//! GPU instanced text rendering through Bevy's UI camera.
//!
//! Bind groups: 0 = Bevy UI view (`SetUiViewBindGroup`), 1 = atlas (cached per
//! `AssetId<Image>`), 2 = single shared `BatchUniforms` dynamic uniform buffer
//! bound with per-batch dynamic offsets.

use bevy::{
    asset::{AssetEvent, AssetId},
    camera::visibility::InheritedVisibility,
    ecs::system::{SystemParamItem, lifetimeless::*},
    math::FloatOrd,
    mesh::VertexBufferLayout,
    platform::collections::HashMap,
    prelude::*,
    render::{
        Extract, GpuResourceAppExt, Render, RenderApp, RenderStartup, RenderSystems,
        render_asset::RenderAssets,
        render_phase::{
            AddRenderCommand, DrawFunctions, PhaseItem, PhaseItemExtraIndex, RenderCommand,
            RenderCommandResult, SetItemPipeline, TrackedRenderPass, ViewSortedRenderPhases,
        },
        render_resource::{
            BindGroup, BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries,
            BlendState, Buffer, BufferDescriptor, BufferId, BufferUsages, ColorTargetState,
            ColorWrites, DynamicUniformBuffer, FragmentState, MultisampleState, PipelineCache,
            PrimitiveState, PrimitiveTopology, RenderPipelineDescriptor, SamplerBindingType,
            ShaderStages, ShaderType, SpecializedRenderPipeline, SpecializedRenderPipelines,
            TextureFormat, TextureSampleType, VertexAttribute, VertexFormat, VertexState,
            VertexStepMode,
            binding_types::{sampler, texture_2d, uniform_buffer},
        },
        renderer::{RenderDevice, RenderQueue},
        sync_component::{SyncComponent, SyncComponentPlugin},
        sync_world::{MainEntity, RenderEntity},
        texture::GpuImage,
        view::{ExtractedView, ViewUniform},
    },
    ui_render::{SetUiViewBindGroup, TransparentUi, UiCameraView, stack_z_offsets},
};
use core::mem::offset_of;

use crate::batch::{BatchDrawData, GlyphBatch, TextQuadInstance};

/// Registers the render-world half: the pipeline, extraction and draw commands.
pub(crate) struct InstancedTextPipelinePlugin;

impl Plugin for InstancedTextPipelinePlugin {
    fn build(&self, app: &mut App) {
        bevy::asset::embedded_asset!(app, "text.wesl");

        app.add_plugins((
            SyncComponentPlugin::<GlyphBatch>::default(),
            SyncComponentPlugin::<BatchDrawData>::default(),
        ));

        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };

        render_app
            .add_render_command::<TransparentUi, DrawInstancedText>()
            .init_gpu_resource::<SpecializedRenderPipelines<InstancedTextPipeline>>()
            .init_gpu_resource::<BatchUniformBuffers>()
            .init_gpu_resource::<AtlasTextureBindGroups>()
            .add_systems(RenderStartup, init_instanced_text_pipeline)
            .add_systems(
                bevy::render::ExtractSchedule,
                (
                    extract_glyph_batches,
                    extract_batch_draw_data,
                    invalidate_atlas_bind_groups,
                ),
            )
            .add_systems(
                Render,
                (
                    queue_instanced_text.in_set(RenderSystems::Queue),
                    prepare_batch_uniforms.in_set(RenderSystems::PrepareResources),
                    prepare_instance_buffers.in_set(RenderSystems::PrepareResources),
                ),
            );
    }
}

impl SyncComponent<RenderApp> for GlyphBatch {
    type Target = (Self, InstanceBuffer, TextureBindGroup);
}

impl SyncComponent<RenderApp> for BatchDrawData {
    type Target = (Self, DynamicUniformByteOffset, ResolvedTargetCamera);
}

type ExtractGlyphBatchQuery = (
    &'static RenderEntity,
    &'static GlyphBatch,
    &'static InheritedVisibility,
);

type ExtractGlyphBatchFilter = Or<(
    Added<RenderEntity>,
    Changed<GlyphBatch>,
    Changed<InheritedVisibility>,
)>;

