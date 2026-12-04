//! Shaped-line cache, Bevy `TextPipeline` driver, and solid fallback quad texture.
//!
//! Font collections, shaping contexts, and rasterized glyph atlas images live in
//! Bevy 0.20's shared `TextPlugin` resources (`TextPipeline`, `FontAtlasSet`,
//! `FontCx`, `LayoutCx`, `ScaleCx`).

use crate::view::font::sanitize_font_px;
use bevy::asset::RenderAssetUsages;
use bevy::asset::{AssetEvent, AssetId};
use bevy::ecs::system::SystemParam;
use bevy::math::FloatOrd;
use bevy::platform::sync::Arc;
use bevy::prelude::*;
use bevy::text::{
    ComputedTextBlock, FontAtlasSet, FontCx, FontFeatures, FontHinting, FontSmoothing, FontSource,
    FontStyle, FontVariations, FontWeight, FontWidth, GenericFontFamily, Justify, LayoutCx,
    LetterSpacing, LineBreak, LineHeight, RemSize, ScaleCx, TextBounds, TextError, TextFont,
    TextLayoutInfo, TextPipeline,
};
use bevy::ui::ComputedUiRenderTargetInfo;
use core::hash::{BuildHasher, Hash, Hasher};
use core::num::NonZeroUsize;
use thiserror::Error;

/// Edge length in pixels of the solid-white fallback quad texture.
pub const SOLID_TEXTURE_SIZE: u32 = 4;

/// Initial raster scale before any text view reports a render-target scale factor.
pub const DEFAULT_RASTER_SCALE: f32 = 2.0;

/// Default entry capacity of the shaped-line cache.
pub const DEFAULT_SHAPE_CACHE_CAPACITY: usize = 8192;

/// Default memory budget of the shaped-line cache, in bytes (an estimate of
/// the cached keys and glyph data).
pub const DEFAULT_SHAPE_CACHE_BYTES: usize = 32 * 1024 * 1024;

/// Normalized UV rectangle `[min, max]` within an atlas image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(Default, Debug, PartialEq)]
pub struct UvRect {
    /// Lower-left (minimum) UV corner.
    pub min: Vec2,
    /// Upper-right (maximum) UV corner.
    pub max: Vec2,
}

/// Resolved atlas entry for a rasterized glyph in Bevy's `FontAtlasSet`.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Debug, PartialEq)]
pub struct GlyphAtlasEntry {
    /// Atlas image this glyph lives in.
    pub texture: AssetId<Image>,
    /// Resolved glyph metrics and UVs.
    pub info: GlyphInfo,
}

/// Metrics for one rasterized glyph: UV rect, logical size, and baseline offset.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Debug, PartialEq)]
#[non_exhaustive]
pub struct GlyphInfo {
    /// UV coordinates in the atlas (`0.0..=1.0`).
    pub uv: UvRect,
    /// Size in logical pixels.
    pub size: Vec2,
    /// Offset from the baseline in logical pixels (`offset.x` = left bearing,
    /// `offset.y` = distance from baseline to glyph top, positive = up).
    pub offset: Vec2,
    /// `false` for color glyphs (emoji), which are drawn untinted.
    pub is_alpha_mask: bool,
}

impl GlyphInfo {
    /// An alpha-mask glyph (tinted by the text color).
    pub fn new(uv: UvRect, size: Vec2, offset: Vec2) -> Self {
        Self {
            uv,
            size,
            offset,
            is_alpha_mask: true,
        }
    }
}

/// Monotonic generation counter bumped whenever [`GlyphAtlas`] invalidates its cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Reflect)]
#[reflect(Default, Debug, PartialEq)]
pub struct AtlasGeneration(pub u64);

/// Boolean face modifiers used when shaping a run with [`GlyphAtlas`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FontStyleFlags {
    /// Whether to shape with a bold face.
    pub bold: bool,
    /// Whether to shape with an italic face.
    pub italic: bool,
}

/// Every `TextFont`-related setting that changes glyph shapes, advances or
/// rasterization, resolved to plain values so it can key the shape cache.
///
/// Built from a view's [`TextFont`] (weight, width, style, features,
/// variations, smoothing) plus its optional [`LetterSpacing`] and
/// [`FontHinting`] components with [`ShapeSettings::from_view`]. Per-span
/// bold/italic ([`FontStyleFlags`]) are layered on top at shaping time: bold
/// raises the weight to at least [`FontWeight::BOLD`], italic turns a
/// `Normal` style into [`FontStyle::Italic`] (an `Oblique` style is kept).
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeSettings {
    /// Base font weight.
    pub weight: FontWeight,
    /// Base font width (ratio of normal width).
    width: FloatOrd,
    /// Base slant style.
    pub style: FontStyle,
    /// OpenType features.
    pub font_features: FontFeatures,
    /// OpenType variations.
    pub font_variations: FontVariations,
    /// Letter spacing in logical pixels (rem values resolved at construction).
    letter_spacing_px: FloatOrd,
    /// Hinting strategy.
    pub hinting: FontHinting,
    /// Antialiasing method.
    pub smoothing: FontSmoothing,
    /// Precomputed hash of the non-`Hash` features/variations.
    opentype_hash: u64,
}

impl Eq for ShapeSettings {}

impl Default for ShapeSettings {
    fn default() -> Self {
        Self::from_view(&TextFont::default(), None, None, RemSize::default())
    }
}

impl ShapeSettings {
    /// Resolve the shaping settings of a view. `letter_spacing` / `hinting`
    /// default to Bevy's defaults when the view has no such component.
    pub fn from_view(
        font: &TextFont,
        letter_spacing: Option<&LetterSpacing>,
        hinting: Option<&FontHinting>,
        rem_size: RemSize,
    ) -> Self {
        let px = crate::view::font::letter_spacing_px(letter_spacing, rem_size);
        let mut hasher = std::hash::DefaultHasher::new();
        if font.font_features != FontFeatures::default() {
            format!("{:?}", font.font_features).hash(&mut hasher);
        }
        if font.font_variations != FontVariations::default() {
            format!("{:?}", font.font_variations).hash(&mut hasher);
        }
        Self {
            weight: font.weight,
            width: FloatOrd(font.width.0),
            style: font.style,
            font_features: font.font_features.clone(),
            font_variations: font.font_variations.clone(),
            letter_spacing_px: FloatOrd(px),
            hinting: hinting.copied().unwrap_or_default(),
            smoothing: font.font_smoothing,
            opentype_hash: hasher.finish(),
        }
    }

    /// Base font width.
    pub fn width(&self) -> FontWidth {
        FontWidth(self.width.0)
    }

    /// Letter spacing in logical pixels.
    pub fn letter_spacing_px(&self) -> f32 {
        self.letter_spacing_px.0
    }

    /// These settings with `style` in place of the view's slant, for a run
    /// with its own [`FontStyle`].
    pub fn with_style(mut self, style: FontStyle) -> Self {
        self.style = style;
        self
    }
}

impl Hash for ShapeSettings {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.weight.hash(state);
        self.width.hash(state);
        match self.style {
            FontStyle::Normal => 0u8.hash(state),
            FontStyle::Italic => 1u8.hash(state),
            FontStyle::Oblique(a) => {
                2u8.hash(state);
                a.map(f32::to_bits).hash(state);
            }
        }
        self.letter_spacing_px.hash(state);
        self.hinting.hash(state);
        self.smoothing.hash(state);
        self.opentype_hash.hash(state);
    }
}

