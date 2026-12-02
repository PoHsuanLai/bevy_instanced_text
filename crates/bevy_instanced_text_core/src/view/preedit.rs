//! IME composition (preedit) text drawn inline at the caret.
//!
//! The composition is spliced into the laid-out row of the caret's buffer line
//! as a virtual inline span, underlined, so it shapes, wraps and scrolls with
//! the surrounding text without touching the host's content or its
//! [`LineStyles`](super::LineStyles). Source-byte addressed APIs (selection,
//! hit-testing, `x_at_byte`) skip over it like any other virtual span.

use core::ops::Range;

use bevy::color::Color;

use super::display_layout::{DisplayLayout, line_x_at_byte};
use super::glyph::{DisplayRow, RowByte, SourceByte, StyledRun, TextDecoration, TextStyle};
use super::text::TextContent;
use crate::edit::ImePreedit;
use crate::text_edit::CharOffset;

/// Where and what to splice into the layout.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PreeditAt<'a> {
    pub line: usize,
    pub byte_in_line: usize,
    pub text: &'a str,
}

impl<'a> PreeditAt<'a> {
    /// The insertion point of `preedit` for a caret at `head`, or `None` when
    /// nothing is being composed.
    pub(crate) fn new<T: TextContent>(
        content: &T,
        head: CharOffset,
        preedit: &'a ImePreedit,
    ) -> Option<Self> {
        if !preedit.is_composing() {
            return None;
        }
        let head = head.0.min(content.char_count());
        let line = content.char_to_line(head);
        let chars_in = head - content.line_to_char(line);
        let text = content.line(line);
        let byte_in_line = text
            .char_indices()
            .nth(chars_in)
            .map_or(text.len(), |(b, _)| b);
        Some(Self {
            line,
            byte_in_line,
            text: &preedit.value,
        })
    }
}

/// Insert `preedit` at the row-text position of source byte `source_byte`,
/// after any virtual span anchored there, as an underlined virtual span.
pub(crate) fn splice_preedit(
    text: &mut String,
    runs: &mut Vec<StyledRun>,
    virtual_ranges: &mut Vec<Range<RowByte>>,
    source_byte: usize,
    preedit: &str,
    default_fg: Color,
) {
    let len = preedit.len();
    if len == 0 {
        return;
    }
    let mut at = source_byte;
    for range in virtual_ranges.iter() {
        if range.start.0 <= at {
            at += range.end.0 - range.start.0;
        } else {
            break;
        }
    }
    let content_end = text.strip_suffix('\n').unwrap_or(text).len();
    let mut at = at.min(content_end);
    while !text.is_char_boundary(at) {
        at -= 1;
    }

    let before = runs
        .iter()
        .rev()
        .find(|r| r.byte_range.start.0 < at)
        .map(|r| r.style.clone());
    let base = before.unwrap_or_else(|| TextStyle::fg(default_fg));
    let style = {
        let mut style = base;
        style.bg = None;
        style.decoration |= TextDecoration::UNDERLINE;
        style.link = None;
        style
    };

    text.insert_str(at, preedit);

    if runs.is_empty() {
        let plain = TextStyle::fg(default_fg);
        let total = text.len();
        for (range, style) in [
            (0..at, plain.clone()),
            (at..at + len, style),
            (at + len..total, plain),
        ] {
            if range.start < range.end {
                runs.push(StyledRun::new(
                    RowByte(range.start)..RowByte(range.end),
                    style,
                ));
            }
        }
    } else {
        let mut out = Vec::with_capacity(runs.len() + 2);
        for run in runs.drain(..) {
            let Range { start, end } = run.byte_range.clone();
            if end.0 <= at {
                out.push(run);
            } else if start.0 >= at {
                out.push(StyledRun::new(
                    RowByte(start.0 + len)..RowByte(end.0 + len),
                    run.style,
                ));
            } else {
                out.push(StyledRun::new(start..RowByte(at), run.style.clone()));
                out.push(StyledRun::new(
                    RowByte(at + len)..RowByte(end.0 + len),
                    run.style,
                ));
            }
        }
        let position = out.partition_point(|r| r.byte_range.start.0 < at);
        out.insert(
            position,
            StyledRun::new(RowByte(at)..RowByte(at + len), style),
        );
        *runs = out;
    }

    let mut shifted = Vec::with_capacity(virtual_ranges.len() + 1);
    for range in virtual_ranges.drain(..) {
        if range.start.0 >= at {
            shifted.push(RowByte(range.start.0 + len)..RowByte(range.end.0 + len));
        } else {
            shifted.push(range);
        }
    }
    let position = shifted.partition_point(|r| r.start.0 < at);
    shifted.insert(position, RowByte(at)..RowByte(at + len));
    *virtual_ranges = shifted;
}

