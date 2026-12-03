//! View primitives: generic text state, paint-ready layout, and overlays.

pub mod anchor;
pub mod display_layout;
pub mod font;
pub mod glyph;
pub mod layout_produce;
mod line_index;
pub mod measurement;
pub mod overlay;
pub mod plugin;
pub(crate) mod preedit;
pub mod row_metrics;
pub mod text;
pub mod text_style;

pub use anchor::{AnchorPoint, AnchorPrecision, BufferAnchorParam, LineColumn};
pub use bevy::text::TextColor;
pub use display_layout::{
    DisplayLayout, TAB_WIDTH_CELLS, expand_tabs, line_width, line_x_at_byte, next_tab_stop,
    tab_expanded_columns, tab_stop_px,
};
#[allow(
    deprecated,
    reason = "re-exports the deprecated fixed-viewport helpers until 0.2"
)]
pub use font::{
    BoldSynthesis, FALLBACK_VIEWPORT, FontSizePx, FontSynthesis, ItalicSynthesis, MonoCellWidth,
    MonoFontFaces, RowBandMetrics, font_size_px, font_size_px_with, resolve_line_height,
    resolve_line_height_with, row_band_metrics,
};
pub use glyph::{
    BufferLine, DecorationMetrics, DisplayRow, LayoutRow, LineShape, RowByte, ShapedGlyph,
    SourceByte, StyledRun, TextDecoration, TextStyle, is_line_break_char, shaping_text,
    trim_line_end,
};
pub use layout_produce::{TextLayoutSystems, ViewportScroll, visible_buffer_range};
pub use measurement::LayoutTuning;
pub use overlay::{
    CornerRadii, RowPosition, RowRect, RowSpanX, RowVertical, SelectionUnderlays, TextOverlays,
    TextUnderlays, for_each_row_in_buffer_span,
};
pub use plugin::{InstancedTextPlugin, TextContentPlugin};
pub use preedit::caret_position;
#[allow(
    deprecated,
    reason = "re-exports the deprecated fixed-viewport helpers until 0.2"
)]
pub use row_metrics::{
    RowMetrics, RowMetricsParam, ViewMetricsError, row_metrics, row_metrics_with_baseline,
};
pub use text::{ContentMetrics, InstancedText, TextContent};
pub use text_style::{
    FormattedSpan, HiddenLines, LineStyles, StyledLinesError, TextWrap, styled_line, styled_lines,
};