/// Error returned when setting an invalid raster scale on [`GlyphAtlas`].
#[derive(Debug, Clone, PartialEq, Error)]
#[non_exhaustive]
pub enum InvalidRasterScaleError {
    /// The scale was zero, negative, or not finite.
    #[error("raster scale must be positive and finite, got {scale}")]
    NonPositiveOrNonFinite {
        /// The rejected scale.
        scale: f32,
    },
}

/// Typed failure returned by [`GlyphAtlas::try_shape_line_with_source`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ShapeLineError {
    /// The referenced font handle has not finished loading into `FontCx`.
    #[error("referenced font handle has not finished loading into FontCx")]
    FontNotLoaded,
    /// The font size is not a positive finite number.
    #[error("font size {0} is not a positive finite number")]
    InvalidFontSize(f32),
    /// Bevy's `TextPipeline` failed to shape the line.
    #[error("Bevy TextPipeline failed: {0}")]
    Pipeline(#[from] TextError),
    /// The atlas image is missing from `Assets<Image>`.
    #[error("atlas image {0:?} missing from Assets<Image>")]
    MissingAtlasImage(AssetId<Image>),
}

/// Solid-white quad texture and interior UV sample used for backgrounds, carets,
/// and selection highlights.
#[derive(Resource, Clone, Debug, Reflect)]
#[reflect(Resource, Debug)]
pub struct SolidQuadTexture {
    /// Handle to the white texture.
    pub texture: Handle<Image>,
    /// UV rectangle sampling the texture interior.
    pub uv: UvRect,
}

impl SolidQuadTexture {
    /// Allocate the 4×4 white fallback image in `images`.
    pub fn new(images: &mut Assets<Image>) -> Self {
        // Start from `Image::default()` (a 1x1 white `Rgba8UnormSrgb` 2D image) and
        // resize it in place; this avoids naming wgpu types, which are only
        // re-exported by `bevy_render`.
        let mut image = Image::default();
        image.texture_descriptor.size.width = SOLID_TEXTURE_SIZE;
        image.texture_descriptor.size.height = SOLID_TEXTURE_SIZE;
        image.data = Some(vec![
            255u8;
            (SOLID_TEXTURE_SIZE * SOLID_TEXTURE_SIZE * 4) as usize
        ]);
        image.asset_usage = RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
        let texture = images.add(image);

        // Sample the interior so bilinear filtering never bleeds an edge texel.
        let uv = UvRect {
            min: Vec2::splat(0.5 / SOLID_TEXTURE_SIZE as f32),
            max: Vec2::splat((SOLID_TEXTURE_SIZE as f32 - 0.5) / SOLID_TEXTURE_SIZE as f32),
        };
        Self { texture, uv }
    }
}

/// Reusable scratch buffers for shaping lines without per-frame heap allocations.
#[derive(Resource, Default)]
pub struct ShapingScratch {
    computed: ComputedTextBlock,
    layout_info: TextLayoutInfo,
}

/// Borrowed view of Bevy 0.20's shared text-pipeline resources, asset stores,
/// and reusable shaping scratch buffers.
pub struct TextPipelineEnv<'a> {
    /// Bevy's shared `TextPipeline`.
    pub text_pipeline: &'a mut TextPipeline,
    /// Bevy's glyph atlases, keyed by font and size.
    pub font_atlas_set: &'a mut FontAtlasSet,
    /// Font collection and font data.
    pub font_cx: &'a mut FontCx,
    /// Parley layout context.
    pub layout_cx: &'a mut LayoutCx,
    /// Parley scale context.
    pub scale_cx: &'a mut ScaleCx,
    /// Loaded font assets.
    pub fonts: &'a Assets<Font>,
    /// Image assets holding the glyph atlas textures.
    pub images: &'a mut Assets<Image>,
    /// Root font size used to resolve `rem` units.
    pub rem_size: RemSize,
    /// Reusable scratch buffers.
    pub scratch: &'a mut ShapingScratch,
}

/// `SystemParam` bundling Bevy's shared `TextPipeline` resources and
/// [`ShapingScratch`] so systems can construct a [`TextPipelineEnv`].
#[derive(SystemParam)]
pub struct BevyTextParams<'w> {
    /// Bevy's shared `TextPipeline`.
    pub text_pipeline: ResMut<'w, TextPipeline>,
    /// Bevy's glyph atlases, keyed by font and size.
    pub font_atlas_set: ResMut<'w, FontAtlasSet>,
    /// Font collection and font data.
    pub font_cx: ResMut<'w, FontCx>,
    /// Parley layout context.
    pub layout_cx: ResMut<'w, LayoutCx>,
    /// Parley scale context.
    pub scale_cx: ResMut<'w, ScaleCx>,
    /// Loaded font assets.
    pub fonts: Res<'w, Assets<Font>>,
    /// Image assets holding the glyph atlas textures.
    pub images: ResMut<'w, Assets<Image>>,
    /// Root font size used to resolve `rem` units.
    pub rem_size: Res<'w, RemSize>,
    /// Reusable scratch buffers.
    pub scratch: ResMut<'w, ShapingScratch>,
}

impl BevyTextParams<'_> {
    /// Mutably borrow all text-pipeline resources and scratch buffers into a [`TextPipelineEnv`].
    pub fn borrow_env(&mut self) -> TextPipelineEnv<'_> {
        TextPipelineEnv {
            text_pipeline: &mut self.text_pipeline,
            font_atlas_set: &mut self.font_atlas_set,
            font_cx: &mut self.font_cx,
            layout_cx: &mut self.layout_cx,
            scale_cx: &mut self.scale_cx,
            fonts: &self.fonts,
            images: &mut self.images,
            rem_size: *self.rem_size,
            scratch: &mut self.scratch,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum FontSourceKey {
    Handle(AssetId<Font>),
    Family(Arc<str>),
    Families(Arc<str>),
    List(Vec<FontSourceKey>),
    Generic(GenericFontFamily),
}

impl FontSourceKey {
    fn from_source(source: &FontSource) -> Self {
        match source {
            FontSource::Handle(h) => Self::Handle(h.id()),
            FontSource::Family(s) => Self::Family(Arc::from(s.as_str())),
            FontSource::Families(s) => Self::Families(Arc::from(s.as_str())),
            FontSource::List(items) => Self::List(items.iter().map(Self::from_source).collect()),
            FontSource::Generic(g) => Self::Generic(*g),
        }
    }

    fn matches_source(&self, source: &FontSource) -> bool {
        match (self, source) {
            (Self::Handle(a), FontSource::Handle(b)) => *a == b.id(),
            (Self::Family(a), FontSource::Family(b)) => a.as_ref() == b.as_str(),
            (Self::Families(a), FontSource::Families(b)) => a.as_ref() == b.as_str(),
            (Self::List(a), FontSource::List(b)) => {
                a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.matches_source(y))
            }
            (Self::Generic(a), FontSource::Generic(b)) => a == b,
            _ => false,
        }
    }
}

