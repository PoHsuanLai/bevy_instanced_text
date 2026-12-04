//! Main-world batch synchronization: turns each text view's [`DisplayLayout`]
//! into [`GlyphBatch`] entities linked back to the view via [`BatchOf`].

use bevy::math::Affine2;
use bevy::prelude::*;
use bevy::text::{
    Strikethrough, StrikethroughColor, TextBackgroundColor, TextLayout, Underline, UnderlineColor,
};
use bevy::ui::widget::TextShadow;
use bevy::ui::{
    CalculatedClip, ComputedNode, ComputedUiRenderTargetInfo, ComputedUiTargetCamera,
    ScrollPosition, ui_transform::UiGlobalTransform,
};
use bevy_instanced_text_core::atlas::{
    AtlasGeneration, BevyTextParams, GlyphAtlas, ShapeSettings, SolidQuadTexture,
};
use bevy_instanced_text_core::view::{
    DisplayLayout, MonoFontFaces, RowRect, SelectionUnderlays, TextOverlays, TextUnderlays,
    font_size_px_with,
};

use crate::batch::{
    BatchDrawData, BatchTier, FontFaces, GlyphBatch, PreparedBatch, SelectedText, TextBatchContext,
    ViewTextStyle, build_layout_glyph_batches, build_overlay_batches,
};

/// The [`ViewTextStyle`] the text layer was last built with, so a change to or
/// removal of any of Bevy's decoration components triggers a rebuild.
#[derive(Component)]
pub(crate) struct AppliedViewTextStyle(ViewTextStyle);

/// System set for syncing text view GPU batches. Order downstream `.after(TextViewRenderSystems)`.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct TextViewRenderSystems;

/// Relationship placed on spawned batch entities pointing back to their owning text view.
#[derive(Component, Reflect)]
#[relationship(relationship_target = TextViewBatches)]
#[reflect(Component)]
pub struct BatchOf(#[entities] pub Entity);

/// Target relationship component automatically maintained on a text view entity
/// listing all active batch entities spawned for it. Despawning the text view
/// automatically despawns all linked batch entities.
#[derive(Component, Reflect)]
#[relationship_target(relationship = BatchOf, linked_spawn)]
#[reflect(Component)]
pub struct TextViewBatches(#[entities] Vec<Entity>);

impl TextViewBatches {
    /// The batch entities of the view.
    pub fn entities(&self) -> &[Entity] {
        &self.0
    }
}

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Reflect)]
#[reflect(Component, Debug, PartialEq)]
pub(crate) enum ManagedBatchLayer {
    UserUnderlay,
    LayoutText,
    UserOverlay,
}

impl ManagedBatchLayer {
    const fn base_sub_order(self) -> f32 {
        match self {
            ManagedBatchLayer::UserUnderlay => 0.000,
            ManagedBatchLayer::LayoutText => 0.010,
            ManagedBatchLayer::UserOverlay => 0.020,
        }
    }
}

#[derive(bevy::ecs::query::QueryData)]
pub(crate) struct TextViewQuery {
    entity: Entity,
    scroll: Ref<'static, ScrollPosition>,
    computed: Ref<'static, ComputedNode>,
    target_info: Option<Ref<'static, ComputedUiRenderTargetInfo>>,
    stack_index: Ref<'static, bevy::ui::ComputedStackIndex>,
    ui_transform: Ref<'static, UiGlobalTransform>,
    clip: Option<Ref<'static, CalculatedClip>>,
    target_cam: Option<Ref<'static, ComputedUiTargetCamera>>,
    font: Ref<'static, TextFont>,
    letter_spacing: Option<Ref<'static, bevy::text::LetterSpacing>>,
    hinting: Option<Ref<'static, bevy::text::FontHinting>>,
    faces_cfg: Option<Ref<'static, MonoFontFaces>>,
    text_layout: Option<Ref<'static, TextLayout>>,
    layout: Ref<'static, DisplayLayout>,
    underlays: Ref<'static, TextUnderlays>,
    selection_underlays: Option<Ref<'static, SelectionUnderlays>>,
    overlays: Ref<'static, TextOverlays>,
    background: Option<&'static TextBackgroundColor>,
    underline: Has<Underline>,
    underline_color: Option<&'static UnderlineColor>,
    strikethrough: Has<Strikethrough>,
    strikethrough_color: Option<&'static StrikethroughColor>,
    shadow: Option<&'static TextShadow>,
    applied_style: Option<&'static AppliedViewTextStyle>,
    selected: Option<Ref<'static, SelectedText>>,
    batches: Option<&'static TextViewBatches>,
    inherited_vis: Ref<'static, InheritedVisibility>,
}

