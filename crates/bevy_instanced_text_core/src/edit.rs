//! Bridge from Bevy's [`bevy::text::TextEdit`] command enum to our content +
//! selection model.
//!
//! Bevy's first-party text input drives an `EditableText` by queueing
//! [`TextEdit`] commands that a system applies in [`PostUpdate`]. This module
//! offers the same workflow for [`InstancedText`]
//! views: queue commands on a [`TextEditQueue`] and
//! [`apply_text_edit_queue`] applies them (in
//! [`TextEditSystems::ApplyEdits`]).
//!
//! # Mutation
//!
//! [`TextContent`] is read-only, so destructive commands (`Insert`,
//! `Backspace`, `Paste`, ...) need an [`EditableContent`] implementation and a
//! plugin built with
//! [`TextEditingPlugin::editable`](crate::TextEditingPlugin::editable).
//! Without it, only cursor/selection movement and `Copy` are applied.
//!
//! # Supported commands
//!
//! Movement and selection: `Left`, `Right`, `WordLeft`, `WordRight`, `Up`,
//! `Down`, `TextStart`, `TextEnd`, `HardLineStart`, `HardLineEnd`, `LineStart`,
//! `LineEnd`, `CollapseSelection`, `SelectAll`, `SelectAllIfCollapsed`.
//! Clipboard: `Copy`, plus `Cut`/`Paste` for editable content. Text:
//! `Insert`, `Backspace`, `BackspaceWord`, `Delete`, `DeleteWord`,
//! `ImeSetCompose`, `ImeCommit` (the last four only for editable content, apart
//! from `ImeSetCompose` which only updates [`ImePreedit`]).
//!
//! Not supported (ignored): the point-based commands (`MoveToPoint`,
//! `SelectWordAtPoint`, `SelectLineAtPoint`, `SelectedHardLineAtPoint`,
//! `ExtendSelectionToPoint`, `ShiftClickExtension`; pointer observers already
//! cover these) and the scroll commands (`ScrollByLines`, `ScrollTo`,
//! `ScrollBy`; scrolling is driven by `ScrollPosition`).
//!
//! # Semantics and limits
//!
//! * Offsets are Unicode scalar values (`char`s), not grapheme clusters.
//! * `Up`/`Down` and line start/end operate on buffer (hard) lines; there is no
//!   soft-wrap awareness and no sticky column.
//! * Any command collapses secondary cursors to the primary selection.
//! * Word motion looks at most 256 chars away.

use core::ops::Range;

use crate::view::{InstancedText, TextContent, TextLayoutSystems};
use bevy::clipboard::{Clipboard, ClipboardPlugin, ClipboardRead};
use bevy::prelude::*;
use bevy::text::{TextEdit, TextReadWriteMode};

use crate::clipboard::{CopySelectionError, copy_selection, selection_text};
use crate::color::{TextCursorColor, TextSelectionColor};
use crate::cursor::{CursorBlink, CursorSettings, CursorStyle};
use crate::selection::{Selection, SelectionCollection, SelectionId, SelectionMode};
use crate::text_edit::{
    Anchor, AnchorBias, AnchorId, AnchorSet, CharOffset, EditDelta, EditVersion,
};
use crate::text_state::{CursorState, SelectableText, SelectionHighlight, SelectionState};

/// Content that can be mutated by character range, enabling destructive
/// [`TextEdit`] commands.
pub trait EditableContent: TextContent {
    /// Replace the characters in `range` (char offsets, already clamped to the
    /// content length) with `text`.
    fn replace_chars(&mut self, range: Range<usize>, text: &str);
}

impl EditableContent for String {
    fn replace_chars(&mut self, range: Range<usize>, text: &str) {
        let byte = |chars: usize| {
            self.char_indices()
                .nth(chars)
                .map_or(self.len(), |(b, _)| b)
        };
        let (start, end) = (byte(range.start), byte(range.end));
        self.replace_range(start..end, text);
    }
}

