//! Model, layout, CPU glyph atlas and editing model for `bevy_instanced_text`.
//!
//! Everything here works without the GPU or the input stack.
//!
//! - **Layout** ([`view`]): the generic [`InstancedText<T>`] content component,
//!   per-line styling, soft wrap, and the [`DisplayLayout`] snapshot produced
//!   each frame, plus [`TextUnderlays`] / [`TextOverlays`] decoration rectangles.
//! - **Glyph atlas** ([`atlas`]): shaping and rasterization through Bevy's shared
//!   `TextPipeline` / `FontAtlasSet`, the CPU-side [`GlyphAtlas`], and
//!   [`GlyphAtlasPlugin`].
//! - **Editing model**: multi-cursor [`SelectionState`], [`CursorState`], anchors
//!   and [`EditDelta`]s, clipboard copy ([`copy_selection`]), and the bridge
//!   from Bevy's [`TextEdit`](bevy::text::TextEdit) commands
//!   ([`TextEditQueue`], [`TextEditingPlugin`]).
//!
//! It depends on neither `bevy_render` nor `bevy_input` / `bevy_window`.
//! Drawing lives in `bevy_instanced_text_render`; keyboard, pointer and IME
//! handling live in `bevy_instanced_text_widgets`, which feed this crate through
//! [`TextEditQueue`]. Most applications use the `bevy_instanced_text` umbrella.
//!
//! Requires Bevy's `TextPlugin` (included in `DefaultPlugins`) to be added before
//! [`GlyphAtlasPlugin`].
//!
//! # Known limitations
//!
//! - `max_characters` counts Unicode scalar values (`char`s), not grapheme
//!   clusters, as Bevy's `EditableText` does.
//! - No right-to-left or bidirectional caret and selection behaviour: caret
//!   placement and selection assume left-to-right order.
//! - No undo or redo, as in Bevy 0.20's `EditableText`.
//! - `String` content finds a line by scanning for newlines, so a lookup costs
//!   O(line index); use a rope-backed [`TextContent`] for large documents.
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
pub use visual_motion::PreferredCaretX;

pub mod prelude {
    //! Common types for spawning text views and driving the editing model.
    pub use crate::atlas::{GlyphAtlasPlugin, GlyphAtlasSystems};
    #[allow(
        deprecated,
        reason = "re-exports the deprecated fixed-viewport helpers until 0.2"
    )]
    pub use crate::view::{
        AnchorPoint, AnchorPrecision, BoldSynthesis, BufferAnchorParam, BufferLine, ContentMetrics,
        CornerRadii, DisplayLayout, DisplayRow, FontSynthesis, FormattedSpan, HiddenLines,
        InstancedText, InstancedTextPlugin, ItalicSynthesis, LayoutRow, LayoutTuning, LineColumn,
        LineStyles, MonoCellWidth, MonoFontFaces, RowByte, RowMetrics, RowMetricsParam, RowRect,
        RowSpanX, RowVertical, SelectionUnderlays, SourceByte, StyledLinesError, StyledRun,
        TextColor, TextContent, TextContentPlugin, TextDecoration, TextLayoutSystems, TextOverlays,
        TextStyle, TextUnderlays, TextWrap, ViewMetricsError, resolve_line_height,
        resolve_line_height_with, row_metrics, row_metrics_with_baseline, styled_line,
        styled_lines,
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