/// Extract changed [`GlyphBatch`] payloads without cloning instance buffers on
/// pure transform, scroll, or clip updates (and uses O(1) `Arc` clone when dirty).
fn extract_glyph_batches(
    mut commands: Commands,
    batches: Extract<Query<ExtractGlyphBatchQuery, ExtractGlyphBatchFilter>>,
) {
    for (render_entity, batch, vis) in batches.iter() {
        let entity = render_entity.id();
        if !vis.get() || batch.instances.is_empty() {
            commands
                .entity(entity)
                .remove::<(GlyphBatch, InstanceBuffer, TextureBindGroup)>();
            continue;
        }
        commands.entity(entity).insert(batch.clone());
    }
}

type ExtractDrawDataQuery = (
    &'static RenderEntity,
    &'static BatchDrawData,
    &'static InheritedVisibility,
);

type ExtractDrawDataFilter = Or<(
    Added<RenderEntity>,
    Changed<BatchDrawData>,
    Changed<InheritedVisibility>,
)>;

/// Extract transform, clip, and camera routing changes independently of vertex payloads.
fn extract_batch_draw_data(
    mut commands: Commands,
    batches: Extract<Query<ExtractDrawDataQuery, ExtractDrawDataFilter>>,
    cam_render_entities: Extract<Query<&RenderEntity>>,
) {
    for (render_entity, draw_data, vis) in batches.iter() {
        let entity = render_entity.id();
        if !vis.get() {
            commands.entity(entity).remove::<(
                BatchDrawData,
                ResolvedTargetCamera,
                DynamicUniformByteOffset,
            )>();
            continue;
        }

        let resolved_cam = draw_data
            .target_camera
            .and_then(|cam| cam_render_entities.get(cam).ok().map(|r| r.id()));

        let mut ec = commands.entity(entity);
        ec.insert(*draw_data);
        if let Some(target) = resolved_cam {
            ec.insert(ResolvedTargetCamera(target));
        } else {
            ec.remove::<ResolvedTargetCamera>();
        }
    }
}

/// Evict cached atlas bind groups when underlying `Image` assets are created,
/// modified (e.g. `FontAtlas` growth), removed, or dropped.
fn invalidate_atlas_bind_groups(
    mut events: Extract<MessageReader<AssetEvent<Image>>>,
    mut bind_groups: ResMut<AtlasTextureBindGroups>,
) {
    for event in events.read() {
        match event {
            AssetEvent::Added { id }
            | AssetEvent::Modified { id }
            | AssetEvent::Removed { id }
            | AssetEvent::Unused { id } => {
                bind_groups.groups.remove(id);
            }
            _ => {}
        }
    }
}

/// Render-world resolution of `BatchDrawData::target_camera`.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedTargetCamera(pub Entity);

/// Per-batch dynamic byte offset into [`BatchUniformBuffers::buffer`].
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct DynamicUniformByteOffset(pub u32);

#[derive(Component)]
pub struct InstanceBuffer {
    pub buffer: Buffer,
    pub instance_count: u32,
    pub byte_capacity: u64,
}

#[derive(Component)]
pub struct TextureBindGroup {
    pub texture_id: AssetId<Image>,
    pub bind_group: BindGroup,
}

#[derive(Resource, Default)]
pub struct AtlasTextureBindGroups {
    pub groups: HashMap<AssetId<Image>, BindGroup>,
}

/// GPU layout of [`BatchDrawData`]. Matches `struct BatchUniforms` in `text.wesl`.
#[derive(Clone, Copy, ShaderType)]
pub struct BatchUniforms {
    pub affine_row0: Vec3,
    pub affine_row1: Vec3,
    pub clip_min: Vec2,
    pub clip_max: Vec2,
    pub clip_enabled: u32,
}

#[derive(Resource, Default)]
pub struct BatchUniformBuffers {
    pub buffer: DynamicUniformBuffer<BatchUniforms>,
    pub bind_group: Option<(BufferId, BindGroup)>,
}