/// Signature of the mutation hook installed by
/// [`TextEditingPlugin::editable`](crate::TextEditingPlugin::editable).
pub type ReplaceChars<T> = fn(&mut T, Range<usize>, &str);

/// Resource holding the mutation hook for content type `T` (`None` = read-only).
#[derive(Resource)]
pub struct ContentMutator<T: TextContent>(pub Option<ReplaceChars<T>>);

/// Opt-in marker making a view keyboard-editable: focused keyboard input is
/// mapped to [`TextEdit`] commands, IME is enabled while focused, and
/// [`ImePreedit`] tracks composition.
///
/// Editing can be restricted per entity with Bevy's [`TextReadWriteMode`].
#[derive(Component, Clone, Copy, Debug, Reflect)]
#[reflect(Component, Default, Debug)]
#[require(SelectableText, TextEditQueue, ImePreedit, crate::CursorState)]
pub struct TextEditable {
    /// Whether Enter inserts a newline.
    pub allow_newlines: bool,
}

impl Default for TextEditable {
    fn default() -> Self {
        Self {
            allow_newlines: true,
        }
    }
}

/// Pending [`TextEdit`] commands for a view, applied in order each frame.
#[derive(Component, Default)]
pub struct TextEditQueue {
    pending: Vec<TextEdit>,
    pending_paste: Option<ClipboardRead>,
}

impl TextEditQueue {
    /// Queue a Bevy [`TextEdit`] command (applied in [`PostUpdate`]).
    pub fn queue_edit(&mut self, edit: TextEdit) {
        self.pending.push(edit);
    }

    /// Commands waiting to be applied.
    pub fn pending(&self) -> &[TextEdit] {
        &self.pending
    }

    /// Whether nothing is waiting (including an in-flight async paste).
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty() && self.pending_paste.is_none()
    }

    /// Drop every queued command and any in-flight paste.
    pub fn clear(&mut self) {
        self.pending.clear();
        self.pending_paste = None;
    }
}

/// In-progress IME composition (excluded from the content, like Bevy's preedit).
#[derive(Component, Default, Clone, Debug, PartialEq, Eq)]
pub struct ImePreedit {
    /// Preedit string; empty when not composing.
    pub value: String,
    /// Selection within `value` as byte offsets `(anchor, focus)`, or `None` to
    /// hide the caret.
    pub cursor: Option<(usize, usize)>,
}

impl ImePreedit {
    /// Whether an IME composition is active.
    pub fn is_composing(&self) -> bool {
        !self.value.is_empty()
    }
}

/// Result of applying one command.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EditOutcome {
    /// The content text was mutated.
    pub text_changed: bool,
    /// The selection / caret may have moved.
    pub selection_changed: bool,
    /// The command is unsupported or was rejected (read-only mode, no mutation hook, ...).
    pub ignored: bool,
}

fn needs_mutation(edit: &TextEdit) -> bool {
    matches!(
        edit,
        TextEdit::Cut
            | TextEdit::Paste
            | TextEdit::Insert(_)
            | TextEdit::Backspace
            | TextEdit::BackspaceWord
            | TextEdit::Delete
            | TextEdit::DeleteWord
            | TextEdit::ImeCommit { .. }
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Space,
    Word,
    Other,
}

fn class(c: char) -> CharClass {
    if c.is_whitespace() {
        CharClass::Space
    } else if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else {
        CharClass::Other
    }
}

const WORD_WINDOW: usize = 256;

fn word_start_before<T: TextContent>(content: &T, pos: usize) -> usize {
    let from = pos.saturating_sub(WORD_WINDOW);
    let text = content.slice_chars(from..pos);
    let mut idx = pos;
    let mut run: Option<CharClass> = None;
    for c in text.chars().rev() {
        let cl = class(c);
        match run {
            None if cl == CharClass::Space => {}
            None => run = Some(cl),
            Some(r) if r != cl => break,
            Some(_) => {}
        }
        idx -= 1;
    }
    idx
}

fn word_end_after<T: TextContent>(content: &T, pos: usize) -> usize {
    let to = (pos + WORD_WINDOW).min(content.char_count());
    let text = content.slice_chars(pos..to);
    let mut idx = pos;
    let mut run: Option<CharClass> = None;
    for c in text.chars() {
        let cl = class(c);
        match run {
            None if cl == CharClass::Space => {}
            None => run = Some(cl),
            Some(r) if r != cl => break,
            Some(_) => {}
        }
        idx += 1;
    }
    idx
}

struct Editor<'a, T: TextContent> {
    content: &'a mut T,
    mutator: Option<ReplaceChars<T>>,
    sel: &'a mut SelectionState,
    text_changed: bool,
}