/// Display row and line-local pixel x (the `x_left` of
/// [`caret_overlay`](crate::caret_overlay)) of the caret of a view whose
/// primary selection head is `head`.
///
/// While `preedit` is composing the caret sits at the preedit cursor inside the
/// composition, or is hidden (`None`) when the IME reports no cursor. Returns
/// `None` as well when the caret's row is not part of `layout`.
pub fn caret_position<T: TextContent>(
    content: &T,
    layout: &DisplayLayout,
    head: CharOffset,
    preedit: &ImePreedit,
) -> Option<(DisplayRow, f32)> {
    let head = head.0.min(content.char_count());
    let line = content.char_to_line(head);
    let text = content.line(line);
    let chars_in = head - content.line_to_char(line);
    let byte = text
        .char_indices()
        .nth(chars_in)
        .map_or(text.len(), |(b, _)| b);
    let (display_row, byte_in_row) =
        layout.buffer_to_display(u32::try_from(line).ok()?, SourceByte(byte))?;
    let row = layout.find_line(display_row)?;
    let after = row.concat_byte_for_source_byte(byte_in_row);
    let x_after = line_x_at_byte(row, after, layout.char_width);

    if !preedit.is_composing() {
        return Some((display_row, x_after));
    }
    let (_, focus) = preedit.cursor?;
    let start = RowByte(after.0.checked_sub(preedit.value.len())?);
    if !row.virtual_byte_ranges.contains(&(start..after)) {
        return Some((display_row, x_after));
    }
    let mut focus = focus.min(preedit.value.len());
    while !preedit.value.is_char_boundary(focus) {
        focus -= 1;
    }
    Some((
        display_row,
        line_x_at_byte(row, RowByte(start.0 + focus), layout.char_width),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::{BufferLine, LayoutRow};
    use bevy::platform::sync::Arc;

    fn spliced(
        text: &str,
        source_byte: usize,
        preedit: &str,
    ) -> (String, Vec<StyledRun>, Vec<Range<RowByte>>) {
        let mut text = text.to_string();
        let mut runs = Vec::new();
        let mut virtuals = Vec::new();
        splice_preedit(
            &mut text,
            &mut runs,
            &mut virtuals,
            source_byte,
            preedit,
            Color::WHITE,
        );
        (text, runs, virtuals)
    }

    #[test]
    fn plain_line_gets_three_runs_and_a_virtual_range() {
        let (text, runs, virtuals) = spliced("hello\n", 2, "ZZ");
        assert_eq!(text, "heZZllo\n");
        assert_eq!(virtuals, vec![RowByte(2)..RowByte(4)]);
        let ranges: Vec<_> = runs.iter().map(|r| r.byte_range.clone()).collect();
        assert_eq!(
            ranges,
            vec![
                RowByte(0)..RowByte(2),
                RowByte(2)..RowByte(4),
                RowByte(4)..RowByte(8),
            ]
        );
        assert!(runs[1].style.decoration.contains(TextDecoration::UNDERLINE));
        assert!(runs[0].style.decoration.is_empty());
    }

    #[test]
    fn styled_runs_are_split_and_shifted() {
        let mut text = "abcdef".to_string();
        let red = TextStyle::fg(Color::srgb(1.0, 0.0, 0.0));
        let mut runs = vec![StyledRun::new(RowByte(0)..RowByte(6), red.clone())];
        let mut virtuals = vec![RowByte(6)..RowByte(8)];
        text.push_str("::");
        splice_preedit(&mut text, &mut runs, &mut virtuals, 3, "XY", Color::WHITE);
        assert_eq!(text, "abcXYdef::");
        let ranges: Vec<_> = runs.iter().map(|r| r.byte_range.clone()).collect();
        assert_eq!(
            ranges,
            vec![
                RowByte(0)..RowByte(3),
                RowByte(3)..RowByte(5),
                RowByte(5)..RowByte(8)
            ]
        );
        assert_eq!(runs[1].style.fg, red.fg, "inherits the text color");
        assert_eq!(
            virtuals,
            vec![RowByte(3)..RowByte(5), RowByte(8)..RowByte(10)]
        );
    }

    #[test]
    fn inserts_after_a_virtual_span_anchored_at_the_same_byte() {
        let mut text = "ab>>cd".to_string();
        let mut runs = Vec::new();
        let mut virtuals = vec![RowByte(2)..RowByte(4)];
        splice_preedit(&mut text, &mut runs, &mut virtuals, 2, "Z", Color::WHITE);
        assert_eq!(text, "ab>>Zcd");
        assert_eq!(
            virtuals,
            vec![RowByte(2)..RowByte(4), RowByte(4)..RowByte(5)]
        );
    }

    #[test]
    fn preedit_is_flagged_changed_only_when_the_composition_changes() {
        use crate::{
            Clipboard, ContentMutator, EditableContent, InstancedText, SelectionState,
            TextEditQueue, TextEditable, apply_text_edit_queue,
        };
        use bevy::prelude::*;
        use bevy::text::TextEdit;

        #[derive(Resource, Default)]
        struct Changes(u32);
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<Clipboard>()
            .init_resource::<Changes>()
            .insert_resource(ContentMutator::<String>(Some(
                <String as EditableContent>::replace_chars,
            )))
            .add_systems(
                Update,
                (
                    apply_text_edit_queue::<String>,
                    (|q: Query<(), Changed<ImePreedit>>, mut n: ResMut<Changes>| {
                        n.0 += q.iter().count() as u32;
                    })
                    .after(apply_text_edit_queue::<String>),
                ),
            );
        let e = app
            .world_mut()
            .spawn((
                InstancedText::<String>::new("ab"),
                TextEditable::default(),
                SelectionState::default(),
            ))
            .id();
        app.update();
        let send = |app: &mut App, edit: TextEdit| {
            app.world_mut().resource_mut::<Changes>().0 = 0;
            app.world_mut()
                .get_mut::<TextEditQueue>(e)
                .unwrap()
                .queue_edit(edit);
            app.update();
            app.world().resource::<Changes>().0
        };
        let compose = TextEdit::ImeSetCompose {
            value: "x".into(),
            cursor: None,
        };
        assert_eq!(send(&mut app, compose.clone()), 1);
        assert_eq!(send(&mut app, compose), 0, "same composition again");
        assert_eq!(
            send(&mut app, TextEdit::Right(false)),
            0,
            "plain caret move"
        );
        assert_eq!(send(&mut app, TextEdit::ImeCommit { value: "y".into() }), 1);
    }

    #[test]
    fn composing_and_committing_restart_the_caret_blink() {
        use crate::{
            Clipboard, ContentMutator, CursorBlink, CursorSettings, EditableContent, InstancedText,
            SelectionState, TextEditQueue, TextEditable, apply_text_edit_queue,
        };
        use bevy::prelude::*;
        use bevy::text::TextEdit;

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
                InstancedText::<String>::new("ab"),
                TextEditable::default(),
                SelectionState::default(),
            ))
            .id();
        app.update();
        let pause = app.world().get::<CursorSettings>(e).unwrap().blink_pause;
        let restarted = CursorBlink::PauseAfterMove { remaining: pause };
        for edit in [
            TextEdit::ImeSetCompose {
                value: "x".into(),
                cursor: None,
            },
            TextEdit::ImeCommit { value: "y".into() },
        ] {
            *app.world_mut().get_mut::<CursorBlink>(e).unwrap() = CursorBlink::Blinking {
                elapsed: core::time::Duration::from_millis(300),
                visible: false,
            };
            app.world_mut()
                .get_mut::<TextEditQueue>(e)
                .unwrap()
                .queue_edit(edit.clone());
            app.update();
            assert_eq!(
                *app.world().get::<CursorBlink>(e).unwrap(),
                restarted,
                "{edit:?}"
            );
        }
    }

    #[test]
    fn caret_follows_the_preedit_cursor_and_hides_without_one() {
        let (text, runs, virtuals) = spliced("ab", 1, "ZZZ");
        let layout = DisplayLayout {
            lines: Arc::new(vec![LayoutRow {
                display_row: DisplayRow(0),
                buffer_row: BufferLine(0),
                buffer_byte_offset: SourceByte::ZERO,
                is_wrap_continuation: false,
                y_top: 0.0,
                x_offset: 0.0,
                text,
                runs,
                line_bg: None,
                line_height: None,
                shape: None,
                virtual_byte_ranges: virtuals,
            }]),
            visible_rows: 0..1,
            total_display_rows: 1,
            char_width: 10.0,
            ..Default::default()
        };
        let content = "ab".to_string();
        let mut preedit = ImePreedit {
            value: "ZZZ".into(),
            cursor: Some((1, 1)),
        };
        let at = |preedit: &ImePreedit| caret_position(&content, &layout, CharOffset(1), preedit);
        // "aZZZb": the cursor after the first preedit char.
        assert_eq!(at(&preedit), Some((DisplayRow(0), 20.0)));
        preedit.cursor = Some((3, 3));
        assert_eq!(at(&preedit), Some((DisplayRow(0), 40.0)));
        preedit.cursor = None;
        assert_eq!(at(&preedit), None);
        // Not composing: plain caret position after `a`.
        let plain = DisplayLayout {
            lines: Arc::new(vec![LayoutRow {
                text: "ab".into(),
                runs: Vec::new(),
                virtual_byte_ranges: Vec::new(),
                ..layout.lines[0].clone()
            }]),
            ..layout.clone()
        };
        assert_eq!(
            caret_position(&content, &plain, CharOffset(1), &ImePreedit::default()),
            Some((DisplayRow(0), 10.0))
        );
    }
}
