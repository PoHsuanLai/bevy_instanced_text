//! Buffer-position → node-local logical px anchoring.
//!
//! [`BufferAnchorParam`] is the higher-level companion to
//! [`crate::RowMetricsParam`]: it folds in the editor's `InstancedText`
//! and `DisplayLayout` so LSP-flavored `(line, character)` and
//! rope-flavored `char_index` lookups land on the same screen pixel.
//!
//! Buffer→display row honors soft-wrap and folding via
//! [`DisplayLayout::buffer_to_display`] when a layout is present, else
//! a 1:1 mapping. Pixel-x uses [`DisplayLayout::x_at_byte`] with a
//! monospace fallback (`character * char_width`).
//!
//! # Example — UI-node popup
//!
//! ```ignore
//! fn render_completion(
//!     mut commands: Commands,
//!     anchors: BufferAnchorParam,
//!     popups: Query<(Entity, &CompletionPopupData)>,
//! ) {
//!     for (editor, popup) in popups.iter() {
//!         let anchor = anchors.at_buffer_pos(editor, popup.line, popup.character);
//!         commands.entity(popup_entity).insert(Node {
//!             position_type: PositionType::Absolute,
//!             left: Val::Px(anchor.below_left.x),
//!             top: Val::Px(anchor.below_left.y),
//!             ..default()
//!         });
//!     }
//! }
//! ```

use bevy::ecs::entity::Entity;
use bevy::ecs::system::{Query, Res, SystemParam};
use bevy::math::Vec2;
use bevy::text::RemSize;

use bevy::ui::{ComputedNode, ComputedUiRenderTargetInfo, ScrollPosition};

use std::marker::PhantomData;

use super::bounds::{DEFAULT_BASELINE_OFFSET_RATIO, RowMetrics, row_metrics_with_baseline};
use super::font::{MonoCellWidth, font_size_px_with, resolve_line_height_with};
use super::pipeline::DisplayLayout;
use super::text::{InstancedText, TextContent};
use bevy::text::TextFont;

/// Resolved coordinates for a buffer position, in node-local logical
/// pixels (top-left origin, +Y down) — the same space `Node::top` /
/// `Node::left` consume and the same space `render_layout` emits glyph
/// positions in.
///
/// Every flavor a consumer plausibly needs is materialized once at
/// query time so callers don't pick the wrong combination of
/// `RowMetrics` / horizontal-scroll. Numeric cost: half a dozen
/// multiplies and adds — far cheaper than the cache miss from
/// re-fetching components per call site.
#[derive(Clone, Copy, Debug)]
pub struct AnchorPoint {
    /// Display row, post soft-wrap and folding when a layout is present.
    pub display_row: u32,
    /// Line-local pen-x (no `text_area_left`, no horizontal scroll).
    pub pixel_x: f32,
    /// Cell's leaded-box top-left.
    pub top_left: Vec2,
    /// `top_left + (0, line_height)`. Popups flipping below the cursor
    /// anchor here.
    pub below_left: Vec2,
    /// Glyph-band midpoint — for decorations that should sit *with* the
    /// text rather than straddling the leaded box.
    pub band_center: Vec2,
    /// Glyph baseline at this column.
    pub baseline: Vec2,
    pub line_height: f32,
    /// `top_left` lies within the visible viewport.
    pub on_screen: bool,
}

/// `SystemParam` resolving `(line, character)` or char-index to an
/// [`AnchorPoint`]. Generic over the buffer's [`TextContent`] so
/// terminals, labels, and rope-backed editors share one anchor lookup.
/// Falls back to monospace pixel-x when no layout is attached.
type BufferAnchorQuery<'w, 's, T> = Query<
    'w,
    's,
    (
        Entity,
        &'static ComputedNode,
        &'static ScrollPosition,
        &'static TextFont,
        &'static bevy::text::LineHeight,
        &'static MonoCellWidth,
        &'static InstancedText<T>,
        Option<&'static DisplayLayout>,
        Option<&'static ComputedUiRenderTargetInfo>,
    ),
>;

#[derive(SystemParam)]
pub struct BufferAnchorParam<'w, 's, T: TextContent = String> {
    query: BufferAnchorQuery<'w, 's, T>,
    rem_size: Option<Res<'w, RemSize>>,
    _phantom: PhantomData<&'w T>,
}

struct ResolvedRowContext<'a, T: TextContent> {
    computed: &'a ComputedNode,
    mono: &'a MonoCellWidth,
    buffer: &'a T,
    layout: Option<&'a DisplayLayout>,
    line_height: f32,
    metrics: RowMetrics,
}

impl<'w, 's, T: TextContent> BufferAnchorParam<'w, 's, T> {
    fn rem_size(&self) -> RemSize {
        self.rem_size.as_deref().copied().unwrap_or_default()
    }