impl<T: TextContent> Editor<'_, T> {
    fn len(&self) -> usize {
        self.content.char_count()
    }
    fn head(&self) -> usize {
        self.sel.selections.primary().head_offset().0
    }
    fn anchor(&self) -> usize {
        self.sel.selections.primary().anchor_offset().0
    }
    fn has_selection(&self) -> bool {
        self.sel.selections.primary().has_selection()
    }
    fn range(&self) -> (usize, usize) {
        let (s, e) = self.sel.selections.primary().range();
        (s.0, e.0)
    }

    fn set(&mut self, head: usize, anchor: usize) {
        let len = self.len();
        self.sel.selections.clear_secondary();
        let p = self.sel.selections.primary_mut();
        p.head.offset = CharOffset(head.min(len));
        p.anchor.offset = CharOffset(anchor.min(len));
        p.mode = SelectionMode::Simple;
    }

    fn move_head(&mut self, target: usize, extend: bool) {
        let anchor = if extend { self.anchor() } else { target };
        self.set(target, anchor);
    }

    fn replace(&mut self, range: Range<usize>, text: &str) {
        let Some(mutator) = self.mutator else { return };
        let len = self.len();
        let range = range.start.min(len)..range.end.min(len);
        if range.is_empty() && text.is_empty() {
            return;
        }
        mutator(self.content, range.clone(), text);
        self.text_changed = true;
        let caret = range.start + text.chars().count();
        self.set(caret, caret);
    }

    fn delete_or_selection(&mut self, fallback: Range<usize>) {
        if self.has_selection() {
            let (s, e) = self.range();
            self.replace(s..e, "");
        } else {
            self.replace(fallback, "");
        }
    }

    fn vertical(&mut self, down: bool, extend: bool) {
        let head = self.head();
        let line = self.content.char_to_line(head);
        let col = head - self.content.line_to_char(line);
        let last = self.content.line_count().saturating_sub(1);
        let target = if down {
            if line >= last {
                self.len()
            } else {
                self.content.line_to_char(line + 1) + col.min(self.content.line_len_chars(line + 1))
            }
        } else if line == 0 {
            0
        } else {
            self.content.line_to_char(line - 1) + col.min(self.content.line_len_chars(line - 1))
        };
        self.move_head(target, extend);
    }

    fn line_bounds(&self) -> (usize, usize) {
        let line = self.content.char_to_line(self.head());
        let start = self.content.line_to_char(line);
        (start, start + self.content.line_len_chars(line))
    }
}

