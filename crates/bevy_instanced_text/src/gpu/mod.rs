//! GPU text rendering via instanced draw calls and Bevy's shared glyph atlas.
//!
//! 1. **Glyph Atlas** — shapes lines and rasterizes glyphs by driving Bevy
//!    0.20's shared `TextPipeline` + `FontAtlasSet` (`parley`).
//! 2. **Instanced Rendering** — renders all visible glyphs per tier/texture
//!    via GPU instanced quads with cached vertex buffers and bind groups.

mod font_atlas;
mod pipeline;

use bevy::prelude::*;

pub(crate) use font_atlas::atlas_image_handle;
pub use font_atlas::{
    ATLAS_SIZE, BevyTextParams, DEFAULT_RASTER_SCALE, DEFAULT_SHAPE_CACHE_CAPACITY, GlyphAtlas,
    GlyphAtlasPlugin, GlyphInfo, GlyphKey, TextPipelineEnv,
};

pub use pipeline::InstancedTextRenderPlugin;

/// System condition: true once the glyph atlas resource exists.
pub fn atlas_ready(atlas: Option<Res<GlyphAtlas>>) -> bool {
    atlas.is_some()
}