fn prepare_batch_uniforms(
    mut commands: Commands,
    mut query: Query<(
        Entity,
        &BatchDrawData,
        Option<&mut DynamicUniformByteOffset>,
    )>,
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    pipeline: Res<InstancedTextPipeline>,
    pipeline_cache: Res<PipelineCache>,
    mut uniforms: ResMut<BatchUniformBuffers>,
) {
    uniforms.buffer.clear();

    let mut pending_inserts = Vec::new();
    for (entity, draw_data, existing_offset) in &mut query {
        let (clip_min, clip_max, clip_enabled) = match draw_data.clip {
            Some(rect) => (rect.min, rect.max, 1u32),
            None => (Vec2::ZERO, Vec2::ZERO, 0u32),
        };
        let x_axis = draw_data.affine.matrix2.x_axis;
        let y_axis = draw_data.affine.matrix2.y_axis;
        let t = draw_data.affine.translation;
        let uniform = BatchUniforms {
            affine_row0: Vec3::new(x_axis.x, y_axis.x, t.x),
            affine_row1: Vec3::new(x_axis.y, y_axis.y, t.y),
            clip_min,
            clip_max,
            clip_enabled,
        };
        let offset = uniforms.buffer.push(&uniform);
        if let Some(mut existing) = existing_offset {
            if existing.0 != offset {
                existing.0 = offset;
            }
        } else {
            pending_inserts.push((entity, offset));
        }
    }
    uniforms.buffer.write_buffer(&render_device, &render_queue);

    if let (Some(buffer_id), Some(binding)) = (
        uniforms.buffer.buffer().map(|b| b.id()),
        uniforms.buffer.binding(),
    ) {
        let needs_rebuild = uniforms
            .bind_group
            .as_ref()
            .is_none_or(|(cached_id, _)| *cached_id != buffer_id);
        if needs_rebuild {
            let layout = pipeline_cache.get_bind_group_layout(&pipeline.batch_bind_group_layout);
            let bg = render_device.create_bind_group(
                "batch_uniform_bind_group",
                &layout,
                &BindGroupEntries::single(binding),
            );
            uniforms.bind_group = Some((buffer_id, bg));
        }
        for (entity, offset) in pending_inserts {
            commands
                .entity(entity)
                .insert(DynamicUniformByteOffset(offset));
        }
    }
}

/// Smallest instance buffer allocated, in bytes.
const MIN_INSTANCE_BUFFER_BYTES: u64 = 4096;

type PrepareInstanceQuery = (
    Entity,
    Ref<'static, GlyphBatch>,
    Option<&'static mut InstanceBuffer>,
    Option<&'static TextureBindGroup>,
);

