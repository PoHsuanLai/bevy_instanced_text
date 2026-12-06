//! Display-row aware caret motions.
//!
//! `Up` / `Down` move by display row (soft wrap and hidden lines included) and
//! keep a preferred horizontal position across consecutive vertical moves.
//! `LineStart` / `LineEnd` go to the edges of the display row the caret is on.
//! All of them need the view's [`DisplayLayout`]; [`apply_text_edit_queue`]
//! falls back to the content-only motions of [`apply_text_edit`] when no
//! usable layout exists. [`apply_visual_motion`] is the same step for one
//! [`Selection`], for editors that move several.
//!
//! [`apply_text_edit_queue`]: crate::apply_text_edit_queue
//! [`apply_text_edit`]: crate::apply_text_edit

use bevy::prelude::*;
use bevy::text::TextEdit;
use unicode_segmentation::UnicodeSegmentation;

use crate::selection::{Selection, SelectionMode};
use crate::text_edit::CharOffset;
use crate::text_state::SelectionState;
use crate::view::{DisplayLayout, LayoutRow, SourceByte, TextContent};

/// Bytes of a buffer line inspected on each side of a position when snapping
/// to a grapheme boundary.
const GRAPHEME_WINDOW_BYTES: usize = 256;

/// Horizontal position a caret keeps across consecutive `Up` / `Down` moves.
///
/// The position is only honoured while the caret is still where the last
/// vertical move left it, so any other move (typing, clicking, `Left`, ...)
/// implicitly starts a new run.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct PreferredCaretX {
    /// Row-relative pixel x (including the row's `x_offset`).
    pub x: f32,
    /// Where the caret landed after the vertical move that set `x`.
    pub at: CharOffset,
    /// Whether `x` is set.
    pub active: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Motion {
    Up,
    Down,
    RowStart,
    RowEnd,
}

fn motion_of(edit: &TextEdit) -> Option<(Motion, bool)> {
    match *edit {
        TextEdit::Up(extend) => Some((Motion::Up, extend)),
        TextEdit::Down(extend) => Some((Motion::Down, extend)),
        TextEdit::LineStart(extend) => Some((Motion::RowStart, extend)),
        TextEdit::LineEnd(extend) => Some((Motion::RowEnd, extend)),
        _ => None,
    }
}

/// The selection a display-row motion moves `selection` to.
///
/// `edit` is `TextEdit::Up`, `Down`, `LineStart` or `LineEnd`; its flag says
/// whether to extend the selection. `Up` / `Down` move by display row (soft wrap
/// and hidden lines included) and keep the selection's own
/// [`preferred_x`](Selection::preferred_x) across consecutive moves, the way
/// parley's `Selection::next_visual_line` keeps `h_pos`. `LineStart` /
/// `LineEnd` go to the edges of the display row.
///
/// Returns `None` when `edit` is another command, or when `layout` doesn't hold
/// the selection's row (it covers only the rows around the viewport). Callers
/// then fall back to the buffer-line motion of
/// [`apply_text_edit`](crate::apply_text_edit).
///
/// `layout` must describe the current content: a stale layout isn't detected
/// and can move to the wrong row. After an edit, until the next layout pass,
/// use `apply_text_edit` instead.
///
/// An editor with several selections calls this once per selection.
///
/// ```
/// # use bevy::text::TextEdit;
/// # use bevy_instanced_text_core::{apply_visual_motion, DisplayLayout, Selection};
/// # let layout = DisplayLayout::default();
/// let text = String::from("one\ntwo");
/// let selection = Selection::cursor(1);
/// let moved = apply_visual_motion(&selection, &TextEdit::Down(false), &text, &layout)
///     .unwrap_or(selection); // no laid-out rows here: keep it as it was
/// # assert_eq!(moved.head_offset().0, 1);
/// ```
pub fn apply_visual_motion<T: TextContent>(
    selection: &Selection,
    edit: &TextEdit,
    content: &T,
    layout: &DisplayLayout,
) -> Option<Selection> {
    let (motion, extend) = motion_of(edit)?;
    let len = content.char_count();
    let head = selection.head_offset().0.min(len);
    let anchor = selection.anchor_offset().0.min(len);
    let (target, preferred_x) =
        visual_target(content, layout, head, motion, selection.preferred_x())?;
    let mut moved = selection.clone();
    moved.head.offset = CharOffset(target);
    moved.anchor.offset = CharOffset(if extend { anchor } else { target });
    moved.mode = SelectionMode::Simple;
    moved.set_preferred_x(preferred_x);
    Some(moved)
}

