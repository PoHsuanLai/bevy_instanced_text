//! GPU-accelerated text rendering engine for Bevy.
//!
//! Shapes lines and rasterizes glyphs by driving Bevy's built-in text pipeline
//! (`TextPipeline` / `FontAtlasSet`, backed by [parley](https://docs.rs/parley)),
//! then issues instanced GPU draw calls per text view. The crate is pure
//! rendering infrastructure — it owns no cursor, selection, or input handling.
//!
//! Requires Bevy's `TextPlugin` (included in `DefaultPlugins`) to be added before
//! [`GlyphAtlasPlugin`]. The GPU renderer is behind the default `render` feature.
//!
//! ## Concepts
//!
//! A text view entity is a standard Bevy UI `Node` carrying an [`InstancedText<T>`].
//! Size it with `Node::width`/`height`; add `Node::padding` to inset the text
//! area from the node edges.
//!
//! Components paired with [`InstancedText<T>`]:
//!
//! - **`TextFont`** — font path, size, and line height.
//! - **[`TextColor`]** — default foreground color.
//! - **[`LineStyles`]** — per-line [`FormattedSpan`] lists (colors, bold, italic,
//!   inline backgrounds).
//! - **[`HiddenLines`]** — which buffer lines to hide (e.g. folded regions).
//! - **[`TextWrap`]** — optional soft-wrap width budget and continuation indent.
//! - **[`TextUnderlays`]** / **[`TextOverlays`]** — decoration rectangles written by the host.
//!
//! The engine produces a **[`DisplayLayout`]** — an immutable per-frame snapshot
//! of laid-out rows — and renders it. Hosts needing pixel-accurate hit-testing or
//! overlay placement read `DisplayLayout` and [`RowMetricsParam`] / [`BufferAnchorParam`].
//!
//! ## Multiple cameras
//!
//! Text views follow standard Bevy UI camera routing: a view renders through
//! its resolved `ComputedUiTargetCamera`. For split-pane layouts, give each
//! camera a `Camera::viewport` and tag each UI root with `UiTargetCamera`:
//!
//! ```rust,no_run
//! # use bevy::prelude::*;
//! # use bevy::camera::Viewport;
//! # use bevy_instanced_text::prelude::*;
//! # fn setup(mut commands: Commands) {
//! let left = commands
//!     .spawn((
//!         Camera2d,
//!         Camera {
//!             viewport: Some(Viewport {
//!                 physical_position: UVec2::ZERO,
//!                 physical_size: UVec2::new(640, 720),
//!                 ..default()
//!             }),
//!             ..default()
//!         },
//!     ))
//!     .id();
//!
//! commands.spawn((
//!     InstancedText::<String>::new("left pane"),
//!     Node { width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() },
//!     UiTargetCamera(left),
//! ));
//! # }
//! ```
//!
//! ## Quick start
//!
//! ```rust,no_run
//! use bevy::prelude::*;
//! use bevy_instanced_text::prelude::*;
//!
//! App::new()
//!     .add_plugins(DefaultPlugins)
//!     .add_plugins(InstancedTextPlugins)
//!     .add_systems(Startup, |mut commands: Commands| {
//!         commands.spawn(Camera2d);
//!         commands.spawn((
//!             InstancedText::<String>::new("hello world"),
//!             Node {
//!                 width: Val::Vw(100.0),
//!                 height: Val::Vh(100.0),
//!                 ..default()
//!             },
//!             TextFont::default(),
//!         ));
//!     })
//!     .run();
//! ```

pub mod gpu;
pub mod view;

pub use gpu::*;
pub use view::*;

pub mod prelude {
    //! Common types for spawning and rendering text views.
    #[cfg(feature = "render")]
    pub use crate::gpu::InstancedTextRenderPlugin;
    pub use crate::gpu::{GlyphAtlasPlugin, GlyphAtlasSystems};
    pub use crate::view::{
        AnchorPoint, AnchorPrecision, BatchOf, BoldSynthesis, BufferAnchorParam, BufferLine,
        ContentMetrics, CornerRadii, DisplayLayout, DisplayRow, FontSynthesis, FormattedSpan,
        HiddenLines, InstancedText, InstancedTextPlugin, InstancedTextPlugins, ItalicSynthesis,
        LayoutRow, LayoutTuning, LineColumn, LineStyles, MonoCellWidth, MonoFontFaces, RowByte,
        RowMetrics, RowMetricsParam, RowRect, RowSpanX, RowVertical, SourceByte, StyledLinesError,
        StyledRun, TextColor, TextContent, TextContentPlugin, TextDecoration, TextLayoutSystems,
        TextOverlays, TextStyle, TextUnderlays, TextViewBatches, TextViewRenderSystems, TextWrap,
        ViewMetricsError, resolve_line_height, resolve_line_height_with, row_metrics,
        row_metrics_with_baseline, styled_line, styled_lines,
    };
}