#[expect(
    clippy::too_many_arguments,
    reason = "Prepare system accesses render device/queue, pipeline cache, and GPU asset stores"
)]
fn prepare_instance_buffers(
    mut commands: Commands,
    mut query: Query<PrepareInstanceQuery>,
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    pipeline: Res<InstancedTextPipeline>,
    pipeline_cache: Res<PipelineCache>,
    gpu_images: Res<RenderAssets<GpuImage>>,
    mut cached_atlas_groups: ResMut<AtlasTextureBindGroups>,
) {
    let atlas_layout = pipeline_cache.get_bind_group_layout(&pipeline.atlas_bind_group_layout);

    for (entity, batch, instance_buf_opt, tex_bg_opt) in &mut query {
        if batch.instances.is_empty() {
            commands
                .entity(entity)
                .remove::<(InstanceBuffer, TextureBindGroup)>();
            continue;
        }

        if batch.is_changed() || instance_buf_opt.is_none() {
            let contents: &[u8] = bytemuck::cast_slice(&batch.instances);
            let byte_len = contents.len() as u64;
            let instance_count = batch.instances.len() as u32;
            match instance_buf_opt {
                Some(mut existing)
                    if byte_len <= existing.byte_capacity
                        && byte_len * 4 >= existing.byte_capacity =>
                {
                    render_queue.write_buffer(&existing.buffer, 0, contents);
                    existing.instance_count = instance_count;
                }
                _ => {
                    // Leave headroom so a growing view reuses the buffer; only the used bytes
                    // are ever written or drawn.
                    let byte_capacity = byte_len.saturating_mul(2).max(MIN_INSTANCE_BUFFER_BYTES);
                    let buffer = render_device.create_buffer(&BufferDescriptor {
                        label: Some("glyph_instance_buffer"),
                        size: byte_capacity,
                        usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });
                    render_queue.write_buffer(&buffer, 0, contents);
                    commands.entity(entity).insert(InstanceBuffer {
                        buffer,
                        instance_count,
                        byte_capacity,
                    });
                }
            }
        }

        let texture_id = batch.atlas_texture.id();
        let cache_has_id = cached_atlas_groups.groups.contains_key(&texture_id);
        let entity_matches =
            tex_bg_opt.is_some_and(|tb| tb.texture_id == texture_id) && cache_has_id;

        if !entity_matches
            && let Some(bind_group) = cached_atlas_groups
                .groups
                .get(&texture_id)
                .cloned()
                .or_else(|| {
                    let gpu_image = gpu_images.get(&batch.atlas_texture)?;
                    let bg = render_device.create_bind_group(
                        "text_atlas_bind_group",
                        &atlas_layout,
                        &BindGroupEntries::sequential((
                            &gpu_image.texture_view,
                            &gpu_image.sampler,
                        )),
                    );
                    cached_atlas_groups.groups.insert(texture_id, bg.clone());
                    Some(bg)
                })
        {
            commands.entity(entity).insert(TextureBindGroup {
                texture_id,
                bind_group,
            });
        }
    }
}

#[derive(Resource, Clone)]
pub struct InstancedTextPipeline {
    pub view_bind_group_layout: BindGroupLayoutDescriptor,
    pub atlas_bind_group_layout: BindGroupLayoutDescriptor,
    pub batch_bind_group_layout: BindGroupLayoutDescriptor,
    pub shader: Handle<Shader>,
}

fn init_instanced_text_pipeline(mut commands: Commands, asset_server: Res<AssetServer>) {
    let view_bind_group_layout = BindGroupLayoutDescriptor::new(
        "instanced_text_view_layout",
        &BindGroupLayoutEntries::single(
            ShaderStages::VERTEX_FRAGMENT,
            uniform_buffer::<ViewUniform>(true),
        ),
    );

    let atlas_bind_group_layout = BindGroupLayoutDescriptor::new(
        "instanced_text_atlas_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_2d(TextureSampleType::Float { filterable: true }),
                sampler(SamplerBindingType::Filtering),
            ),
        ),
    );

    let batch_bind_group_layout = BindGroupLayoutDescriptor::new(
        "instanced_text_batch_layout",
        &BindGroupLayoutEntries::single(
            ShaderStages::VERTEX_FRAGMENT,
            uniform_buffer::<BatchUniforms>(true),
        ),
    );

    let shader = bevy::asset::load_embedded_asset!(asset_server.as_ref(), "text.wesl");

    commands.insert_resource(InstancedTextPipeline {
        view_bind_group_layout,
        atlas_bind_group_layout,
        batch_bind_group_layout,
        shader,
    });
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub struct InstancedTextPipelineKey {
    pub target_format: TextureFormat,
    pub msaa_samples: u32,
}

impl SpecializedRenderPipeline for InstancedTextPipeline {
    type Key = InstancedTextPipelineKey;

