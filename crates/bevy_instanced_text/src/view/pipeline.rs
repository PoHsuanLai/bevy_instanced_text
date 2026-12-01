//! `DisplayLayout` — the immutable, paint-ready snapshot the renderer consumes.

use bevy::prelude::*;
use std::ops::Range;
use std::sync::Arc;

use super::glyph::ShapedLine;

/// Per-entity rendering snapshot. Written by [`crate::view::text_access::produce_layouts`];
/// read-only for the renderer.
// Not Reflect: contains Arc<Vec<ShapedLine>> with GlyphKey leaves
// that don't impl Reflect, and would be stale anyway (rebuilt every frame).
#[derive(Component, Clone)]
pub struct DisplayLayout {
    /// Visible-window slice of shaped lines. Shared (Arc) so scroll-only and
    /// content-only paths can swap one without rebuilding the other.
    pub lines: Arc<Vec<ShapedLine>>,
    /// Display row range covered by `lines` (absolute, into the full document).
    pub visible_rows: Range<u32>,
    /// Total display row count for the entire document (for sizing external scroll UI).
    pub total_display_rows: u32,
    pub line_height: f32,
    /// Width of one column in pixels. Monospace assumption — for proportional fonts
    /// this is a hint only and per-glyph advance from shaping wins.
    pub char_width: f32,
    /// Vertical baseline offset within a line, in pixels.
    pub baseline_offset: f32,
    /// Default foreground color when a `ShapedLine.runs` is empty.
    pub default_fg: Color,
    /// Bumps when content / wrap / fold / styling changes (anything that invalidates `lines`).
    pub version: u64,
    /// Bumps independently when only scroll changed — same `lines`, different viewport slice.
    pub scroll_version: u64,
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
            version: 0,
            scroll_version: 0,
        }
    }
}