impl Hash for FontSourceKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self {
            Self::Handle(id) => {
                0u8.hash(state);
                id.hash(state);
            }
            Self::Family(s) => {
                1u8.hash(state);
                s.as_ref().hash(state);
            }
            Self::Families(s) => {
                2u8.hash(state);
                s.as_ref().hash(state);
            }
            Self::List(items) => {
                3u8.hash(state);
                items.len().hash(state);
                for item in items {
                    item.hash(state);
                }
            }
            Self::Generic(g) => {
                4u8.hash(state);
                g.hash(state);
            }
        }
    }
}

fn hash_font_source<H: Hasher>(source: &FontSource, state: &mut H) {
    match source {
        FontSource::Handle(h) => {
            0u8.hash(state);
            h.id().hash(state);
        }
        FontSource::Family(s) => {
            1u8.hash(state);
            s.as_str().hash(state);
        }
        FontSource::Families(s) => {
            2u8.hash(state);
            s.as_str().hash(state);
        }
        FontSource::List(items) => {
            3u8.hash(state);
            items.len().hash(state);
            for item in items.iter() {
                hash_font_source(item, state);
            }
        }
        FontSource::Generic(g) => {
            4u8.hash(state);
            g.hash(state);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ShapeCacheKey {
    text: Arc<str>,
    font_size: FloatOrd,
    font_source: FontSourceKey,
    style: FontStyleFlags,
    settings: ShapeSettings,
}

struct ShapeCacheKeyRef<'a> {
    text: &'a str,
    font_size: FloatOrd,
    font_source: &'a FontSource,
    style: FontStyleFlags,
    settings: &'a ShapeSettings,
}

impl Hash for ShapeCacheKeyRef<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.text.hash(state);
        self.font_size.hash(state);
        hash_font_source(self.font_source, state);
        self.style.hash(state);
        self.settings.hash(state);
    }
}

impl bevy::platform::collections::Equivalent<ShapeCacheKey> for ShapeCacheKeyRef<'_> {
    fn equivalent(&self, key: &ShapeCacheKey) -> bool {
        key.font_size == self.font_size
            && key.style == self.style
            && key.settings == *self.settings
            && key.text.as_ref() == self.text
            && key.font_source.matches_source(self.font_source)
    }
}

/// Entries per set of the shaped-line cache.
const SHAPE_CACHE_WAYS: usize = 8;

struct ShapeCacheEntry {
    hash: u64,
    key: ShapeCacheKey,
    shape: Arc<crate::view::glyph::LineShape>,
    bytes: usize,
}

/// Set-associative shaped-line cache: a power-of-two number of sets of
/// [`SHAPE_CACHE_WAYS`] entries each. A hit moves its entry to the back of its
/// set and a full set evicts its front, so each set is a small LRU. Beyond the
/// entry capacity the cache is bounded by an estimate of its memory use.
struct ShapeCache {
    sets: Vec<Vec<ShapeCacheEntry>>,
    len: usize,
    bytes: usize,
    max_bytes: usize,
    /// Next set to evict from when over the byte budget.
    cursor: usize,
}

impl ShapeCache {
    fn new(capacity: usize, max_bytes: usize) -> Self {
        let sets = 1usize << (capacity / SHAPE_CACHE_WAYS).max(1).ilog2();
        Self {
            sets: (0..sets).map(|_| Vec::new()).collect(),
            len: 0,
            bytes: 0,
            max_bytes,
            cursor: 0,
        }
    }

    fn set_index(&self, hash: u64) -> usize {
        hash as usize & (self.sets.len() - 1)
    }

    fn hash_of(key: &ShapeCacheKeyRef<'_>) -> u64 {
        bevy::platform::hash::FixedHasher.hash_one(key)
    }

    fn get(
        &mut self,
        lookup: &ShapeCacheKeyRef<'_>,
        hash: u64,
    ) -> Option<Arc<crate::view::glyph::LineShape>> {
        use bevy::platform::collections::Equivalent;
        let index = self.set_index(hash);
        let set = &mut self.sets[index];
        let pos = set
            .iter()
            .position(|e| e.hash == hash && lookup.equivalent(&e.key))?;
        set[pos..].rotate_left(1);
        set.last().map(|e| Arc::clone(&e.shape))
    }

    fn insert(&mut self, hash: u64, key: ShapeCacheKey, shape: Arc<crate::view::glyph::LineShape>) {
        let bytes = core::mem::size_of::<ShapeCacheEntry>()
            + key.text.len()
            + shape.glyphs.len() * core::mem::size_of::<crate::view::glyph::ShapedGlyph>();
        let index = self.set_index(hash);
        if self.sets[index].len() >= SHAPE_CACHE_WAYS {
            self.evict_front(index);
        }
        self.sets[index].push(ShapeCacheEntry {
            hash,
            key,
            shape,
            bytes,
        });
        self.len += 1;
        self.bytes += bytes;
        while self.bytes > self.max_bytes && self.len > 1 {
            let index = self.cursor % self.sets.len();
            self.cursor = self.cursor.wrapping_add(1);
            if !self.sets[index].is_empty() {
                self.evict_front(index);
            }
        }
    }

    fn evict_front(&mut self, index: usize) {
        let evicted = self.sets[index].remove(0);
        self.len -= 1;
        self.bytes -= evicted.bytes;
    }

    fn clear(&mut self) {
        self.sets.iter_mut().for_each(Vec::clear);
        self.len = 0;
        self.bytes = 0;
    }
}

/// Shaped-line cache and raster scale resource.
#[derive(Resource)]
pub struct GlyphAtlas {
    /// Bumped whenever the shape cache clears.
    generation: AtlasGeneration,
    /// `None` disables caching.
    shape_cache: Option<ShapeCache>,
    raster_scale: f32,
    shape_by_word: bool,
}

impl Default for GlyphAtlas {
    fn default() -> Self {
        Self::with_capacity(NonZeroUsize::new(DEFAULT_SHAPE_CACHE_CAPACITY))
    }
}

impl GlyphAtlas {
    /// Bumped whenever the shape cache clears; compare against a stored value
    /// to know when cached shapes must be rebuilt.
    pub fn generation(&self) -> AtlasGeneration {
        self.generation
    }

    /// Construct a [`GlyphAtlas`] with the default cache capacity.
    pub fn new() -> Self {
        Self::default()
    }

    /// Construct a [`GlyphAtlas`] with a custom shape-cache capacity (`None` disables caching).
    pub fn with_capacity(shape_cache_capacity: Option<NonZeroUsize>) -> Self {
        Self::with_limits(shape_cache_capacity, DEFAULT_SHAPE_CACHE_BYTES)
    }

    /// Construct a [`GlyphAtlas`] whose shape cache holds at most
    /// `shape_cache_capacity` lines (`None` disables caching) and roughly
    /// `shape_cache_bytes` bytes.
    pub fn with_limits(
        shape_cache_capacity: Option<NonZeroUsize>,
        shape_cache_bytes: usize,
    ) -> Self {
        Self {
            generation: AtlasGeneration(0),
            shape_cache: shape_cache_capacity
                .map(|capacity| ShapeCache::new(capacity.get(), shape_cache_bytes)),
            raster_scale: DEFAULT_RASTER_SCALE,
            shape_by_word: true,
        }
    }

