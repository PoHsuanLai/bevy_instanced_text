//! [`DisplayLayout`] — the immutable, paint-ready snapshot the renderer consumes.

use bevy::platform::sync::Arc;
use bevy::prelude::*;
use core::ops::Range;

use super::glyph::{
    BufferLine, DisplayRow, LayoutRow, LineShape, RowByte, SourceByte, trim_line_end,
};

/// Tab stop interval in monospace cells. A tab advances to the next multiple of
/// this many cells, both when painted (see [`expand_tabs`]) and in the
/// unshaped fallback, hit-testing and measurement paths.
pub const TAB_WIDTH_CELLS: usize = 4;

/// Pixel interval between tab stops for a cell pitch of `char_width`.
#[inline]
pub fn tab_stop_px(char_width: f32) -> f32 {
    char_width * TAB_WIDTH_CELLS as f32
}

/// The first tab stop strictly after `x`, for stops every `tab_px`.
#[inline]
pub fn next_tab_stop(x: f32, tab_px: f32) -> f32 {
    if tab_px <= 0.0 || !tab_px.is_finite() {
        return x;
    }
    ((x / tab_px + 1e-4).floor() + 1.0) * tab_px
}

/// Display columns `text` occupies when each tab advances to the next tab stop.
pub fn tab_expanded_columns(text: &str) -> usize {
    text.chars().fold(0, |col, c| {
        if c == '\t' {
            col + TAB_WIDTH_CELLS - col % TAB_WIDTH_CELLS
        } else {
            col + 1
        }
    })
}

/// Widen every tab glyph of a shaped line so it ends on a tab stop. Fonts
/// shape a tab as one ordinary cell; this shifts the glyphs after each tab
/// and grows the line width, leaving byte offsets untouched.
///
/// `text` must be the string that was shaped (same byte offsets) and
/// `origin_x` the line-local x at which the shape starts, since stops are
/// measured from the start of the row. Returns `shape` unchanged when `text`
/// has no tab.
pub fn expand_tabs(
    shape: &Arc<LineShape>,
    text: &str,
    origin_x: f32,
    tab_px: f32,
) -> Arc<LineShape> {
    if !text.contains('\t') || tab_px <= 0.0 || !tab_px.is_finite() {
        return Arc::clone(shape);
    }
    let mut out = (**shape).clone();
    let mut shift = 0.0_f32;
    let mut last_tab_byte = None;
    for i in 0..out.glyphs.len() {
        let original_x = shape.glyphs[i].x;
        out.glyphs[i].x = original_x + shift;
        let byte = shape.glyphs[i].byte_index;
        if text.as_bytes().get(byte.0) != Some(&b'\t') || last_tab_byte == Some(byte) {
            continue;
        }
        last_tab_byte = Some(byte);
        let next_x = shape
            .glyphs
            .get(i + 1..)
            .and_then(|rest| rest.iter().find(|g| g.byte_index != byte))
            .map_or(shape.width, |g| g.x);
        let start = origin_x + out.glyphs[i].x;
        let advance = next_tab_stop(start, tab_px) - start;
        shift += advance - (next_x - original_x);
    }
    out.width = shape.width + shift;
    Arc::new(out)
}

/// Width of a row: its shape's advance, or the unshaped estimate.
pub fn line_width(line: &LayoutRow, char_width: f32) -> f32 {
    line.shape.as_ref().map_or_else(
        || line_x_at_byte(line, RowByte(line.text.len()), char_width),
        |s| s.width,
    )
}

/// Per-entity rendering snapshot. Inserted and updated by
/// [`crate::view::layout_produce::produce_layouts`]; read-only for the renderer.
#[derive(Component, Clone, Debug, Reflect)]
#[reflect(Component, Debug)]
pub struct DisplayLayout {
    /// Visible-window slice of laid-out display rows.
    pub lines: Arc<Vec<LayoutRow>>,
    /// Display row range covered by `lines` (absolute, into the full document).
    pub visible_rows: Range<u32>,
    /// Total display row count for the entire document (for sizing external scroll UI).
    pub total_display_rows: u32,
    /// Height of one display row in logical pixels.
    pub line_height: f32,
    /// Width of one column in logical pixels (monospace fallback hint).
    pub char_width: f32,
    /// Vertical baseline offset within a line, in logical pixels.
    pub baseline_offset: f32,
    /// Default foreground color when `LayoutRow::runs` is empty.
    pub default_fg: Color,
}