#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct BatchSyncState<'w, 's> {
    prev_batches_q: Query<'w, 's, &'static TextViewBatches, Without<DisplayLayout>>,
    batch_layer_q: Query<'w, 's, (Entity, &'static ManagedBatchLayer, &'static BatchDrawData)>,
    removed_layouts: RemovedComponents<'w, 's, DisplayLayout>,
    removed_clips: RemovedComponents<'w, 's, CalculatedClip>,
    removed_faces: RemovedComponents<'w, 's, MonoFontFaces>,
}

pub(crate) fn register_types(app: &mut App) {
    app.register_type::<ManagedBatchLayer>();
}

/// Synchronize main-world batch entities for every text view with a [`DisplayLayout`].
///
/// Updates layers incrementally:
/// - Transform/clip/camera changes update [`BatchDrawData`] on existing batch entities without rebuilding vertex instances.
/// - [`TextOverlays`] / [`TextUnderlays`] changes only rebuild their respective layer.
/// - Layout/font/style changes rebuild text glyph batches (and positional overlays).
pub(crate) fn sync_text_views(
    mut commands: Commands,
    text_views: Query<TextViewQuery, With<DisplayLayout>>,
    sync_state: BatchSyncState,
    solid: Res<SolidQuadTexture>,
    mut atlas: ResMut<GlyphAtlas>,
    mut text_params: BevyTextParams,
    mut last_atlas_gen: Local<AtlasGeneration>,
) {
    let _span = bevy::prelude::info_span!("sync_text_views").entered();
    let mut sync_state = sync_state;

    for removed in sync_state.removed_layouts.read() {
        if text_views.contains(removed) {
            continue;
        }
        if let Ok(batches) = sync_state.prev_batches_q.get(removed) {
            for &batch_e in batches.entities() {
                if let Ok(mut ec) = commands.get_entity(batch_e) {
                    ec.despawn();
                }
            }
        }
    }

    let atlas_invalidated =
        *last_atlas_gen != atlas.generation() || text_params.rem_size.is_changed();
    *last_atlas_gen = atlas.generation();

    let mut removed_clip_entities: Vec<Entity> = sync_state.removed_clips.read().collect();
    removed_clip_entities.sort_unstable();
    removed_clip_entities.dedup();

    let mut removed_face_entities: Vec<Entity> = sync_state.removed_faces.read().collect();
    removed_face_entities.sort_unstable();
    removed_face_entities.dedup();

    let mut env = text_params.borrow_env();

    for row in text_views.iter() {
        let clip_removed = removed_clip_entities.binary_search(&row.entity).is_ok();
        let faces_removed = removed_face_entities.binary_search(&row.entity).is_ok();

        let view_style = ViewTextStyle {
            background: row.background.map(|c| c.0),
            underline: row.underline,
            underline_color: row.underline_color.map(|c| c.0),
            strikethrough: row.strikethrough,
            strikethrough_color: row.strikethrough_color.map(|c| c.0),
            shadow: row.shadow.copied(),
        };
        // `AppliedViewTextStyle` is inserted by the first pass over a view, so it
        // also records that the view was built once, even when that produced no batches.
        let view_style_changed = row
            .applied_style
            .is_none_or(|applied| applied.0 != view_style);
        if view_style_changed {
            commands
                .entity(row.entity)
                .insert(AppliedViewTextStyle(view_style));
        }

        let text_geometry_dirty = atlas_invalidated
            || view_style_changed
            || row.selected.as_ref().is_some_and(|s| s.is_changed())
            || faces_removed
            || row.layout.is_changed()
            || row.computed.is_changed()
            || row.font.is_changed()
            || row.letter_spacing.as_ref().is_some_and(|c| c.is_changed())
            || row.hinting.as_ref().is_some_and(|c| c.is_changed())
            || row.faces_cfg.as_ref().is_some_and(|f| f.is_changed())
            || row.scroll.is_changed()
            || row.text_layout.as_ref().is_some_and(|t| t.is_changed())
            || row.target_info.as_ref().is_some_and(|t| t.is_changed());

        let underlays_dirty = text_geometry_dirty
            || row.underlays.is_changed()
            || row
                .selection_underlays
                .as_ref()
                .is_some_and(|s| s.is_changed());
        let overlays_dirty = text_geometry_dirty || row.overlays.is_changed();
        let draw_data_dirty = clip_removed
            || row.ui_transform.is_changed()
            || row.inherited_vis.is_changed()
            || row.computed.is_changed()
            || row.stack_index.is_changed()
            || row.clip.as_ref().is_some_and(|c| c.is_changed())
            || row.target_cam.as_ref().is_some_and(|c| c.is_changed());

        if !underlays_dirty && !text_geometry_dirty && !overlays_dirty && !draw_data_dirty {
            continue;
        }

        let tv_entity = row.entity;
        let inv = row.computed.inverse_scale_factor();
        let scale = 1.0 / inv;
        let size_phys = row.computed.size();
        let ui_affine: Affine2 = **row.ui_transform;
        let composed = ui_affine
            * Affine2::from_translation(-0.5 * size_phys)
            * Affine2::from_scale(Vec2::splat(scale));

        let base_draw_data = BatchDrawData {
            affine: composed,
            clip: view_clip(row.clip.as_deref(), &row.computed, &row.ui_transform),
            stack_index: row.stack_index.0,
            target_camera: row.target_cam.as_ref().and_then(|c| c.get()),
            sub_order: 0.0,
        };
        // Batches are linked via `BatchOf`, not `ChildOf`, so Bevy's visibility
        // propagation treats them as roots. Mirror the view's resolved visibility
        // explicitly: `Visibility::Inherited` on a root would resolve to visible.
        let target_visibility = BatchVisibility::from_view(row.inherited_vis.get());

        let existing_for_layer = |target_layer: ManagedBatchLayer| -> Vec<(Entity, BatchDrawData)> {
            let Some(batches) = row.batches else {
                return Vec::new();
            };
            batches
                .entities()
                .iter()
                .filter_map(|&e| {
                    sync_state
                        .batch_layer_q
                        .get(e)
                        .ok()
                        .filter(|(_, layer, _)| **layer == target_layer)
                        .map(|(entity, _, draw_data)| (entity, *draw_data))
                })
                .collect()
        };

        if !underlays_dirty && !text_geometry_dirty && !overlays_dirty {
            // Pure transform/clip/visibility update — patch `BatchDrawData` in place.
            if let Some(batches) = row.batches {
                for &batch_e in batches.entities() {
                    if let Ok((_, _, existing_dd)) = sync_state.batch_layer_q.get(batch_e) {
                        commands.entity(batch_e).insert((
                            BatchDrawData {
                                sub_order: existing_dd.sub_order,
                                ..base_draw_data
                            },
                            target_visibility.visibility,
                            target_visibility.inherited,
                        ));
                    }
                }
            }
            continue;
        }

        let inset = row.computed.content_inset();
        let content_start_x = inset.min_inset.x * inv;
        let content_end_inset_x = inset.max_inset.x * inv;

        if underlays_dirty {
            // Host underlays first, selection highlights on top of them.
            let combined;
            let underlay_rects: &[RowRect] = match row.selection_underlays.as_deref() {
                Some(sel) if !sel.0.is_empty() => {
                    combined = [row.underlays.0.as_slice(), sel.0.as_slice()].concat();
                    &combined
                }
                _ => &row.underlays.0,
            };
            let prepared = build_overlay_batches(
                BatchTier::Below,
                underlay_rects,
                &row.layout,
                &row.computed,
                content_start_x,
                content_end_inset_x,
                row.scroll.x,
                &solid,
                env.font_atlas_set,
            );
            sync_layer_batches(
                &mut commands,
                tv_entity,
                ManagedBatchLayer::UserUnderlay,
                &existing_for_layer(ManagedBatchLayer::UserUnderlay),
                prepared,
                base_draw_data,
                target_visibility,
            );
        } else if draw_data_dirty {
            update_layer_draw_data(
                &mut commands,
                &existing_for_layer(ManagedBatchLayer::UserUnderlay),
                base_draw_data,
                target_visibility,
            );
        }

        if text_geometry_dirty {
            let justify = row
                .text_layout
                .as_ref()
                .map(|t| t.justify)
                .unwrap_or_default();
            let faces = match row.faces_cfg.as_deref() {
                Some(cfg) => FontFaces {
                    regular: row.font.font.clone(),
                    bold: cfg.bold.clone(),
                    italic: cfg.italic.clone(),
                    bold_italic: cfg.bold_italic.clone(),
                    synthesis: cfg.synthesis,
                },
                None => FontFaces::single(match &row.font.font {
                    bevy::text::FontSource::Handle(h) => Some(h.clone()),
                    _ => None,
                }),
            };
            let faces = if matches!(row.font.font, bevy::text::FontSource::Handle(_)) {
                faces
            } else {
                FontFaces {
                    regular: row.font.font.clone(),
                    ..faces
                }
            };
            let viewport_logical = row
                .target_info
                .as_ref()
                .map(|i| i.logical_size())
                .unwrap_or_else(|| size_phys * inv);
            let font_px = font_size_px_with(row.font.font_size, viewport_logical, env.rem_size);
            let shape = ShapeSettings::from_view(
                &row.font,
                row.letter_spacing.as_deref(),
                row.hinting.as_deref(),
                env.rem_size,
            );
            let prepared = {
                let _render_span =
                    bevy::prelude::info_span!("build_layout_glyph_batches").entered();
                build_layout_glyph_batches(
                    &row.layout,
                    &row.computed,
                    &solid,
                    &mut atlas,
                    &mut env,
                    &TextBatchContext {
                        view_style,
                        selected: row.selected.as_deref().cloned(),
                        content_start_x,
                        content_end_inset_x,
                        horizontal_scroll_offset: row.scroll.x,
                        font_size: font_px,
                        faces,
                        shape,
                        justify,
                    },
                )
            };
            sync_layer_batches(
                &mut commands,
                tv_entity,
                ManagedBatchLayer::LayoutText,
                &existing_for_layer(ManagedBatchLayer::LayoutText),
                prepared,
                base_draw_data,
                target_visibility,
            );
        } else if draw_data_dirty {
            update_layer_draw_data(
                &mut commands,
                &existing_for_layer(ManagedBatchLayer::LayoutText),
                base_draw_data,
                target_visibility,
            );
        }

        if overlays_dirty {
            let prepared = build_overlay_batches(
                BatchTier::Above,
                &row.overlays.0,
                &row.layout,
                &row.computed,
                content_start_x,
                content_end_inset_x,
                row.scroll.x,
                &solid,
                env.font_atlas_set,
            );
            sync_layer_batches(
                &mut commands,
                tv_entity,
                ManagedBatchLayer::UserOverlay,
                &existing_for_layer(ManagedBatchLayer::UserOverlay),
                prepared,
                base_draw_data,
                target_visibility,
            );
        } else if draw_data_dirty {
            update_layer_draw_data(
                &mut commands,
                &existing_for_layer(ManagedBatchLayer::UserOverlay),
                base_draw_data,
                target_visibility,
            );
        }
    }
}

