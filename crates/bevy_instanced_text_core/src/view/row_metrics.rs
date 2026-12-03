//! Row-anchor positioning helpers in node-local logical pixels (top-left
//! origin, +Y down) — the same space `Node::top`/`Node::left` consume.
//!
//! Prefer pushing a [`RowRect`](super::overlay::RowRect) into
//! [`TextOverlays`](super::overlay::TextOverlays) for row-aligned decorations;
//! reach for these helpers when positioning sibling UI `Node`s relative to a glyph cell.

use bevy::ecs::entity::Entity;
use bevy::ecs::query::QueryEntityError;
use bevy::math::{Rect, Vec2};
use bevy::text::{RemSize, TextFont};
use bevy::ui::{ComputedNode, ComputedUiRenderTargetInfo, ScrollPosition};
use thiserror::Error;

use super::display_layout::DisplayLayout;
use super::font::{
    DEFAULT_BASELINE_OFFSET_RATIO as FONT_BASELINE_OFFSET_RATIO, MonoCellWidth, font_size_px_with,
    resolve_line_height_with, row_band_metrics,
};
use super::glyph::DisplayRow;

/// Default baseline-offset ratio (~32% of font size).
pub const DEFAULT_BASELINE_OFFSET_RATIO: f32 = FONT_BASELINE_OFFSET_RATIO;

/// Typed error returned by [`RowMetricsParam::try_get`] and [`super::anchor::BufferAnchorParam::try_at_buffer_pos`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum ViewMetricsError {
    /// The entity does not exist.
    #[error("entity {0:?} does not exist")]
    EntityNotFound(Entity),
    /// The entity lacks the components needed to compute row metrics.
    #[error("entity {0:?} is missing required text-view metrics components")]
    MissingComponents(Entity),
    /// The entity could not be queried because of conflicting world access.
    #[error("entity {0:?} could not be queried due to conflicting world access")]
    QueryConflict(Entity),
}

impl ViewMetricsError {
    pub(crate) fn from_query_error(entity: Entity, err: QueryEntityError) -> Self {
        match err {
            QueryEntityError::NotSpawned(_) => Self::EntityNotFound(entity),
            QueryEntityError::QueryDoesNotMatch(_, _) => Self::MissingComponents(entity),
            QueryEntityError::AliasedMutability(_) => Self::QueryConflict(entity),
        }
    }
}

/// Snapshot of row-anchor constants for one text view. All output coords are in
/// node-local logical px (top-left origin, +Y down).
#[derive(Clone, Copy, Debug)]
pub struct RowMetrics {
    text_area_top_with_scroll: f32,
    text_area_left: f32,
    text_area_right_inset: f32,
    viewport_width: f32,
    viewport_height: f32,
    char_width: f32,
    line_height: f32,
    baseline_offset: f32,
    horizontal_scroll: f32,
}

/// Build a [`RowMetrics`] using the canonical baseline ratio.
#[deprecated(
    since = "0.1.1",
    note = "resolves viewport and rem font sizes against the node size and a default `RemSize`; use `RowMetricsParam`, or `row_metrics_with_baseline` with `DisplayLayout::baseline_offset` and `char_width`"
)]
pub fn row_metrics(
    computed: &ComputedNode,
    scroll: &ScrollPosition,
    font: &TextFont,
    line_height: f32,
    mono: &MonoCellWidth,
) -> RowMetrics {
    let baseline = super::font::font_size_px_with(
        font.font_size,
        super::font::FALLBACK_VIEWPORT,
        RemSize::default(),
    ) * DEFAULT_BASELINE_OFFSET_RATIO;
    let char_width = mono.pitch_for_view(
        font,
        None,
        computed.size() * computed.inverse_scale_factor(),
        RemSize::default(),
    );
    row_metrics_with_baseline(computed, scroll, line_height, char_width, baseline)
}

