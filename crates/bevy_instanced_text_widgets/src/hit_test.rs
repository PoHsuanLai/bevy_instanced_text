//! Node-local hit-testing from logical coordinates to [`CharOffset`].

use bevy::prelude::*;
use bevy::text::Justify;
use bevy_instanced_text_core::{
    CharOffset, DisplayLayout, LayoutRow, SourceByte, TextContent, line_width,
};

/// Geometry inputs required to map node-local coordinates to a [`CharOffset`].
#[derive(Clone, Copy, Debug)]
pub struct HitTestMetrics {
    /// Text-area top-left offset inside the node (typically `content_inset.min_inset` in logical px).
    pub text_area_origin: Vec2,
    /// Current scroll offset (`ScrollPosition.0`, logical px).
    pub scroll: Vec2,
    /// Single row height in logical px.
    pub line_height: f32,
    /// Monospace cell advance width (used as fallback when a row isn't shaped).
    pub cell_width: f32,
    /// The view's `TextLayout::justify`.
    pub justify: Justify,
    /// Width of the content box (node width minus insets, logical px) that
    /// [`justify`](Self::justify) aligns rows within.
    pub content_width: f32,
}

/// Horizontal shift applied to a row by `justify`, for a row `line_width` wide
/// inside a content box `content_width` wide. Same computation as the render
/// crate's batch builder (`batch.rs`, `justify_offset`).
pub(crate) fn justify_offset(justify: Justify, content_width: f32, line_width: f32) -> f32 {
    match justify {
        Justify::Left | Justify::Start | Justify::Justified => 0.0,
        Justify::Center => (content_width - line_width).max(0.0) * 0.5,
        Justify::Right | Justify::End => (content_width - line_width).max(0.0),
    }
}

/// Justify shift of `row`, using the same width the renderer uses.
pub(crate) fn row_justify_offset(
    row: &LayoutRow,
    layout: &DisplayLayout,
    metrics: &HitTestMetrics,
) -> f32 {
    let line_width = line_width(row, layout.char_width);
    justify_offset(metrics.justify, metrics.content_width, line_width)
}

fn floor_char_boundary(s: &str, idx: usize) -> usize {
    let clamped = idx.min(s.len());
    (0..=clamped)
        .rev()
        .find(|&i| s.is_char_boundary(i))
        .unwrap_or(0)
}

/// Convert node-local logical coordinates `(0, 0)` at the node's top-left corner
/// to a [`CharOffset`] within `content`.
pub fn local_pos_to_char_offset<T: TextContent>(
    local_pos: Vec2,
    content: &T,
    layout: Option<&DisplayLayout>,
    metrics: HitTestMetrics,
) -> CharOffset {
    let relative = local_pos - metrics.text_area_origin + metrics.scroll;

    if let Some(layout) = layout
        && !layout.lines.is_empty()
    {
        // Rows are sorted by `y_top` (node-local, scroll already applied) and may
        // differ in height.
        let idx = layout
            .lines
            .partition_point(|l| l.y_top <= local_pos.y)
            .saturating_sub(1);
        let row = &layout.lines[idx];
        let height = row.line_height.unwrap_or(layout.line_height);
        let is_last = row.display_row.0 + 1 >= layout.total_display_rows;
        if is_last && local_pos.y >= row.y_top + height {
            return CharOffset(content.char_count());
        }
        let x = relative.x - row.x_offset - row_justify_offset(row, layout, &metrics);
        if let Some(byte_in_row) = layout.byte_at_x(row.display_row, x) {
            let line_count = content.line_count();
            let buffer_line = row.buffer_row.as_usize().min(line_count.saturating_sub(1));
            let line_text = content.line(buffer_line);
            let target_byte =
                floor_char_boundary(&line_text, row.buffer_byte_offset.0 + byte_in_row.0);
            let chars_into_line = line_text[..target_byte].chars().count();
            return CharOffset(content.line_to_char(buffer_line) + chars_into_line);
        }
    }

    let line_count = content.line_count();
    let display_row = if metrics.line_height > 0.0 {
        (relative.y / metrics.line_height).max(0.0) as usize
    } else {
        0
    };
    let total_display_rows = layout
        .map(|l| l.total_display_rows as usize)
        .unwrap_or(line_count);
    if display_row >= total_display_rows {
        return CharOffset(content.char_count());
    }

    let fallback_line = display_row.min(line_count.saturating_sub(1));
    let line_start_char = content.line_to_char(fallback_line);
    let col = if metrics.cell_width > 0.0 {
        (relative.x / metrics.cell_width).max(0.0) as usize
    } else {
        0
    };
    let line_len = content.line_len_chars(fallback_line);
    CharOffset(line_start_char + col.min(line_len))
}

