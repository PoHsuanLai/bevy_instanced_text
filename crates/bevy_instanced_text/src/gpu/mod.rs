//! GPU text rendering via instanced draw calls and Bevy's shared glyph atlas.
//!
//! 1. **Glyph Atlas** — shapes lines and rasterizes glyphs by driving Bevy
//!    0.20's shared `TextPipeline` + `FontAtlasSet` (`parley`).
//! 2. **Instanced Rendering** — renders visible glyphs and overlays per tier
//!    and texture via GPU instanced quads with cached vertex buffers and bind groups.

mod font_atlas;
#[cfg(feature = "render")]
mod pipeline;

pub(crate) use font_atlas::atlas_image_handle;
pub use font_atlas::{
    AtlasGeneration, BevyTextParams, DEFAULT_RASTER_SCALE, DEFAULT_SHAPE_CACHE_CAPACITY,
    FontStyleFlags, GlyphAtlas, GlyphAtlasEntry, GlyphAtlasPlugin, GlyphAtlasSystems, GlyphInfo,
    InvalidRasterScaleError, SOLID_TEXTURE_SIZE, ShapeLineError, ShapingScratch, SolidQuadTexture,
    TextPipelineEnv, UvRect,
};

#[cfg(feature = "render")]
pub use pipeline::InstancedTextRenderPlugin;