/// [`apply_visual_motion`] on a view's primary selection, keeping the view's
/// [`PreferredCaretX`] in step. Returns whether the edit was handled; otherwise
/// nothing changed.
pub(crate) fn apply_view_visual_motion<T: TextContent>(
    edit: &TextEdit,
    content: &T,
    sel: &mut SelectionState,
    layout: &DisplayLayout,
    preferred: Option<&mut PreferredCaretX>,
) -> bool {
    let mut primary = sel.selections.primary().clone();
    if let Some(p) = preferred.as_deref()
        && p.active
        && p.at == primary.head.offset
    {
        primary.set_preferred_x(Some(p.x));
    }
    let Some(moved) = apply_visual_motion(&primary, edit, content, layout) else {
        return false;
    };
    if let Some(p) = preferred
        && let Some(x) = moved.preferred_x()
    {
        *p = PreferredCaretX {
            x,
            at: moved.head.offset,
            active: true,
        };
    }
    sel.selections.clear_secondary();
    sel.selections.replace_primary(moved);
    true
}

/// The target char offset of `motion` from `head`, and the preferred x to keep
/// (vertical moves only).
fn visual_target<T: TextContent>(
    content: &T,
    layout: &DisplayLayout,
    head: usize,
    motion: Motion,
    preferred_x: Option<f32>,
) -> Option<(usize, Option<f32>)> {
    let (row, byte_in_row) = locate(content, layout, head)?;
    match motion {
        Motion::RowStart => Some((offset_at(content, row, SourceByte::ZERO), None)),
        Motion::RowEnd => Some((row_end_offset(content, row), None)),
        Motion::Up | Motion::Down => {
            let x = match preferred_x {
                Some(x) => x,
                None => row.x_offset + layout.x_at_byte(row.display_row, byte_in_row)?,
            };
            let current = row.display_row.0;
            let target_row = if motion == Motion::Up {
                match current.checked_sub(1) {
                    Some(r) => r,
                    None => return Some((0, None)),
                }
            } else {
                current + 1
            };
            let Some(target) = layout.find_line(target_row) else {
                let past_end = layout.visible_rows.end >= layout.total_display_rows;
                return (motion == Motion::Down && past_end).then(|| (content.char_count(), None));
            };
            let byte = layout.byte_at_x(target.display_row, x - target.x_offset)?;
            let mut offset = offset_at(content, target, byte);
            // The end of a soft-wrapped row is also the start of the next one;
            // keep the caret on the row that was targeted.
            let row_end = row_end_offset(content, target);
            if offset > row_end {
                offset = row_end;
            }
            Some((offset, Some(x)))
        }
    }
}

/// The display row holding char `offset` and the row-local source byte there.
fn locate<'a, T: TextContent>(
    content: &T,
    layout: &'a DisplayLayout,
    offset: usize,
) -> Option<(&'a LayoutRow, SourceByte)> {
    let line = content.char_to_line(offset);
    let text = content.line(line);
    let chars_in = offset.saturating_sub(content.line_to_char(line));
    let byte = text
        .char_indices()
        .nth(chars_in)
        .map_or(text.len(), |(b, _)| b);
    let line_u32 = u32::try_from(line).ok()?;
    let (display_row, byte_in_row) = layout.buffer_to_display(line_u32, SourceByte(byte))?;
    Some((layout.find_line(display_row)?, byte_in_row))
}

/// Char offset of the row-local source byte `byte` in `row`, snapped back to a
/// grapheme boundary and clamped to the line's content.
fn offset_at<T: TextContent>(content: &T, row: &LayoutRow, byte: SourceByte) -> usize {
    let line = row.buffer_row.as_usize();
    let text = content.line(line);
    let text = trim_line_break(&text);
    let target = floor_grapheme_boundary(text, row.buffer_byte_offset.0 + byte.0);
    content.line_to_char(line) + text[..target].chars().count()
}