    /// Whether ASCII lines are shaped word by word on a cache miss (the default).
    ///
    /// Each word (with the spaces after it) is cached on its own, so editing
    /// one word of a line reshapes only that word. The glyphs match shaping the
    /// whole line for monospaced fonts. Views with explicit `font_features` or
    /// `font_variations` always shape whole lines; disable this for fonts that
    /// kern or substitute across a space.
    pub fn shape_by_word(&self) -> bool {
        self.shape_by_word
    }

    /// See [`shape_by_word`](Self::shape_by_word).
    pub fn set_shape_by_word(&mut self, enabled: bool) {
        self.shape_by_word = enabled;
    }

    /// Clear the shaped-line cache and bump `generation`.
    pub fn clear(&mut self) {
        if let Some(cache) = &mut self.shape_cache {
            cache.clear();
        }
        self.generation.0 += 1;
    }

    /// Current glyph rasterization scale.
    pub fn raster_scale(&self) -> f32 {
        self.raster_scale
    }

    /// Set the rasterization scale and invalidate cached shapes when changed.
    pub fn set_raster_scale(&mut self, scale: f32) -> Result<(), InvalidRasterScaleError> {
        if !scale.is_finite() || scale <= 0.0 {
            return Err(InvalidRasterScaleError::NonPositiveOrNonFinite { scale });
        }
        if (self.raster_scale - scale).abs() < f32::EPSILON {
            return Ok(());
        }
        self.raster_scale = scale;
        self.clear();
        Ok(())
    }
}

/// System set containing every [`GlyphAtlas`] maintenance system (raster-scale
/// sync, shape-cache invalidation on font asset changes).
///
/// Ordered after Bevy's `load_font_assets_into_font_collection`, the
/// `ComputedUiRenderTargetInfo` propagation and asset events, and before
/// [`TextLayoutSystems`](crate::view::TextLayoutSystems), so layout always sees
/// an up-to-date atlas. Order systems that depend on the atlas scale after it.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct GlyphAtlasSystems;

/// Initializes [`GlyphAtlas`], [`ShapingScratch`], and [`SolidQuadTexture`],
/// keeps the raster scale synced to the UI render targets' scale factors, and
/// invalidates cached shapes on font asset changes.
///
/// Like Bevy's own text-consuming plugins this does not own the text resources
/// (`TextPipeline`, `FontAtlasSet`, `FontCx`, ...): it requires
/// [`TextPlugin`](bevy::text::TextPlugin) (and thus `AssetPlugin` /
/// `ImagePlugin`, as in `DefaultPlugins`) to be added **before** it.
///
/// # Panics
///
/// Panics if `TextPlugin` has not been added.
pub struct GlyphAtlasPlugin;

impl Plugin for GlyphAtlasPlugin {
    fn build(&self, app: &mut App) {
        assert!(
            app.is_plugin_added::<bevy::text::TextPlugin>(),
            "GlyphAtlasPlugin requires `bevy::text::TextPlugin` (included in `DefaultPlugins`); \
             add it before `GlyphAtlasPlugin` / `InstancedTextPlugins`"
        );

        let solid = {
            let mut images = app.world_mut().get_resource_mut::<Assets<Image>>().expect(
                "GlyphAtlasPlugin requires `Assets<Image>` (add `ImagePlugin` / `DefaultPlugins`)",
            );
            SolidQuadTexture::new(&mut images)
        };

        app.register_type::<SolidQuadTexture>()
            .register_type::<UvRect>()
            .init_resource::<GlyphAtlas>()
            .init_resource::<ShapingScratch>()
            .insert_resource(solid)
            .configure_sets(
                PostUpdate,
                GlyphAtlasSystems
                    .after(bevy::asset::AssetEventSystems)
                    .after(bevy::app::PropagateSet::<ComputedUiRenderTargetInfo>::default())
                    .after(bevy::text::load_font_assets_into_font_collection)
                    .before(crate::view::TextLayoutSystems),
            )
            .add_systems(
                PostUpdate,
                (sync_atlas_scale, invalidate_shape_cache_on_font_change).in_set(GlyphAtlasSystems),
            );
    }
}

/// Raster scale for the shared atlas: the largest scale factor among the UI
/// render targets of all text views. The atlas (and its shape cache) is a single
/// shared resource, so one scale must serve every view; taking the maximum keeps
/// glyphs sharp on the densest target (lower-density targets just downsample).
/// Derived from `ComputedUiRenderTargetInfo`, the same per-node source layout
/// uses, rather than reading `Window` / `PrimaryWindow`. With no text views the
/// scale is left untouched.
fn sync_atlas_scale(
    mut atlas: ResMut<GlyphAtlas>,
    targets: Query<&ComputedUiRenderTargetInfo, With<crate::view::DisplayLayout>>,
) {
    let Some(scale) = targets
        .iter()
        .map(ComputedUiRenderTargetInfo::scale_factor)
        .max_by(f32::total_cmp)
    else {
        return;
    };
    // Compare first: `set_raster_scale` goes through `DerefMut`, which would flag
    // the atlas as changed every frame.
    if (atlas.raster_scale() - scale).abs() < f32::EPSILON {
        return;
    }
    if let Err(err) = atlas.set_raster_scale(scale) {
        warn!("ignoring invalid UI render target scale factor: {err}");
    }
}

