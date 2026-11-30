//! Glyph atlas: shapes lines and rasterizes glyphs by driving Bevy 0.20's
//! shared text pipeline (`TextPipeline`, `FontAtlasSet`, `FontCx`, `LayoutCx`,
//! `ScaleCx`) and caching shaped `LineShape`s plus the tiny solid-pixel quad
//! texture.
//!
//! `shape_line_source` / `shape_line` lay out a single line via
//! `TextPipeline::update_buffer` and rasterize glyphs via
//! `TextPipeline::update_text_layout_info`, reading exact cluster byte offsets
//! back from `ComputedTextBlock::buffer()` (`parley::Layout`).

use bevy::asset::{AssetEvent, AssetId, RenderAssetUsages};
use bevy::ecs::system::SystemParam;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::text::{
    ComputedTextBlock, Font, FontAtlasSet, FontCx, FontHinting, FontSize, FontSource,
    GenericFontFamily, Justify, LayoutCx, LetterSpacing, LineBreak, LineHeight, RemSize, ScaleCx,
    TextBounds, TextFont, TextLayoutInfo, TextPipeline,
};
use std::collections::VecDeque;
use std::sync::Arc;

/// Solid-pixel texture size. Holds white pixels for background / overlay quads
/// (glyph atlas textures live in Bevy's shared `FontAtlasSet`).
pub const ATLAS_SIZE: u32 = 4;

/// Fallback supersampling factor when no primary window is available
/// (e.g. headless tests).
pub const DEFAULT_RASTER_SCALE: f32 = 2.0;

/// Default FIFO cap on the shaped-line cache.
pub const DEFAULT_SHAPE_CACHE_CAPACITY: usize = 8192;

/// Stable identity for a shaped+rasterized glyph in Bevy's `FontAtlasSet`.
///
/// `size` / `offset` are in logical pixels; `uv_*` are normalized against the
/// owning `FontAtlas` texture dimensions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphKey {
    /// Atlas image this glyph lives in.
    pub texture: AssetId<Image>,
    /// Resolved glyph info (UVs, logical size, placement offset).
    pub info: GlyphInfo,
}

/// Atlas entry for one rasterized glyph: UV rect, size, placement offset, and advance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphInfo {
    /// UV coordinates in the atlas (0.0 to 1.0)
    pub uv_min: Vec2,
    pub uv_max: Vec2,
    /// Size in logical pixels (atlas stores high-res, rendering uses logical size)
    pub size: Vec2,
    /// Offset from the baseline in logical pixels (`offset.x` = left bearing,
    /// `offset.y` = distance from baseline to glyph top, positive = up).
    pub offset: Vec2,
    pub advance: f32,
}

/// Borrowed view of Bevy 0.20's shared text-pipeline resources plus asset
/// stores needed to shape lines and rasterize glyphs.
pub struct TextPipelineEnv<'a> {
    pub text_pipeline: &'a mut TextPipeline,
    pub font_atlas_set: &'a mut FontAtlasSet,
    pub font_cx: &'a mut FontCx,
    pub layout_cx: &'a mut LayoutCx,
    pub scale_cx: &'a mut ScaleCx,
    pub fonts: &'a Assets<Font>,
    pub images: &'a mut Assets<Image>,
    pub rem_size: RemSize,
}

/// `SystemParam` bundling Bevy's shared `TextPipeline` resources so systems can
/// borrow them concisely and construct a [`TextPipelineEnv`].
#[derive(SystemParam)]
pub struct BevyTextParams<'w> {
    pub text_pipeline: ResMut<'w, TextPipeline>,
    pub font_atlas_set: ResMut<'w, FontAtlasSet>,
    pub font_cx: ResMut<'w, FontCx>,
    pub layout_cx: ResMut<'w, LayoutCx>,
    pub scale_cx: ResMut<'w, ScaleCx>,
    pub fonts: Res<'w, Assets<Font>>,
    pub images: ResMut<'w, Assets<Image>>,
    pub rem_size: Res<'w, RemSize>,
}