impl Default for DisplayLayout {
    fn default() -> Self {
        Self {
            lines: Arc::new(Vec::new()),
            visible_rows: 0..0,
            total_display_rows: 0,
            line_height: 16.0,
            char_width: 8.0,
            baseline_offset: 0.0,
            default_fg: Color::WHITE,
        }
    }
}

impl DisplayLayout {
    /// Look up a [`LayoutRow`] by `display_row` in O(1) when rows are contiguous
    /// (falling back to binary search otherwise).
    pub fn find_line(&self, display_row: impl Into<DisplayRow>) -> Option<&LayoutRow> {
        let display_row = display_row.into();
        if self.lines.is_empty() {
            return None;
        }
        if let Some(offset) = display_row.0.checked_sub(self.visible_rows.start)
            && let Some(candidate) = self.lines.get(offset as usize)
            && candidate.display_row == display_row
        {
            return Some(candidate);
        }
        self.lines
            .binary_search_by_key(&display_row, |l| l.display_row)
            .ok()
            .map(|idx| &self.lines[idx])
    }

    /// Cheap nothing-changed check via pointer equality.
    pub fn lines_unchanged(&self, other: &DisplayLayout) -> bool {
        Arc::ptr_eq(&self.lines, &other.lines)
    }

    /// Total height of the document in logical pixels (`total_display_rows * line_height`).
    pub fn total_content_height(&self) -> f32 {
        self.total_display_rows as f32 * self.line_height
    }

    /// Maximum sensible `ScrollPosition.y` for this layout against a node of
    /// `viewport_height` logical pixels. Pins the last row to the bottom of
    /// the viewport; returns `0.0` when content fits entirely.
    pub fn scroll_to_bottom_target(&self, viewport_height: f32) -> f32 {
        (self.total_content_height() - viewport_height).max(0.0)
    }

    /// Pixel x where source `byte` begins within `display_row`, line-local
    /// (does not include `LayoutRow::x_offset`).
    ///
    /// Returns `None` if `display_row` is not in this layout's visible window.
    pub fn x_at_byte(&self, display_row: impl Into<DisplayRow>, byte: SourceByte) -> Option<f32> {
        let line = self.find_line(display_row)?;
        let concat = line.concat_byte_for_source_byte(byte);
        Some(line_x_at_byte(line, concat, self.char_width))
    }

    /// Pixel x at the right edge of a source-byte range's rendered glyphs in
    /// `display_row`, line-local. Excludes any virtual span anchored *at* `end_byte`.
    ///
    /// Returns `None` if `display_row` is not in this layout's visible window.
    pub fn x_after_source_range(
        &self,
        display_row: impl Into<DisplayRow>,
        start_byte: SourceByte,
        end_byte: SourceByte,
    ) -> Option<f32> {
        let display_row = display_row.into();
        if end_byte <= start_byte {
            return self.x_at_byte(display_row, start_byte);
        }
        let line = self.find_line(display_row)?;
        let mut concat_end = end_byte.0;
        for range in &line.virtual_byte_ranges {
            if range.start.0 < concat_end {
                concat_end += range.end.0 - range.start.0;
            } else {
                break;
            }
        }
        Some(line_x_at_byte(line, RowByte(concat_end), self.char_width))
    }

    /// Source byte offset within `display_row` at pixel x (line-local).
    /// Inverse of [`x_at_byte`](Self::x_at_byte).
    ///
    /// Returns `None` if `display_row` is not in this layout's visible window.
    pub fn byte_at_x(&self, display_row: impl Into<DisplayRow>, x: f32) -> Option<SourceByte> {
        let line = self.find_line(display_row)?;
        let concat = line_byte_at_x(line, x, self.char_width);
        Some(concat_to_source_with_snap(line, concat, x, self.char_width))
    }

    /// Layout-local pixel position `(x, y_top)` of `byte` within `display_row`.
    ///
    /// Returns `None` if `display_row` is not in this layout's visible window.
    pub fn pos_at_byte(
        &self,
        display_row: impl Into<DisplayRow>,
        byte: SourceByte,
    ) -> Option<Vec2> {
        let line = self.find_line(display_row)?;
        let concat = line.concat_byte_for_source_byte(byte);
        let x = line.x_offset + line_x_at_byte(line, concat, self.char_width);
        Some(Vec2::new(x, line.y_top))
    }