    fn specialize(&self, key: Self::Key) -> RenderPipelineDescriptor {
        let instance_layout = VertexBufferLayout {
            array_stride: size_of::<TextQuadInstance>() as u64,
            step_mode: VertexStepMode::Instance,
            attributes: vec![
                VertexAttribute {
                    format: VertexFormat::Float32x2,
                    offset: offset_of!(TextQuadInstance, position) as u64,
                    shader_location: 0,
                },
                VertexAttribute {
                    format: VertexFormat::Float32x2,
                    offset: offset_of!(TextQuadInstance, uv_min) as u64,
                    shader_location: 1,
                },
                VertexAttribute {
                    format: VertexFormat::Float32x2,
                    offset: offset_of!(TextQuadInstance, uv_max) as u64,
                    shader_location: 2,
                },
                VertexAttribute {
                    format: VertexFormat::Float32x2,
                    offset: offset_of!(TextQuadInstance, size) as u64,
                    shader_location: 3,
                },
                VertexAttribute {
                    format: VertexFormat::Float32x4,
                    offset: offset_of!(TextQuadInstance, color) as u64,
                    shader_location: 4,
                },
                VertexAttribute {
                    format: VertexFormat::Float32x4,
                    offset: offset_of!(TextQuadInstance, corner_radii) as u64,
                    shader_location: 5,
                },
                VertexAttribute {
                    format: VertexFormat::Float32,
                    offset: offset_of!(TextQuadInstance, z_index) as u64,
                    shader_location: 6,
                },
                VertexAttribute {
                    format: VertexFormat::Float32,
                    offset: offset_of!(TextQuadInstance, skew) as u64,
                    shader_location: 7,
                },
            ],
        };

        let format = key.target_format;

        RenderPipelineDescriptor {
            vertex: VertexState {
                shader: self.shader.clone(),
                shader_defs: vec![],
                entry_point: Some("vertex".into()),
                buffers: vec![instance_layout],
                ..default()
            },
            fragment: Some(FragmentState {
                shader: self.shader.clone(),
                shader_defs: vec![],
                entry_point: Some("fragment".into()),
                targets: vec![Some(ColorTargetState {
                    format,
                    blend: Some(BlendState::ALPHA_BLENDING),
                    write_mask: ColorWrites::ALL,
                })],
                ..default()
            }),
            layout: vec![
                self.view_bind_group_layout.clone(),
                self.atlas_bind_group_layout.clone(),
                self.batch_bind_group_layout.clone(),
            ],
            primitive: PrimitiveState {
                topology: PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..default()
            },
            depth_stencil: None,
            multisample: MultisampleState {
                count: key.msaa_samples,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            immediate_size: 0,
            zero_initialize_workgroup_memory: true,
            label: Some("instanced_text_pipeline".into()),
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Bevy render queue systems bind several distinct ECS resources"
)]
fn queue_instanced_text(
    transparent_ui_draw_functions: Res<DrawFunctions<TransparentUi>>,
    instanced_text_pipeline: Res<InstancedTextPipeline>,
    mut pipelines: ResMut<SpecializedRenderPipelines<InstancedTextPipeline>>,
    pipeline_cache: Res<PipelineCache>,
    batches: Query<(
        Entity,
        &MainEntity,
        &GlyphBatch,
        &BatchDrawData,
        Option<&ResolvedTargetCamera>,
    )>,
    mut transparent_render_phases: ResMut<ViewSortedRenderPhases<TransparentUi>>,
    main_views: Query<(Entity, &UiCameraView)>,
    ui_views: Query<&ExtractedView>,
) {
    let draw_function = transparent_ui_draw_functions
        .read()
        .id::<DrawInstancedText>();

    let mut by_main_camera: HashMap<
        Entity,
        (bevy::render::view::RetainedViewEntity, TextureFormat),
    > = HashMap::default();
    for (main_render_entity, ui_camera_view) in &main_views {
        if let Ok(view) = ui_views.get(ui_camera_view.0) {
            by_main_camera.insert(
                main_render_entity,
                (view.retained_view_entity, view.target_format),
            );
        }
    }

    let fallback_views: Vec<(bevy::render::view::RetainedViewEntity, TextureFormat)> =
        if by_main_camera.is_empty() {
            ui_views
                .iter()
                .map(|view| (view.retained_view_entity, view.target_format))
                .filter(|(rve, _)| transparent_render_phases.contains_key(rve))
                .collect()
        } else {
            Vec::new()
        };

    for (entity, main_entity, batch, draw_data, resolved_cam) in &batches {
        if batch.instances.is_empty() {
            continue;
        }

        let single_route = resolved_cam.and_then(|c| by_main_camera.get(&c.0).copied());
        let routes: &[(bevy::render::view::RetainedViewEntity, TextureFormat)] = match &single_route
        {
            Some(route) => core::slice::from_ref(route),
            None => &fallback_views,
        };

        for &(retained_view, target_format) in routes {
            let Some(transparent_phase) = transparent_render_phases.get_mut(&retained_view) else {
                continue;
            };

            let pipeline_id = pipelines.specialize(
                &pipeline_cache,
                &instanced_text_pipeline,
                InstancedTextPipelineKey {
                    target_format,
                    msaa_samples: 1,
                },
            );

            let sort = draw_data.stack_index as f32 + stack_z_offsets::TEXT + draw_data.sub_order;

            transparent_phase.add_transient(TransparentUi {
                entity: (entity, *main_entity),
                pipeline: pipeline_id,
                draw_function,
                sort_key: FloatOrd(sort),
                batch_range: 0..1,
                extra_index: PhaseItemExtraIndex::None,
                indexed: false,
            });
        }
    }
}

type DrawInstancedText = (
    SetItemPipeline,
    SetUiViewBindGroup<0>,
    SetAtlasBindGroup<1>,
    SetBatchUniformBindGroup<2>,
    DrawGlyphInstances,
);

struct SetAtlasBindGroup<const I: usize>;

impl<P: PhaseItem, const I: usize> RenderCommand<P> for SetAtlasBindGroup<I> {
    type Param = ();
    type ViewQuery = ();
    type ItemQuery = Read<TextureBindGroup>;

    fn render<'w>(
        _item: &P,
        _view: (),
        atlas_bind_group: Option<&'w TextureBindGroup>,
        _param: SystemParamItem<'w, '_, Self::Param>,
        pass: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        let Some(bg) = atlas_bind_group else {
            return RenderCommandResult::Skip;
        };
        pass.set_bind_group(I, &bg.bind_group, &[]);
        RenderCommandResult::Success
    }
}

struct SetBatchUniformBindGroup<const I: usize>;

impl<P: PhaseItem, const I: usize> RenderCommand<P> for SetBatchUniformBindGroup<I> {
    type Param = SRes<BatchUniformBuffers>;
    type ViewQuery = ();
    type ItemQuery = Read<DynamicUniformByteOffset>;

