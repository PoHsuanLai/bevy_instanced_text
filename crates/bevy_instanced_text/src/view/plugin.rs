//! Text view plugin — registers layout production and GPU batch rendering for
//! `InstancedText<T>` entities.
//!
//! [`InstancedTextPlugin`] sets up the core rendering infrastructure.
//! [`TextContentPlugin<T>`] registers `produce_layouts::<T>` for a specific
//! content type — add one per `T` you use. [`InstancedTextPlugins`] bundles
//! everything including `String` content support.

use std::marker::PhantomData;

use bevy::app::{PluginGroup, PluginGroupBuilder};
use bevy::camera::visibility::VisibilitySystems;
use bevy::math::Affine2;
use bevy::prelude::*;
use bevy::text::{RemSize, TextLayout};
use bevy::ui::{
    CalculatedClip, ComputedNode, ComputedUiRenderTargetInfo, ComputedUiTargetCamera, ContentSize,
    Measure, MeasureArgs, NodeMeasure, ScrollPosition, UiSystems, ui_transform::UiGlobalTransform,
};

use super::font::{MonoCellWidth, MonoFontFaces, font_size_px_with, resolve_line_height_with};
use super::measurement::LayoutTuning;
use super::overlay::{TextOverlays, TextUnderlays};
use super::pipeline::DisplayLayout;
use super::render::{BatchTransform, GlyphBatchComponent, render_layout};
use super::text::{ContentMetrics, InstancedText, TextContent};
use super::text_access::{LayoutProduceSet, produce_layouts};
use super::text_style::{HiddenLines, TextBounds};
use crate::gpu::{
    BevyTextParams, GlyphAtlas, GlyphAtlasPlugin, InstancedTextRenderPlugin, atlas_ready,
};
pub use bevy::text::{TextBackgroundColor, TextColor};

/// Contains `update_text_views`. Order downstream `.after(TextViewRenderSet)`.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct TextViewRenderSet;

/// Taffy `Measure` reporting an `InstancedText`'s intrinsic size so flex
/// containers can size `width: auto` / `height: auto` nodes cleanly.
#[derive(Clone)]
struct InstancedTextMeasure {
    intrinsic_height: f32,
    max_content_width: f32,
    min_content_width: f32,
    line_height: f32,
    cell_px: f32,
    indent_px: f32,
    wrap_width: Option<f32>,
    wrap_enabled: bool,
    visible_lines: usize,
    /// Per-visible-line display width in monospace cells (tabs expanded to 4),
    /// populated when wrapping is enabled and line count is modest.
    line_cells: Option<std::sync::Arc<Vec<u32>>>,
    total_cells: usize,
}

impl Measure for InstancedTextMeasure {
    fn measure(&mut self, args: MeasureArgs<'_>) -> Vec2 {
        use bevy::ui::AvailableSpace;
        let width = args
            .known_width
            .unwrap_or_else(|| match args.available_width {
                AvailableSpace::Definite(w) => w.min(self.max_content_width),
                AvailableSpace::MinContent => self.min_content_width,
                AvailableSpace::MaxContent => self.max_content_width,
            });
        let height = args.known_height.unwrap_or_else(|| {
            if !self.wrap_enabled || self.line_height <= 0.0 {
                return self.intrinsic_height;
            }
            let budget_px = args
                .known_width
                .or(self.wrap_width)
                .or(match args.available_width {
                    AvailableSpace::Definite(w) => Some(w),
                    _ => None,
                });
            let Some(budget_px) = budget_px.filter(|w| w.is_finite() && *w > 0.0) else {
                return self.intrinsic_height;
            };
            let cell_px = self.cell_px.max(1.0);
            let cols = (budget_px / cell_px).max(1.0) as usize;
            let indent_cols = (self.indent_px / cell_px).max(0.0).floor() as usize;
            let cont_cols = cols.saturating_sub(indent_cols).max(1);
            let total_rows: usize = match &self.line_cells {
                Some(lines) => lines
                    .iter()
                    .map(|&c| {
                        let c = c as usize;
                        if c <= cols {
                            1
                        } else {
                            1 + (c - cols).div_ceil(cont_cols)
                        }
                    })
                    .sum(),
                None => self.total_cells.div_ceil(cols).max(self.visible_lines),
            };
            self.line_height * total_rows.max(1) as f32
        });
        Vec2::new(width, height)
    }
}