/// Visibility components written onto every managed batch of a text view.
#[derive(Clone, Copy)]
struct BatchVisibility {
    visibility: Visibility,
    inherited: InheritedVisibility,
}

impl BatchVisibility {
    fn from_view(visible: bool) -> Self {
        if visible {
            Self {
                visibility: Visibility::Visible,
                inherited: InheritedVisibility::VISIBLE,
            }
        } else {
            Self {
                visibility: Visibility::Hidden,
                inherited: InheritedVisibility::HIDDEN,
            }
        }
    }
}

fn update_layer_draw_data(
    commands: &mut Commands,
    existing: &[(Entity, BatchDrawData)],
    base_draw_data: BatchDrawData,
    target_visibility: BatchVisibility,
) {
    for &(entity, existing_dd) in existing {
        commands.entity(entity).insert((
            BatchDrawData {
                sub_order: existing_dd.sub_order,
                ..base_draw_data
            },
            target_visibility.visibility,
            target_visibility.inherited,
        ));
    }
}

fn sync_layer_batches(
    commands: &mut Commands,
    tv_entity: Entity,
    layer: ManagedBatchLayer,
    existing: &[(Entity, BatchDrawData)],
    prepared: Vec<PreparedBatch>,
    base_draw_data: BatchDrawData,
    target_visibility: BatchVisibility,
) {
    const SUB_ORDER_STEP: f32 = 0.0001;
    let base_sub = layer.base_sub_order();
    let count = prepared.len();

    for (i, batch) in prepared.into_iter().enumerate() {
        let batch_comp = GlyphBatch {
            instances: batch.instances,
            atlas_texture: batch.texture,
        };
        let draw_data = BatchDrawData {
            sub_order: base_sub + i as f32 * SUB_ORDER_STEP,
            ..base_draw_data
        };

        if let Some(&(existing_e, _)) = existing.get(i) {
            commands.entity(existing_e).insert((
                batch_comp,
                draw_data,
                target_visibility.visibility,
                target_visibility.inherited,
            ));
        } else {
            commands.spawn((
                batch_comp,
                draw_data,
                layer,
                Name::new("TextViewBatch"),
                target_visibility.visibility,
                target_visibility.inherited,
                BatchOf(tv_entity),
            ));
        }
    }

    for &(extra_e, _) in existing.iter().skip(count) {
        if let Ok(mut ec) = commands.get_entity(extra_e) {
            ec.despawn();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ClipResult {
    Unclipped,
    Rect(Rect),
    FullyClipped,
}

impl ClipResult {
    fn into_clip_rect(self) -> Option<Rect> {
        match self {
            ClipResult::Unclipped => None,
            ClipResult::Rect(r) => Some(r),
            // Empty marker rect (`min > max`) discarded in `fragment`.
            ClipResult::FullyClipped => Some(Rect {
                min: Vec2::ONE,
                max: Vec2::ZERO,
            }),
        }
    }
}

/// The clip for a view's batches: its ancestors' clip narrowed to the view's
/// own content box, as Bevy clips an `EditableText`. Layout shapes a few rows
/// past each edge of the viewport, and those must not draw outside the node.
fn view_clip(
    clip: Option<&CalculatedClip>,
    computed: &ComputedNode,
    transform: &UiGlobalTransform,
) -> Option<Rect> {
    let clip = clip
        .cloned()
        .unwrap_or_default()
        .with_rect(computed.content_box(), transform);
    resolve_calculated_clip(Some(&clip))
}

/// Convert Bevy 0.20's `CalculatedClip` into a viewport-local AABB `Rect` in
/// physical pixels.
fn resolve_calculated_clip(clip: Option<&CalculatedClip>) -> Option<Rect> {
    let Some(clip) = clip else {
        return ClipResult::Unclipped.into_clip_rect();
    };
    let rects = match clip {
        CalculatedClip::FullyClipped => return ClipResult::FullyClipped.into_clip_rect(),
        CalculatedClip::Rects(rects) => rects,
    };
    if rects.is_empty() {
        return ClipResult::Unclipped.into_clip_rect();
    }

    const UNCLIPPED_BOUND: f32 = 1e15;
    let mut combined: Option<Rect> = None;
    for clip_rect in rects {
        let r = clip_rect.rect;
        if r.min.x > r.max.x || r.min.y > r.max.y {
            return ClipResult::FullyClipped.into_clip_rect();
        }
        if clip_rect.world_to_clip_local.matrix2.determinant().abs() < 1e-6 {
            return ClipResult::FullyClipped.into_clip_rect();
        }
        let local_to_world = clip_rect.world_to_clip_local.inverse();
        let is_axis_aligned = local_to_world.matrix2.x_axis.y.abs() < 1e-6
            && local_to_world.matrix2.y_axis.x.abs() < 1e-6;

        let world_rect = if is_axis_aligned {
            // Single-axis clipping leaves the unclipped axis at ±INF; handle each axis
            // independently so `0.0 * (±INF)` never yields `NaN`.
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

    match combined {
        Some(rect) if rect.is_empty() => ClipResult::FullyClipped.into_clip_rect(),
        Some(rect) => ClipResult::Rect(rect).into_clip_rect(),
        None => ClipResult::Unclipped.into_clip_rect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Batches are `BatchOf` roots, so Bevy's visibility propagation recomputes
    /// their `InheritedVisibility` from `Visibility` alone. A hidden view must
    /// therefore write an explicit `Visibility::Hidden`, never `Inherited`.
    #[test]
    fn batch_visibility_is_explicit_for_parentless_batches() {
        let hidden = BatchVisibility::from_view(false);
        assert_eq!(hidden.visibility, Visibility::Hidden);
        assert_eq!(hidden.inherited, InheritedVisibility::HIDDEN);

        let shown = BatchVisibility::from_view(true);
        assert_eq!(shown.visibility, Visibility::Visible);
        assert_eq!(shown.inherited, InheritedVisibility::VISIBLE);
    }

    #[test]
    fn views_clip_to_their_own_content_box() {
        use bevy::ui::CalculatedClipRect;

        // 100x50 node with 10 px padding, centred at (200, 100).
        let mut computed = ComputedNode {
            size: Vec2::new(100.0, 50.0),
            ..default()
        };
        computed.padding.min_inset = Vec2::splat(10.0);
        computed.padding.max_inset = Vec2::splat(10.0);
        let transform = UiGlobalTransform::from_xy(200.0, 100.0);

        // Even without a clipping ancestor, rows past the edges are cut off.
        assert_eq!(
            view_clip(None, &computed, &transform),
            Some(Rect::new(160.0, 85.0, 240.0, 115.0))
        );

        // An ancestor's clip still narrows it.
        let ancestor = CalculatedClip::Rects(
            [CalculatedClipRect {
                rect: Rect::new(0.0, 0.0, 200.0, 1000.0),
                world_to_clip_local: Affine2::IDENTITY,
            }]
            .into_iter()
            .collect(),
        );
        assert_eq!(
            view_clip(Some(&ancestor), &computed, &transform),
            Some(Rect::new(160.0, 85.0, 200.0, 115.0))
        );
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
    fn view_without_glyphs_is_not_rebuilt_on_idle_frames() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::image::ImagePlugin::default(),
            bevy::text::TextPlugin,
            bevy_instanced_text_core::GlyphAtlasPlugin,
            bevy_instanced_text_core::InstancedTextPlugin,
            crate::InstancedTextRenderPlugin,
        ));
        let view = app
            .world_mut()
            .spawn((
                bevy_instanced_text_core::InstancedText::<String>::new(""),
                ComputedNode {
                    size: Vec2::new(200.0, 100.0),
                    inverse_scale_factor: 1.0,
                    ..default()
                },
            ))
            .id();
        for _ in 0..4 {
            app.update();
        }
        assert!(app.world().get::<DisplayLayout>(view).is_some());
        assert!(app.world().get::<TextViewBatches>(view).is_none());

        let built_at = app.world().resource_ref::<GlyphAtlas>().last_changed();
        for _ in 0..3 {
            app.update();
        }
        assert_eq!(
            app.world().resource_ref::<GlyphAtlas>().last_changed(),
            built_at,
            "an idle view that produced no batches must not rebuild its glyph batches"
        );
    }

    /// A host-drawn caret lives in `TextOverlays`: blinking or moving it must
    /// rebuild only the overlay layer, never the glyph batches.
    #[test]
    fn overlay_changes_do_not_rebuild_glyph_batches() {
        use bevy_instanced_text_core::{CornerRadii, DisplayRow, RowSpanX, RowVertical};

        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::image::ImagePlugin::default(),
            bevy::text::TextPlugin,
            bevy_instanced_text_core::GlyphAtlasPlugin,
            bevy_instanced_text_core::InstancedTextPlugin,
            crate::InstancedTextRenderPlugin,
        ));
        let view = app
            .world_mut()
            .spawn((
                bevy_instanced_text_core::InstancedText::<String>::new("hello\nworld"),
                ComputedNode {
                    size: Vec2::new(200.0, 100.0),
                    inverse_scale_factor: 1.0,
                    ..default()
                },
            ))
            .id();
        for _ in 0..4 {
            app.update();
        }
        let caret = |width: f32| {
            vec![RowRect {
                display_row: DisplayRow(0),
                horizontal: RowSpanX::new(0.0, width),
                vertical: RowVertical::FullRow,
                color: Color::WHITE,
                corners: CornerRadii::ZERO,
            }]
        };
        app.world_mut().get_mut::<TextOverlays>(view).unwrap().0 = caret(2.0);
        app.update();
        app.update();
        let overlay_batches = |app: &App| {
            let world = app.world();
            let batches = world.get::<TextViewBatches>(view).expect("caret batch");
            batches
                .entities()
                .iter()
                .filter(|&&e| {
                    world.get::<ManagedBatchLayer>(e) == Some(&ManagedBatchLayer::UserOverlay)
                })
                .map(|&e| {
                    world
                        .entity(e)
                        .get_ref::<GlyphBatch>()
                        .unwrap()
                        .last_changed()
                })
                .collect::<Vec<_>>()
        };
        let overlay_before = overlay_batches(&app);
        assert_eq!(overlay_before.len(), 1);
        let atlas_before = app.world().resource_ref::<GlyphAtlas>().last_changed();

        app.world_mut().get_mut::<TextOverlays>(view).unwrap().0 = caret(3.0);
        app.update();

        assert_ne!(
            overlay_batches(&app),
            overlay_before,
            "the caret layer is rebuilt"
        );
        assert_eq!(
            app.world().resource_ref::<GlyphAtlas>().last_changed(),
            atlas_before,
            "glyph batches are not rebuilt"
        );
    }
}
