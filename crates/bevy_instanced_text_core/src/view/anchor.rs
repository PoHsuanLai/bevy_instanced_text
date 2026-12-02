//! Buffer-position → node-local logical px anchoring.
//!
//! [`BufferAnchorParam`] resolves either a line-local column ([`LineColumn`])
//! or a document-wide `char_index` into an [`AnchorPoint`], handling soft wrap
//! and folding via [`DisplayLayout::buffer_to_display`](super::display_layout::DisplayLayout::buffer_to_display) when available.

use bevy::ecs::entity::Entity;
use bevy::ecs::system::{Query, Res, SystemParam};
use bevy::math::Vec2;
use bevy::text::RemSize;

use super::glyph::{BufferLine, DisplayRow, SourceByte};
use super::row_metrics::{RowMetrics, RowMetricsQuery, RowMetricsQueryItem, ViewMetricsError};
use super::text::{InstancedText, TextContent};

/// Column addressing unit for [`BufferAnchorParam::at_buffer_pos`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LineColumn {
    /// Zero-based UTF-8 byte offset within the buffer line.
    Byte(usize),
    /// Zero-based Unicode char / monospace cell index within the buffer line.
    Cell(usize),
}

/// How accurately [`AnchorPoint`] was resolved relative to rendered glyph metrics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AnchorPrecision {
    /// Mapped through [`DisplayLayout`](super::display_layout::DisplayLayout) using shaped/laid-out row coordinates.
    Shaped,
    /// Resolved on a 1:1 line-to-row monospace grid because no [`DisplayLayout`](super::display_layout::DisplayLayout) exists yet.
    MonospaceFallback,
    /// Target line was outside `DisplayLayout.visible_rows` or folded; estimated 1:1.
    OffscreenEstimated,
}

/// Resolved coordinates for a buffer position, in node-local logical
/// pixels (top-left origin, +Y down) — the same space `Node::top` / `Node::left` consume.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct AnchorPoint {
    /// Display row containing the position.
    pub display_row: DisplayRow,
    /// Line-local pen-x (no `text_area_left`, no horizontal scroll).
    pub pixel_x: f32,
    /// Cell's leaded-box top-left.
    pub top_left: Vec2,
    /// `top_left + (0, line_height)`. Popups flipping below the cursor anchor here.
    pub below_left: Vec2,
    /// Glyph-band midpoint.
    pub band_center: Vec2,
    /// Glyph baseline at this column.
    pub baseline: Vec2,
    /// Height of the row in logical pixels.
    pub line_height: f32,
    /// `top_left` lies within the visible viewport.
    pub on_screen: bool,
    /// Accuracy tier of the resolved anchor.
    pub precision: AnchorPrecision,
}

/// `SystemParam` resolving `(line, LineColumn)` or document `char_index` to an
/// [`AnchorPoint`]. Shares [`RowMetricsQuery`] with [`super::row_metrics::RowMetricsParam`].
#[derive(SystemParam)]
pub struct BufferAnchorParam<'w, 's, T: TextContent = String> {
    query: Query<'w, 's, (RowMetricsQuery, &'static InstancedText<T>)>,
    rem_size: Option<Res<'w, RemSize>>,
}

impl<'w, 's, T: TextContent> BufferAnchorParam<'w, 's, T> {
    fn rem_size(&self) -> RemSize {
        self.rem_size.as_deref().copied().unwrap_or_default()
    }

    fn resolve_row_context(
        &self,
        entity: Entity,
    ) -> Result<(RowMetricsQueryItem<'_, '_>, &T, f32, RowMetrics), ViewMetricsError> {
        let (row_item, buffer) = self
            .query
            .get(entity)
            .map_err(|err| ViewMetricsError::from_query_error(entity, err))?;
        let (line_height, metrics) = row_item.resolve_with_line_height(self.rem_size());
        Ok((row_item, buffer, line_height, metrics))
    }