fn line_display_cells(trimmed: &str) -> usize {
    trimmed.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

fn intrinsic_widths<T: TextContent>(
    buffer: &T,
    cell_px: f32,
    hidden: Option<&HiddenLines>,
    collect_line_cells: bool,
) -> (f32, f32, usize, Option<Vec<u32>>, usize) {
    let mut max_chars = 0usize;
    let mut min_chars = 0usize;
    let mut visible_lines = 0usize;
    let mut total_cells = 0usize;
    let mut line_cells = if collect_line_cells {
        Some(Vec::new())
    } else {
        None
    };

    let mut measure_line = |idx: usize, trimmed: &str| {
        if hidden.is_some_and(|h| !h.is_visible(idx)) {
            return;
        }
        visible_lines += 1;
        let cells = line_display_cells(trimmed);
        total_cells += cells;
        max_chars = max_chars.max(cells);
        if let Some(ref mut list) = line_cells {
            list.push(cells as u32);
        }
        for word in trimmed.split([' ', '\t']) {
            min_chars = min_chars.max(word.chars().count());
        }
    };

    match buffer.as_contiguous_str() {
        Some(body) => {
            for (idx, trimmed) in body.split('\n').enumerate() {
                measure_line(idx, trimmed);
            }
        }
        None => {
            for i in 0..buffer.line_count() {
                let line = buffer.line(i);
                measure_line(i, line.strip_suffix('\n').unwrap_or(&line));
            }
        }
    }
    (
        max_chars as f32 * cell_px,
        min_chars as f32 * cell_px,
        visible_lines.max(1),
        line_cells,
        total_cells,
    )
}

/// Links a text view to its batch rendering entities. Managed by `update_text_views`.
#[derive(Component, Reflect)]
#[reflect(Component)]
pub struct TextViewBatchEntity(pub Vec<Entity>);

/// Registers `measure_text_buffer::<T>` and `produce_layouts::<T>` for a
/// specific [`TextContent`] type.
pub struct TextContentPlugin<T: TextContent>(PhantomData<T>);

impl<T: TextContent> Default for TextContentPlugin<T> {
    fn default() -> Self {
        Self(PhantomData)
    }
}

impl<T: TextContent> Plugin for TextContentPlugin<T> {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            (
                measure_text_buffer::<T>.in_set(UiSystems::Content),
                produce_layouts::<T>
                    .run_if(atlas_ready)
                    .in_set(LayoutProduceSet)
                    .after(UiSystems::Layout)
                    .after(bevy::text::load_font_assets_into_font_collection),
            ),
        );
    }
}

#[derive(bevy::ecs::query::QueryData)]
#[query_data(mutable)]
struct MeasureRow<T: TextContent> {
    entity: Entity,
    content_size: &'static mut ContentSize,
    buffer: &'static InstancedText<T>,
    line_height: &'static bevy::text::LineHeight,
    font: &'static TextFont,
    mono: &'static MonoCellWidth,
    bounds: Option<&'static super::text_style::TextBounds>,
    text_layout: Option<&'static TextLayout>,
    hidden: Option<&'static HiddenLines>,
    target_info: Option<&'static ComputedUiRenderTargetInfo>,
}

type MeasureChanged<T> = Or<(
    Changed<InstancedText<T>>,
    Changed<bevy::text::LineHeight>,
    Changed<TextFont>,
    Changed<MonoCellWidth>,
    Changed<super::text_style::TextBounds>,
    Changed<TextLayout>,
    Changed<HiddenLines>,
    Changed<ComputedUiRenderTargetInfo>,
    Added<ContentSize>,
)>;