/// Apply a single [`TextEdit`] to `content` and `sel`.
///
/// `mutator` enables destructive commands (see the module docs). A pending
/// async `Paste` is reported through `pending_paste` so the caller can retry it
/// on a later frame.
#[expect(
    clippy::too_many_arguments,
    reason = "Public pure entry point taking each piece of view state explicitly"
)]
pub fn apply_text_edit<T: TextContent>(
    edit: &TextEdit,
    content: &mut T,
    mutator: Option<ReplaceChars<T>>,
    sel: &mut SelectionState,
    preedit: &mut ImePreedit,
    clipboard: &mut Clipboard,
    mode: TextReadWriteMode,
    pending_paste: &mut Option<ClipboardRead>,
) -> EditOutcome {
    let mut out = EditOutcome::default();
    if mode == TextReadWriteMode::Static
        || (mode == TextReadWriteMode::ReadOnly && edit.is_destructive())
        || (mutator.is_none() && needs_mutation(edit))
    {
        out.ignored = true;
        return out;
    }
    let mut ed = Editor {
        content,
        mutator,
        sel,
        text_changed: false,
    };
    out.selection_changed = true;
    match edit {
        TextEdit::Copy => {
            match copy_selection(ed.sel, &*ed.content, clipboard) {
                Ok(()) | Err(CopySelectionError::EmptySelection) => {}
                Err(CopySelectionError::Clipboard(err)) => warn!("clipboard copy failed: {err}"),
            }
            out.selection_changed = false;
        }
        TextEdit::Cut => {
            if let Some(text) = selection_text(ed.sel, &*ed.content) {
                match clipboard.set_text(text) {
                    Ok(()) => {
                        let (s, e) = ed.range();
                        ed.replace(s..e, "");
                    }
                    // Do not delete text that could not be placed on the clipboard.
                    Err(err) => warn!("clipboard cut failed: {err}"),
                }
            }
        }
        TextEdit::Paste => {
            let mut read = clipboard.fetch_text();
            match read.poll_result() {
                Some(Ok(text)) => {
                    let (s, e) = ed.range();
                    ed.replace(s..e, &text);
                }
                Some(Err(_)) => {}
                None => *pending_paste = Some(read),
            }
        }
        TextEdit::Insert(text) | TextEdit::ImeCommit { value: text } => {
            if matches!(edit, TextEdit::ImeCommit { .. }) {
                *preedit = ImePreedit::default();
            }
            let (s, e) = ed.range();
            ed.replace(s..e, text.as_str());
        }
        TextEdit::Backspace => {
            let h = ed.head();
            ed.delete_or_selection(h.saturating_sub(1)..h);
        }
        TextEdit::BackspaceWord => {
            let h = ed.head();
            let start = word_start_before(&*ed.content, h);
            ed.delete_or_selection(start..h);
        }
        TextEdit::Delete => {
            let h = ed.head();
            ed.delete_or_selection(h..h + 1);
        }
        TextEdit::DeleteWord => {
            let h = ed.head();
            let end = word_end_after(&*ed.content, h);
            ed.delete_or_selection(h..end);
        }
        TextEdit::Left(extend) => {
            if !extend && ed.has_selection() {
                let s = ed.range().0;
                ed.set(s, s);
            } else {
                let h = ed.head().saturating_sub(1);
                ed.move_head(h, *extend);
            }
        }
        TextEdit::Right(extend) => {
            if !extend && ed.has_selection() {
                let e = ed.range().1;
                ed.set(e, e);
            } else {
                let h = ed.head() + 1;
                ed.move_head(h.min(ed.len()), *extend);
            }
        }
        TextEdit::WordLeft(extend) => {
            let t = word_start_before(&*ed.content, ed.head());
            ed.move_head(t, *extend);
        }
        TextEdit::WordRight(extend) => {
            let t = word_end_after(&*ed.content, ed.head());
            ed.move_head(t, *extend);
        }
        TextEdit::Up(extend) => ed.vertical(false, *extend),
        TextEdit::Down(extend) => ed.vertical(true, *extend),
        TextEdit::TextStart(extend) => ed.move_head(0, *extend),
        TextEdit::TextEnd(extend) => {
            let len = ed.len();
            ed.move_head(len, *extend);
        }
        TextEdit::HardLineStart(extend) | TextEdit::LineStart(extend) => {
            let t = ed.line_bounds().0;
            ed.move_head(t, *extend);
        }
        TextEdit::HardLineEnd(extend) | TextEdit::LineEnd(extend) => {
            let t = ed.line_bounds().1;
            ed.move_head(t, *extend);
        }
        TextEdit::CollapseSelection => {
            let h = ed.head();
            ed.set(h, h);
        }
        TextEdit::SelectAll => {
            let len = ed.len();
            ed.set(len, 0);
        }
        TextEdit::SelectAllIfCollapsed => {
            if !ed.has_selection() {
                let len = ed.len();
                ed.set(len, 0);
            } else {
                out.selection_changed = false;
            }
        }
        TextEdit::ImeSetCompose { value, cursor } => {
            preedit.value = value.to_string();
            preedit.cursor = if value.is_empty() {
                None
            } else {
                cursor.map(|c| (c.anchor, c.focus))
            };
            out.selection_changed = false;
        }
        TextEdit::MoveToPoint(_)
        | TextEdit::SelectWordAtPoint(_)
        | TextEdit::SelectLineAtPoint(_)
        | TextEdit::SelectedHardLineAtPoint(_)
        | TextEdit::ExtendSelectionToPoint(_)
        | TextEdit::ShiftClickExtension(_)
        | TextEdit::ScrollByLines(_)
        | TextEdit::ScrollTo(_)
        | TextEdit::ScrollBy(_) => {
            out.selection_changed = false;
            out.ignored = true;
        }
    }
    out.text_changed = ed.text_changed;
    out
}

