//! GPU instanced text rendering through Bevy's UI camera.
//!
//! Bind groups: 0 = Bevy UI view (`SetUiViewBindGroup`), 1 = atlas (cached per
//! `AssetId<Image>`), 2 = single shared `BatchUniform` dynamic uniform buffer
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
            BlendState, Buffer, BufferId, BufferInitDescriptor, BufferUsages, ColorTargetState,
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

use crate::view::render::{BatchTransform, GlyphBatchComponent, GlyphInstance};

/// Registers the GPU instanced text render pipeline.
pub struct InstancedTextRenderPlugin;

impl Plugin for InstancedTextRenderPlugin {
    fn build(&self, app: &mut App) {
        bevy::asset::embedded_asset!(app, "text.wesl");

        // Sync batch entities into the render world without cloning `instances`
        // every frame via `ExtractComponent`; `extract_text_batches` gates on
        // `Added<RenderEntity>` / `Changed<...>` instead.
        app.add_plugins((
            SyncComponentPlugin::<GlyphBatchComponent>::default(),
            SyncComponentPlugin::<BatchTransform>::default(),
        ));

        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };

        render_app
            .add_render_command::<TransparentUi, DrawInstancedText>()
            .init_gpu_resource::<SpecializedRenderPipelines<InstancedTextPipeline>>()
            .init_gpu_resource::<BatchTransformUniforms>()
            .init_gpu_resource::<AtlasTextureBindGroups>()
            .add_systems(RenderStartup, init_instanced_text_pipeline)
            .add_systems(
                bevy::render::ExtractSchedule,
                (extract_text_batches, invalidate_atlas_bind_groups),
            )
            .add_systems(
                Render,
                (
                    queue_instanced_text.in_set(RenderSystems::Queue),
                    prepare_batch_transform_uniforms.in_set(RenderSystems::PrepareResources),
                    prepare_instance_buffers.in_set(RenderSystems::PrepareResources),
                ),
            );
    }
}

impl SyncComponent<RenderApp> for GlyphBatchComponent {
    type Target = (Self, InstanceBuffer, TextureBindGroup);
}

impl SyncComponent<RenderApp> for BatchTransform {
    type Target = (Self, BatchUniformOffset, ResolvedTargetCamera);
}

type ExtractBatchRow = (
    &'static RenderEntity,
    &'static GlyphBatchComponent,
    &'static BatchTransform,
    &'static InheritedVisibility,
);

type ExtractBatchFilter = Or<(
    Added<RenderEntity>,
    Changed<GlyphBatchComponent>,
    Changed<BatchTransform>,
    Changed<InheritedVisibility>,
)>;

/// Dirty-checked extraction from main-world `TextViewBatch` entities into their
/// persistent render-world twins.
fn extract_text_batches(
    mut commands: Commands,
    batches: Extract<Query<ExtractBatchRow, ExtractBatchFilter>>,
    cam_render_entities: Extract<Query<&RenderEntity>>,
) {
    for (batch_render, batch, transform, vis) in batches.iter() {
        let render_entity = batch_render.id();
        if !vis.get() || batch.instances.is_empty() {
            commands.entity(render_entity).remove::<(
                GlyphBatchComponent,
                BatchTransform,
                ResolvedTargetCamera,
                BatchUniformOffset,
                InstanceBuffer,
                TextureBindGroup,
            )>();
            continue;
        }

        let resolved_cam = transform
            .target_camera
            .and_then(|cam| cam_render_entities.get(cam).ok().map(|r| r.id()));

        let mut ec = commands.entity(render_entity);
        ec.insert((
            GlyphBatchComponent {
                instances: batch.instances.clone(),
                atlas_texture: batch.atlas_texture.clone(),
            },
            *transform,
        ));
        if let Some(target) = resolved_cam {
            ec.insert(ResolvedTargetCamera(target));
        } else {
            ec.remove::<ResolvedTargetCamera>();
        }
    }
}

/// Evict cached atlas bind groups when underlying `Image` assets are modified
/// (e.g. `FontAtlas` growth) or removed.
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

/// Render-world resolution of `BatchTransform::target_camera`.
#[derive(Component, Clone, Copy)]
pub struct ResolvedTargetCamera(pub Entity);

/// Per-batch dynamic offset into [`BatchTransformUniforms::buffer`].
#[derive(Component, Clone, Copy)]
pub struct BatchUniformOffset(pub u32);