type MeasureQuerySet<'w, 's, T> = ParamSet<
    'w,
    's,
    (
        Query<'static, 'static, MeasureRow<T>, MeasureChanged<T>>,
        Query<'static, 'static, MeasureRow<T>>,
    ),
>;

fn measure_text_buffer<T: TextContent>(
    mut queries: MeasureQuerySet<T>,
    mut removed_bounds: RemovedComponents<super::text_style::TextBounds>,
    mut removed_layout: RemovedComponents<TextLayout>,
    mut removed_hidden: RemovedComponents<HiddenLines>,
    rem_size: Option<Res<RemSize>>,
) {
    let rem = rem_size.as_deref().copied().unwrap_or_default();
    let rem_changed = rem_size.as_ref().is_some_and(|r| r.is_changed());

    let apply = |mut row: MeasureRowItem<'_, '_, T>| {
        let viewport_logical = row
            .target_info
            .map(|i| i.logical_size())
            .unwrap_or(Vec2::new(1280.0, 720.0));
        let lh =
            resolve_line_height_with(*row.line_height, row.font.font_size, viewport_logical, rem);
        let bounds = row.bounds.copied().unwrap_or_default();
        let wrap_enabled = row
            .text_layout
            .is_none_or(|tl| !matches!(tl.linebreak, bevy::text::LineBreak::NoWrap));
        let collect_cells = wrap_enabled && row.buffer.line_count() <= 8192;
        let (max_content_width, min_content_width, visible_lines, line_cells, total_cells) =
            intrinsic_widths(&**row.buffer, row.mono.px, row.hidden, collect_cells);
        row.content_size
            .set(NodeMeasure::Custom(Box::new(InstancedTextMeasure {
                intrinsic_height: lh * visible_lines as f32,
                max_content_width,
                min_content_width,
                line_height: lh,
                cell_px: row.mono.px,
                indent_px: bounds.indent_px,
                wrap_width: bounds.width,
                wrap_enabled,
                visible_lines,
                line_cells: line_cells.map(std::sync::Arc::new),
                total_cells,
            })));
    };

    if rem_changed {
        removed_bounds.clear();
        removed_layout.clear();
        removed_hidden.clear();
        for row in queries.p1().iter_mut() {
            apply(row);
        }
        return;
    }

    let mut dirty_removed: Vec<Entity> = removed_bounds
        .read()
        .chain(removed_layout.read())
        .chain(removed_hidden.read())
        .collect();
    dirty_removed.sort_unstable();
    dirty_removed.dedup();

    let mut applied = bevy::platform::collections::HashSet::<Entity>::default();
    for row in queries.p0().iter_mut() {
        applied.insert(row.entity);
        apply(row);
    }
    let mut all_q = queries.p1();
    for entity in dirty_removed {
        if applied.contains(&entity) {
            continue;
        }
        if let Ok(row) = all_q.get_mut(entity) {
            apply(row);
        }
    }
}

/// Registers the core instanced text rendering systems and `TextContentPlugin<String>`.
#[derive(Default)]
pub struct InstancedTextPlugin;

impl Plugin for InstancedTextPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<LayoutTuning>()
            .register_type::<MonoFontFaces>()
            .register_type::<MonoCellWidth>()
            .register_type::<super::overlay::RectOverlay>()
            .register_type::<super::overlay::RowVertical>()
            .register_type::<TextBounds>()
            .register_type::<TextViewBatchEntity>()
            .register_type::<TextUnderlays>()
            .register_type::<TextOverlays>()
            .register_type::<ContentMetrics>();

        if !app.is_plugin_added::<TextContentPlugin<String>>() {
            app.add_plugins(TextContentPlugin::<String>::default());
        }

        app.add_systems(
            PostUpdate,
            update_text_views
                .run_if(atlas_ready)
                .in_set(TextViewRenderSet)
                .after(LayoutProduceSet)
                .after(UiSystems::PostLayout)
                .after(UiSystems::Stack)
                .after(VisibilitySystems::VisibilityPropagate),
        );
    }
}