    fn resolve_row_context(&self, entity: Entity) -> Option<ResolvedRowContext<'_, T>> {
        let (_, computed, scroll, font, lh, mono, buffer, layout, target_info) =
            self.query.get(entity).ok()?;
        let viewport_logical = target_info
            .map(|i| i.logical_size())
            .unwrap_or_else(|| computed.size() * computed.inverse_scale_factor());
        let rem = self.rem_size();
        let line_height = resolve_line_height_with(*lh, font.font_size, viewport_logical, rem);
        let metrics = build_metrics(
            computed,
            scroll.y,
            scroll.x,
            font,
            line_height,
            mono,
            layout,
            viewport_logical,
            rem,
        );
        Some(ResolvedRowContext {
            computed,
            mono,
            buffer: &**buffer,
            layout,
            line_height,
            metrics,
        })
    }

    /// Anchor a buffer `(line, character)` on `entity`.
    ///
    /// `character` is a byte offset within the line when a layout is
    /// attached, or a monospace cell index otherwise. LSP servers
    /// report UTF-16 code units; convert before calling for non-ASCII.
    pub fn at_buffer_pos(&self, entity: Entity, line: u32, character: u32) -> Option<AnchorPoint> {
        let ctx = self.resolve_row_context(entity)?;

        let (display_row, pixel_x) =
            resolve_display_row_and_x(line, character as usize, ctx.mono, ctx.layout);

        Some(self.build_anchor(
            ctx.computed,
            ctx.line_height,
            &ctx.metrics,
            display_row,
            pixel_x,
        ))
    }

    /// Anchor a content `char_index` (char offset within the buffer's
    /// [`TextContent`]). Convenient for popups whose state stores the
    /// trigger position as a char offset rather than `(line, character)`.
    pub fn at_char_index(&self, entity: Entity, char_index: usize) -> Option<AnchorPoint> {
        let ResolvedRowContext {
            computed,
            mono,
            buffer,
            layout,
            line_height,
            metrics,
        } = self.resolve_row_context(entity)?;

        let char_index = char_index.min(buffer.char_count());
        let line_index = buffer.char_to_line(char_index);
        let line_start = buffer.line_to_char(line_index);
        let col_chars = char_index - line_start;

        if let Some(layout) = layout {
            // Convert character column within the buffer line into UTF-8 bytes
            // for `DisplayLayout::buffer_to_display` / `x_at_byte`.
            let line_str = buffer.line(line_index);
            let byte_in_line = line_str
                .char_indices()
                .nth(col_chars)
                .map(|(bi, _)| bi)
                .unwrap_or(line_str.len());
            if let Some((display_row, byte_in_row)) =
                layout.buffer_to_display(line_index as u32, byte_in_line)
            {
                let pixel_x = layout
                    .x_at_byte(display_row, byte_in_row)
                    .unwrap_or(byte_in_row as f32 * mono.px);
                return Some(self.build_anchor(
                    computed,
                    line_height,
                    &metrics,
                    display_row,
                    pixel_x,
                ));
            }
        }

        let (display_row, pixel_x) =
            resolve_display_row_and_x(line_index as u32, col_chars, mono, None);

        Some(self.build_anchor(computed, line_height, &metrics, display_row, pixel_x))
    }

    fn build_anchor(
        &self,
        computed: &ComputedNode,
        line_height: f32,
        metrics: &RowMetrics,
        display_row: u32,
        pixel_x: f32,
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

        // `computed` is read indirectly via `metrics`.
        let _ = computed;

        AnchorPoint {
            display_row,
            pixel_x,
            top_left,
            below_left,
            band_center,
            baseline,
            line_height,
            on_screen,
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Internal builder taking resolved RemSize and viewport logical size"
)]
fn build_metrics(
    computed: &ComputedNode,
    scroll_y: f32,
    horizontal_scroll: f32,
    font: &TextFont,
    line_height: f32,
    mono: &MonoCellWidth,
    layout: Option<&DisplayLayout>,
    viewport_logical: Vec2,
    rem_size: RemSize,
) -> RowMetrics {
    let baseline = layout.map(|l| l.baseline_offset).unwrap_or(
        font_size_px_with(font.font_size, viewport_logical, rem_size)
            * DEFAULT_BASELINE_OFFSET_RATIO,
    );
    row_metrics_with_baseline(
        computed,
        scroll_y,
        horizontal_scroll,
        line_height,
        mono,
        baseline,
    )
}