    /// Map `(buffer_row, byte_in_line)` to `(display_row, byte_in_display_row)`.
    /// Returns `None` if no row in the visible window matches.
    pub fn buffer_to_display(
        &self,
        buffer_row: impl Into<BufferLine>,
        byte_in_line: SourceByte,
    ) -> Option<(DisplayRow, SourceByte)> {
        let buffer_row = buffer_row.into();
        let idx = self.lines.partition_point(|l| {
            (l.buffer_row, l.buffer_byte_offset) <= (buffer_row, byte_in_line)
        });
        let line = idx
            .checked_sub(1)
            .and_then(|i| self.lines.get(i))
            .filter(|l| l.buffer_row == buffer_row)?;

        let virtual_bytes: usize = line
            .virtual_byte_ranges
            .iter()
            .map(|r| r.end.0 - r.start.0)
            .sum();
        let source_len = trim_line_end(&line.text)
            .len()
            .saturating_sub(virtual_bytes);
        let local = byte_in_line.0.saturating_sub(line.buffer_byte_offset.0);
        Some((line.display_row, SourceByte(local.min(source_len))))
    }
}

/// Translate a concat-byte hit-test result into a [`SourceByte`], snapping
/// out of any virtual range the concat byte falls inside.
fn concat_to_source_with_snap(
    line: &LayoutRow,
    concat_byte: RowByte,
    x_for_snap: f32,
    char_width_fallback: f32,
) -> SourceByte {
    let Some(range) = line.virtual_range_at_concat_byte(concat_byte) else {
        return line.source_byte_for_concat_byte(concat_byte);
    };
    let (range_left_x, range_right_x) = if let Some(shape) = &line.shape {
        let left = shape
            .glyphs
            .iter()
            .find(|g| g.byte_index >= range.start)
            .map(|g| g.x)
            .unwrap_or(0.0);
        let right = shape
            .glyphs
            .iter()
            .find(|g| g.byte_index >= range.end)
            .map(|g| g.x)
            .unwrap_or(shape.width);
        (left, right)
    } else {
        (
            line_x_at_byte(line, range.start, char_width_fallback),
            line_x_at_byte(line, range.end, char_width_fallback),
        )
    };
    let mid = (range_left_x + range_right_x) * 0.5;
    let edge_concat = if x_for_snap >= mid {
        range.end
    } else {
        range.start
    };
    line.source_byte_for_concat_byte(edge_concat)
}

/// Line-local pixel x for a [`RowByte`] offset. Low-level helper shared with the
/// render crate's batch builder.
pub fn line_x_at_byte(line: &LayoutRow, byte: RowByte, char_width_fallback: f32) -> f32 {
    if let Some(shape) = &line.shape {
        for g in &shape.glyphs {
            if g.byte_index >= byte {
                return g.x;
            }
        }
        return shape.width;
    }
    let clamped = byte.0.min(line.text.len());
    let safe = (0..=clamped)
        .rev()
        .find(|&i| line.text.is_char_boundary(i))
        .unwrap_or(0);
    let prefix = &line.text[..safe];
    let tab_px = tab_stop_px(char_width_fallback);
    let mut x = 0.0;
    for ch in prefix.chars() {
        if ch == '\t' {
            x = next_tab_stop(x, tab_px);
        } else if ch != '\n' && ch != '\r' {
            x += char_width_fallback;
        }
    }
    x
}