type EditRow<T> = (
    &'static mut InstancedText<T>,
    &'static mut TextEditQueue,
    &'static mut SelectionState,
    Option<&'static mut CursorState>,
    Option<&'static mut ImePreedit>,
    Option<&'static TextReadWriteMode>,
    Option<&'static CursorSettings>,
    Option<&'static mut CursorBlink>,
);

/// Drain every [`TextEditQueue`] and apply its commands.
///
/// Runs in [`TextEditSystems::ApplyEdits`].
/// The content component is only flagged as changed when text was mutated.
pub fn apply_text_edit_queue<T: TextContent>(
    mut views: Query<EditRow<T>>,
    mutator: Res<ContentMutator<T>>,
    mut clipboard: ResMut<Clipboard>,
) {
    for (mut content, mut queue, mut sel, mut cursor, mut preedit, mode, settings, mut blink) in
        &mut views
    {
        if queue.is_empty() {
            continue;
        }
        let mode = mode.copied().unwrap_or_default();
        let mut local_preedit = ImePreedit::default();
        let queue = &mut *queue;

        // Resume a paste that was still pending on an earlier frame; edits queued
        // behind it keep their order.
        if let Some(mut read) = queue.pending_paste.take() {
            match read.poll_result() {
                Some(Ok(text)) => {
                    let outcome = apply_text_edit(
                        &TextEdit::Insert(text.as_str().into()),
                        &mut content.bypass_change_detection().0,
                        mutator.0,
                        &mut sel,
                        preedit.as_deref_mut().unwrap_or(&mut local_preedit),
                        &mut clipboard,
                        mode,
                        &mut None,
                    );
                    if outcome.text_changed {
                        content.set_changed();
                    }
                }
                Some(Err(_)) => {}
                None => {
                    queue.pending_paste = Some(read);
                    continue;
                }
            }
        }

        let edits = core::mem::take(&mut queue.pending);
        let mut iter = edits.into_iter();
        let mut moved = false;
        while let Some(edit) = iter.next() {
            let outcome = apply_text_edit(
                &edit,
                &mut content.bypass_change_detection().0,
                mutator.0,
                &mut sel,
                preedit.as_deref_mut().unwrap_or(&mut local_preedit),
                &mut clipboard,
                mode,
                &mut queue.pending_paste,
            );
            if outcome.text_changed {
                content.set_changed();
            }
            moved |= outcome.selection_changed || outcome.text_changed;
            if queue.pending_paste.is_some() {
                queue.pending.extend(iter);
                break;
            }
        }
        if moved {
            let head = sel.selections.primary().head_offset();
            if let Some(cursor) = cursor.as_deref_mut() {
                cursor.position = head;
            }
            if let (Some(blink), Some(settings)) = (blink.as_deref_mut(), settings) {
                blink.reset_on_move(settings);
            }
        }
    }
}