fn resolve_display_row_and_x(
    buffer_line: u32,
    byte_in_line: usize,
    mono: &MonoCellWidth,
    layout: Option<&DisplayLayout>,
) -> (u32, f32) {
    if let Some(layout) = layout
        && let Some((display_row, byte_in_row)) =
            layout.buffer_to_display(buffer_line, byte_in_line)
    {
        let pixel_x = layout
            .x_at_byte(display_row, byte_in_row)
            .unwrap_or(byte_in_row as f32 * mono.px);
        return (display_row, pixel_x);
    }
    // Fallback: 1:1 buffer-line → display-row, monospace columns.
    (buffer_line, byte_in_line as f32 * mono.px)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::font::MonoCellWidth;
    use crate::view::pipeline::DisplayLayout;
    use bevy::ecs::system::RunSystemOnce;
    use bevy::math::Vec2;
    use bevy::prelude::*;
    use bevy::ui::ScrollPosition;

    fn make_computed() -> bevy::ui::ComputedNode {
        bevy::ui::ComputedNode {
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
        let mono = MonoCellWidth { px: 8.4 };
        let buffer = InstancedText::<String>::new("hello world\nsecond line\nthird");
        let layout = DisplayLayout {
            baseline_offset: 14.0 * 0.32,
            ..default()
        };

        let mut world = World::new();
        let entity = world
            .spawn((computed, scroll, font, line_height, mono, buffer, layout))
            .id();
        (world, entity)
    }

    /// `at_buffer_pos` and `at_char_index` should agree when given
    /// equivalent inputs — same row, same column, same screen coords.
    /// If they drift the two LSP entry points (`(line, character)`
    /// from LSP semantic data, `char_index` from popup state) will
    /// produce visually different popups for the same logical position.
    #[test]
    fn buffer_pos_and_char_index_agree() {
        let (mut world, entity) = make_editor_world();
        let (a, b) = world
            .run_system_once(move |anchors: BufferAnchorParam<String>| {
                let a = anchors.at_buffer_pos(entity, 1, 3).unwrap();
                // "hello world\n" = 12 chars, "sec" = 3 → char_index 15.
                let b = anchors.at_char_index(entity, 15).unwrap();
                (a, b)
            })
            .unwrap();
        assert_eq!(a.display_row, b.display_row);
        assert!((a.pixel_x - b.pixel_x).abs() < 1e-3);
        assert!((a.top_left - b.top_left).length() < 1e-3);
    }

    /// Without a `DisplayLayout` (or with one whose
    /// `buffer_to_display` returns `None`), the helper must still
    /// produce a sensible fallback so consumers don't blow up before
    /// the first layout pass. Matches the rope→cell math the example's
    /// `cursor_screen_pos` used pre-API.
    #[test]
    fn fallback_uses_monospace_columns() {
        let computed = make_computed();
        let scroll = ScrollPosition::default();
        let font = bevy::text::TextFont::from_font_size(14.0);
        let line_height = bevy::text::LineHeight::Px(21.0);
        let mono = MonoCellWidth { px: 8.4 };
        let buffer = InstancedText::<String>::new("plain text");

        let mut world = World::new();
        let entity = world
            .spawn((computed, scroll, font, line_height, mono, buffer))
            .id();

        let anchor = world
            .run_system_once(move |anchors: BufferAnchorParam<String>| {
                anchors.at_buffer_pos(entity, 0, 5).unwrap()
            })
            .unwrap();
        // No layout → 1:1 buffer-row, monospace columns.
        assert_eq!(anchor.display_row, 0);
        assert!((anchor.pixel_x - 5.0 * 8.4).abs() < 1e-3);
    }

    /// The anchor the helper produces must match the math
    /// `cursor_screen_pos` did manually before this API existed —
    /// otherwise migrating callers shifts their popups.
    #[test]
    fn top_left_matches_legacy_cursor_screen_pos() {
        let (mut world, entity) = make_editor_world();
        let anchor = world
            .run_system_once(move |anchors: BufferAnchorParam<String>| {
                anchors.at_buffer_pos(entity, 1, 3).unwrap()
            })
            .unwrap();

        // Legacy formula from examples/editor_lsp.rs::cursor_screen_pos
        // — now lives entirely in `RowMetrics::cell_top_left_at_x`.
        let computed = make_computed();
        let mono = MonoCellWidth { px: 8.4 };
        let metrics =
            super::row_metrics_with_baseline(&computed, 100.0, 0.0, 21.0, &mono, 14.0 * 0.32);
        let expected = metrics.cell_top_left_at_x(1, 3.0 * mono.px);

        assert!((anchor.top_left.x - expected.x).abs() < 1e-3);
        assert!((anchor.top_left.y - expected.y).abs() < 1e-3);
    }

    /// The anchor the helper produces must match
    /// `RowMetrics::cell_top_left_at_x` — the helper is a convenience
    /// wrapper, not a parallel code path.
    #[test]
    fn top_left_matches_row_metrics() {
        let (mut world, entity) = make_editor_world();
        let anchor = world
            .run_system_once(move |anchors: BufferAnchorParam<String>| {
                anchors.at_buffer_pos(entity, 2, 4).unwrap()
            })
            .unwrap();

        let computed = make_computed();
        let mono = MonoCellWidth { px: 8.4 };
        let metrics =
            super::row_metrics_with_baseline(&computed, 100.0, 0.0, 21.0, &mono, 14.0 * 0.32);
        let expected = metrics.cell_top_left_at_x(2, 4.0 * mono.px);

        assert!((anchor.top_left - expected).length() < 1e-3);
    }

    #[test]
    fn at_char_index_handles_multibyte_utf8() {
        use crate::view::glyph::{LineShape, ShapedGlyph, ShapedLine};
        let mut world = World::new();
        let body = "▶ a→b\n▶ cd";
        // Line 0: '▶' (3B) + ' ' (1B) + 'a' (1B) + '→' (3B) + 'b' (1B) + '\n' (1B)
        // 'b' on line 0 is char_index 4, byte 8.
        let shape = std::sync::Arc::new(LineShape {
            glyphs: vec![
                ShapedGlyph {
                    x: 0.0,
                    byte_index: 0,
                    cache_key: crate::gpu::GlyphKey {
                        texture: bevy::asset::AssetId::default(),
                        info: crate::gpu::GlyphInfo {
                            uv_min: Vec2::ZERO,
                            uv_max: Vec2::ZERO,
                            size: Vec2::ZERO,
                            offset: Vec2::ZERO,
                            advance: 0.0,
                        },
                    },
                },
                ShapedGlyph {
                    x: 10.0,
                    byte_index: 3,
                    cache_key: crate::gpu::GlyphKey {
                        texture: bevy::asset::AssetId::default(),
                        info: crate::gpu::GlyphInfo {
                            uv_min: Vec2::ZERO,
                            uv_max: Vec2::ZERO,
                            size: Vec2::ZERO,
                            offset: Vec2::ZERO,
                            advance: 0.0,
                        },
                    },
                },
                ShapedGlyph {
                    x: 20.0,
                    byte_index: 4,
                    cache_key: crate::gpu::GlyphKey {
                        texture: bevy::asset::AssetId::default(),
                        info: crate::gpu::GlyphInfo {
                            uv_min: Vec2::ZERO,
                            uv_max: Vec2::ZERO,
                            size: Vec2::ZERO,
                            offset: Vec2::ZERO,
                            advance: 0.0,
                        },
                    },
                },
                ShapedGlyph {
                    x: 30.0,
                    byte_index: 5,
                    cache_key: crate::gpu::GlyphKey {
                        texture: bevy::asset::AssetId::default(),
                        info: crate::gpu::GlyphInfo {
                            uv_min: Vec2::ZERO,
                            uv_max: Vec2::ZERO,
                            size: Vec2::ZERO,
                            offset: Vec2::ZERO,
                            advance: 0.0,
                        },
                    },
                },
                ShapedGlyph {
                    x: 40.0,
                    byte_index: 8,
                    cache_key: crate::gpu::GlyphKey {
                        texture: bevy::asset::AssetId::default(),
                        info: crate::gpu::GlyphInfo {
                            uv_min: Vec2::ZERO,
                            uv_max: Vec2::ZERO,
                            size: Vec2::ZERO,
                            offset: Vec2::ZERO,
                            advance: 0.0,
                        },
                    },
                },
            ],
            width: 50.0,
            font_size: 14.0,
        });
        let layout = DisplayLayout {
            lines: std::sync::Arc::new(vec![ShapedLine {
                display_row: 0,
                buffer_row: 0,
                buffer_byte_offset: 0,
                is_wrap_continuation: false,
                y_top: 0.0,
                x_offset: 0.0,
                text: "▶ a→b".to_string(),
                runs: Vec::new(),
                line_bg: None,
                line_height: None,
                padding_top: 0.0,
                padding_bottom: 0.0,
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
                MonoCellWidth { px: 8.4 },
                InstancedText::<String>::new(body),
                layout,
            ))
            .id();
        let (by_pos, by_char) = world
            .run_system_once(move |anchors: BufferAnchorParam<String>| {
                (
                    anchors.at_buffer_pos(entity, 0, 8).unwrap(),
                    anchors.at_char_index(entity, 4).unwrap(),
                )
            })
            .unwrap();
        assert!((by_pos.pixel_x - 40.0).abs() < 1e-3);
        assert!((by_char.pixel_x - by_pos.pixel_x).abs() < 1e-3);
    }
}