/// Inverse of [`line_x_at_byte`]: snap a line-local pixel x to the nearest cluster boundary.
pub(crate) fn line_byte_at_x(line: &LayoutRow, x: f32, char_width_fallback: f32) -> RowByte {
    let trimmed_len = trim_line_end(&line.text).len();
    if let Some(shape) = &line.shape {
        if shape.glyphs.is_empty() || x <= 0.0 {
            return RowByte(
                shape
                    .glyphs
                    .first()
                    .map(|g| g.byte_index.0.min(trimmed_len))
                    .unwrap_or(0),
            );
        }
        for window in shape.glyphs.windows(2) {
            let cur = &window[0];
            let next = &window[1];
            if x < next.x {
                let mid = (cur.x + next.x) * 0.5;
                return if x < mid {
                    cur.byte_index
                } else {
                    next.byte_index
                };
            }
        }
        let Some(last) = shape.glyphs.last() else {
            return RowByte::ZERO;
        };
        let last_end_x = shape.width.max(last.x);
        let mid = (last.x + last_end_x) * 0.5;
        return if x < mid {
            RowByte(last.byte_index.0.min(trimmed_len))
        } else {
            RowByte(trimmed_len)
        };
    }
    if char_width_fallback <= 0.0 || x <= 0.0 {
        return RowByte::ZERO;
    }
    let tab_px = tab_stop_px(char_width_fallback);
    let mut byte = 0;
    let mut current_x = 0.0;
    for ch in line.text.chars() {
        if ch == '\n' || ch == '\r' {
            break;
        }
        let next_x = if ch == '\t' {
            next_tab_stop(current_x, tab_px)
        } else {
            current_x + char_width_fallback
        };
        let mid = (current_x + next_x) * 0.5;
        if x < mid {
            return RowByte(byte);
        }
        current_x = next_x;
        byte += ch.len_utf8();
    }
    RowByte(byte)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout_with(total_rows: u32, line_height: f32) -> DisplayLayout {
        DisplayLayout {
            total_display_rows: total_rows,
            line_height,
            ..Default::default()
        }
    }

    #[test]
    fn total_content_height_multiplies_rows_by_line_height() {
        let layout = layout_with(10, 21.0);
        assert!((layout.total_content_height() - 210.0).abs() < 1e-4);
    }

    #[test]
    fn scroll_to_bottom_zero_when_content_fits() {
        let layout = layout_with(5, 20.0);
        assert_eq!(layout.scroll_to_bottom_target(200.0), 0.0);
        assert_eq!(layout.scroll_to_bottom_target(100.0), 0.0);
    }

    #[test]
    fn scroll_to_bottom_pins_last_row() {
        let layout = layout_with(20, 20.0);
        assert!((layout.scroll_to_bottom_target(100.0) - 300.0).abs() < 1e-4);
    }

    #[test]
    fn byte_at_x_snaps_single_and_last_glyph_midpoint_without_newline() {
        use crate::atlas::{GlyphAtlasEntry, GlyphInfo, UvRect};
        use crate::view::glyph::{LineShape, ShapedGlyph};
        let entry = GlyphAtlasEntry {
            texture: bevy::asset::AssetId::default(),
            info: GlyphInfo {
                uv: UvRect::default(),
                size: Vec2::ZERO,
                offset: Vec2::ZERO,
                is_alpha_mask: true,
            },
        };
        let shape = Arc::new(LineShape {
            decoration: None,
            glyphs: vec![ShapedGlyph {
                x: 0.0,
                byte_index: RowByte(0),
                atlas_entry: entry,
            }],
            width: 10.0,
            advance: 10.0,
            font_size: 16.0,
        });
        let layout = DisplayLayout {
            lines: Arc::new(vec![LayoutRow {
                display_row: DisplayRow(0),
                buffer_row: BufferLine(0),
                buffer_byte_offset: SourceByte::ZERO,
                is_wrap_continuation: false,
                y_top: 0.0,
                x_offset: 0.0,
                text: "a\n".to_string(),
                runs: Vec::new(),
                line_bg: None,
                line_height: None,
                shape: Some(shape),
                virtual_byte_ranges: Vec::new(),
            }]),
            visible_rows: 0..1,
            total_display_rows: 1,
            ..default()
        };
        assert_eq!(layout.byte_at_x(0u32, 2.0), Some(SourceByte(0)));
        assert_eq!(layout.byte_at_x(0u32, 8.0), Some(SourceByte(1)));
    }

    fn two_glyph_layout(text: &str) -> DisplayLayout {
        use crate::atlas::{GlyphAtlasEntry, GlyphInfo, UvRect};
        use crate::view::glyph::{LineShape, ShapedGlyph};
        let entry = GlyphAtlasEntry {
            texture: bevy::asset::AssetId::default(),
            info: GlyphInfo {
                uv: UvRect::default(),
                size: Vec2::ZERO,
                offset: Vec2::ZERO,
                is_alpha_mask: true,
            },
        };
        let glyph = |x: f32, byte: usize| ShapedGlyph {
            x,
            byte_index: RowByte(byte),
            atlas_entry: entry,
        };
        let shape = Arc::new(LineShape {
            decoration: None,
            glyphs: vec![glyph(0.0, 0), glyph(10.0, 1)],
            width: 20.0,
            advance: 20.0,
            font_size: 16.0,
        });
        DisplayLayout {
            lines: Arc::new(vec![LayoutRow {
                display_row: DisplayRow(0),
                buffer_row: BufferLine(0),
                buffer_byte_offset: SourceByte::ZERO,
                is_wrap_continuation: false,
                y_top: 0.0,
                x_offset: 0.0,
                text: text.to_string(),
                runs: Vec::new(),
                line_bg: None,
                line_height: None,
                shape: Some(shape),
                virtual_byte_ranges: Vec::new(),
            }]),
            visible_rows: 0..1,
            total_display_rows: 1,
            ..default()
        }
    }

    #[test]
    fn byte_at_x_past_crlf_line_end_stays_before_the_terminator() {
        for text in ["ab\r\n", "ab\n", "ab\r", "ab"] {
            let layout = two_glyph_layout(text);
            assert_eq!(
                layout.byte_at_x(0u32, 500.0),
                Some(SourceByte(2)),
                "{text:?}"
            );
        }
    }

    #[test]
    fn buffer_to_display_clamps_to_crlf_trimmed_length() {
        let layout = two_glyph_layout("ab\r\n");
        let (_, byte) = layout.buffer_to_display(0u32, SourceByte(3)).unwrap();
        assert_eq!(byte, SourceByte(2));
    }

    fn plain_row(text: &str) -> LayoutRow {
        LayoutRow {
            display_row: DisplayRow(0),
            buffer_row: BufferLine(0),
            buffer_byte_offset: SourceByte::ZERO,
            is_wrap_continuation: false,
            y_top: 0.0,
            x_offset: 0.0,
            text: text.to_string(),
            runs: Vec::new(),
            line_bg: None,
            line_height: None,
            shape: None,
            virtual_byte_ranges: Vec::new(),
        }
    }

    #[test]
    fn unshaped_tabs_advance_to_tab_stops() {
        let row = plain_row("a\tb\tc");
        // 10px cells: "a" ends at 10, the tab runs to the stop at 40, "b" to 50,
        // the next tab to 80.
        assert_eq!(line_x_at_byte(&row, RowByte(2), 10.0), 40.0);
        assert_eq!(line_x_at_byte(&row, RowByte(3), 10.0), 50.0);
        assert_eq!(line_x_at_byte(&row, RowByte(4), 10.0), 80.0);
        assert_eq!(line_width(&row, 10.0), 90.0);
        assert_eq!(line_byte_at_x(&row, 35.0, 10.0), RowByte(2));
        assert_eq!(line_byte_at_x(&row, 20.0, 10.0), RowByte(1));
        assert_eq!(tab_expanded_columns("a\tb\tc"), 9);
    }

    #[test]
    fn expand_tabs_widens_shaped_tabs_and_shifts_following_glyphs() {
        use crate::atlas::{GlyphAtlasEntry, GlyphInfo, UvRect};
        use crate::view::glyph::ShapedGlyph;
        let entry = GlyphAtlasEntry {
            texture: bevy::asset::AssetId::default(),
            info: GlyphInfo {
                uv: UvRect::default(),
                size: Vec2::ZERO,
                offset: Vec2::ZERO,
                is_alpha_mask: true,
            },
        };
        let glyph = |x: f32, byte: usize| ShapedGlyph {
            x,
            byte_index: RowByte(byte),
            atlas_entry: entry,
        };
        let shape = Arc::new(LineShape {
            decoration: None,
            glyphs: vec![glyph(0.0, 0), glyph(10.0, 1), glyph(20.0, 2)],
            width: 30.0,
            advance: 30.0,
            font_size: 16.0,
        });
        let out = expand_tabs(&shape, "a\tb", 0.0, tab_stop_px(10.0));
        let xs: Vec<f32> = out.glyphs.iter().map(|g| g.x).collect();
        assert_eq!(xs, vec![0.0, 10.0, 40.0]);
        assert_eq!(out.width, 50.0);
        assert!(Arc::ptr_eq(&shape, &expand_tabs(&shape, "abc", 0.0, 40.0)));

        let mut row = plain_row("a\tb");
        row.shape = Some(out);
        let layout = DisplayLayout {
            lines: Arc::new(vec![row]),
            visible_rows: 0..1,
            total_display_rows: 1,
            char_width: 10.0,
            ..default()
        };
        assert_eq!(layout.x_at_byte(0u32, SourceByte(2)), Some(40.0));
        assert_eq!(layout.byte_at_x(0u32, 38.0), Some(SourceByte(2)));
    }
}