impl BevyTextParams<'_> {
    /// Borrow all text-pipeline resources into a [`TextPipelineEnv`].
    pub fn as_env(&mut self) -> TextPipelineEnv<'_> {
        TextPipelineEnv {
            text_pipeline: &mut self.text_pipeline,
            font_atlas_set: &mut self.font_atlas_set,
            font_cx: &mut self.font_cx,
            layout_cx: &mut self.layout_cx,
            scale_cx: &mut self.scale_cx,
            fonts: &self.fonts,
            images: &mut self.images,
            rem_size: *self.rem_size,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum FontSourceKey {
    Handle(AssetId<Font>),
    Family(String),
    Families(String),
    List(Vec<FontSourceKey>),
    Generic(u8),
}

impl FontSourceKey {
    fn from_source(source: &FontSource) -> Self {
        match source {
            FontSource::Handle(h) => Self::Handle(h.id()),
            FontSource::Family(s) => Self::Family(s.to_string()),
            FontSource::Families(s) => Self::Families(s.to_string()),
            FontSource::List(items) => Self::List(items.iter().map(Self::from_source).collect()),
            FontSource::Generic(g) => Self::Generic(match g {
                GenericFontFamily::Serif => 0,
                GenericFontFamily::SansSerif => 1,
                GenericFontFamily::Cursive => 2,
                GenericFontFamily::Fantasy => 3,
                GenericFontFamily::Monospace => 4,
                GenericFontFamily::SystemUi => 5,
                GenericFontFamily::UiSerif => 6,
                GenericFontFamily::UiSansSerif => 7,
                GenericFontFamily::UiMonospace => 8,
                GenericFontFamily::UiRounded => 9,
                GenericFontFamily::Emoji => 10,
                GenericFontFamily::Math => 11,
                GenericFontFamily::FangSong => 12,
            }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ShapeCacheKey {
    text: Arc<str>,
    font_size_bits: u32,
    font_source: FontSourceKey,
    bold: bool,
    italic: bool,
}

/// GPU glyph-atlas support resource.
///
/// Owns the solid-white fallback quad texture, shaped-line cache, raster
/// scale factor, and reusable `ComputedTextBlock`/`TextLayoutInfo` scratch
/// state. Font collections, shaping contexts, and rasterized glyph atlas
/// images live in Bevy 0.20's shared `TextPlugin` resources (`TextPipeline`,
/// `FontAtlasSet`, `FontCx`, `LayoutCx`, `ScaleCx`) to avoid duplicating atlases
/// or leaking `SourceCache` memory.
#[derive(Resource)]
pub struct GlyphAtlas {
    /// Tiny image holding white pixels for solid background / overlay quads.
    pub texture: Handle<Image>,
    /// Generation counter — bumped whenever the shape cache clears.
    pub generation: u64,
    /// UV info for a solid white pixel (texture is [`GlyphAtlas::texture`]).
    pub solid_uv: GlyphInfo,

    /// Scratch block reused across `shape_line` calls.
    computed: ComputedTextBlock,
    /// Scratch layout-info reused across `shape_line` calls.
    layout_info: TextLayoutInfo,

    /// Collision-verified shaped-line cache.
    shape_cache: HashMap<ShapeCacheKey, Arc<crate::view::glyph::LineShape>>,
    shape_cache_order: VecDeque<ShapeCacheKey>,
    /// Glyph rasterization scale, synced to the primary window's `scale_factor`.
    raster_scale: f32,
    /// Per-instance cap on `shape_cache`.
    shape_cache_capacity: usize,
}

impl GlyphAtlas {
    pub fn new(images: &mut Assets<Image>) -> Self {
        Self::new_with_capacity(images, DEFAULT_SHAPE_CACHE_CAPACITY)
    }

    /// Construct with a custom shape-cache capacity.
    pub fn new_with_capacity(images: &mut Assets<Image>, shape_cache_capacity: usize) -> Self {
        let pixels = vec![255u8; (ATLAS_SIZE * ATLAS_SIZE * 4) as usize];
        let image = Image::new(
            Extent3d {
                width: ATLAS_SIZE,
                height: ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            pixels,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );
        let texture = images.add(image);

        // Sample the center so bilinear filtering never bleeds an edge texel.
        let solid_uv = GlyphInfo {
            uv_min: Vec2::splat(0.5 / ATLAS_SIZE as f32),
            uv_max: Vec2::splat((ATLAS_SIZE as f32 - 0.5) / ATLAS_SIZE as f32),
            size: Vec2::ONE,
            offset: Vec2::ZERO,
            advance: 0.0,
        };

        Self {
            texture,
            generation: 0,
            solid_uv,
            computed: ComputedTextBlock::default(),
            layout_info: TextLayoutInfo::default(),
            shape_cache: HashMap::with_capacity(shape_cache_capacity),
            shape_cache_order: VecDeque::with_capacity(shape_cache_capacity),
            raster_scale: DEFAULT_RASTER_SCALE,
            shape_cache_capacity,
        }
    }

    /// Clear the shaped-line cache and bump `generation` for downstream
    /// `update_text_views` invalidation.
    pub fn clear(&mut self) {
        self.shape_cache.clear();
        self.shape_cache_order.clear();
        self.generation += 1;
    }

    /// Current glyph rasterization scale.
    pub fn raster_scale(&self) -> f32 {
        self.raster_scale
    }

    /// Set the rasterization scale and invalidate cached shapes when changed.
    pub fn set_raster_scale(&mut self, scale: f32) {
        let scale = scale.max(0.1);
        if (self.raster_scale - scale).abs() < f32::EPSILON {
            return;
        }
        self.raster_scale = scale;
        self.clear();
    }
}

/// Inserts [`GlyphAtlas`], keeps its raster scale synced to the primary window,
/// invalidates cached shapes on font asset updates, and ensures Bevy's text
/// resources exist when `TextPlugin` is absent.
pub struct GlyphAtlasPlugin;

impl Plugin for GlyphAtlasPlugin {
    fn build(&self, app: &mut App) {
        // Initialize Bevy's text resources idempotently in `build()` so headless
        // tests driving `App::update()` without `TextPlugin` satisfy `BevyTextParams`
        // and `AssetEvent<Font>`. Avoid `init_asset::<Font>()` here so adding
        // `TextPlugin` / `AssetPlugin` afterward will not register duplicate asset systems.
        app.init_resource::<TextPipeline>()
            .init_resource::<FontAtlasSet>()
            .init_resource::<FontCx>()
            .init_resource::<LayoutCx>()
            .init_resource::<ScaleCx>()
            .init_resource::<RemSize>()
            .add_message::<AssetEvent<Font>>();

        if !app.world().contains_resource::<Assets<Font>>() {
            app.init_resource::<Assets<Font>>();
        }
        if !app.world().contains_resource::<Assets<Image>>() {
            app.init_resource::<Assets<Image>>();
        }

        app.add_systems(Startup, setup_glyph_atlas)
            .add_systems(PreUpdate, sync_atlas_scale)
            .add_systems(
                PostUpdate,
                invalidate_shape_cache_on_font_change
                    .after(bevy::asset::AssetEventSystems)
                    .before(crate::view::LayoutProduceSet),
            );
    }

    fn finish(&self, app: &mut App) {
        if !app.is_plugin_added::<bevy::text::TextPlugin>() {
            // When running headlessly with `Assets<Font>` but without `TextPlugin`,
            // still populate `Font::alias` / `FontCx` and prune `SourceCache`.
            if app.world().contains_resource::<Assets<Font>>() {
                app.add_systems(
                    PostUpdate,
                    bevy::text::load_font_assets_into_font_collection
                        .after(bevy::app::PropagateSet::<TextFont>::default()),
                )
                .add_systems(Last, trim_font_source_cache);
            }
        }
    }
}

fn trim_font_source_cache(mut font_cx: ResMut<FontCx>) {
    font_cx.source_cache.prune(2, false);
}

fn setup_glyph_atlas(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    primary_window: Option<Single<&bevy::window::Window, With<bevy::window::PrimaryWindow>>>,
) {
    let mut atlas = GlyphAtlas::new(&mut images);
    if let Some(window) = primary_window {
        atlas.set_raster_scale(window.scale_factor());
    }
    commands.insert_resource(atlas);
}

/// Compare the primary window's `scale_factor` to the atlas's cached scale
/// and invalidate cached shapes on mismatch.
fn sync_atlas_scale(
    atlas: Option<ResMut<GlyphAtlas>>,
    primary_window: Option<Single<&bevy::window::Window, With<bevy::window::PrimaryWindow>>>,
) {
    let (Some(mut atlas), Some(window)) = (atlas, primary_window) else {
        return;
    };
    atlas.set_raster_scale(window.scale_factor());
}

/// Drop cached shapes whenever any `Font` asset reloads or unloads so stale
/// glyphs / advances do not linger across asset events.
fn invalidate_shape_cache_on_font_change(
    mut font_events: MessageReader<AssetEvent<Font>>,
    atlas: Option<ResMut<GlyphAtlas>>,
) {
    let Some(mut atlas) = atlas else {
        font_events.clear();
        return;
    };
    let mutated = font_events.read().any(|ev| {
        matches!(
            ev,
            AssetEvent::Added { .. }
                | AssetEvent::Modified { .. }
                | AssetEvent::Removed { .. }
                | AssetEvent::LoadedWithDependencies { .. }
        )
    });
    if mutated {
        atlas.clear();
    }
}

/// Resolve the strong `Handle<Image>` for an atlas texture in `font_atlas_set`.
pub(crate) fn atlas_image_handle(
    font_atlas_set: &FontAtlasSet,
    id: AssetId<Image>,
) -> Option<Handle<Image>> {
    for atlases in font_atlas_set.values() {
        for atlas in atlases {
            if atlas.texture.id() == id {
                return Some(atlas.texture.clone());
            }
        }
    }
    None
}

mod shaping {
    use super::*;
    use crate::view::glyph::{LineShape, ShapedGlyph};

    impl GlyphAtlas {
        /// Shape a single line using an optional `Handle<Font>` and rasterize
        /// its glyphs into `env.font_atlas_set`.
        pub fn shape_line(
            &mut self,
            text: &str,
            font_size: f32,
            font: Option<&Handle<Font>>,
            env: &mut TextPipelineEnv<'_>,
        ) -> Arc<LineShape> {
            let source = match font {
                Some(h) => FontSource::Handle(h.clone()),
                None => FontSource::default(),
            };
            self.shape_line_source(text, font_size, &source, false, false, env)
        }

        /// Shape a single line with an arbitrary [`FontSource`] and style flags,
        /// returning a cached `Arc<LineShape>`.
        pub fn shape_line_source(
            &mut self,
            text: &str,
            font_size: f32,
            font_source: &FontSource,
            bold: bool,
            italic: bool,
            env: &mut TextPipelineEnv<'_>,
        ) -> Arc<LineShape> {
            let key = ShapeCacheKey {
                text: Arc::from(text),
                font_size_bits: font_size.to_bits(),
                font_source: FontSourceKey::from_source(font_source),
                bold,
                italic,
            };

            if let Some(cached) = self.shape_cache.get(&key) {
                return Arc::clone(cached);
            }

            // A `None` here means the font asset has not finished loading yet.
            // Return an empty shape without caching it so it reshapes next frame.
            let Some(shape) = self.drive_pipeline(text, font_size, font_source, bold, italic, env)
            else {
                return Arc::new(LineShape {
                    glyphs: Vec::new(),
                    width: 0.0,
                    font_size,
                });
            };

            if self.shape_cache_capacity > 0 {
                if self.shape_cache_order.len() >= self.shape_cache_capacity
                    && let Some(victim) = self.shape_cache_order.pop_front()
                {
                    self.shape_cache.remove(&victim);
                }
                let arc = Arc::new(shape);
                self.shape_cache.insert(key.clone(), Arc::clone(&arc));
                self.shape_cache_order.push_back(key);
                arc
            } else {
                Arc::new(shape)
            }
        }

        /// Drive Bevy's `TextPipeline` for a single span and extract exact
        /// cluster byte offsets from `self.computed.buffer()` (`parley::Layout`).
        fn drive_pipeline(
            &mut self,
            text: &str,
            font_size: f32,
            font_source: &FontSource,
            bold: bool,
            italic: bool,
            env: &mut TextPipelineEnv<'_>,
        ) -> Option<LineShape> {
            if text.is_empty() {
                return Some(LineShape {
                    glyphs: Vec::new(),
                    width: 0.0,
                    font_size,
                });
            }

            // Confirm any referenced `Handle<Font>` (top-level or nested inside `List`)
            // has been loaded and registered into `FontCx` (`!font.alias.is_empty()`).
            if !all_font_handles_loaded(font_source, env.fonts) {
                return None;
            }

            let scale = self.raster_scale;
            let mut text_font = TextFont {
                font: font_source.clone(),
                font_size: FontSize::Px(font_size),
                ..default()
            };
            if bold {
                text_font.weight = bevy::text::FontWeight(700);
            }
            if italic {
                text_font.style = bevy::text::FontStyle::Italic;
            }

            let entity = Entity::PLACEHOLDER;
            let spans = core::iter::once((
                entity,
                0usize,
                bevy::text::TextElement::Text {
                    text,
                    font: &text_font,
                    color: Color::WHITE,
                    line_height: LineHeight::default(),
                    letter_spacing: LetterSpacing::default(),
                },
            ));

            env.text_pipeline
                .update_buffer(
                    env.fonts,
                    spans,
                    LineBreak::NoWrap,
                    Justify::Left,
                    TextBounds::UNBOUNDED,
                    scale,
                    &mut self.computed,
                    env.font_cx,
                    env.layout_cx,
                    Vec2::ZERO,
                    env.rem_size,
                )
                .ok()?;

            env.text_pipeline
                .update_text_layout_info(
                    &mut self.layout_info,
                    env.font_atlas_set,
                    env.images,
                    &mut self.computed,
                    env.scale_cx,
                    TextBounds::UNBOUNDED,
                    Justify::Left,
                    FontHinting::default(),
                )
                .ok()?;

            // Collect exact cluster start byte offsets matching `update_text_layout_info`'s
            // visual glyph iteration (`u16::try_from(glyph.id).is_ok()`), advancing by each
            // `GlyphRun`'s glyph slice so runs split across style indices never duplicate clusters.
            let mut cluster_byte_starts: Vec<usize> =
                Vec::with_capacity(self.layout_info.glyphs.len());
            for line in self.computed.buffer().lines() {
                let mut last_run_range: Option<core::ops::Range<usize>> = None;
                let mut run_glyph_cursor = 0usize;
                for item in line.items() {
                    if let parley::PositionedLayoutItem::GlyphRun(glyph_run) = item {
                        let run = glyph_run.run();
                        let run_range = run.text_range();
                        if last_run_range.as_ref() != Some(&run_range) {
                            last_run_range = Some(run_range);
                            run_glyph_cursor = 0;
                        }
                        let run_glyph_count = glyph_run.glyphs().count();
                        for (start, glyph) in run
                            .visual_clusters()
                            .flat_map(|c| {
                                let s = c.text_range().start;
                                c.glyphs().map(move |g| (s, g))
                            })
                            .skip(run_glyph_cursor)
                            .take(run_glyph_count)
                        {
                            if u16::try_from(glyph.id).is_ok() {
                                cluster_byte_starts.push(start);
                            }
                        }
                        run_glyph_cursor += run_glyph_count;
                    }
                }
            }

            let inv = 1.0 / scale;
            let mut glyphs: Vec<ShapedGlyph> = Vec::with_capacity(self.layout_info.glyphs.len());
            let mut tex_dims: Vec<(AssetId<Image>, Vec2)> = Vec::new();

            for (gi, g) in self.layout_info.glyphs.iter().enumerate() {
                let atlas = &g.atlas_info;
                let dims = if let Some(&(_, dims)) =
                    tex_dims.iter().find(|&&(id, _)| id == atlas.texture)
                {
                    dims
                } else {
                    let dims = env
                        .images
                        .get(atlas.texture)
                        .map(|i| {
                            let s = i.size();
                            Vec2::new(s.x as f32, s.y as f32)
                        })
                        .unwrap_or(Vec2::ONE);
                    tex_dims.push((atlas.texture, dims));
                    dims
                };
                let rect = atlas.rect;
                let size_phys = rect.size();
                // Recover pen origin in logical px from baked center position.
                let pen_phys = g.position - size_phys / 2.0 - atlas.offset;
                let pen_x_logical = pen_phys.x * inv;

                let info = GlyphInfo {
                    uv_min: Vec2::new(rect.min.x / dims.x, rect.min.y / dims.y),
                    uv_max: Vec2::new(rect.max.x / dims.x, rect.max.y / dims.y),
                    size: size_phys * inv,
                    // Bevy offset = (left, -top); the crate wants (left, top).
                    offset: Vec2::new(atlas.offset.x * inv, -atlas.offset.y * inv),
                    advance: 0.0,
                };

                let byte_index = cluster_byte_starts
                    .get(gi)
                    .copied()
                    .unwrap_or(text.len())
                    .min(text.len());

                glyphs.push(ShapedGlyph {
                    x: pen_x_logical,
                    byte_index,
                    cache_key: GlyphKey {
                        texture: atlas.texture,
                        info,
                    },
                });
            }

            let width = self.layout_info.size.x * inv;

            Some(LineShape {
                glyphs,
                width,
                font_size,
            })
        }
    }
}

fn all_font_handles_loaded(font_source: &FontSource, fonts: &Assets<Font>) -> bool {
    match font_source {
        FontSource::Handle(handle) => fonts.get(handle).is_some_and(|f| !f.alias.is_empty()),
        FontSource::List(_) => font_source.flatten().into_iter().all(|src| match src {
            FontSource::Handle(handle) => fonts.get(handle).is_some_and(|f| !f.alias.is_empty()),
            _ => true,
        }),
        _ => true,
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    /// Headless text environment holding Bevy's shared `TextPipeline` resources
    /// and a minimal `World` for running `load_font_assets_into_font_collection`.
    pub struct HeadlessTextEnv {
        pub world: World,
        pub atlas: GlyphAtlas,
    }

    impl HeadlessTextEnv {
        pub fn new() -> Self {
            let mut world = World::new();
            let mut images = Assets::<Image>::default();
            let atlas = GlyphAtlas::new(&mut images);
            world.insert_resource(images);
            world.insert_resource(Assets::<Font>::default());
            world.insert_resource(TextPipeline::default());
            world.insert_resource(FontAtlasSet::default());
            world.insert_resource(FontCx::default());
            world.insert_resource(LayoutCx::default());
            world.insert_resource(ScaleCx::default());
            world.insert_resource(RemSize::default());
            Self { world, atlas }
        }

        pub fn add_font(&mut self, bytes: Vec<u8>) -> Handle<Font> {
            let handle = self
                .world
                .resource_mut::<Assets<Font>>()
                .add(Font::from_bytes(bytes));
            self.world
                .run_system_once(bevy::text::load_font_assets_into_font_collection)
                .expect("load_font_assets_into_font_collection succeeds");
            handle
        }

        pub fn shape_line(
            &mut self,
            text: &str,
            font_size: f32,
            font: &Handle<Font>,
        ) -> Arc<crate::view::glyph::LineShape> {
            let mut pipeline = self.world.remove_resource::<TextPipeline>().unwrap();
            let mut atlas_set = self.world.remove_resource::<FontAtlasSet>().unwrap();
            let mut font_cx = self.world.remove_resource::<FontCx>().unwrap();
            let mut layout_cx = self.world.remove_resource::<LayoutCx>().unwrap();
            let mut scale_cx = self.world.remove_resource::<ScaleCx>().unwrap();
            let fonts = self.world.remove_resource::<Assets<Font>>().unwrap();
            let mut images = self.world.remove_resource::<Assets<Image>>().unwrap();
            let rem_size = *self.world.resource::<RemSize>();

            let out = {
                let mut env = TextPipelineEnv {
                    text_pipeline: &mut pipeline,
                    font_atlas_set: &mut atlas_set,
                    font_cx: &mut font_cx,
                    layout_cx: &mut layout_cx,
                    scale_cx: &mut scale_cx,
                    fonts: &fonts,
                    images: &mut images,
                    rem_size,
                };
                self.atlas.shape_line(text, font_size, Some(font), &mut env)
            };

            self.world.insert_resource(pipeline);
            self.world.insert_resource(atlas_set);
            self.world.insert_resource(font_cx);
            self.world.insert_resource(layout_cx);
            self.world.insert_resource(scale_cx);
            self.world.insert_resource(fonts);
            self.world.insert_resource(images);
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::HeadlessTextEnv;

    #[test]
    fn shapes_asset_font_to_glyphs_headless() {
        let mut env = HeadlessTextEnv::new();
        let bytes = include_bytes!("../../../../examples/assets/fonts/FiraMono-Regular.ttf");
        let handle = env.add_font(bytes.to_vec());

        let shape = env.shape_line("Hi", 16.0, &handle);

        assert!(
            !shape.glyphs.is_empty(),
            "asset font should shape to glyphs headlessly, got none"
        );
        assert!(shape.width > 0.0, "shaped line should have positive width");
    }

    #[test]
    fn cluster_byte_indices_handle_multibyte_and_ligatures() {
        let mut env = HeadlessTextEnv::new();
        let bytes = include_bytes!("../../../../examples/assets/fonts/FiraMono-Regular.ttf");
        let handle = env.add_font(bytes.to_vec());

        // "▶ a→b" has 3-byte symbols before ASCII; byte indices must match source UTF-8 boundaries.
        let text = "▶ a→b";
        let shape = env.shape_line(text, 16.0, &handle);
        assert!(!shape.glyphs.is_empty());
        for g in &shape.glyphs {
            assert!(
                text.is_char_boundary(g.byte_index),
                "glyph byte_index {} is not a UTF-8 boundary in {:?}",
                g.byte_index,
                text
            );
        }
        assert_eq!(shape.glyphs.first().map(|g| g.byte_index), Some(0));
        assert_eq!(
            shape.glyphs.last().map(|g| g.byte_index),
            Some(text.len() - 1)
        );
    }

    #[test]
    fn font_asset_modified_invalidates_shape_cache() {
        use bevy::asset::AssetEvent;
        use bevy::prelude::{App, AssetId, Assets, MessageWriter, PostUpdate, Update};
        use bevy::text::Font;

        let mut env = HeadlessTextEnv::new();
        let bytes = include_bytes!("../../../../examples/assets/fonts/FiraMono-Regular.ttf");
        let handle = env.add_font(bytes.to_vec());
        let first = env.shape_line("cache", 16.0, &handle);
        let gen_before = env.atlas.generation;

        let mut app = App::new();
        app.insert_resource(env.atlas);
        app.insert_resource(Assets::<Font>::default());
        app.add_message::<AssetEvent<Font>>();
        app.add_systems(PostUpdate, super::invalidate_shape_cache_on_font_change);
        app.add_systems(Update, move |mut w: MessageWriter<AssetEvent<Font>>| {
            w.write(AssetEvent::Modified {
                id: AssetId::default(),
            });
        });
        app.update();

        let atlas = app.world().resource::<super::GlyphAtlas>();
        assert!(
            atlas.generation > gen_before,
            "modifying a Font asset must clear shape_cache and bump generation"
        );
        assert!(!first.glyphs.is_empty());
    }
}