/// Drop cached shapes whenever any `Font` asset loads or reloads so stale
/// glyphs / advances do not linger across asset events.
fn invalidate_shape_cache_on_font_change(
    mut font_events: MessageReader<AssetEvent<Font>>,
    mut atlas: ResMut<GlyphAtlas>,
) {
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

/// Words of `text`, each with the spaces that follow it, and their byte offsets.
fn words_with_trailing_spaces(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let bytes = text.as_bytes();
    let mut start = 0;
    core::iter::from_fn(move || {
        if start >= bytes.len() {
            return None;
        }
        let word_start = start;
        let mut end = start;
        while end < bytes.len() && bytes[end] != b' ' {
            end += 1;
        }
        while end < bytes.len() && bytes[end] == b' ' {
            end += 1;
        }
        start = end;
        Some((word_start, &text[word_start..end]))
    })
}

/// Lines worth shaping word by word: plain ASCII with at least two words.
fn is_word_splittable(text: &str) -> bool {
    text.is_ascii()
        && !text.contains(['\t', '\n', '\r'])
        && words_with_trailing_spaces(text).nth(1).is_some()
}

mod shaping {
    use super::*;
    use crate::view::glyph::{LineShape, RowByte, ShapedGlyph};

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
            self.shape_line_with_source(
                text,
                font_size,
                &source,
                FontStyleFlags::default(),
                &ShapeSettings::default(),
                env,
            )
        }

        /// Shape a single line with an arbitrary [`FontSource`] and style flags,
        /// returning a cached `Arc<LineShape>` or an empty uncached fallback if the
        /// font asset is still loading. Logs unexpected pipeline errors.
        pub fn shape_line_with_source(
            &mut self,
            text: &str,
            font_size: f32,
            font_source: &FontSource,
            style: FontStyleFlags,
            settings: &ShapeSettings,
            env: &mut TextPipelineEnv<'_>,
        ) -> Arc<LineShape> {
            match self.try_shape_line_with_source(
                text,
                font_size,
                font_source,
                style,
                settings,
                env,
            ) {
                Ok(shape) => shape,
                Err(ShapeLineError::FontNotLoaded | ShapeLineError::InvalidFontSize(_)) => {
                    Arc::new(LineShape {
                        decoration: None,
                        glyphs: Vec::new(),
                        width: 0.0,
                        advance: 0.0,
                        font_size,
                    })
                }
                Err(err) => {
                    warn!("shape_line_with_source failed: {err}");
                    Arc::new(LineShape {
                        decoration: None,
                        glyphs: Vec::new(),
                        width: 0.0,
                        advance: 0.0,
                        font_size,
                    })
                }
            }
        }

        /// Shape a single line with explicit [`ShapeLineError`] reporting instead of
        /// silently falling back to an empty line.
        pub fn try_shape_line_with_source(
            &mut self,
            text: &str,
            font_size: f32,
            font_source: &FontSource,
            style: FontStyleFlags,
            settings: &ShapeSettings,
            env: &mut TextPipelineEnv<'_>,
        ) -> Result<Arc<LineShape>, ShapeLineError> {
            let font_size =
                sanitize_font_px(font_size).ok_or(ShapeLineError::InvalidFontSize(font_size))?;
            let lookup = ShapeCacheKeyRef {
                text,
                font_size: FloatOrd(font_size),
                font_source,
                style,
                settings,
            };

            let hash = ShapeCache::hash_of(&lookup);
            if let Some(cache) = &mut self.shape_cache
                && let Some(cached) = cache.get(&lookup, hash)
            {
                return Ok(cached);
            }

            // Explicit OpenType features or variations may form ligatures or
            // contextual forms across spaces, so they keep whole-line shaping.
            let word_safe = settings.font_features == FontFeatures::default()
                && settings.font_variations == FontVariations::default();
            let shape = if self.shape_by_word && word_safe && is_word_splittable(text) {
                self.shape_words(text, font_size, font_source, style, settings, env)?
            } else {
                self.drive_pipeline(text, font_size, font_source, style, settings, env)?
            };

            let shape = Arc::new(shape);
            if let Some(cache) = &mut self.shape_cache {
                cache.insert(
                    hash,
                    ShapeCacheKey {
                        text: Arc::from(text),
                        font_size: FloatOrd(font_size),
                        font_source: FontSourceKey::from_source(font_source),
                        style,
                        settings: settings.clone(),
                    },
                    Arc::clone(&shape),
                );
            }
            Ok(shape)
        }

        /// Shape `text` as consecutive words, each through the shape cache, and
        /// join the results.
        fn shape_words(
            &mut self,
            text: &str,
            font_size: f32,
            font_source: &FontSource,
            style: FontStyleFlags,
            settings: &ShapeSettings,
            env: &mut TextPipelineEnv<'_>,
        ) -> Result<LineShape, ShapeLineError> {
            let mut glyphs = Vec::new();
            let mut advance = 0.0;
            let mut decoration = None;
            for (start, word) in words_with_trailing_spaces(text) {
                let shape = self.try_shape_line_with_source(
                    word,
                    font_size,
                    font_source,
                    style,
                    settings,
                    env,
                )?;
                decoration = decoration.or(shape.decoration);
                glyphs.extend(shape.glyphs.iter().map(|glyph| ShapedGlyph {
                    x: glyph.x + advance,
                    byte_index: RowByte(glyph.byte_index.0 + start),
                    ..*glyph
                }));
                advance += shape.advance;
            }
            let scale = self.raster_scale;
            Ok(LineShape {
                decoration,
                glyphs,
                width: (advance * scale).ceil() / scale,
                font_size,
                advance,
            })
        }

        /// Drive Bevy's `TextPipeline` for a single span and extract exact
        /// cluster byte offsets from `env.scratch.computed.buffer()` (`parley::Layout`).
        fn drive_pipeline(
            &mut self,
            text: &str,
            font_size: f32,
            font_source: &FontSource,
            style: FontStyleFlags,
            settings: &ShapeSettings,
            env: &mut TextPipelineEnv<'_>,
        ) -> Result<LineShape, ShapeLineError> {
            if text.is_empty() {
                return Ok(LineShape {
                    decoration: None,
                    glyphs: Vec::new(),
                    width: 0.0,
                    advance: 0.0,
                    font_size,
                });
            }

            if !all_font_handles_loaded(font_source, env.fonts) {
                return Err(ShapeLineError::FontNotLoaded);
            }

            let scale = self.raster_scale;
            let mut text_font = TextFont {
                font: font_source.clone(),
                font_size: FontSize::Px(font_size),
                weight: settings.weight,
                width: settings.width(),
                style: settings.style,
                font_smoothing: settings.smoothing,
                font_features: settings.font_features.clone(),
                font_variations: settings.font_variations.clone(),
            };
            if style.bold {
                text_font.weight = settings.weight.max(bevy::text::FontWeight::BOLD);
            }
            if style.italic && settings.style == bevy::text::FontStyle::Normal {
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
                    letter_spacing: LetterSpacing::Px(settings.letter_spacing_px()),
                },
            ));

            let scratch = &mut *env.scratch;

            env.text_pipeline.update_buffer(
                env.fonts,
                spans,
                LineBreak::NoWrap,
                Justify::Left,
                TextBounds::UNBOUNDED,
                scale,
                &mut scratch.computed,
                env.font_cx,
                env.layout_cx,
                Vec2::ZERO,
                env.rem_size,
            )?;

            env.text_pipeline.update_text_layout_info(
                &mut scratch.layout_info,
                env.font_atlas_set,
                env.images,
                &mut scratch.computed,
                env.scale_cx,
                TextBounds::UNBOUNDED,
                Justify::Left,
                settings.hinting,
            )?;

            let mut cluster_byte_starts: Vec<usize> =
                Vec::with_capacity(scratch.layout_info.glyphs.len());
            let mut decoration: Option<crate::view::DecorationMetrics> = None;
            for line in scratch.computed.buffer().lines() {
                let mut last_run_range: Option<core::ops::Range<usize>> = None;
                let mut run_glyph_cursor = 0usize;
                for item in line.items() {
                    if let parley::PositionedLayoutItem::GlyphRun(glyph_run) = item {
                        let run = glyph_run.run();
                        if decoration.is_none() {
                            let m = run.metrics();
                            let inv = 1.0 / scale;
                            decoration = Some(crate::view::DecorationMetrics {
                                underline_offset: m.underline_offset * inv,
                                underline_size: m.underline_size * inv,
                                strikethrough_offset: m.strikethrough_offset * inv,
                                strikethrough_size: m.strikethrough_size * inv,
                            });
                        }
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
            let mut glyphs: Vec<ShapedGlyph> = Vec::with_capacity(scratch.layout_info.glyphs.len());
            let mut tex_dims: Vec<(AssetId<Image>, Vec2)> = Vec::new();

            for (gi, g) in scratch.layout_info.glyphs.iter().enumerate() {
                let atlas = &g.atlas_info;
                let dims = if let Some(&(_, dims)) =
                    tex_dims.iter().find(|&&(id, _)| id == atlas.texture)
                {
                    dims
                } else {
                    let img = env
                        .images
                        .get(atlas.texture)
                        .ok_or(ShapeLineError::MissingAtlasImage(atlas.texture))?;
                    let s = img.size();
                    let dims = Vec2::new(s.x as f32, s.y as f32);
                    tex_dims.push((atlas.texture, dims));
                    dims
                };
                let rect = atlas.rect;
                let size_phys = rect.size();
                // Recover pen origin in logical px from baked center position.
                let pen_phys = g.position - size_phys / 2.0 - atlas.offset;
                let pen_x_logical = pen_phys.x * inv;

                let info = GlyphInfo {
                    uv: UvRect {
                        min: Vec2::new(rect.min.x / dims.x, rect.min.y / dims.y),
                        max: Vec2::new(rect.max.x / dims.x, rect.max.y / dims.y),
                    },
                    size: size_phys * inv,
                    // Bevy offset = (left, -top); the crate wants (left, top).
                    offset: Vec2::new(atlas.offset.x * inv, -atlas.offset.y * inv),
                    is_alpha_mask: atlas.is_alpha_mask,
                };

                let byte_index = cluster_byte_starts
                    .get(gi)
                    .copied()
                    .unwrap_or(text.len())
                    .min(text.len());

                glyphs.push(ShapedGlyph {
                    x: pen_x_logical,
                    byte_index: RowByte(byte_index),
                    atlas_entry: GlyphAtlasEntry {
                        texture: atlas.texture,
                        info,
                    },
                });
            }

            let width = scratch.layout_info.size.x * inv;
            let advance = scratch.computed.buffer().full_width() * inv;

            Ok(LineShape {
                glyphs,
                width,
                font_size,
                decoration,
                advance,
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
            let images = Assets::<Image>::default();
            let atlas = GlyphAtlas::new();
            world.insert_resource(images);
            world.insert_resource(Assets::<Font>::default());
            world.insert_resource(TextPipeline::default());
            world.insert_resource(FontAtlasSet::default());
            world.insert_resource(FontCx::default());
            world.insert_resource(LayoutCx::default());
            world.insert_resource(ScaleCx::default());
            world.insert_resource(RemSize::default());
            world.insert_resource(ShapingScratch::default());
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
            self.shape_line_with(
                text,
                font_size,
                font,
                FontStyleFlags::default(),
                &ShapeSettings::default(),
            )
        }

        pub fn shape_line_with(
            &mut self,
            text: &str,
            font_size: f32,
            font: &Handle<Font>,
            flags: FontStyleFlags,
            settings: &ShapeSettings,
        ) -> Arc<crate::view::glyph::LineShape> {
            let mut pipeline = self.world.remove_resource::<TextPipeline>().unwrap();
            let mut atlas_set = self.world.remove_resource::<FontAtlasSet>().unwrap();
            let mut font_cx = self.world.remove_resource::<FontCx>().unwrap();
            let mut layout_cx = self.world.remove_resource::<LayoutCx>().unwrap();
            let mut scale_cx = self.world.remove_resource::<ScaleCx>().unwrap();
            let fonts = self.world.remove_resource::<Assets<Font>>().unwrap();
            let mut images = self.world.remove_resource::<Assets<Image>>().unwrap();
            let rem_size = *self.world.resource::<RemSize>();
            let mut scratch = self.world.remove_resource::<ShapingScratch>().unwrap();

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
                    scratch: &mut scratch,
                };
                self.atlas.shape_line_with_source(
                    text,
                    font_size,
                    &FontSource::Handle(font.clone()),
                    flags,
                    settings,
                    &mut env,
                )
            };

            self.world.insert_resource(pipeline);
            self.world.insert_resource(atlas_set);
            self.world.insert_resource(font_cx);
            self.world.insert_resource(layout_cx);
            self.world.insert_resource(scale_cx);
            self.world.insert_resource(fonts);
            self.world.insert_resource(images);
            self.world.insert_resource(scratch);
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FloatOrd, FontSource, FontSourceKey, SHAPE_CACHE_WAYS, ShapeCache, ShapeCacheEntry,
        ShapeCacheKey, ShapeCacheKeyRef,
    };

    fn cache_key(text: &str) -> ShapeCacheKey {
        ShapeCacheKey {
            text: Arc::from(text),
            font_size: FloatOrd(14.0),
            font_source: FontSourceKey::from_source(&FontSource::default()),
            style: FontStyleFlags::default(),
            settings: ShapeSettings::default(),
        }
    }

    fn lookup<'a>(
        text: &'a str,
        settings: &'a ShapeSettings,
        source: &'a FontSource,
    ) -> ShapeCacheKeyRef<'a> {
        ShapeCacheKeyRef {
            text,
            font_size: FloatOrd(14.0),
            font_source: source,
            style: FontStyleFlags::default(),
            settings,
        }
    }

    fn empty_shape() -> Arc<crate::view::glyph::LineShape> {
        Arc::new(crate::view::glyph::LineShape {
            decoration: None,
            glyphs: Vec::new(),
            width: 0.0,
            advance: 0.0,
            font_size: 14.0,
        })
    }

    #[test]
    fn shape_cache_evicts_least_recently_used_within_a_set() {
        let settings = ShapeSettings::default();
        let source = FontSource::default();
        // Capacity of one set: eviction order is easy to follow.
        let mut cache = ShapeCache::new(SHAPE_CACHE_WAYS, usize::MAX);
        let texts: Vec<String> = (0..SHAPE_CACHE_WAYS).map(|i| format!("line {i}")).collect();
        let hit = |cache: &mut ShapeCache, text: &str| {
            let l = lookup(text, &settings, &source);
            let hash = ShapeCache::hash_of(&l);
            cache.get(&l, hash).is_some()
        };
        for text in &texts {
            let hash = ShapeCache::hash_of(&lookup(text, &settings, &source));
            cache.insert(hash, cache_key(text), empty_shape());
        }
        assert!(hit(&mut cache, &texts[0]), "oldest entry is still cached");
        let hash = ShapeCache::hash_of(&lookup("newcomer", &settings, &source));
        cache.insert(hash, cache_key("newcomer"), empty_shape());
        assert!(hit(&mut cache, &texts[0]), "a hit refreshes the entry");
        assert!(
            !hit(&mut cache, &texts[1]),
            "the least recently used entry is evicted"
        );
        assert!(hit(&mut cache, "newcomer"));
        assert_eq!(cache.len, SHAPE_CACHE_WAYS);
    }

    #[test]
    fn shape_cache_is_bounded_by_bytes() {
        let settings = ShapeSettings::default();
        let source = FontSource::default();
        let mut cache = ShapeCache::new(1024, 4 * core::mem::size_of::<ShapeCacheEntry>() + 64);
        for i in 0..100 {
            let text = format!("l{i}");
            let hash = ShapeCache::hash_of(&lookup(&text, &settings, &source));
            cache.insert(hash, cache_key(&text), empty_shape());
        }
        assert!(cache.len <= 5, "{} entries kept", cache.len);
        assert!(cache.bytes <= cache.max_bytes + core::mem::size_of::<ShapeCacheEntry>() + 8);
    }
    use super::test_support::HeadlessTextEnv;
    use super::{FontStyleFlags, InvalidRasterScaleError, ShapeLineError, ShapeSettings, TextFont};
    use bevy::platform::sync::Arc;
    use bevy::text::{
        FontFeatureTag, FontFeatures, FontHinting, FontSmoothing, FontStyle, FontVariationTag,
        FontVariations, FontWeight, FontWidth, LetterSpacing, RemSize,
    };

    fn settings(
        font: TextFont,
        ls: Option<LetterSpacing>,
        h: Option<FontHinting>,
    ) -> ShapeSettings {
        ShapeSettings::from_view(&font, ls.as_ref(), h.as_ref(), RemSize::default())
    }

    #[test]
    fn every_shape_setting_participates_in_cache_key() {
        let mut env = HeadlessTextEnv::new();
        let bytes = include_bytes!("../../../examples/assets/fonts/FiraMono-Regular.ttf");
        let handle = env.add_font(bytes.to_vec());
        let flags = FontStyleFlags::default();
        let base = settings(TextFont::default(), None, None);
        let first = env.shape_line_with("cache", 16.0, &handle, flags, &base);
        let again = env.shape_line_with("cache", 16.0, &handle, flags, &base.clone());
        assert!(
            Arc::ptr_eq(&first, &again),
            "equal settings must hit the cache"
        );

        let variants = [
            settings(
                TextFont {
                    weight: FontWeight::BOLD,
                    ..Default::default()
                },
                None,
                None,
            ),
            settings(
                TextFont {
                    width: FontWidth(0.75),
                    ..Default::default()
                },
                None,
                None,
            ),
            settings(
                TextFont {
                    style: FontStyle::Italic,
                    ..Default::default()
                },
                None,
                None,
            ),
            settings(
                TextFont {
                    font_features: FontFeatures::builder()
                        .enable(FontFeatureTag::STANDARD_LIGATURES)
                        .build(),
                    ..Default::default()
                },
                None,
                None,
            ),
            settings(
                TextFont {
                    font_variations: FontVariations::builder()
                        .set(FontVariationTag::new(b"wght"), 700.0)
                        .build(),
                    ..Default::default()
                },
                None,
                None,
            ),
            settings(TextFont::default(), Some(LetterSpacing::Px(2.0)), None),
            settings(TextFont::default(), None, Some(FontHinting::Enabled)),
            settings(
                TextFont {
                    font_smoothing: FontSmoothing::None,
                    ..Default::default()
                },
                None,
                None,
            ),
        ];
        for (i, v) in variants.iter().enumerate() {
            assert_ne!(v, &base, "variant {i} must differ from base");
            let shaped = env.shape_line_with("cache", 16.0, &handle, flags, v);
            assert!(!Arc::ptr_eq(&first, &shaped), "variant {i} must re-shape");
        }
    }

    #[test]
    fn letter_spacing_increases_advances_and_rem_resolves() {
        let mut env = HeadlessTextEnv::new();
        let bytes = include_bytes!("../../../examples/assets/fonts/FiraMono-Regular.ttf");
        let handle = env.add_font(bytes.to_vec());
        let flags = FontStyleFlags::default();
        let plain = env.shape_line_with(
            "abcd",
            16.0,
            &handle,
            flags,
            &settings(TextFont::default(), None, None),
        );
        let spaced = env.shape_line_with(
            "abcd",
            16.0,
            &handle,
            flags,
            &settings(TextFont::default(), Some(LetterSpacing::Px(3.0)), None),
        );
        assert!(
            spaced.width > plain.width + 8.0,
            "{} vs {}",
            spaced.width,
            plain.width
        );
        let xs: Vec<f32> = spaced.glyphs.iter().map(|g| g.x).collect();
        let xp: Vec<f32> = plain.glyphs.iter().map(|g| g.x).collect();
        assert!((xs[1] - xp[1] - 3.0).abs() < 0.5);

        let rem = ShapeSettings::from_view(
            &TextFont::default(),
            Some(&LetterSpacing::Rem(0.5)),
            None,
            RemSize(20.0),
        );
        assert_eq!(rem.letter_spacing_px(), 10.0);
    }

    #[test]
    fn span_flags_layer_on_view_weight_and_style() {
        let mut env = HeadlessTextEnv::new();
        let bytes = include_bytes!("../../../examples/assets/fonts/FiraMono-Regular.ttf");
        let handle = env.add_font(bytes.to_vec());
        let s = settings(
            TextFont {
                weight: FontWeight(900),
                ..Default::default()
            },
            None,
            None,
        );
        let plain = env.shape_line_with("ab", 16.0, &handle, FontStyleFlags::default(), &s);
        let bold = env.shape_line_with(
            "ab",
            16.0,
            &handle,
            FontStyleFlags {
                bold: true,
                italic: false,
            },
            &s,
        );
        let italic = env.shape_line_with(
            "ab",
            16.0,
            &handle,
            FontStyleFlags {
                bold: false,
                italic: true,
            },
            &s,
        );
        assert!(!Arc::ptr_eq(&plain, &bold));
        assert!(!Arc::ptr_eq(&plain, &italic));
        assert_eq!(s.weight, FontWeight(900));
        assert_eq!(s.width(), FontWidth::NORMAL);
    }

    #[test]
    fn shapes_asset_font_to_glyphs_headless() {
        let mut env = HeadlessTextEnv::new();
        let bytes = include_bytes!("../../../examples/assets/fonts/FiraMono-Regular.ttf");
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
        let bytes = include_bytes!("../../../examples/assets/fonts/FiraMono-Regular.ttf");
        let handle = env.add_font(bytes.to_vec());

        // "▶ a→b" has 3-byte symbols before ASCII; byte indices must match source UTF-8 boundaries.
        let text = "▶ a→b";
        let shape = env.shape_line(text, 16.0, &handle);
        assert!(!shape.glyphs.is_empty());
        for g in &shape.glyphs {
            assert!(
                text.is_char_boundary(g.byte_index.0),
                "glyph byte_index {} is not a UTF-8 boundary in {:?}",
                g.byte_index.0,
                text
            );
        }
        assert_eq!(shape.glyphs.first().map(|g| g.byte_index.0), Some(0));
        assert_eq!(
            shape.glyphs.last().map(|g| g.byte_index.0),
            Some(text.len() - 1)
        );
    }

    #[test]
    fn font_asset_modified_invalidates_shape_cache() {
        use bevy::asset::AssetEvent;
        use bevy::prelude::{App, AssetId, Assets, MessageWriter, PostUpdate, Update};
        use bevy::text::Font;

        let mut env = HeadlessTextEnv::new();
        let bytes = include_bytes!("../../../examples/assets/fonts/FiraMono-Regular.ttf");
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

    #[test]
    fn set_raster_scale_rejects_invalid_values() {
        let mut atlas = super::GlyphAtlas::new();
        assert_eq!(
            atlas.set_raster_scale(0.0),
            Err(InvalidRasterScaleError::NonPositiveOrNonFinite { scale: 0.0 })
        );
        assert_eq!(
            atlas.set_raster_scale(-1.0),
            Err(InvalidRasterScaleError::NonPositiveOrNonFinite { scale: -1.0 })
        );
        assert!(matches!(
            atlas.set_raster_scale(f32::NAN),
            Err(InvalidRasterScaleError::NonPositiveOrNonFinite { .. })
        ));
    }

    #[test]
    #[should_panic(expected = "requires `bevy::text::TextPlugin`")]
    fn plugin_panics_without_text_plugin() {
        let mut app = bevy::prelude::App::new();
        app.add_plugins(super::GlyphAtlasPlugin);
    }

    #[test]
    fn atlas_scale_follows_max_render_target_scale() {
        use bevy::ecs::system::RunSystemOnce;
        use bevy::ui::ComputedUiRenderTargetInfo;

        let mut world = bevy::prelude::World::new();
        world.insert_resource(super::GlyphAtlas::new());
        // Fields are `pub(crate)` in bevy_ui; set the scale through reflection.
        let info = |scale_factor: f32| {
            use bevy::reflect::{PartialReflect, structs::Struct};
            let mut info = ComputedUiRenderTargetInfo::default();
            info.field_mut("scale_factor")
                .unwrap()
                .apply(scale_factor.as_partial_reflect());
            info
        };
        world.spawn((crate::view::DisplayLayout::default(), info(1.0)));
        world.spawn((crate::view::DisplayLayout::default(), info(3.0)));
        world.run_system_once(super::sync_atlas_scale).unwrap();
        assert_eq!(world.resource::<super::GlyphAtlas>().raster_scale(), 3.0);
    }

    #[test]
    fn solid_quad_texture_is_white_square() {
        let mut images = bevy::prelude::Assets::<bevy::prelude::Image>::default();
        let solid = super::SolidQuadTexture::new(&mut images);
        let image = images.get(&solid.texture).unwrap();
        assert_eq!(image.width(), super::SOLID_TEXTURE_SIZE);
        assert_eq!(image.height(), super::SOLID_TEXTURE_SIZE);
        assert!(image.data.as_ref().unwrap().iter().all(|&b| b == 255));
    }

    #[test]
    fn unloaded_font_returns_typed_pending_error() {
        let mut env = HeadlessTextEnv::new();
        let unloaded = bevy::asset::Handle::default();
        let mut pipeline = env
            .world
            .remove_resource::<bevy::text::TextPipeline>()
            .unwrap();
        let mut atlas_set = env
            .world
            .remove_resource::<bevy::text::FontAtlasSet>()
            .unwrap();
        let mut font_cx = env.world.remove_resource::<bevy::text::FontCx>().unwrap();
        let mut layout_cx = env.world.remove_resource::<bevy::text::LayoutCx>().unwrap();
        let mut scale_cx = env.world.remove_resource::<bevy::text::ScaleCx>().unwrap();
        let fonts = env
            .world
            .remove_resource::<bevy::prelude::Assets<bevy::text::Font>>()
            .unwrap();
        let mut images = env
            .world
            .remove_resource::<bevy::prelude::Assets<bevy::prelude::Image>>()
            .unwrap();
        let rem_size = *env.world.resource::<bevy::text::RemSize>();
        let mut scratch = env
            .world
            .remove_resource::<super::ShapingScratch>()
            .unwrap();

        let err = {
            let mut p_env = super::TextPipelineEnv {
                text_pipeline: &mut pipeline,
                font_atlas_set: &mut atlas_set,
                font_cx: &mut font_cx,
                layout_cx: &mut layout_cx,
                scale_cx: &mut scale_cx,
                fonts: &fonts,
                images: &mut images,
                rem_size,
                scratch: &mut scratch,
            };
            env.atlas
                .try_shape_line_with_source(
                    "hi",
                    16.0,
                    &bevy::text::FontSource::Handle(unloaded),
                    super::FontStyleFlags::default(),
                    &super::ShapeSettings::default(),
                    &mut p_env,
                )
                .unwrap_err()
        };
        assert!(matches!(err, ShapeLineError::FontNotLoaded));
    }

    fn font_size_env() -> (HeadlessTextEnv, bevy::prelude::Handle<bevy::text::Font>) {
        let mut env = HeadlessTextEnv::new();
        let bytes = include_bytes!("../../../examples/assets/fonts/FiraMono-Regular.ttf");
        let handle = env.add_font(bytes.to_vec());
        (env, handle)
    }

    #[test]
    fn non_finite_and_non_positive_font_sizes_shape_to_nothing() {
        let (mut env, handle) = font_size_env();
        for size in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN, 0.0, -4.0] {
            let shape = env.shape_line("abc", size, &handle);
            assert!(shape.glyphs.is_empty(), "size {size}");
            assert_eq!(shape.width, 0.0);
        }
    }

    #[test]
    fn huge_font_sizes_are_clamped() {
        let (mut env, handle) = font_size_env();
        let capped = env.shape_line("ab", crate::view::font::MAX_FONT_SIZE_PX, &handle);
        for size in [1.0e5, 1.0e6, f32::MAX] {
            let shape = env.shape_line("ab", size, &handle);
            assert_eq!(shape.glyphs.len(), 2, "size {size}");
            assert_eq!(shape.font_size, crate::view::font::MAX_FONT_SIZE_PX);
            assert_eq!(shape.width, capped.width);
        }
    }

    #[test]
    fn word_shaping_matches_whole_line_shaping() {
        let mut env = HeadlessTextEnv::new();
        let flags = FontStyleFlags::default();
        let settings = ShapeSettings::default();
        let regular = env.add_font(
            include_bytes!("../../../examples/assets/fonts/FiraMono-Regular.ttf").to_vec(),
        );
        let medium = env.add_font(
            include_bytes!("../../../examples/assets/fonts/FiraMono-Medium.ttf").to_vec(),
        );
        let lines = [
            "the quick brown fox jumps over the lazy dog",
            "  leading,  double  spaces and trailing ones   ",
            "fn main() { println!(\"hi\"); } // -> => != == <= >= :: ... www",
            "a b",
            "label 0001 value 0042",
            "AVATAR To Ty Wa . , ; : ! ? ' \" ( ) [ ] { } / \\ | - _ + * & ^ % $ # @ ~ `",
        ];
        for font in [&regular, &medium] {
            for line in lines {
                env.atlas.clear();
                env.atlas.set_shape_by_word(false);
                let whole = env.shape_line_with(line, 15.0, font, flags, &settings);
                env.atlas.clear();
                env.atlas.set_shape_by_word(true);
                let joined = env.shape_line_with(line, 15.0, font, flags, &settings);
                assert_eq!(whole.glyphs.len(), joined.glyphs.len(), "{line:?}");
                assert!(
                    (whole.width - joined.width).abs() < 1e-3,
                    "{line:?}: {} vs {}",
                    whole.width,
                    joined.width
                );
                for (a, b) in whole.glyphs.iter().zip(&joined.glyphs) {
                    assert!((a.x - b.x).abs() < 1e-3, "{line:?}: {} vs {}", a.x, b.x);
                    assert_eq!(a.byte_index, b.byte_index, "{line:?}");
                    assert_eq!(a.atlas_entry, b.atlas_entry, "{line:?}");
                }
                assert_eq!(
                    whole.decoration.is_some(),
                    joined.decoration.is_some(),
                    "{line:?}"
                );
            }
        }
    }

    #[test]
    fn words_keep_their_trailing_spaces_and_offsets() {
        let words: Vec<_> = super::words_with_trailing_spaces("  ab  cd e").collect();
        assert_eq!(words, [(0, "  "), (2, "ab  "), (6, "cd "), (9, "e")]);
        assert!(!super::is_word_splittable("oneword"));
        assert!(!super::is_word_splittable("two words\there"));
        assert!(!super::is_word_splittable("two wörds"));
        assert!(super::is_word_splittable("two words"));
    }
}