/// Full bundle: [`GlyphAtlasPlugin`] + [`InstancedTextRenderPlugin`]
/// + [`InstancedTextPlugin`].
pub struct InstancedTextPlugins;

impl PluginGroup for InstancedTextPlugins {
    fn build(self) -> PluginGroupBuilder {
        PluginGroupBuilder::start::<Self>()
            .add(GlyphAtlasPlugin)
            .add(InstancedTextRenderPlugin)
            .add(InstancedTextPlugin)
    }
}

/// The per-text-view columns `update_text_views` reads.
#[derive(bevy::ecs::query::QueryData)]
pub struct TextViewRow {
    entity: Entity,
    scroll: Ref<'static, ScrollPosition>,
    computed: Ref<'static, ComputedNode>,
    target_info: Option<Ref<'static, ComputedUiRenderTargetInfo>>,
    stack_index: Ref<'static, bevy::ui::ComputedStackIndex>,
    ui_transform: Ref<'static, UiGlobalTransform>,
    clip: Option<Ref<'static, CalculatedClip>>,
    target_cam: Option<Ref<'static, ComputedUiTargetCamera>>,
    font: Ref<'static, TextFont>,
    faces_cfg: Ref<'static, MonoFontFaces>,
    text_layout: Option<Ref<'static, TextLayout>>,
    layout: Ref<'static, DisplayLayout>,
    underlays: Ref<'static, TextUnderlays>,
    overlays: Ref<'static, TextOverlays>,
    batch_entity: Option<&'static TextViewBatchEntity>,
    inherited_vis: Ref<'static, InheritedVisibility>,
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct BatchCleanup<'w, 's> {
    entities: &'w bevy::ecs::entity::Entities,
    prev_batch_q: Query<'w, 's, &'static TextViewBatchEntity, Without<DisplayLayout>>,
    removed_layouts: RemovedComponents<'w, 's, DisplayLayout>,
    removed_clips: RemovedComponents<'w, 's, CalculatedClip>,
}

pub fn update_text_views(
    mut commands: Commands,
    text_views: Query<TextViewRow, With<DisplayLayout>>,
    mut cleanup: BatchCleanup,
    mut atlas: ResMut<GlyphAtlas>,
    mut text_params: BevyTextParams,
    mut last_atlas_gen: Local<u64>,
) {
    let _span = bevy::prelude::info_span!("update_text_views").entered();

    for removed in cleanup.removed_layouts.read() {
        if text_views.contains(removed) {
            continue;
        }
        if let Ok(batch_list) = cleanup.prev_batch_q.get(removed) {
            for &batch_e in &batch_list.0 {
                if let Ok(mut ec) = commands.get_entity(batch_e) {
                    ec.despawn();
                }
            }
        }
        if let Ok(mut ec) = commands.get_entity(removed) {
            ec.remove::<TextViewBatchEntity>();
        }
    }

    let atlas_invalidated =
        *last_atlas_gen != atlas.generation || text_params.rem_size.is_changed();
    *last_atlas_gen = atlas.generation;

    let mut removed_clip_entities: Vec<Entity> = cleanup.removed_clips.read().collect();
    removed_clip_entities.sort_unstable();
    removed_clip_entities.dedup();

    let mut env = text_params.as_env();

    for row in text_views.iter() {
        let clip_removed = removed_clip_entities.binary_search(&row.entity).is_ok();
        let any_changed = atlas_invalidated
            || clip_removed
            || row.batch_entity.is_none()
            || row.layout.is_changed()
            || row.underlays.is_changed()
            || row.overlays.is_changed()
            || row.ui_transform.is_changed()
            || row.inherited_vis.is_changed()
            || row.computed.is_changed()
            || row.stack_index.is_changed()
            || row.font.is_changed()
            || row.faces_cfg.is_changed()
            || row.scroll.is_changed()
            || row.clip.as_ref().is_some_and(|c| c.is_changed())
            || row.target_cam.as_ref().is_some_and(|c| c.is_changed())
            || row.text_layout.as_ref().is_some_and(|t| t.is_changed())
            || row.target_info.as_ref().is_some_and(|t| t.is_changed());

        if !any_changed {
            continue;
        }

        let tv_entity = row.entity;
        let justify = row
            .text_layout
            .as_ref()
            .map(|t| t.justify)
            .unwrap_or_default();
        let faces = super::render::FontFaces {
            regular: row.font.font.clone(),
            bold: row.faces_cfg.font_bold.clone(),
            italic: row.faces_cfg.font_italic.clone(),
            bold_italic: row.faces_cfg.font_bold_italic.clone(),
            synthesis: row.faces_cfg.font_synthesis,
        };

        let inv = row.computed.inverse_scale_factor();
        let inset = row.computed.content_inset();
        let content_start_x = inset.min_inset.x * inv;
        let content_end_inset_x = inset.max_inset.x * inv;
        let scale = 1.0 / inv;
        let size_phys = row.computed.size();
        let ui_affine: Affine2 = **row.ui_transform;
        let composed = ui_affine
            * Affine2::from_translation(-0.5 * size_phys)
            * Affine2::from_scale(Vec2::splat(scale));

        let viewport_logical = row
            .target_info
            .as_ref()
            .map(|i| i.logical_size())
            .unwrap_or_else(|| size_phys * inv);
        let font_px = font_size_px_with(row.font.font_size, viewport_logical, env.rem_size);

        let base_batch_transform = BatchTransform {
            affine: [
                composed.matrix2.x_axis.x,
                composed.matrix2.y_axis.x,
                composed.translation.x,
                composed.matrix2.x_axis.y,
                composed.matrix2.y_axis.y,
                composed.translation.y,
            ],
            clip: resolve_calculated_clip(row.clip.as_deref()),
            stack_index: row.stack_index.0,
            target_camera: row.target_cam.as_ref().and_then(|c| c.get()),
            sub_order: 0.0,
        };

        let render_output = {
            let _render_span = bevy::prelude::info_span!("render_layout").entered();
            render_layout(
                &row.layout,
                &row.underlays.0,
                &row.overlays.0,
                &row.computed,
                &mut atlas,
                &mut env,
                super::render::RenderContext {
                    content_start_x,
                    content_end_inset_x,
                    horizontal_scroll_offset: row.scroll.x,
                    font_size: font_px,
                    faces,
                    justify,
                },
            )
        };
        let batches = render_output.batches;
        let prev_batches = row.batch_entity.map(|b| b.0.as_slice()).unwrap_or(&[]);

        if batches.is_empty() {
            for &batch_e in prev_batches {
                if let Ok(mut ec) = commands.get_entity(batch_e) {
                    ec.insert((Visibility::Hidden, InheritedVisibility::HIDDEN));
                }
            }
            if row.batch_entity.is_none() {
                commands
                    .entity(tv_entity)
                    .insert(TextViewBatchEntity(Vec::new()));
            }
            continue;
        }

        const SUB_ORDER_STEP: f32 = 0.0001;
        let target_inherited = if row.inherited_vis.get() {
            InheritedVisibility::VISIBLE
        } else {
            InheritedVisibility::HIDDEN
        };

        let mut new_batch_entities = Vec::with_capacity(batches.len());
        let batch_count = batches.len();
        for (i, group) in batches.into_iter().enumerate() {
            let batch_comp = GlyphBatchComponent {
                instances: group.instances,
                atlas_texture: group.texture,
            };
            let batch_transform = BatchTransform {
                sub_order: i as f32 * SUB_ORDER_STEP,
                ..base_batch_transform
            };

            if let Some(&existing) = prev_batches
                .get(i)
                .filter(|&&e| cleanup.entities.contains(e))
            {
                commands.entity(existing).insert((
                    batch_comp,
                    batch_transform,
                    Visibility::Inherited,
                    target_inherited,
                ));
                new_batch_entities.push(existing);
            } else {
                let spawned = commands
                    .spawn((
                        batch_comp,
                        batch_transform,
                        Name::new("TextViewBatch"),
                        Visibility::Inherited,
                        target_inherited,
                        ChildOf(tv_entity),
                    ))
                    .id();
                new_batch_entities.push(spawned);
            }
        }

        for &extra_e in prev_batches.iter().skip(batch_count) {
            if let Ok(mut ec) = commands.get_entity(extra_e) {
                ec.despawn();
            }
        }

        if prev_batches != new_batch_entities.as_slice() {
            commands
                .entity(tv_entity)
                .insert(TextViewBatchEntity(new_batch_entities));
        }
    }
}

/// Convert Bevy 0.20's `CalculatedClip` into a single viewport-local AABB `Rect`
/// in physical pixels.
fn resolve_calculated_clip(clip: Option<&CalculatedClip>) -> Option<Rect> {
    let clip = clip?;
    let fully_clipped = || Rect {
        min: Vec2::ONE,
        max: Vec2::ZERO,
    };
    let rects = match clip {
        CalculatedClip::FullyClipped => return Some(fully_clipped()),
        CalculatedClip::Rects(rects) => rects,
    };
    if rects.is_empty() {
        return None;
    }

    const UNCLIPPED_BOUND: f32 = 1e15;
    let mut combined: Option<Rect> = None;
    for clip_rect in rects {
        let r = clip_rect.rect;
        if r.min.x > r.max.x || r.min.y > r.max.y {
            return Some(fully_clipped());
        }
        if clip_rect.world_to_clip_local.matrix2.determinant().abs() < 1e-6 {
            return Some(fully_clipped());
        }
        let local_to_world = clip_rect.world_to_clip_local.inverse();
        let is_axis_aligned = local_to_world.matrix2.x_axis.y.abs() < 1e-6
            && local_to_world.matrix2.y_axis.x.abs() < 1e-6;

        let world_rect = if is_axis_aligned {
            // Single-axis clipping (e.g. `Overflow::scroll_y()`) leaves the
            // unclipped axis at ±INF; handle each axis independently so
            // `0.0 * (±INF)` never produces `NaN`.
            let (min_x, max_x) = if r.min.x.is_finite() && r.max.x.is_finite() {
                let a = local_to_world.transform_point2(Vec2::new(r.min.x, 0.0)).x;
                let b = local_to_world.transform_point2(Vec2::new(r.max.x, 0.0)).x;
                (a.min(b), a.max(b))
            } else {
                (-UNCLIPPED_BOUND, UNCLIPPED_BOUND)
            };
            let (min_y, max_y) = if r.min.y.is_finite() && r.max.y.is_finite() {
                let a = local_to_world.transform_point2(Vec2::new(0.0, r.min.y)).y;
                let b = local_to_world.transform_point2(Vec2::new(0.0, r.max.y)).y;
                (a.min(b), a.max(b))
            } else {
                (-UNCLIPPED_BOUND, UNCLIPPED_BOUND)
            };
            Rect {
                min: Vec2::new(min_x, min_y),
                max: Vec2::new(max_x, max_y),
            }
        } else {
            let finite_r = Rect {
                min: Vec2::new(
                    r.min.x.clamp(-UNCLIPPED_BOUND, UNCLIPPED_BOUND),
                    r.min.y.clamp(-UNCLIPPED_BOUND, UNCLIPPED_BOUND),
                ),
                max: Vec2::new(
                    r.max.x.clamp(-UNCLIPPED_BOUND, UNCLIPPED_BOUND),
                    r.max.y.clamp(-UNCLIPPED_BOUND, UNCLIPPED_BOUND),
                ),
            };
            let corners = [
                finite_r.min,
                Vec2::new(finite_r.max.x, finite_r.min.y),
                finite_r.max,
                Vec2::new(finite_r.min.x, finite_r.max.y),
            ];
            let p0 = local_to_world.transform_point2(corners[0]);
            let mut rect = Rect::from_corners(p0, p0);
            for c in &corners[1..] {
                rect = rect.union_point(local_to_world.transform_point2(*c));
            }
            rect
        };
        combined = Some(match combined {
            Some(acc) => acc.intersect(world_rect),
            None => world_rect,
        });
    }

    let final_rect = combined?;
    if final_rect.is_empty() {
        Some(fully_clipped())
    } else {
        Some(final_rect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intrinsic_width_max_is_widest_line() {
        let buffer = String::from("short\nfourteen chars\nmid");
        let (max_w, _min_w, _, _, _) = intrinsic_widths(&buffer, 10.0, None, false);
        assert_eq!(max_w, 140.0);
    }

    #[test]
    fn intrinsic_width_min_is_longest_word() {
        let buffer = String::from("a soft wrapping budget");
        let (_max_w, min_w, _, _, _) = intrinsic_widths(&buffer, 10.0, None, false);
        assert_eq!(min_w, 80.0);
    }

    #[test]
    fn intrinsic_width_ignores_trailing_newline() {
        let buffer = String::from("abcd\n");
        let (max_w, _min_w, _, _, _) = intrinsic_widths(&buffer, 10.0, None, false);
        assert_eq!(max_w, 40.0);
    }

    #[test]
    fn resolve_calculated_clip_handles_rects_and_fully_clipped() {
        use bevy::ui::CalculatedClipRect;

        assert_eq!(resolve_calculated_clip(None), None);

        let clipped = resolve_calculated_clip(Some(&CalculatedClip::FullyClipped)).unwrap();
        assert!(clipped.is_empty());

        let translated = CalculatedClip::Rects(
            [CalculatedClipRect {
                rect: Rect::new(-10.0, -10.0, 10.0, 10.0),
                world_to_clip_local: Affine2::from_translation(Vec2::new(-50.0, -40.0)),
            }]
            .into_iter()
            .collect(),
        );
        let resolved = resolve_calculated_clip(Some(&translated)).unwrap();
        assert_eq!(resolved, Rect::new(40.0, 30.0, 60.0, 50.0));

        let disjoint = CalculatedClip::Rects(
            [
                CalculatedClipRect {
                    rect: Rect::new(0.0, 0.0, 10.0, 10.0),
                    world_to_clip_local: Affine2::IDENTITY,
                },
                CalculatedClipRect {
                    rect: Rect::new(20.0, 20.0, 30.0, 30.0),
                    world_to_clip_local: Affine2::IDENTITY,
                },
            ]
            .into_iter()
            .collect(),
        );
        let disjoint_resolved = resolve_calculated_clip(Some(&disjoint)).unwrap();
        assert!(disjoint_resolved.is_empty());

        // Single-axis scroll/clip leaves the unclipped axis at ±INFINITY; ensure no NaNs.
        let scroll_y = CalculatedClip::Rects(
            [CalculatedClipRect {
                rect: Rect::new(f32::NEG_INFINITY, 10.0, f32::INFINITY, 200.0),
                world_to_clip_local: Affine2::from_translation(Vec2::new(0.0, -5.0)),
            }]
            .into_iter()
            .collect(),
        );
        let scroll_y_resolved = resolve_calculated_clip(Some(&scroll_y)).unwrap();
        assert!(scroll_y_resolved.min.x.is_finite());
        assert!(scroll_y_resolved.max.x.is_finite());
        assert_eq!(scroll_y_resolved.min.y, 15.0);
        assert_eq!(scroll_y_resolved.max.y, 205.0);
    }

    #[test]
    fn instanced_text_requires_core_components_without_plugin() {
        let mut world = World::new();
        let entity = world.spawn(InstancedText::<String>::new("hello")).id();
        assert!(world.get::<Node>(entity).is_some());
        assert!(world.get::<TextFont>(entity).is_some());
        assert!(world.get::<DisplayLayout>(entity).is_some());
        assert!(world.get::<MonoCellWidth>(entity).is_some());
        assert!(world.get::<InheritedVisibility>(entity).is_some());
        // Hidden spawns stay hidden until propagated.
        let hidden = world
            .spawn((InstancedText::<String>::new("hidden"), Visibility::Hidden))
            .id();
        assert!(!world.get::<InheritedVisibility>(hidden).unwrap().get());
    }
}
