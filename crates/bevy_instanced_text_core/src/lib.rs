//! Content, layout, glyph atlas and editing model for `bevy_instanced_text`.
//!
//! # Content
//!
//! [`InstancedText<T>`] holds a view's text, for any `T: TextContent`; `String`
//! is built in, and a rope can implement [`TextContent`] for large documents.
//!
//! # Layout
//!
//! Each frame the rows inside a view's node are shaped through Bevy's
//! `TextPipeline` and laid out into its [`DisplayLayout`], with the styles from
//! [`LineStyles`] and the wrapping from `TextLayout` and [`TextWrap`]. Glyphs are
//! cached in the [`GlyphAtlas`].
//!
//! # Editing
//!
//! A view's [`SelectionState`] holds its selections. [`TextEditable`] views apply
//! Bevy's `TextEdit` commands queued on their [`TextEditQueue`], and report
//! each change with a [`TextEditApplied`] event.
//!
//! [`InstancedText<T>`]: InstancedText

#![warn(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]
pub mod atlas;
pub mod clipboard;
pub mod color;
pub mod cursor;
pub mod edit;
pub mod selection;
pub mod text_edit;
pub mod text_state;
pub mod view;
mod visual_motion;

pub use atlas::{
    AtlasGeneration, BevyTextParams, DEFAULT_RASTER_SCALE, DEFAULT_SHAPE_CACHE_BYTES,
    DEFAULT_SHAPE_CACHE_CAPACITY, FontStyleFlags, GlyphAtlas, GlyphAtlasEntry, GlyphAtlasPlugin,
    GlyphAtlasSystems, GlyphInfo, InvalidRasterScaleError, SOLID_TEXTURE_SIZE, ShapeLineError,
    ShapeSettings, ShapingScratch, SolidQuadTexture, TextPipelineEnv, UvRect,
};
pub use bevy::clipboard::{Clipboard, ClipboardError, ClipboardPlugin, ClipboardRead};
pub use clipboard::{CopySelectionError, copy_selection, selection_text};
pub use color::{TextCursorColor, TextSelectionColor, caret_color, selection_color};
pub use cursor::{CursorBlink, CursorSettings, CursorStyle, caret_overlay};
pub use edit::{
    ContentMutator, EditConstraints, EditOutcome, EditableContent, ImePreedit, ReplaceChars,
    TextEditApplied, TextEditFilter, TextEditQueue, TextEditSystems, TextEditable,
    TextEditingPlugin, apply_text_edit, apply_text_edit_queue,
};
pub use selection::{
    DEFAULT_SEMANTIC_ESCAPE_CHARS, Selection, SelectionCollection, SelectionId, SelectionMode,
};
pub use text_edit::{
    AnchorBias, AnchorId, AnchorSet, CharAnchor, CharOffset, EditDelta, EditVersion,
    InvalidTextEditError, TextEditKind,
};
pub use text_state::{CursorState, SelectableText, SelectionHighlight, SelectionState};
pub use view::*;
pub use visual_motion::{PreferredCaretX, apply_visual_motion};

pub mod prelude {
    //! Common types for spawning text views and driving the editing model.
    pub use crate::atlas::{GlyphAtlasPlugin, GlyphAtlasSystems};
    pub use crate::view::{
        AnchorPoint, AnchorPrecision, BoldSynthesis, BufferAnchorParam, BufferLine, ContentMetrics,
        CornerRadii, DisplayLayout, DisplayRow, FontSynthesis, FormattedSpan, HiddenLines,
        InstancedText, InstancedTextPlugin, ItalicSynthesis, LayoutRow, LayoutTuning, LineColumn,
        LineStyles, MonoCellWidth, MonoFontFaces, RowByte, RowMetrics, RowMetricsParam, RowRect,
        RowSpanX, RowVertical, SelectionUnderlays, SourceByte, StyledLinesError, StyledRun,
        TextColor, TextContent, TextContentPlugin, TextDecoration, TextLayoutSystems, TextOverlays,
        TextStyle, TextUnderlays, TextWrap, ViewMetricsError, resolve_line_height,
        resolve_line_height_with, row_metrics_with_baseline, styled_line, styled_lines,
    };
    pub use crate::{
        AnchorBias, AnchorId, AnchorSet, CharAnchor, CharOffset, Clipboard, ClipboardError,
        ClipboardPlugin, ClipboardRead, CopySelectionError, CursorBlink, CursorSettings,
        CursorState, CursorStyle, DEFAULT_SEMANTIC_ESCAPE_CHARS, EditDelta, EditVersion,
        EditableContent, ImePreedit, InvalidTextEditError, PreferredCaretX, SelectableText,
        Selection, SelectionCollection, SelectionHighlight, SelectionId, SelectionMode,
        SelectionState, TextCursorColor, TextEditFilter, TextEditKind, TextEditQueue,
        TextEditSystems, TextEditable, TextEditingPlugin, TextSelectionColor, caret_color,
        caret_overlay, caret_position, copy_selection, selection_color, selection_text,
    };
}