/// Node-local logical position of the bottom-left of the caret at `head`
/// (`(0, 0)` at the node's top-left corner), the inverse of
/// [`local_pos_to_char_offset`]. `None` when the caret's row is not laid out.
pub(crate) fn char_offset_to_local_pos<T: TextContent>(
    head: CharOffset,
    content: &T,
    layout: &DisplayLayout,
    metrics: &HitTestMetrics,
) -> Option<Vec2> {
    let line = content.char_to_line(head.0);
    let chars_into_line = head.0.saturating_sub(content.line_to_char(line));
    let text = content.line(line);
    let byte = text
        .char_indices()
        .nth(chars_into_line)
        .map_or(text.len(), |(b, _)| b);
    let (display_row, byte_in_row) = layout.buffer_to_display(line as u32, SourceByte(byte))?;
    let row = layout.find_line(display_row)?;
    let x = layout.x_at_byte(display_row, byte_in_row)?;
    let height = row.line_height.unwrap_or(layout.line_height);
    // `y_top` is node-local with the vertical scroll already applied.
    Some(Vec2::new(
        metrics.text_area_origin.x - metrics.scroll.x
            + row.x_offset
            + row_justify_offset(row, layout, metrics)
            + x,
        row.y_top + height,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_instanced_text_core::{BufferLine, DisplayRow};

    #[test]
    fn local_pos_handles_stale_layout_utf8_and_horizontal_scroll() {
        let content = String::from("▶ alpha\n");
        let mono = 10.0;
        let pos = local_pos_to_char_offset(
            Vec2::new(20.0, 5.0),
            &content,
            None,
            HitTestMetrics {
                text_area_origin: Vec2::ZERO,
                scroll: Vec2::new(30.0, 0.0),
                line_height: 20.0,
                cell_width: mono,
                justify: Justify::Left,
                content_width: 0.0,
            },
        );
        // rel_x = 20 + 30 = 50px -> col 5 on 7-char line.
        assert_eq!(pos, CharOffset(5));

        let stale_layout = DisplayLayout {
            total_display_rows: 2,
            lines: bevy::platform::sync::Arc::new(vec![LayoutRow {
                display_row: DisplayRow(0),
                buffer_row: BufferLine(0),
                buffer_byte_offset: SourceByte(100),
                is_wrap_continuation: false,
                y_top: 0.0,
                x_offset: 0.0,
                text: "stale".to_string(),
                runs: Vec::new(),
                line_bg: None,
                line_height: None,
                shape: None,
                virtual_byte_ranges: Vec::new(),
            }]),
            ..Default::default()
        };
        let safe = local_pos_to_char_offset(
            Vec2::new(20.0, 5.0),
            &content,
            Some(&stale_layout),
            HitTestMetrics {
                text_area_origin: Vec2::ZERO,
                scroll: Vec2::ZERO,
                line_height: 20.0,
                cell_width: mono,
                justify: Justify::Left,
                content_width: 0.0,
            },
        );
        assert!(safe.0 <= content.char_count());
    }

    fn row(n: u32, text: &str, y_top: f32, line_height: Option<f32>) -> LayoutRow {
        LayoutRow {
            display_row: DisplayRow(n),
            buffer_row: BufferLine(n),
            buffer_byte_offset: SourceByte::ZERO,
            is_wrap_continuation: false,
            y_top,
            x_offset: 0.0,
            text: text.to_string(),
            runs: Vec::new(),
            line_bg: None,
            line_height,
            shape: None,
            virtual_byte_ranges: Vec::new(),
        }
    }

    fn metrics(justify: Justify, content_width: f32) -> HitTestMetrics {
        HitTestMetrics {
            text_area_origin: Vec2::ZERO,
            scroll: Vec2::ZERO,
            line_height: 20.0,
            cell_width: 10.0,
            justify,
            content_width,
        }
    }

    fn layout(rows: Vec<LayoutRow>) -> DisplayLayout {
        DisplayLayout {
            total_display_rows: rows.len() as u32,
            visible_rows: 0..rows.len() as u32,
            lines: bevy::platform::sync::Arc::new(rows),
            line_height: 20.0,
            char_width: 10.0,
            ..Default::default()
        }
    }

    #[test]
    fn hit_test_applies_the_justify_offset_of_the_renderer() {
        let content = String::from("abcd\nabcd");
        let layout = layout(vec![
            row(0, "abcd\n", 0.0, None),
            row(1, "abcd", 20.0, None),
        ]);
        // Both rows are 40px wide (the line terminator takes no space) inside a
        // 100px box; the renderer shifts them by 30 (Center) / 60 (Right).
        for (justify, shift) in [(Justify::Center, 30.0), (Justify::Right, 60.0)] {
            let m = metrics(justify, 100.0);
            let at = |x: f32, y: f32| {
                local_pos_to_char_offset(Vec2::new(x, y), &content, Some(&layout), m)
            };
            assert_eq!(at(shift + 20.0, 5.0), CharOffset(2), "{justify:?} row 0");
            assert_eq!(
                at(shift + 20.0, 25.0),
                CharOffset(5 + 2),
                "{justify:?} row 1"
            );
        }
        // Left is unshifted.
        let m = metrics(Justify::Left, 100.0);
        assert_eq!(
            local_pos_to_char_offset(Vec2::new(20.0, 5.0), &content, Some(&layout), m),
            CharOffset(2)
        );
    }

    #[test]
    fn hit_test_finds_rows_with_their_own_heights() {
        let content = String::from("aa\nbb\ncc");
        // Row 0 is 40px tall, rows 1 and 2 use the 20px default.
        let layout = layout(vec![
            row(0, "aa\n", 0.0, Some(40.0)),
            row(1, "bb\n", 40.0, None),
            row(2, "cc", 60.0, None),
        ]);
        let m = metrics(Justify::Left, 100.0);
        let at = |y: f32| local_pos_to_char_offset(Vec2::new(4.0, y), &content, Some(&layout), m);
        assert_eq!(at(35.0), CharOffset(0));
        assert_eq!(at(45.0), CharOffset(3));
        assert_eq!(at(65.0), CharOffset(6));
        // Below the last row: end of content.
        assert_eq!(at(90.0), CharOffset(8));
    }

    #[test]
    fn vertical_scroll_is_already_part_of_the_row_positions() {
        // Rows 5.. of a 20px-row document, scrolled by 100px under a 10px inset:
        // row 5 starts at y = 10 - 100 + 100 = 10.
        let content = (0..12)
            .map(|i| format!("l{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let rows = (5..9)
            .map(|n| row(n, &format!("l{n}\n"), 10.0 - 100.0 + n as f32 * 20.0, None))
            .collect();
        let mut layout = layout(rows);
        layout.total_display_rows = 12;
        let m = HitTestMetrics {
            text_area_origin: Vec2::new(0.0, 10.0),
            scroll: Vec2::new(0.0, 100.0),
            ..metrics(Justify::Left, 100.0)
        };
        // Pointer 5px into the second visible row (display row 6, line 6).
        let hit = local_pos_to_char_offset(Vec2::new(0.0, 35.0), &content, Some(&layout), m);
        assert_eq!(hit, CharOffset(content.line_to_char(6)));
        let caret = char_offset_to_local_pos(hit, &content, &layout, &m).unwrap();
        assert_eq!(caret.y, 50.0, "bottom of the row that sits at y = 30..50");
    }

    #[test]
    fn caret_position_round_trips_with_justify_and_row_heights() {
        let content = String::from("aa\nbbbb");
        let layout = layout(vec![
            row(0, "aa\n", 0.0, Some(40.0)),
            row(1, "bbbb", 40.0, None),
        ]);
        let m = metrics(Justify::Right, 100.0);
        // Row 1 is 40px wide, shifted by 60; caret after 2 chars -> x = 80, bottom = 60.
        let pos = char_offset_to_local_pos(CharOffset(5), &content, &layout, &m).unwrap();
        assert_eq!(pos, Vec2::new(80.0, 60.0));
        let back = local_pos_to_char_offset(pos - Vec2::new(0.0, 5.0), &content, Some(&layout), m);
        assert_eq!(back, CharOffset(5));
    }

    #[test]
    fn justify_offset_counts_chars_not_bytes_for_unshaped_rows() {
        let row = LayoutRow {
            display_row: DisplayRow(0),
            buffer_row: BufferLine(0),
            buffer_byte_offset: SourceByte::ZERO,
            is_wrap_continuation: false,
            y_top: 0.0,
            x_offset: 0.0,
            text: "ééé".to_string(),
            runs: Vec::new(),
            line_bg: None,
            line_height: None,
            shape: None,
            virtual_byte_ranges: Vec::new(),
        };
        let layout = DisplayLayout {
            char_width: 10.0,
            ..Default::default()
        };
        let metrics = HitTestMetrics {
            text_area_origin: Vec2::ZERO,
            scroll: Vec2::ZERO,
            line_height: 20.0,
            cell_width: 10.0,
            justify: Justify::Right,
            content_width: 100.0,
        };
        assert_eq!(row_justify_offset(&row, &layout, &metrics), 70.0);
    }
}