/// System sets registered by [`TextEditingPlugin`].
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum TextEditSystems {
    /// Applies every [`TextEditQueue`] to content + selection, in `PostUpdate`
    /// before [`TextLayoutSystems`]. Input crates
    /// (e.g. `bevy_instanced_text_widgets`) order themselves around this set.
    ApplyEdits,
}

/// Registers the editing model for content type `T`: the reflected selection /
/// cursor / anchor types, [`ClipboardPlugin`] (as `bevy_text` does), the
/// [`ContentMutator<T>`] hook and [`apply_text_edit_queue::<T>`].
///
/// This plugin is input-agnostic: anything may push [`TextEdit`] commands onto a
/// [`TextEditQueue`]. The default plugin is read-only (selection, caret
/// movement, copy); [`editable`](Self::editable) additionally applies
/// destructive commands. Unique per content type.
pub struct TextEditingPlugin<T: TextContent> {
    mutator: Option<ReplaceChars<T>>,
}

impl<T: TextContent> Default for TextEditingPlugin<T> {
    fn default() -> Self {
        Self { mutator: None }
    }
}

impl<T: TextContent> TextEditingPlugin<T> {
    /// Install an explicit mutation hook (`None` = read-only). Prefer
    /// [`editable`](Self::editable) for [`EditableContent`] types.
    pub fn with_mutator(mutator: Option<ReplaceChars<T>>) -> Self {
        Self { mutator }
    }
}

impl<T: EditableContent> TextEditingPlugin<T> {
    /// Like [`default`](Default::default) but lets queued `TextEdit` commands
    /// (typing, deleting, paste, IME commit) mutate the content.
    pub fn editable() -> Self {
        Self {
            mutator: Some(T::replace_chars),
        }
    }
}

impl<T: TextContent> Plugin for TextEditingPlugin<T> {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<ClipboardPlugin>() {
            app.add_plugins(ClipboardPlugin);
        }
        if !app.is_plugin_added::<TextEditingTypesPlugin>() {
            app.add_plugins(TextEditingTypesPlugin);
        }
        app.insert_resource(ContentMutator::<T>(self.mutator));
        app.add_systems(
            PostUpdate,
            apply_text_edit_queue::<T>.in_set(TextEditSystems::ApplyEdits),
        );
    }
}

/// Content-type independent half of [`TextEditingPlugin`], added once.
struct TextEditingTypesPlugin;