    /// Anchor a buffer `(line, column)` on `entity` with typed error reporting.
    pub fn try_at_buffer_pos(
        &self,
        entity: Entity,
        line: impl Into<BufferLine>,
        column: LineColumn,
    ) -> Result<AnchorPoint, ViewMetricsError> {
        let line = line.into();
        let (row_item, buffer, line_height, metrics) = self.resolve_row_context(entity)?;
        let (byte_in_line, fallback_col) = match column {
            LineColumn::Byte(b) => (b, b),
            LineColumn::Cell(col) => {
                let line_str = buffer.line(line.as_usize());
                let byte = line_str
                    .char_indices()
                    .nth(col)
                    .map(|(bi, _)| bi)
                    .unwrap_or(line_str.len());
                (byte, col)
            }
        };

        let (display_row, pixel_x, precision) = resolve_display_row_and_x(
            line,
            SourceByte(byte_in_line),
            fallback_col,
            metrics.cell_width(),
            row_item.layout,
        );

        Ok(build_anchor(
            row_item.computed,
            line_height,
            &metrics,
            display_row,
            pixel_x,
            precision,
        ))
    }

    /// Anchor a buffer `(line, column)` on `entity`.
    pub fn at_buffer_pos(
        &self,
        entity: Entity,
        line: impl Into<BufferLine>,
        column: LineColumn,
    ) -> Option<AnchorPoint> {
        self.try_at_buffer_pos(entity, line, column).ok()
    }

    /// Anchor a document-wide `char_index` with typed error reporting.
    pub fn try_at_char_index(
        &self,
        entity: Entity,
        char_index: usize,
    ) -> Result<AnchorPoint, ViewMetricsError> {
        let (row_item, buffer, line_height, metrics) = self.resolve_row_context(entity)?;

        let char_index = char_index.min(buffer.char_count());
        let line_index = buffer.char_to_line(char_index);
        let line_start = buffer.line_to_char(line_index);
        let col_chars = char_index - line_start;
        let line_str = buffer.line(line_index);
        let byte_in_line = line_str
            .char_indices()
            .nth(col_chars)
            .map(|(bi, _)| bi)
            .unwrap_or(line_str.len());

        let buffer_line = BufferLine::try_from(line_index).unwrap_or(BufferLine(u32::MAX));
        let (display_row, pixel_x, precision) = resolve_display_row_and_x(
            buffer_line,
            SourceByte(byte_in_line),
            col_chars,
            metrics.cell_width(),
            row_item.layout,
        );

        Ok(build_anchor(
            row_item.computed,
            line_height,
            &metrics,
            display_row,
            pixel_x,
            precision,
        ))
    }

