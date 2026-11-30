//! View primitives: generic text state, paint-ready layout, overlays, renderer.

pub mod bounds;
pub mod cursor;
pub mod font;
pub mod glyph;
pub mod measurement;
pub mod overlay;
pub mod pipeline;
pub mod plugin;
pub mod render;
pub mod text;
pub mod text_access;
pub mod text_style;

pub use bounds::{RowMetrics, RowMetricsParam, row_metrics, row_metrics_with_baseline};
pub use cursor::{AnchorPoint, BufferAnchorParam};
pub use font::{
    FontSizePx, FontSynthesis, MonoCellWidth, MonoFontFaces, font_size_px, font_size_px_with,
    resolve_line_height, resolve_line_height_with,
};
pub use pipeline::DisplayLayout;
pub use text_access::{LayoutProduceSet, visible_buffer_range};

pub use bevy::text::{TextBackgroundColor, TextColor};
pub use glyph::{ShapedLine, TextDecoration, TextFormat};
pub use overlay::{
    CornerRadii, RectOverlay, RowPosition, RowVertical, TextOverlays, TextUnderlays,
    for_each_row_in_buffer_span,
};
pub use plugin::{
    InstancedTextPlugin, InstancedTextPlugins, TextContentPlugin, TextViewBatchEntity,
    TextViewRenderSet,
};
pub use render::{BatchTransform, GlyphBatchComponent, GlyphInstance};
pub use text::{ContentMetrics, InstancedText, TextContent};
pub use text_style::{
    FormattedSpan, HiddenLines, LineStyles, TextBounds, fg, span, styled_line, styled_lines,
};