#[derive(Component)]
pub struct InstanceBuffer {
    pub buffer: Buffer,
    pub length: usize,
    pub capacity: u64,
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

/// GPU layout of `BatchTransform`. Matches `struct Batch` in `text.wesl`.
#[derive(Clone, Copy, ShaderType)]
pub struct BatchUniform {
    pub affine_row0: Vec3,
    pub affine_row1: Vec3,
    pub clip_min: Vec2,
    pub clip_max: Vec2,
    pub clip_enabled: u32,
}

#[derive(Resource, Default)]
pub struct BatchTransformUniforms {
    pub buffer: DynamicUniformBuffer<BatchUniform>,
    pub bind_group: Option<(BufferId, BindGroup)>,
}

fn prepare_batch_transform_uniforms(
    mut commands: Commands,
    query: Query<(Entity, &BatchTransform)>,
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    pipeline: Res<InstancedTextPipeline>,
    pipeline_cache: Res<PipelineCache>,
    mut uniforms: ResMut<BatchTransformUniforms>,
) {
    uniforms.buffer.clear();

    let mut offsets = Vec::new();
    for (entity, transform) in &query {
        let (clip_min, clip_max, clip_enabled) = match transform.clip {
            Some(rect) => (rect.min, rect.max, 1u32),
            None => (Vec2::ZERO, Vec2::ZERO, 0u32),
        };
        let uniform = BatchUniform {
            affine_row0: Vec3::new(
                transform.affine[0],
                transform.affine[1],
                transform.affine[2],
            ),
            affine_row1: Vec3::new(
                transform.affine[3],
                transform.affine[4],
                transform.affine[5],
            ),
            clip_min,
            clip_max,
            clip_enabled,
        };
        let offset = uniforms.buffer.push(&uniform);
        offsets.push((entity, offset));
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
                "batch_transform_bind_group",
                &layout,
                &BindGroupEntries::single(binding),
            );
            uniforms.bind_group = Some((buffer_id, bg));
        }
        for (entity, offset) in offsets {
            commands.entity(entity).insert(BatchUniformOffset(offset));
        }
    }
}

type PrepareInstanceRow = (
    Entity,
    Ref<'static, GlyphBatchComponent>,
    Option<&'static mut InstanceBuffer>,
    Option<&'static TextureBindGroup>,
);

#[expect(
    clippy::too_many_arguments,
    reason = "Prepare system accesses render device/queue, pipeline cache, and GPU asset stores"
)]
fn prepare_instance_buffers(
    mut commands: Commands,
    mut query: Query<PrepareInstanceRow>,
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
            match instance_buf_opt {
                Some(mut existing)
                    if byte_len <= existing.capacity && byte_len * 4 >= existing.capacity =>
                {
                    render_queue.write_buffer(&existing.buffer, 0, contents);
                    existing.length = batch.instances.len();
                }
                _ => {
                    let buffer = render_device.create_buffer_with_data(&BufferInitDescriptor {
                        label: Some("glyph_instance_buffer"),
                        contents,
                        usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                    });
                    commands.entity(entity).insert(InstanceBuffer {
                        buffer,
                        length: batch.instances.len(),
                        capacity: byte_len,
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
    pub view_layout: BindGroupLayoutDescriptor,
    pub atlas_bind_group_layout: BindGroupLayoutDescriptor,
    pub batch_bind_group_layout: BindGroupLayoutDescriptor,
    pub shader: Handle<Shader>,
}

fn init_instanced_text_pipeline(mut commands: Commands, asset_server: Res<AssetServer>) {
    let view_layout = BindGroupLayoutDescriptor::new(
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
            uniform_buffer::<BatchUniform>(true),
        ),
    );

    let shader = bevy::asset::load_embedded_asset!(asset_server.as_ref(), "text.wesl");

    commands.insert_resource(InstancedTextPipeline {
        view_layout,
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
            array_stride: std::mem::size_of::<GlyphInstance>() as u64,
            step_mode: VertexStepMode::Instance,
            attributes: vec![
                VertexAttribute {
                    format: VertexFormat::Float32x2,
                    offset: 0,
                    shader_location: 0,
                },
                VertexAttribute {
                    format: VertexFormat::Float32x2,
                    offset: 8,
                    shader_location: 1,
                },
                VertexAttribute {
                    format: VertexFormat::Float32x2,
                    offset: 16,
                    shader_location: 2,
                },
                VertexAttribute {
                    format: VertexFormat::Float32x2,
                    offset: 24,
                    shader_location: 3,
                },
                VertexAttribute {
                    format: VertexFormat::Float32x4,
                    offset: 32,
                    shader_location: 4,
                },
                VertexAttribute {
                    format: VertexFormat::Float32x4,
                    offset: 48,
                    shader_location: 5,
                },
                VertexAttribute {
                    format: VertexFormat::Float32,
                    offset: 64,
                    shader_location: 6,
                },
                VertexAttribute {
                    format: VertexFormat::Float32,
                    offset: 68,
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
                self.view_layout.clone(),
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
        &GlyphBatchComponent,
        &BatchTransform,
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

    for (entity, main_entity, batch, transform, resolved_cam) in &batches {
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

            let sort = transform.stack_index as f32 + stack_z_offsets::TEXT + transform.sub_order;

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
    DrawTextInstanced,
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
    type Param = SRes<BatchTransformUniforms>;
    type ViewQuery = ();
    type ItemQuery = Read<BatchUniformOffset>;

    fn render<'w>(
        _item: &P,
        _view: (),
        batch_offset: Option<&'w BatchUniformOffset>,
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

struct DrawTextInstanced;

impl<P: PhaseItem> RenderCommand<P> for DrawTextInstanced {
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
        if instance_buffer.length == 0 {
            return RenderCommandResult::Skip;
        }

        pass.set_vertex_buffer(0, instance_buffer.buffer.slice(..));
        pass.draw(0..6, 0..instance_buffer.length as u32);

        RenderCommandResult::Success
    }
}

#[cfg(test)]
mod tests {
    use super::BatchUniform;
    use bevy::render::render_resource::ShaderType;

    #[test]
    fn batch_uniform_matches_wgsl_stride() {
        // Two vec3<f32> (12B + 4B align padding each), two vec2<f32> (8B each),
        // u32 clip_enabled (4B), and 12B tail align padding -> 64B uniform block.
        assert_eq!(BatchUniform::min_size().get(), 64);
    }
}