/// As [`row_metrics`] with an explicit `baseline_offset` (e.g. from [`DisplayLayout::baseline_offset`]).
pub fn row_metrics_with_baseline(
    computed: &ComputedNode,
    scroll: &ScrollPosition,
    line_height: f32,
    char_width: f32,
    baseline_offset: f32,
) -> RowMetrics {
    let inv = computed.inverse_scale_factor();
    let logical = computed.size() * inv;
    let inset = computed.content_inset();
    let text_area_left = inset.min_inset.x * inv;
    let text_area_right_inset = inset.max_inset.x * inv;
    let text_area_top = inset.min_inset.y * inv;
    RowMetrics {
        text_area_top_with_scroll: text_area_top - scroll.y,
        text_area_left,
        text_area_right_inset,
        viewport_width: logical.x,
        viewport_height: logical.y,
        char_width,
        line_height,
        baseline_offset,
        horizontal_scroll: scroll.x,
    }
}

impl RowMetrics {
    /// Y of `display_row`'s leaded-box top.
    pub fn row_y_top(&self, display_row: impl Into<DisplayRow>) -> f32 {
        self.text_area_top_with_scroll + display_row.into().0 as f32 * self.line_height
    }

    /// Rect covering the row's full leaded box, spanning the text area.
    pub fn row_full_box(&self, display_row: impl Into<DisplayRow>) -> Rect {
        self.row_full_box_with_height(display_row, self.line_height)
    }

    /// [`row_full_box`](Self::row_full_box) with an explicit per-row `line_height` override.
    pub fn row_full_box_with_height(
        &self,
        display_row: impl Into<DisplayRow>,
        line_height: f32,
    ) -> Rect {
        let y_top = self.text_area_top_with_scroll + display_row.into().0 as f32 * line_height;
        let content_width = self.row_content_width();
        Rect {
            min: Vec2::new(self.text_area_left, y_top),
            max: Vec2::new(self.text_area_left + content_width, y_top + line_height),
        }
    }

    /// Rect covering the row's visible glyph band (cap-to-descender).
    pub fn row_glyph_band(&self, display_row: impl Into<DisplayRow>) -> Rect {
        self.row_glyph_band_with_height(display_row, self.line_height)
    }

    /// [`row_glyph_band`](Self::row_glyph_band) with an explicit per-row `line_height` override.
    pub fn row_glyph_band_with_height(
        &self,
        display_row: impl Into<DisplayRow>,
        line_height: f32,
    ) -> Rect {
        let band = row_band_metrics(line_height, self.baseline_offset);
        let y_top = self.text_area_top_with_scroll + display_row.into().0 as f32 * line_height;
        let band_top = y_top + band.band_top_y_offset;
        let content_width = self.row_content_width();
        Rect {
            min: Vec2::new(self.text_area_left, band_top),
            max: Vec2::new(
                self.text_area_left + content_width,
                band_top + band.cap_to_descender,
            ),
        }
    }

    /// Top-left of the cell at `(display_row, column)` on a monospace grid.
    pub fn cell_top_left(&self, display_row: impl Into<DisplayRow>, column: u32) -> Vec2 {
        let pixel_x = column as f32 * self.char_width;
        self.cell_top_left_at_x(display_row, pixel_x)
    }

    /// Top-left of a cell at the given line-local pen-x (before horizontal scroll).
    pub fn cell_top_left_at_x(&self, display_row: impl Into<DisplayRow>, pixel_x: f32) -> Vec2 {
        Vec2::new(
            self.text_area_left + pixel_x - self.horizontal_scroll,
            self.row_y_top(display_row),
        )
    }

    /// Top-left of `(display_row, column)` snapped to the glyph band.
    pub fn cell_glyph_band_top_left(
        &self,
        display_row: impl Into<DisplayRow>,
        column: u32,
    ) -> Vec2 {
        let band = self.row_glyph_band(display_row);
        Vec2::new(
            self.text_area_left + column as f32 * self.char_width - self.horizontal_scroll,
            band.min.y,
        )
    }