    fn render<'w>(
        _item: &P,
        _view: (),
        batch_offset: Option<&'w DynamicUniformByteOffset>,
        uniforms: SystemParamItem<'w, '_, Self::Param>,
        pass: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        let (Some(offset), Some((_, bg))) = (batch_offset, &uniforms.into_inner().bind_group)
        else {
            return RenderCommandResult::Skip;
        };
        pass.set_bind_group(I, bg, &[offset.0]);
        RenderCommandResult::Success
    }
}

struct DrawGlyphInstances;

impl<P: PhaseItem> RenderCommand<P> for DrawGlyphInstances {
    type Param = ();
    type ViewQuery = ();
    type ItemQuery = Read<InstanceBuffer>;

    fn render<'w>(
        _item: &P,
        _view: (),
        instance_buffer: Option<&'w InstanceBuffer>,
        _param: SystemParamItem<'w, '_, Self::Param>,
        pass: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        let Some(instance_buffer) = instance_buffer else {
            return RenderCommandResult::Skip;
        };
        if instance_buffer.instance_count == 0 {
            return RenderCommandResult::Skip;
        }

        pass.set_vertex_buffer(
            0,
            instance_buffer.buffer.slice(
                ..u64::from(instance_buffer.instance_count) * size_of::<TextQuadInstance>() as u64,
            ),
        );
        pass.draw(0..6, 0..instance_buffer.instance_count);

        RenderCommandResult::Success
    }
}

#[cfg(test)]
mod tests {
    use super::BatchUniforms;
    use bevy::render::render_resource::ShaderType;

    #[test]
    fn batch_uniforms_matches_wgsl_stride() {
        // Two vec3<f32> (12B + 4B align padding each), two vec2<f32> (8B each),
        // u32 clip_enabled (4B), and 12B tail align padding -> 64B uniform block.
        assert_eq!(BatchUniforms::min_size().get(), 64);
    }
}
