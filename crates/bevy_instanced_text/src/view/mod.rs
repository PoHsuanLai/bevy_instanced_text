//! View primitives: generic text state, paint-ready layout, overlays, and batching.

pub mod anchor;
pub mod display_layout;
pub mod font;
pub mod glyph;
pub mod layout_produce;
pub mod measurement;
pub mod overlay;
pub mod plugin;
pub mod render;
pub mod row_metrics;
pub mod text;
pub mod text_style;

pub use anchor::{AnchorPoint, AnchorPrecision, BufferAnchorParam, LineColumn};
pub use bevy::text::TextColor;
pub use display_layout::{DisplayLayout, TAB_WIDTH_CELLS};
pub use font::{
    BoldSynthesis, FontSizePx, FontSynthesis, ItalicSynthesis, MonoCellWidth, MonoFontFaces,
    font_size_px, font_size_px_with, resolve_line_height, resolve_line_height_with,
};
pub use glyph::{
    BufferLine, DisplayRow, LayoutRow, LineShape, RowByte, ShapedGlyph, SourceByte, StyledRun,
    TextDecoration, TextStyle,
};
pub use layout_produce::{TextLayoutSystems, ViewportScroll, visible_buffer_range};
pub use measurement::LayoutTuning;
pub use overlay::{
    CornerRadii, RowPosition, RowRect, RowSpanX, RowVertical, TextOverlays, TextUnderlays,
    for_each_row_in_buffer_span,
};
pub use plugin::{
    BatchOf, InstancedTextPlugin, InstancedTextPlugins, TextContentPlugin, TextViewBatches,
    TextViewRenderSystems,
};
pub use render::{
    BatchDrawData, BatchTier, FontFaces, GlyphBatch, PreparedBatch, TextBatchContext,
    TextQuadInstance, build_layout_glyph_batches, build_overlay_batches, build_text_batches,
};
pub use row_metrics::{
    RowMetrics, RowMetricsParam, ViewMetricsError, row_metrics, row_metrics_with_baseline,
};
pub use text::{ContentMetrics, InstancedText, TextContent};
pub use text_style::{
    FormattedSpan, HiddenLines, LineStyles, StyledLinesError, TextWrap, styled_line, styled_lines,
};
