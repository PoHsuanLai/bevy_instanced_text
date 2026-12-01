//! GPU-accelerated text rendering engine for Bevy.
//!
//! Shapes lines and rasterizes glyphs by driving Bevy's built-in text pipeline
//! (`TextPipeline` / `FontAtlasSet`, backed by [parley](https://docs.rs/parley)),
//! then issues instanced GPU draw calls per text view.
//!
//! This is the umbrella crate, split by layer like Bevy's own text stack:
//!
//! | Crate | Bevy analogue | Contents | Feature |
//! |---|---|---|---|
//! | [`core`] (`bevy_instanced_text_core`) | `bevy_text` | model, layout, CPU atlas, editing model, clipboard | always |
//! | `render` (`bevy_instanced_text_render`) | `bevy_ui_render` | batches, GPU pipeline, selection underlays | `render` (default) |
//! | `widgets` (`bevy_instanced_text_widgets`) | `bevy_ui_widgets` | keyboard, pointer, IME, focus | `widgets` (default) |
//!
//! The core is re-exported at the root, so `bevy_instanced_text::InstancedText`
//! and friends keep working. Requires Bevy's `TextPlugin` (included in
//! `DefaultPlugins`) to be added before [`GlyphAtlasPlugin`].
//!
//! [`InstancedTextPlugins`] adds the core and (with `render`) the renderer.
//! Input plugins are generic over the content type and are added explicitly:
//! `app.add_plugins(InstancedTextWidgetsPlugin::<String>::default())`
//! (or `::editable()` for editable content).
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

pub use bevy_instanced_text_core::*;

/// The model / layout / CPU-atlas / editing layer (`bevy_instanced_text_core`).
pub mod core {
    pub use bevy_instanced_text_core::*;
}

/// The GPU renderer (`bevy_instanced_text_render`).
#[cfg(feature = "render")]
pub mod render {
    pub use bevy_instanced_text_render::*;
}

/// Keyboard, pointer, IME and focus handling (`bevy_instanced_text_widgets`).
#[cfg(feature = "widgets")]
pub mod widgets {
    pub use bevy_instanced_text_widgets::*;
}

#[cfg(feature = "render")]
pub use bevy_instanced_text_render::{
    BatchOf, InstancedTextRenderPlugin, SelectionRenderPlugin, SelectionRenderSystems,
    TextViewBatches, TextViewRenderSystems,
};
#[cfg(feature = "widgets")]
#[allow(deprecated)]
pub use bevy_instanced_text_widgets::InstancedTextInteractionPlugin;
#[cfg(feature = "widgets")]
pub use bevy_instanced_text_widgets::{
    ClickKind, ClickTracker, DragPhase, HitTestMetrics, InstancedTextWidgetsPlugin, LastPress,
    Modifier, MultiClickSettings, PointerDragState, ScrollDisabled, Shortcut,
    TextInteractionBindings, TextInteractionSystems, local_pos_to_char_offset,
};

use bevy::app::{PluginGroup, PluginGroupBuilder};

/// [`GlyphAtlasPlugin`] + [`InstancedTextPlugin`] and, with the `render`
/// feature (on by default), [`InstancedTextRenderPlugin`].
///
/// Requires Bevy's `TextPlugin` (part of `DefaultPlugins`) to be added first.
/// Widgets are not included because they are generic over the content type; add
/// `InstancedTextWidgetsPlugin::<T>` yourself.
pub struct InstancedTextPlugins;

impl PluginGroup for InstancedTextPlugins {
    fn build(self) -> PluginGroupBuilder {
        let group = PluginGroupBuilder::start::<Self>()
            .add(GlyphAtlasPlugin)
            .add(InstancedTextPlugin);
        #[cfg(feature = "render")]
        let group = group.add(InstancedTextRenderPlugin);
        group
    }
}

pub mod prelude {
    //! Common types for spawning, rendering and interacting with text views.
    pub use bevy_instanced_text_core::prelude::*;
    #[cfg(feature = "render")]
    pub use bevy_instanced_text_render::{
        BatchOf, InstancedTextRenderPlugin, SelectionRenderPlugin, TextViewBatches,
        TextViewRenderSystems,
    };
    #[cfg(feature = "widgets")]
    pub use bevy_instanced_text_widgets::prelude::*;

    pub use crate::InstancedTextPlugins;
}