    /// Y of `display_row`'s glyph baseline.
    pub fn glyph_baseline_y(&self, display_row: impl Into<DisplayRow>) -> f32 {
        self.row_y_top(display_row) + self.line_height * 0.5 + self.baseline_offset
    }

    /// Width of one column in logical pixels.
    pub fn cell_width(&self) -> f32 {
        self.char_width
    }

    /// Height of one row in logical pixels.
    pub fn row_height(&self) -> f32 {
        self.line_height
    }

    /// Left edge of the text area within the node, in logical pixels.
    pub fn text_area_left(&self) -> f32 {
        self.text_area_left
    }

    /// Display row containing node-local Y coordinate `local_y`.
    pub fn pick_row(&self, local_y: f32) -> Option<DisplayRow> {
        if self.line_height <= 0.0 {
            return None;
        }
        let rel = local_y - self.text_area_top_with_scroll;
        if rel < 0.0 {
            return None;
        }
        Some(DisplayRow((rel / self.line_height) as u32))
    }

    /// Display row containing a normalized node-space position (`-0.5..0.5` on
    /// each axis, as in a picking hit's `position`).
    pub fn pick_row_from_normalized(&self, normalized: Vec2) -> Option<DisplayRow> {
        self.pick_row((normalized.y + 0.5) * self.viewport_height)
    }

    /// Monospace column containing a normalized node-space position (`-0.5..0.5`
    /// on each axis, as in a picking hit's `position`).
    pub fn pick_column_from_normalized(&self, normalized: Vec2) -> Option<u32> {
        self.pick_column((normalized.x + 0.5) * self.viewport_width)
    }

    /// Monospace column containing node-local X coordinate `local_x`.
    pub fn pick_column(&self, local_x: f32) -> Option<u32> {
        if self.char_width <= 0.0 {
            return None;
        }
        let rel = local_x - self.text_area_left + self.horizontal_scroll;
        if rel < 0.0 {
            return None;
        }
        Some((rel / self.char_width) as u32)
    }

    fn row_content_width(&self) -> f32 {
        (self.viewport_width - self.text_area_left - self.text_area_right_inset).max(0.0)
    }
}

/// The per-text-view columns [`RowMetricsParam`] reads to build a [`RowMetrics`].
#[derive(bevy::ecs::query::QueryData)]
pub struct RowMetricsQuery {
    pub(crate) entity: Entity,
    pub(crate) computed: &'static ComputedNode,
    pub(crate) scroll: &'static ScrollPosition,
    pub(crate) font: &'static TextFont,
    pub(crate) line_height: &'static bevy::text::LineHeight,
    pub(crate) mono: &'static MonoCellWidth,
    pub(crate) letter_spacing: Option<&'static bevy::text::LetterSpacing>,
    pub(crate) layout: Option<&'static DisplayLayout>,
    pub(crate) target_info: Option<&'static ComputedUiRenderTargetInfo>,
}

impl RowMetricsQueryItem<'_, '_> {
    /// Resolve this view's line height and [`RowMetrics`].
    pub(crate) fn resolve_with_line_height(&self, rem_size: RemSize) -> (f32, RowMetrics) {
        let viewport_logical = self
            .target_info
            .map(|i| i.logical_size())
            .unwrap_or_else(|| self.computed.size() * self.computed.inverse_scale_factor());
        let line_height = resolve_line_height_with(
            *self.line_height,
            self.font.font_size,
            viewport_logical,
            rem_size,
        );
        let baseline = self.layout.map(|l| l.baseline_offset).unwrap_or_else(|| {
            font_size_px_with(self.font.font_size, viewport_logical, rem_size)
                * DEFAULT_BASELINE_OFFSET_RATIO
        });
        let char_width = self.layout.map(|l| l.char_width).unwrap_or_else(|| {
            self.mono
                .pitch_for_view(self.font, self.letter_spacing, viewport_logical, rem_size)
        });
        let metrics = row_metrics_with_baseline(
            self.computed,
            self.scroll,
            line_height,
            char_width,
            baseline,
        );
        (line_height, metrics)
    }
}