impl DisplayLayout {
    /// Look up a `ShapedLine` by `display_row` in O(1) when rows are contiguous
    /// (falling back to binary search otherwise).
    pub(crate) fn find_line(&self, display_row: u32) -> Option<&ShapedLine> {
        if self.lines.is_empty() {
            return None;
        }
        if let Some(offset) = display_row.checked_sub(self.visible_rows.start)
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

    /// Total height of the document in logical pixels — equivalent to
    /// `total_display_rows * line_height`. Use this to size an external
    /// scroll UI, or as the upper clamp for `scroll_to_bottom_target`.
    pub fn total_content_height(&self) -> f32 {
        self.total_display_rows as f32 * self.line_height
    }

    /// Maximum sensible `ScrollPosition.y` for this layout against a node of
    /// `viewport_height` logical pixels. Pins the last row to the bottom of
    /// the viewport; returns `0.0` when content fits entirely.
    ///
    /// Pair with `scroll_pos.y = layout.scroll_to_bottom_target(h)` to
    /// "scroll to end" without the `f32::MAX` hack.
    pub fn scroll_to_bottom_target(&self, viewport_height: f32) -> f32 {
        (self.total_content_height() - viewport_height).max(0.0)
    }

    /// Pixel x where source `byte` begins within `display_row`, line-local
    /// (does not include `ShapedLine.x_offset`). Uses shaped advances when
    /// present; falls back to a `char_width` walk over `text` otherwise.
    ///
    /// `byte` is a **source** byte — a byte that exists in the source
    /// buffer. Virtual spans inserted by producers don't count toward
    /// this offset; the returned x falls *after* any preceding virtual
    /// runs on the row (so a click after the inlay hint lands past it).
    ///
    /// Returns `None` if `display_row` is not in this layout's visible window.
    pub fn x_at_byte(&self, display_row: u32, byte: usize) -> Option<f32> {
        let line = self.find_line(display_row)?;
        let concat = line.concat_byte_for_source_byte(byte);
        Some(line_x_at_byte(line, concat, self.char_width))
    }

    /// Pixel x at the right edge of a source-byte range's rendered glyphs in
    /// `display_row`, line-local. Differs from `x_at_byte(end_byte)` when a
    /// virtual span (e.g. an inlay hint) is anchored at `end_byte`:
    /// `x_at_byte(end_byte)` would jump past the virtual run, whereas this
    /// returns the source glyphs' own trailing edge — so a highlight box
    /// over `[start_byte, end_byte)` sits flush against the source text and
    /// does not engulf the adjacent inlay.
    ///
    /// Use this when sizing an overlay or background to a specific source
    /// span: bracket-match highlights, find highlights, single-character
    /// selection rendering. `x_at_byte(start)..x_after_source_range(start, end)`
    /// gives the correct rendered span for the source bytes themselves,
    /// excluding any adjacent virtual decoration.
    ///
    /// Advances `end_byte` past any virtual spans strictly preceding it
    /// (`range.start < concat`) so interior virtual runs inside `[start_byte,
    /// end_byte)` are covered while any virtual span anchored *at* `end_byte`
    /// remains excluded.
    ///
    /// Returns `None` if `display_row` is not in this layout's visible window.
    pub fn x_after_source_range(
        &self,
        display_row: u32,
        start_byte: usize,
        end_byte: usize,
    ) -> Option<f32> {
        if end_byte <= start_byte {
            return self.x_at_byte(display_row, start_byte);
        }
        let line = self.find_line(display_row)?;
        let mut concat_end = end_byte;
        for range in &line.virtual_byte_ranges {
            if range.start < concat_end {
                concat_end += range.end - range.start;
            } else {
                break;
            }
        }
        Some(line_x_at_byte(line, concat_end, self.char_width))
    }

    /// Source byte offset within `display_row` at pixel x (line-local).
    /// Inverse of `x_at_byte`. Snaps to the nearest cluster boundary using
    /// shaped advances when present.
    ///
    /// If the click lands inside a virtual span (an inlay hint, etc.) it
    /// snaps to the source byte at the virtual range's left edge if the
    /// click is in the range's left half, otherwise to the source byte at
    /// the right edge. Returned bytes always refer to source positions.
    ///
    /// Returns `None` if `display_row` is not in this layout's visible window.
    pub fn byte_at_x(&self, display_row: u32, x: f32) -> Option<usize> {
        let line = self.find_line(display_row)?;
        let concat = line_byte_at_x(line, x, self.char_width);
        Some(concat_to_source_with_snap(line, concat, x, self.char_width))
    }

    /// Layout-local pixel position `(x, y_top)` of the given byte within
    /// `display_row`. `x` includes the row's `x_offset` (indent), `y_top`
    /// is the row's pre-computed top edge in layout-local coords.
    ///
    /// Hosts wanting world-space coordinates add the `ComputedNode`-derived
    /// origin themselves — this helper stays viewport-agnostic so it works
    /// for hosts that compose multiple viewports / RenderLayers.
    ///
    /// Use case: anchoring inline decorations (images, buttons, gauges)
    /// inside a markdown / chat / log view. Producers attach their own
    /// Components carrying `(buffer_row, byte_offset, …)` and a system
    /// reads `pos_at_byte(buffer_to_display(...))` to position child
    /// `Sprite` / `Node` entities.
    ///
    /// Returns `None` if `display_row` is not in this layout's visible window.
    pub fn pos_at_byte(&self, display_row: u32, byte: usize) -> Option<Vec2> {
        let line = self.find_line(display_row)?;
        let concat = line.concat_byte_for_source_byte(byte);
        let x = line.x_offset + line_x_at_byte(line, concat, self.char_width);
        Some(Vec2::new(x, line.y_top))
    }

    /// Map `(buffer_row, byte_in_line)` to `(display_row, byte_in_display_row)`.
    /// Returns `None` if no row in the visible window matches.
    pub fn buffer_to_display(&self, buffer_row: u32, byte_in_line: usize) -> Option<(u32, usize)> {
        // Rows sharing a buffer_row are in ascending buffer_byte_offset.
        // Pick the largest offset that's <= byte_in_line.
        let mut best: Option<&ShapedLine> = None;
        for line in self.lines.iter() {
            if line.buffer_row != buffer_row {
                continue;
            }
            if line.buffer_byte_offset <= byte_in_line {
                best = Some(line);
            } else {
                break;
            }
        }
        let line = best?;
        let virtual_bytes: usize = line
            .virtual_byte_ranges
            .iter()
            .map(|r| r.end - r.start)
            .sum();
        let source_len = line
            .text
            .strip_suffix('\n')
            .unwrap_or(&line.text)
            .len()
            .saturating_sub(virtual_bytes);
        let local = byte_in_line.saturating_sub(line.buffer_byte_offset);
        Some((line.display_row, local.min(source_len)))
    }
}

/// Translate a concat-byte hit-test result into a source-byte position,
/// snapping out of any virtual range the concat byte falls inside.
///
/// Snap direction: if `x_for_snap` is in the left half of the virtual
/// run, the click is closer to its left edge — return the source byte at
/// that edge. Otherwise return the source byte at the right edge.
fn concat_to_source_with_snap(
    line: &ShapedLine,
    concat_byte: usize,
    x_for_snap: f32,
    char_width_fallback: f32,
) -> usize {
    let Some(range) = line.virtual_range_at_concat_byte(concat_byte) else {
        return line.source_byte_for_concat_byte(concat_byte, false);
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
    let snap_right = x_for_snap >= mid;
    let edge_concat = if snap_right { range.end } else { range.start };
    line.source_byte_for_concat_byte(edge_concat, snap_right)
}

/// Line-local pixel x for a byte offset. Reused by `render.rs` for run start
/// positions and background widths.
pub(crate) fn line_x_at_byte(line: &ShapedLine, byte: usize, char_width_fallback: f32) -> f32 {
    if let Some(shape) = &line.shape {
        for g in &shape.glyphs {
            if g.byte_index >= byte {
                return g.x;
            }
        }
        return shape.width;
    }
    let clamped = byte.min(line.text.len());
    let safe = (0..=clamped)
        .rev()
        .find(|&i| line.text.is_char_boundary(i))
        .unwrap_or(0);
    let prefix = &line.text[..safe];
    let mut x = 0.0;
    for ch in prefix.chars() {
        if ch == '\t' {
            x += char_width_fallback * 4.0;
        } else if ch != '\n' && ch != '\r' {
            x += char_width_fallback;
        }
    }
    x
}

/// Inverse of [`line_x_at_byte`]: snap a line-local pixel x to the nearest cluster boundary.
pub(crate) fn line_byte_at_x(line: &ShapedLine, x: f32, char_width_fallback: f32) -> usize {
    let trimmed_len = line.text.strip_suffix('\n').unwrap_or(&line.text).len();
    if let Some(shape) = &line.shape {
        if shape.glyphs.is_empty() || x <= 0.0 {
            return shape
                .glyphs
                .first()
                .map(|g| g.byte_index.min(trimmed_len))
                .unwrap_or(0);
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
        // Check the last glyph's midpoint (`[last.x, shape.width]`), handling single-glyph lines too.
        let last = shape.glyphs.last().expect("non-empty checked above");
        let last_end_x = shape.width.max(last.x);
        let mid = (last.x + last_end_x) * 0.5;
        return if x < mid {
            last.byte_index.min(trimmed_len)
        } else {
            trimmed_len
        };
    }
    if char_width_fallback <= 0.0 || x <= 0.0 {
        return 0;
    }
    let mut byte = 0;
    let mut current_x = 0.0;
    for ch in line.text.chars() {
        if ch == '\n' || ch == '\r' {
            break;
        }
        let adv = if ch == '\t' {
            char_width_fallback * 4.0
        } else {
            char_width_fallback
        };
        let mid = current_x + adv * 0.5;
        if x < mid {
            return byte;
        }
        current_x += adv;
        byte += ch.len_utf8();
    }
    byte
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

    /// `total_content_height` is `rows * line_height` — no rounding, no off-by-one.
    #[test]
    fn total_content_height_multiplies_rows_by_line_height() {
        let layout = layout_with(10, 21.0);
        assert!((layout.total_content_height() - 210.0).abs() < 1e-4);
    }

    /// When content fits entirely, scroll target is `0` — no negative drift.
    #[test]
    fn scroll_to_bottom_zero_when_content_fits() {
        let layout = layout_with(5, 20.0); // 100 px of content
        assert_eq!(layout.scroll_to_bottom_target(200.0), 0.0);
        assert_eq!(layout.scroll_to_bottom_target(100.0), 0.0);
    }

    #[test]
    fn scroll_to_bottom_pins_last_row() {
        let layout = layout_with(20, 20.0); // 400 px content
        // Viewport 100 px — bottom 100 px shows last 5 rows, so scroll target = 300.
        assert!((layout.scroll_to_bottom_target(100.0) - 300.0).abs() < 1e-4);
    }

    #[test]
    fn byte_at_x_snaps_single_and_last_glyph_midpoint_without_newline() {
        use crate::gpu::{GlyphInfo, GlyphKey};
        use crate::view::glyph::{LineShape, ShapedGlyph, ShapedLine};
        let key = GlyphKey {
            texture: bevy::asset::AssetId::default(),
            info: GlyphInfo {
                uv_min: Vec2::ZERO,
                uv_max: Vec2::ZERO,
                size: Vec2::ZERO,
                offset: Vec2::ZERO,
                advance: 0.0,
            },
        };
        let shape = Arc::new(LineShape {
            glyphs: vec![ShapedGlyph {
                x: 0.0,
                byte_index: 0,
                cache_key: key,
            }],
            width: 10.0,
            font_size: 16.0,
        });
        let layout = DisplayLayout {
            lines: Arc::new(vec![ShapedLine {
                display_row: 0,
                buffer_row: 0,
                buffer_byte_offset: 0,
                is_wrap_continuation: false,
                y_top: 0.0,
                x_offset: 0.0,
                text: "a\n".to_string(),
                runs: Vec::new(),
                line_bg: None,
                line_height: None,
                padding_top: 0.0,
                padding_bottom: 0.0,
                shape: Some(shape),
                virtual_byte_ranges: Vec::new(),
            }]),
            visible_rows: 0..1,
            total_display_rows: 1,
            ..default()
        };
        assert_eq!(layout.byte_at_x(0, 2.0), Some(0));
        assert_eq!(layout.byte_at_x(0, 8.0), Some(1));
    }
}