impl Plugin for TextEditingTypesPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<CharOffset>()
            .register_type::<AnchorId>()
            .register_type::<SelectionId>()
            .register_type::<EditVersion>()
            .register_type::<AnchorBias>()
            .register_type::<Anchor>()
            .register_type::<EditDelta>()
            .register_type::<AnchorSet>()
            .register_type::<Selection>()
            .register_type::<SelectionCollection>()
            .register_type::<SelectionMode>()
            .register_type::<SelectableText>()
            .register_type::<SelectionHighlight>()
            .register_type::<CursorSettings>()
            .register_type::<CursorStyle>()
            .register_type::<CursorBlink>()
            .register_type::<CursorState>()
            .register_type::<SelectionState>()
            .register_type::<TextCursorColor>()
            .register_type::<TextSelectionColor>()
            .register_type::<TextEditable>();
        app.configure_sets(
            PostUpdate,
            TextEditSystems::ApplyEdits.before(TextLayoutSystems),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        text: String,
        sel: SelectionState,
        preedit: ImePreedit,
        clipboard: Clipboard,
        paste: Option<ClipboardRead>,
        mutator: Option<ReplaceChars<String>>,
        mode: TextReadWriteMode,
    }

    impl Fixture {
        fn new(text: &str, head: usize) -> Self {
            let mut sel = SelectionState::default();
            sel.selections.set_cursor(head);
            Self {
                text: text.into(),
                sel,
                preedit: ImePreedit::default(),
                clipboard: Clipboard::default(),
                paste: None,
                mutator: Some(<String as EditableContent>::replace_chars),
                mode: TextReadWriteMode::Editable,
            }
        }

        fn apply(&mut self, edit: TextEdit) -> EditOutcome {
            apply_text_edit(
                &edit,
                &mut self.text,
                self.mutator,
                &mut self.sel,
                &mut self.preedit,
                &mut self.clipboard,
                self.mode,
                &mut self.paste,
            )
        }

        fn head(&self) -> usize {
            self.sel.selections.primary().head_offset().0
        }
        fn range(&self) -> (usize, usize) {
            let (s, e) = self.sel.selections.primary().range();
            (s.0, e.0)
        }
    }

    #[test]
    fn insert_and_backspace_use_char_offsets() {
        let mut f = Fixture::new("héllo", 2);
        assert!(f.apply(TextEdit::Insert("→".into())).text_changed);
        assert_eq!(f.text, "hé→llo");
        assert_eq!(f.head(), 3);
        f.apply(TextEdit::Backspace);
        assert_eq!(f.text, "héllo");
        f.apply(TextEdit::Delete);
        assert_eq!(f.text, "hélo");
        assert_eq!(f.head(), 2);
    }

    #[test]
    fn typing_replaces_selection() {
        let mut f = Fixture::new("hello world", 0);
        f.apply(TextEdit::SelectAll);
        assert_eq!(f.range(), (0, 11));
        f.apply(TextEdit::Insert("x".into()));
        assert_eq!(f.text, "x");
        assert_eq!(f.head(), 1);
    }

    #[test]
    fn horizontal_movement_and_selection_extension() {
        let mut f = Fixture::new("abc", 1);
        f.apply(TextEdit::Right(true));
        assert_eq!(f.range(), (1, 2));
        // Non-extending Left collapses a selection to its start.
        f.apply(TextEdit::Left(false));
        assert_eq!(
            (f.head(), f.sel.selections.primary().has_selection()),
            (1, false)
        );
        f.apply(TextEdit::TextEnd(false));
        assert_eq!(f.head(), 3);
        f.apply(TextEdit::Right(false));
        assert_eq!(f.head(), 3);
    }

    #[test]
    fn word_motion_and_deletion() {
        let mut f = Fixture::new("foo bar  baz", 12);
        f.apply(TextEdit::WordLeft(false));
        assert_eq!(f.head(), 9);
        f.apply(TextEdit::WordLeft(false));
        assert_eq!(f.head(), 4);
        f.apply(TextEdit::WordRight(false));
        assert_eq!(f.head(), 7);
        f.apply(TextEdit::BackspaceWord);
        assert_eq!(f.text, "foo   baz");
        f.apply(TextEdit::DeleteWord);
        assert_eq!(f.text, "foo ");
    }

    #[test]
    fn vertical_movement_keeps_column_and_clamps() {
        let mut f = Fixture::new("abcd\nxy\nlonger", 3);
        f.apply(TextEdit::Down(false));
        assert_eq!(f.head(), 7); // clamped to end of "xy"
        f.apply(TextEdit::Down(false));
        assert_eq!(f.head(), 8 + 2);
        f.apply(TextEdit::Up(false));
        f.apply(TextEdit::Up(false));
        f.apply(TextEdit::Up(false));
        assert_eq!(f.head(), 0);
        f.apply(TextEdit::TextEnd(false));
        f.apply(TextEdit::HardLineStart(true));
        assert_eq!(f.range(), (8, 14));
        f.apply(TextEdit::HardLineEnd(false));
        assert_eq!(f.head(), 14);
    }

    // Uses the in-process fallback buffer; with `system_clipboard` the OS clipboard
    // may be unavailable (headless) and tests must not clobber the user's clipboard.
    #[cfg(not(feature = "system_clipboard"))]
    #[test]
    fn copy_cut_paste_round_trip_through_clipboard() {
        let mut f = Fixture::new("hello world", 0);
        f.apply(TextEdit::Right(true));
        f.apply(TextEdit::Right(true));
        f.apply(TextEdit::Copy);
        f.apply(TextEdit::TextEnd(false));
        f.apply(TextEdit::Paste);
        assert_eq!(f.text, "hello worldhe");
        f.apply(TextEdit::SelectAll);
        f.apply(TextEdit::Cut);
        assert_eq!(f.text, "");
        f.apply(TextEdit::Paste);
        assert_eq!(f.text, "hello worldhe");
    }

    #[test]
    fn read_only_content_supports_navigation_and_copy_only() {
        let mut f = Fixture::new("hello", 0);
        f.mutator = None;
        assert!(f.apply(TextEdit::Insert("x".into())).ignored);
        assert!(f.apply(TextEdit::Backspace).ignored);
        assert_eq!(f.text, "hello");
        let out = f.apply(TextEdit::Right(false));
        assert!(!out.ignored);
        assert_eq!(f.head(), 1);
        f.apply(TextEdit::SelectAll);
        assert_eq!(f.range(), (0, 5));
    }

    #[test]
    fn read_write_mode_gates_destructive_edits() {
        let mut f = Fixture::new("abc", 3);
        f.mode = TextReadWriteMode::ReadOnly;
        assert!(f.apply(TextEdit::Backspace).ignored);
        assert!(!f.apply(TextEdit::Left(false)).ignored);
        f.mode = TextReadWriteMode::Static;
        assert!(f.apply(TextEdit::Left(false)).ignored);
        assert_eq!(f.text, "abc");
    }

    #[test]
    fn ime_compose_and_commit() {
        let mut f = Fixture::new("ab", 2);
        f.apply(TextEdit::ImeSetCompose {
            value: "ni".into(),
            cursor: Some(bevy::text::PreeditCursor {
                anchor: 1,
                focus: 2,
            }),
        });
        assert!(f.preedit.is_composing());
        assert_eq!(f.preedit.cursor, Some((1, 2)));
        assert_eq!(f.text, "ab", "preedit is excluded from the content");
        f.apply(TextEdit::ImeCommit {
            value: "你".into()
        });
        assert_eq!(f.text, "ab你");
        assert!(!f.preedit.is_composing());
        f.apply(TextEdit::clear_ime_compose());
        assert_eq!(f.preedit, ImePreedit::default());
    }

    #[test]
    fn point_and_scroll_commands_are_reported_ignored() {
        let mut f = Fixture::new("abc", 0);
        assert!(f.apply(TextEdit::MoveToPoint(Vec2::ZERO)).ignored);
        assert!(f.apply(TextEdit::ScrollByLines(1.0)).ignored);
    }

    #[test]
    fn queue_is_applied_in_order_by_the_system() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<Clipboard>()
            .insert_resource(ContentMutator::<String>(Some(
                <String as EditableContent>::replace_chars,
            )))
            .add_systems(Update, apply_text_edit_queue::<String>);
        let e = app
            .world_mut()
            .spawn((
                InstancedText::<String>::new("ac"),
                TextEditQueue::default(),
                SelectionState::default(),
                CursorState::default(),
            ))
            .id();
        {
            let mut q = app.world_mut().get_mut::<TextEditQueue>(e).unwrap();
            q.queue_edit(TextEdit::Right(false));
            q.queue_edit(TextEdit::Insert("b".into()));
            q.queue_edit(TextEdit::TextEnd(true));
        }
        app.update();
        let w = app.world();
        assert_eq!(w.get::<InstancedText<String>>(e).unwrap().0, "abc");
        assert!(w.get::<TextEditQueue>(e).unwrap().is_empty());
        assert_eq!(w.get::<CursorState>(e).unwrap().position, CharOffset(3));
    }
}