/// System parameter resolving [`RowMetrics`] for text view entities.
#[derive(bevy::ecs::system::SystemParam)]
pub struct RowMetricsParam<'w, 's> {
    query: bevy::ecs::system::Query<'w, 's, RowMetricsQuery>,
    rem_size: Option<bevy::ecs::system::Res<'w, RemSize>>,
}

impl RowMetricsParam<'_, '_> {
    fn rem_size(&self) -> RemSize {
        self.rem_size.as_deref().copied().unwrap_or_default()
    }

    /// `RowMetrics` for `entity` with typed error discrimination.
    pub fn try_get(&self, entity: Entity) -> Result<RowMetrics, ViewMetricsError> {
        let item = self
            .query
            .get(entity)
            .map_err(|err| ViewMetricsError::from_query_error(entity, err))?;
        Ok(item.resolve_with_line_height(self.rem_size()).1)
    }

    /// `RowMetrics` for `entity`, or `None` if missing/despawned.
    pub fn get(&self, entity: Entity) -> Option<RowMetrics> {
        self.try_get(entity).ok()
    }

    /// `(entity, RowMetrics)` for every text view in the world.
    pub fn iter(&self) -> impl Iterator<Item = (Entity, RowMetrics)> + '_ {
        let rem = self.rem_size();
        self.query
            .iter()
            .map(move |row| (row.entity, row.resolve_with_line_height(rem).1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::overlay::{CornerRadii, RowRect, RowSpanX, RowVertical};

    fn make_metrics() -> RowMetrics {
        let computed = ComputedNode {
            size: Vec2::new(800.0, 600.0),
            inverse_scale_factor: 1.0,
            padding: bevy::sprite::BorderRect {
                min_inset: Vec2::new(50.0, 8.0),
                ..Default::default()
            },
            ..Default::default()
        };
        let scroll = ScrollPosition(Vec2::new(0.0, 100.0));
        let mono = MonoCellWidth::Px(8.4);
        row_metrics_with_baseline(&computed, &scroll, 21.0, mono.resolve(0.0), 14.0 * 0.32)
    }

    #[test]
    fn glyph_band_matches_full_overlay_math() {
        let metrics = make_metrics();
        let line_height = metrics.line_height;
        let baseline_offset = metrics.baseline_offset;

        let baseline_y_off = line_height * 0.5 + baseline_offset;
        let cap_to_descender = baseline_y_off + baseline_offset * 0.6;
        let text_band_above_baseline = cap_to_descender * 0.25;
        let y_off = baseline_y_off - text_band_above_baseline;
        let height = cap_to_descender;

        for display_row in [0u32, 1, 5, 12, 50] {
            let row_y_top = metrics.row_y_top(display_row);
            let engine_band_top = row_y_top + y_off - height * 0.5;
            let engine_band_bot = engine_band_top + height;

            let band = metrics.row_glyph_band(display_row);
            assert!((band.min.y - engine_band_top).abs() < 1e-3);
            assert!((band.max.y - engine_band_bot).abs() < 1e-3);
        }
    }

    #[test]
    fn pick_row_inverts_row_y_top() {
        let metrics = make_metrics();
        for row in [0u32, 1, 5, 12, 50] {
            let y_top = metrics.row_y_top(row);
            let y_mid = y_top + metrics.line_height * 0.5;
            let y_just_below_top = y_top + 0.001;
            assert_eq!(metrics.pick_row(y_top), Some(DisplayRow(row)));
            assert_eq!(metrics.pick_row(y_just_below_top), Some(DisplayRow(row)));
            assert_eq!(metrics.pick_row(y_mid), Some(DisplayRow(row)));
        }
    }

    #[test]
    fn pick_row_rejects_above_text_area() {
        let metrics = make_metrics();
        let y_above = metrics.text_area_top_with_scroll - 10.0;
        assert!(metrics.pick_row(y_above).is_none());
    }

    #[test]
    fn pick_row_from_normalized_matches_pick_row() {
        let metrics = make_metrics();
        for norm_y in [-0.4f32, -0.1, 0.0, 0.25, 0.49] {
            let local_y = (norm_y + 0.5) * 600.0;
            assert_eq!(
                metrics.pick_row_from_normalized(Vec2::new(0.0, norm_y)),
                metrics.pick_row(local_y)
            );
        }
    }

    #[test]
    fn pick_column_inverts_cell_top_left() {
        let metrics = make_metrics();
        for col in [0u32, 1, 7, 25] {
            let pos = metrics.cell_top_left(0u32, col);
            assert_eq!(metrics.pick_column(pos.x + 0.001), Some(col));
            assert_eq!(
                metrics.pick_column(pos.x + metrics.char_width * 0.5),
                Some(col)
            );
        }
    }

    #[test]
    fn full_box_spans_y_top_plus_line_height() {
        let metrics = make_metrics();
        let line_height = metrics.line_height;

        for display_row in [0u32, 1, 5, 12, 50] {
            let row_y_top = metrics.row_y_top(display_row);
            let r = metrics.row_full_box(display_row);
            assert!((r.min.y - row_y_top).abs() < 1e-3);
            assert!((r.max.y - (row_y_top + line_height)).abs() < 1e-3);
        }
    }

    #[test]
    fn cell_top_left_composes_offsets() {
        let metrics = make_metrics();
        let pos = metrics.cell_top_left(3u32, 10);
        let expected_x = metrics.text_area_left + 10.0 * metrics.char_width;
        let expected_y = metrics.row_y_top(3u32);
        assert!((pos.x - expected_x).abs() < 1e-3);
        assert!((pos.y - expected_y).abs() < 1e-3);
    }

    #[test]
    fn overlay_path_remains_idiomatic() {
        let _: RowRect = RowRect {
            display_row: DisplayRow(0),
            horizontal: RowSpanX::new(0.0, 100.0),
            color: Default::default(),
            corners: CornerRadii::ZERO,
            vertical: RowVertical::GlyphBand,
        };
    }

    #[test]
    fn system_param_matches_direct_call() {
        use bevy::ecs::system::RunSystemOnce;
        use bevy::prelude::*;

        let mut world = World::new();
        let computed = ComputedNode {
            size: Vec2::new(800.0, 600.0),
            inverse_scale_factor: 1.0,
            padding: bevy::sprite::BorderRect {
                min_inset: Vec2::new(50.0, 8.0),
                ..default()
            },
            ..default()
        };
        let scroll = ScrollPosition(Vec2::new(0.0, 100.0));
        let font = TextFont::from_font_size(14.0);
        let line_height_comp = bevy::text::LineHeight::Px(21.0);
        let mono = MonoCellWidth::Px(8.4);
        let layout = DisplayLayout {
            baseline_offset: 14.0 * 0.32,
            ..default()
        };

        let direct = row_metrics_with_baseline(
            &computed,
            &scroll,
            21.0,
            mono.resolve(0.0),
            layout.baseline_offset,
        );

        let entity = world
            .spawn((
                computed,
                scroll,
                font.clone(),
                line_height_comp,
                mono,
                layout.clone(),
            ))
            .id();

        let result = world
            .run_system_once(move |metrics: RowMetricsParam| metrics.try_get(entity))
            .unwrap()
            .unwrap();

        for row in [0u32, 1, 7, 42] {
            assert!((direct.row_y_top(row) - result.row_y_top(row)).abs() < 1e-6);
            let a = direct.row_glyph_band(row);
            let b = result.row_glyph_band(row);
            assert!((a.min - b.min).length() < 1e-6);
            assert!((a.max - b.max).length() < 1e-6);
        }
    }
}
