//! This crate provides GPU-instanced text for Bevy UI.
//!
//! An [`InstancedText`] is used like Bevy's `Text`: put it on a UI `Node` and
//! style it with `TextFont`, `TextColor`, `TextLayout` and `LineHeight`. Each
//! view is drawn in one instanced draw call, and only the rows inside the node
//! are shaped, so a view costs about the same at a thousand lines as at a
//! million.
//!
//! ```rust,no_run
//! use bevy::prelude::*;
//! use bevy_instanced_text::prelude::*;
//!
//! App::new()
//!     .add_plugins((DefaultPlugins, InstancedTextPlugins))
//!     .add_systems(Startup, |mut commands: Commands| {
//!         commands.spawn(Camera2d);
//!         commands.spawn((
//!             InstancedText::<String>::new("hello world"),
//!             TextFont::from_font_size(16.0),
//!             Node { width: Val::Px(400.0), height: Val::Px(40.0), ..default() },
//!         ));
//!     })
//!     .run();
//! ```
//!
//! # Styling
//!
//! Bevy's text components on the view (`TextBackgroundColor`, `Underline`,
//! `Strikethrough`, `TextShadow`, `LetterSpacing`, ...) apply to the whole view.
//! Where Bevy styles part of a text with child `TextSpan`s, a view styles runs
//! of each line with [`LineStyles`]; [`styled_line`] builds both the text and
//! its styles from `(text, TextStyle)` pairs. [`HiddenLines`] hides buffer lines,
//! such as folded regions.
//!
//! # Wrapping and scrolling
//!
//! A view wraps to its node unless its `TextLayout` uses `LineBreak::NoWrap`;
//! [`TextWrap`] overrides the width and indents continuation rows. The view
//! scrolls with its `ScrollPosition`, and reports its content size to UI
//! layout, so Bevy's `Scrollbar` can target it.
//!
//! # Selection and editing
//!
//! Add [`InstancedTextWidgetsPlugin`] for pointer selection, keyboard, IME,
//! focus and accessibility. [`SelectableText`] makes a view selectable and
//! [`TextEditable`] makes it editable; edits are Bevy's `TextEdit` commands,
//! queued on the view's [`TextEditQueue`].
//!
//! # Layout
//!
//! Each frame a view's rows are laid out into its [`DisplayLayout`], which is
//! also what to read for hit-testing or for placing [`TextOverlays`] and
//! [`TextUnderlays`].

#![warn(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]
pub use bevy_instanced_text_core::*;

/// Content, layout, glyph atlas and editing model.
pub mod core {
    pub use bevy_instanced_text_core::*;
}

/// The renderer.
#[cfg(feature = "render")]
pub mod render {
    pub use bevy_instanced_text_render::*;
}

/// Keyboard, pointer, IME, focus and accessibility.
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
pub use bevy_instanced_text_widgets::{
    ClickKind, ClickTracker, CollapseSelectionOnBlur, DragPhase, HitTestMetrics,
    InstancedTextWidgetsPlugin, KeepFocusOnEscape, LastPress, Modifier, MultiClickSettings,
    PointerDragState, ScrollDisabled, Shortcut, TextInteractionBindings, TextInteractionSystems,
    local_pos_to_char_offset,
};

use bevy::app::{PluginGroup, PluginGroupBuilder};

/// The plugins for laying out and drawing text views: [`GlyphAtlasPlugin`],
/// [`InstancedTextPlugin`] and, with the `render` feature,
/// [`InstancedTextRenderPlugin`].
///
/// Needs Bevy's `TextPlugin`, which is part of `DefaultPlugins`. Input is added
/// separately with [`InstancedTextWidgetsPlugin`], once per content type.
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

#[cfg(all(doctest, feature = "render", feature = "widgets"))]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
