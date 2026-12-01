//! Node-local hit-testing from logical coordinates to [`CharOffset`].

use bevy::prelude::*;
use bevy_instanced_text::{DisplayLayout, DisplayRow, MonoCellWidth, TextContent};

use crate::text_edit::CharOffset;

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
    pub cell_width: MonoCellWidth,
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

    let display_row = if metrics.line_height > 0.0 {
        (relative.y / metrics.line_height).max(0.0) as usize
    } else {
        0
    };

    let line_count = content.line_count();
    let total_display_rows = layout
        .map(|l| l.total_display_rows as usize)
        .unwrap_or(line_count);
    if display_row >= total_display_rows {
        return CharOffset(content.char_count());
    }

    if let Some(layout) = layout
        && let Ok(row_u32) = u32::try_from(display_row)
        && let Some(row) = layout
            .lines
            .iter()
            .find(|l| l.display_row == DisplayRow(row_u32))
        && let Some(byte_in_row) = layout.byte_at_x(DisplayRow(row_u32), relative.x - row.x_offset)
    {
        let buffer_line = row.buffer_row.as_usize().min(line_count.saturating_sub(1));
        let line_text = content.line(buffer_line);
        let target_byte = floor_char_boundary(&line_text, row.buffer_byte_offset.0 + byte_in_row.0);
        let chars_into_line = line_text[..target_byte].chars().count();
        return CharOffset(
            content
                .line_to_char(buffer_line)
                .saturating_add(chars_into_line)
                .min(content.char_count()),
        );
    }

    let fallback_line = display_row.min(line_count.saturating_sub(1));
    let line_start_char = content.line_to_char(fallback_line);
    let col = if metrics.cell_width.px > 0.0 {
        (relative.x / metrics.cell_width.px).max(0.0) as usize
    } else {
        0
    };
    let line_len = content.line_len_chars(fallback_line);
    CharOffset(line_start_char + col.min(line_len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_instanced_text::{BufferLine, LayoutRow, SourceByte};

    #[test]
    fn local_pos_handles_stale_layout_utf8_and_horizontal_scroll() {
        let content = String::from("▶ alpha\n");
        let mono = MonoCellWidth { px: 10.0 };
        let pos = local_pos_to_char_offset(
            Vec2::new(20.0, 5.0),
            &content,
            None,
            HitTestMetrics {
                text_area_origin: Vec2::ZERO,
                scroll: Vec2::new(30.0, 0.0),
                line_height: 20.0,
                cell_width: mono,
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
            },
        );
        assert!(safe.0 <= content.char_count());
    }
}