/// Char offset of the visual end of `row`: the end of the line for its last
/// row, otherwise just before the trailing whitespace the wrap left on it.
fn row_end_offset<T: TextContent>(content: &T, row: &LayoutRow) -> usize {
    let line = row.buffer_row.as_usize();
    let text = content.line(line);
    let text = trim_line_break(&text);
    let virtual_bytes: usize = row
        .virtual_byte_ranges
        .iter()
        .map(|r| r.end.0 - r.start.0)
        .sum();
    let row_text = row.text.strip_suffix('\n').unwrap_or(&row.text);
    let source_len = row_text.len().saturating_sub(virtual_bytes);
    let start = floor_grapheme_boundary(text, row.buffer_byte_offset.0);
    let mut end = floor_grapheme_boundary(text, row.buffer_byte_offset.0 + source_len);
    if end < text.len()
        && let Some(last) = text[start..end].graphemes(true).next_back()
        && last.chars().all(char::is_whitespace)
    {
        end -= last.len();
    }
    content.line_to_char(line) + text[..end].chars().count()
}

fn trim_line_break(text: &str) -> &str {
    let text = text.strip_suffix('\n').unwrap_or(text);
    text.strip_suffix('\r').unwrap_or(text)
}

/// Largest grapheme boundary of `text` that is at or before `byte`.
fn floor_grapheme_boundary(text: &str, byte: usize) -> usize {
    if byte >= text.len() {
        return text.len();
    }
    let mut from = byte.saturating_sub(GRAPHEME_WINDOW_BYTES);
    while !text.is_char_boundary(from) {
        from -= 1;
    }
    text[from..]
        .grapheme_indices(true)
        .map(|(i, _)| from + i)
        .take_while(|&i| i <= byte)
        .last()
        .unwrap_or(from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::{BufferLine, DisplayRow, RowByte};
    use bevy::platform::sync::Arc;

    /// Monospace layout (8px cells, no shaping) of `String` content soft-wrapped
    /// at `wrap` chars.
    fn layout_for(content: &str, wrap: usize) -> DisplayLayout {
        let mut lines = Vec::new();
        for (idx, line) in content.split('\n').enumerate() {
            let chars: Vec<char> = line.chars().collect();
            let mut start = 0;
            let mut first = true;
            while first || start < chars.len() {
                let end = (start + wrap).min(chars.len());
                let text: String = chars[start..end].iter().collect();
                let byte_off = chars[..start].iter().map(|c| c.len_utf8()).sum();
                lines.push(LayoutRow {
                    display_row: DisplayRow(lines.len() as u32),
                    buffer_row: BufferLine(idx as u32),
                    buffer_byte_offset: SourceByte(byte_off),
                    is_wrap_continuation: !first,
                    y_top: lines.len() as f32 * 16.0,
                    x_offset: 0.0,
                    text,
                    runs: Vec::new(),
                    line_bg: None,
                    line_height: None,
                    shape: None,
                    virtual_byte_ranges: Vec::<core::ops::Range<RowByte>>::new(),
                });
                first = false;
                start = end;
                if start >= chars.len() {
                    break;
                }
            }
        }
        let rows = lines.len() as u32;
        DisplayLayout {
            lines: Arc::new(lines),
            visible_rows: 0..rows,
            total_display_rows: rows,
            ..default()
        }
    }

    fn state(head: usize, anchor: usize) -> SelectionState {
        let mut s = SelectionState::default();
        s.selections.set_selection(head, anchor);
        s
    }

    fn head(s: &SelectionState) -> usize {
        s.selections.primary().head_offset().0
    }

    fn step(
        edit: TextEdit,
        content: &str,
        layout: &DisplayLayout,
        sel: &mut SelectionState,
        pref: &mut PreferredCaretX,
    ) {
        let content = content.to_string();
        assert!(apply_view_visual_motion(
            &edit,
            &content,
            sel,
            layout,
            Some(pref)
        ));
    }

    #[test]
    fn down_moves_by_soft_wrapped_row_not_buffer_line() {
        let text = "abcdefghij\nxy";
        let layout = layout_for(text, 4);
        // Rows: abcd | efgh | ij | xy
        let mut sel = state(1, 1);
        let mut pref = PreferredCaretX::default();
        step(TextEdit::Down(false), text, &layout, &mut sel, &mut pref);
        assert_eq!(head(&sel), 5, "next row of the same buffer line");
        step(TextEdit::Down(false), text, &layout, &mut sel, &mut pref);
        assert_eq!(head(&sel), 9);
        step(TextEdit::Up(false), text, &layout, &mut sel, &mut pref);
        assert_eq!(head(&sel), 5);
    }

    #[test]
    fn public_motion_keeps_preferred_x_per_selection_across_wrapped_rows() {
        // Rows: "abcdefgh" | "ij" (wrapped) | "abcdefgh"
        let text = "abcdefghij\nabcdefgh".to_string();
        let layout = layout_for(&text, 8);
        let down = |s: &Selection| apply_visual_motion(s, &TextEdit::Down(false), &text, &layout);
        // Two carets, in columns 1 and 6 of the first row.
        let a = Selection::cursor(1usize);
        let b = Selection::cursor(6usize);

        // Down onto the short wrapped row: both clamp to its end...
        let a = down(&a).unwrap();
        let b = down(&b).unwrap();
        assert_eq!(a.head_offset().0, 9, "column 1 of the wrapped row");
        assert_eq!(b.head_offset().0, 10, "clamped to the wrapped row's end");
        assert_eq!(a.preferred_x(), Some(8.0));
        assert_eq!(b.preferred_x(), Some(48.0));

        // ...and each gets its own column back on the next long row.
        let a = down(&a).unwrap();
        let b = down(&b).unwrap();
        assert_eq!(a.head_offset().0, 12);
        assert_eq!(b.head_offset().0, 17);

        // Another change to the selection drops the preferred x.
        let mut moved = b.clone();
        moved.head.offset = CharOffset(13);
        assert_eq!(moved.preferred_x(), None);
    }

    #[test]
    fn public_motion_leaves_other_commands_and_unlaid_rows_to_the_caller() {
        let text = "abcd\nefgh".to_string();
        let sel = Selection::cursor(2usize);
        let layout = layout_for(&text, 80);
        assert!(apply_visual_motion(&sel, &TextEdit::Left(false), &text, &layout).is_none());
        assert!(
            apply_visual_motion(
                &sel,
                &TextEdit::Down(false),
                &text,
                &DisplayLayout::default()
            )
            .is_none()
        );
        let extended = apply_visual_motion(&sel, &TextEdit::LineEnd(true), &text, &layout).unwrap();
        assert_eq!(
            (extended.head_offset().0, extended.anchor_offset().0),
            (4, 2)
        );
    }

    #[test]
    fn preferred_x_survives_a_short_row() {
        let text = "abcdef\nx\nabcdef";
        let layout = layout_for(text, 80);
        let mut sel = state(5, 5);
        let mut pref = PreferredCaretX::default();
        step(TextEdit::Down(false), text, &layout, &mut sel, &mut pref);
        assert_eq!(head(&sel), 8, "clamped to the short line end");
        step(TextEdit::Down(false), text, &layout, &mut sel, &mut pref);
        assert_eq!(head(&sel), 14, "column 5 restored on the long line");
        step(TextEdit::Up(false), text, &layout, &mut sel, &mut pref);
        step(TextEdit::Up(false), text, &layout, &mut sel, &mut pref);
        assert_eq!(head(&sel), 5);
    }

    #[test]
    fn preferred_x_is_dropped_once_the_caret_is_moved_elsewhere() {
        let text = "abcdef\nx\nabcdef";
        let layout = layout_for(text, 80);
        let mut sel = state(5, 5);
        let mut pref = PreferredCaretX::default();
        step(TextEdit::Down(false), text, &layout, &mut sel, &mut pref);
        // A click (or any other move) puts the caret somewhere else.
        sel.selections.set_cursor(0usize);
        let mut sel2 = state(7, 7);
        step(TextEdit::Down(false), text, &layout, &mut sel2, &mut pref);
        assert_eq!(head(&sel2), 9, "uses the caret's own column, not column 5");
    }

    #[test]
    fn vertical_moves_land_on_grapheme_boundaries() {
        // Second row holds `e` + U+0301 (one grapheme, two chars).
        let text = "abcd\nae\u{301}bc";
        let layout = layout_for(text, 80);
        let mut sel = state(2, 2);
        let mut pref = PreferredCaretX::default();
        step(TextEdit::Down(false), text, &layout, &mut sel, &mut pref);
        // 8px cells: column 2 would be between `e` and the accent (offset 7).
        assert_eq!(
            head(&sel),
            6,
            "before the cluster, not between e and U+0301"
        );
    }

    #[test]
    fn shift_extends_the_selection_and_keeps_the_anchor() {
        let text = "abcd\nefgh";
        let layout = layout_for(text, 80);
        let mut sel = state(2, 2);
        let mut pref = PreferredCaretX::default();
        step(TextEdit::Down(true), text, &layout, &mut sel, &mut pref);
        assert_eq!(head(&sel), 7);
        assert_eq!(sel.selections.primary().anchor_offset().0, 2);
        step(TextEdit::Up(true), text, &layout, &mut sel, &mut pref);
        assert_eq!(head(&sel), 2);
    }

    #[test]
    fn first_and_last_rows_go_to_text_edges() {
        let text = "abcd\nefgh";
        let layout = layout_for(text, 80);
        let mut pref = PreferredCaretX::default();
        let mut sel = state(2, 2);
        step(TextEdit::Up(false), text, &layout, &mut sel, &mut pref);
        assert_eq!(head(&sel), 0);
        let mut sel = state(7, 7);
        step(TextEdit::Down(false), text, &layout, &mut sel, &mut pref);
        assert_eq!(head(&sel), 9);
    }

    #[test]
    fn line_start_and_end_follow_the_visual_row() {
        let text = "abc def ghi jkl";
        let layout = layout_for(text, 8);
        // Rows: "abc def " | "ghi jkl"
        let mut pref = PreferredCaretX::default();
        let mut sel = state(10, 10);
        step(
            TextEdit::LineStart(false),
            text,
            &layout,
            &mut sel,
            &mut pref,
        );
        assert_eq!(head(&sel), 8);
        let mut sel = state(2, 2);
        step(TextEdit::LineEnd(false), text, &layout, &mut sel, &mut pref);
        assert_eq!(head(&sel), 7, "before the whitespace the wrap left behind");
        let mut sel = state(9, 9);
        step(TextEdit::LineEnd(true), text, &layout, &mut sel, &mut pref);
        assert_eq!(head(&sel), 15);
        assert_eq!(sel.selections.primary().anchor_offset().0, 9);
    }

    #[test]
    fn queue_system_moves_by_display_row_and_falls_back_after_a_text_change() {
        use crate::{
            Clipboard, ContentMutator, InstancedText, TextEditQueue, TextEditable,
            apply_text_edit_queue,
        };
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<Clipboard>()
            .insert_resource(ContentMutator::<String>(Some(
                InstancedText::<String>::replace_chars,
            )))
            .add_systems(Update, apply_text_edit_queue::<String>);
        let text = "abc def ghi";
        let e = app
            .world_mut()
            .spawn((
                InstancedText::<String>::new(text),
                TextEditable::default(),
                SelectionState::default(),
                layout_for(text, 4),
            ))
            .id();
        app.update();
        let queue = |app: &mut App, edits: &[TextEdit]| {
            let mut q = app.world_mut().get_mut::<TextEditQueue>(e).unwrap();
            for edit in edits {
                q.queue_edit(edit.clone());
            }
            app.update();
            app.world()
                .get::<SelectionState>(e)
                .unwrap()
                .selections
                .primary()
                .head_offset()
                .0
        };
        assert_eq!(
            queue(&mut app, &[TextEdit::Down(false)]),
            4,
            "next display row"
        );
        assert_eq!(queue(&mut app, &[TextEdit::LineEnd(false)]), 7);
        assert_eq!(queue(&mut app, &[TextEdit::LineStart(false)]), 4);
        // The layout no longer describes the text after an edit in the same
        // pass: the content-only motion (buffer lines) takes over.
        let after = queue(
            &mut app,
            &[
                TextEdit::TextStart(false),
                TextEdit::Insert("x".into()),
                TextEdit::Down(false),
            ],
        );
        assert_eq!(after, 12, "single buffer line: down goes to the text end");
    }

    #[test]
    fn unresolvable_layouts_are_left_to_the_content_only_fallback() {
        let layout = DisplayLayout::default();
        let mut sel = state(2, 2);
        let mut pref = PreferredCaretX::default();
        assert!(!apply_view_visual_motion(
            &TextEdit::Down(false),
            &"abcd\nefgh".to_string(),
            &mut sel,
            &layout,
            Some(&mut pref)
        ));
        assert!(!apply_view_visual_motion(
            &TextEdit::Left(false),
            &"abcd".to_string(),
            &mut sel,
            &layout,
            None
        ));
    }
}