    /// Anchor a document-wide `char_index`.
    pub fn at_char_index(&self, entity: Entity, char_index: usize) -> Option<AnchorPoint> {
        self.try_at_char_index(entity, char_index).ok()
    }
}

fn build_anchor(
    computed: &bevy::ui::ComputedNode,
    line_height: f32,
    metrics: &RowMetrics,
    display_row: DisplayRow,
    pixel_x: f32,
    precision: AnchorPrecision,
) -> AnchorPoint {
    let inv = computed.inverse_scale_factor();
    let logical = computed.size() * inv;

    let top_left = metrics.cell_top_left_at_x(display_row, pixel_x);
    let below_left = Vec2::new(top_left.x, top_left.y + line_height);
    let band = metrics.row_glyph_band(display_row);
    let band_center = Vec2::new(top_left.x, (band.min.y + band.max.y) * 0.5);
    let baseline = Vec2::new(top_left.x, metrics.glyph_baseline_y(display_row));

    let on_screen = top_left.x >= 0.0
        && top_left.y >= 0.0
        && top_left.x < logical.x
        && top_left.y + line_height <= logical.y;

    AnchorPoint {
        display_row,
        pixel_x,
        top_left,
        below_left,
        band_center,
        baseline,
        line_height,
        on_screen,
        precision,
    }
}

fn resolve_display_row_and_x(
    buffer_line: BufferLine,
    byte_in_line: SourceByte,
    fallback_col: usize,
    char_width: f32,
    layout: Option<&super::display_layout::DisplayLayout>,
) -> (DisplayRow, f32, AnchorPrecision) {
    let Some(layout) = layout else {
        return (
            DisplayRow(buffer_line.0),
            fallback_col as f32 * char_width,
            AnchorPrecision::MonospaceFallback,
        );
    };
    if let Some((display_row, byte_in_row)) = layout.buffer_to_display(buffer_line, byte_in_line)
        && let Some(pixel_x) = layout.x_at_byte(display_row, byte_in_row)
    {
        return (display_row, pixel_x, AnchorPrecision::Shaped);
    }
    (
        DisplayRow(buffer_line.0),
        fallback_col as f32 * char_width,
        AnchorPrecision::OffscreenEstimated,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::display_layout::DisplayLayout;
    use crate::view::font::MonoCellWidth;
    use crate::view::row_metrics::row_metrics_with_baseline;
    use bevy::ecs::system::RunSystemOnce;
    use bevy::prelude::*;
    use bevy::ui::{ComputedNode, ScrollPosition};

    fn make_computed() -> ComputedNode {
        ComputedNode {
            size: Vec2::new(800.0, 600.0),
            inverse_scale_factor: 1.0,
            padding: bevy::sprite::BorderRect {
                min_inset: Vec2::new(50.0, 8.0),
                ..default()
            },
            ..default()
        }
    }

    fn make_editor_world() -> (World, Entity) {
        let computed = make_computed();
        let scroll = ScrollPosition(Vec2::new(0.0, 100.0));
        let font = bevy::text::TextFont::from_font_size(14.0);
        let line_height = bevy::text::LineHeight::Px(21.0);
        let mono = MonoCellWidth::Px(8.4);
        let buffer = InstancedText::<String>::new("hello world\nsecond line\nthird");
        let layout = DisplayLayout {
            baseline_offset: 14.0 * 0.32,
            char_width: mono.resolve(0.0),
            ..default()
        };

        let mut world = World::new();
        let entity = world
            .spawn((computed, scroll, font, line_height, mono, buffer, layout))
            .id();
        (world, entity)
    }

    #[test]
    fn buffer_pos_and_char_index_agree() {
        let (mut world, entity) = make_editor_world();
        let (a, b) = world
            .run_system_once(move |anchors: BufferAnchorParam<String>| {
                let a = anchors
                    .at_buffer_pos(entity, 1u32, LineColumn::Cell(3))
                    .unwrap();
                let b = anchors.at_char_index(entity, 15).unwrap();
                (a, b)
            })
            .unwrap();
        assert_eq!(a.display_row, b.display_row);
        assert!((a.pixel_x - b.pixel_x).abs() < 1e-3);
        assert!((a.top_left - b.top_left).length() < 1e-3);
    }

    #[test]
    fn fallback_uses_monospace_columns() {
        let computed = make_computed();
        let scroll = ScrollPosition::default();
        let font = bevy::text::TextFont::from_font_size(14.0);
        let line_height = bevy::text::LineHeight::Px(21.0);
        let mono = MonoCellWidth::Px(8.4);
        let buffer = InstancedText::<String>::new("plain text");

        let mut world = World::new();
        let entity = world
            .spawn((computed, scroll, font, line_height, mono, buffer))
            .id();

        let anchor = world
            .run_system_once(move |anchors: BufferAnchorParam<String>| {
                anchors
                    .at_buffer_pos(entity, 0u32, LineColumn::Cell(5))
                    .unwrap()
            })
            .unwrap();
        assert_eq!(anchor.display_row, DisplayRow(0));
        assert_eq!(anchor.precision, AnchorPrecision::MonospaceFallback);
        assert!((anchor.pixel_x - 5.0 * 8.4).abs() < 1e-3);
    }

    #[test]
    fn top_left_matches_row_metrics() {
        let (mut world, entity) = make_editor_world();
        let anchor = world
            .run_system_once(move |anchors: BufferAnchorParam<String>| {
                anchors
                    .at_buffer_pos(entity, 2u32, LineColumn::Cell(4))
                    .unwrap()
            })
            .unwrap();

        let computed = make_computed();
        let scroll = ScrollPosition(Vec2::new(0.0, 100.0));
        let mono = MonoCellWidth::Px(8.4);
        let metrics =
            row_metrics_with_baseline(&computed, &scroll, 21.0, mono.resolve(0.0), 14.0 * 0.32);
        let expected = metrics.cell_top_left_at_x(2u32, 4.0 * mono.resolve(0.0));

        assert!((anchor.top_left - expected).length() < 1e-3);
    }

    #[test]
    fn at_char_index_handles_multibyte_utf8() {
        use crate::atlas::{GlyphAtlasEntry, GlyphInfo, UvRect};
        use crate::view::glyph::{LayoutRow, LineShape, RowByte, ShapedGlyph};
        let mut world = World::new();
        let body = "▶ a→b\n▶ cd";
        let mk = || GlyphAtlasEntry {
            texture: bevy::asset::AssetId::default(),
            info: GlyphInfo {
                uv: UvRect::default(),
                size: Vec2::ZERO,
                offset: Vec2::ZERO,
                is_alpha_mask: true,
            },
        };
        let shape = bevy::platform::sync::Arc::new(LineShape {
            decoration: None,
            glyphs: vec![
                ShapedGlyph {
                    x: 0.0,
                    byte_index: RowByte(0),
                    atlas_entry: mk(),
                },
                ShapedGlyph {
                    x: 10.0,
                    byte_index: RowByte(3),
                    atlas_entry: mk(),
                },
                ShapedGlyph {
                    x: 20.0,
                    byte_index: RowByte(4),
                    atlas_entry: mk(),
                },
                ShapedGlyph {
                    x: 30.0,
                    byte_index: RowByte(5),
                    atlas_entry: mk(),
                },
                ShapedGlyph {
                    x: 40.0,
                    byte_index: RowByte(8),
                    atlas_entry: mk(),
                },
            ],
            width: 50.0,
            advance: 50.0,
            font_size: 14.0,
        });
        let layout = DisplayLayout {
            lines: bevy::platform::sync::Arc::new(vec![LayoutRow {
                display_row: DisplayRow(0),
                buffer_row: BufferLine(0),
                buffer_byte_offset: SourceByte::ZERO,
                is_wrap_continuation: false,
                y_top: 0.0,
                x_offset: 0.0,
                text: "▶ a→b".to_string(),
                runs: Vec::new(),
                line_bg: None,
                line_height: None,
                shape: Some(shape),
                virtual_byte_ranges: Vec::new(),
            }]),
            visible_rows: 0..1,
            total_display_rows: 2,
            ..default()
        };
        let entity = world
            .spawn((
                make_computed(),
                ScrollPosition::default(),
                bevy::text::TextFont::from_font_size(14.0),
                bevy::text::LineHeight::Px(21.0),
                MonoCellWidth::Px(8.4),
                InstancedText::<String>::new(body),
                layout,
            ))
            .id();
        let (by_pos, by_char) = world
            .run_system_once(move |anchors: BufferAnchorParam<String>| {
                (
                    anchors
                        .at_buffer_pos(entity, 0u32, LineColumn::Byte(8))
                        .unwrap(),
                    anchors.at_char_index(entity, 4).unwrap(),
                )
            })
            .unwrap();
        assert_eq!(by_pos.precision, AnchorPrecision::Shaped);
        assert!((by_pos.pixel_x - 40.0).abs() < 1e-3);
        assert!((by_char.pixel_x - by_pos.pixel_x).abs() < 1e-3);
    }
}
