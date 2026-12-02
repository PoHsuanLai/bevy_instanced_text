//! GPU instanced-quad renderer for `bevy_instanced_text`.
//!
//! Reads the
//! [`DisplayLayout`](bevy_instanced_text_core::DisplayLayout) produced by
//! `bevy_instanced_text_core`, builds instanced glyph / decoration batches
//! ([`batch`]), keeps one batch entity per layer in sync with the view's UI
//! transform, clip, camera and visibility ([`BatchOf`], [`TextViewBatches`]),
//! and draws them in the render world through Bevy's UI camera.
//!
//! Add [`InstancedTextRenderPlugin`] after
//! [`GlyphAtlasPlugin`](bevy_instanced_text_core::GlyphAtlasPlugin) and
//! [`InstancedTextPlugin`](bevy_instanced_text_core::InstancedTextPlugin).
//! Selection highlights are painted by [`SelectionRenderPlugin<T>`].

#![warn(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]
pub mod batch;
mod pipeline;
mod selection;
mod sync;

use bevy::prelude::*;

pub use batch::{
    BatchDrawData, BatchTier, FontFaces, GlyphBatch, PreparedBatch, SelectedRowSpan, SelectedText,
    TextBatchContext, TextQuadInstance, ViewTextStyle, build_layout_glyph_batches,
    build_overlay_batches, build_text_batches,
};
pub use selection::{SelectionRenderPlugin, SelectionRenderSystems, render_selection_underlays};
pub use sync::{BatchOf, TextViewBatches, TextViewRenderSystems};

use bevy::camera::visibility::VisibilitySystems;
use bevy::ui::UiSystems;
use bevy_instanced_text_core::TextLayoutSystems;

/// Renders [`InstancedText<T>`](bevy_instanced_text_core::InstancedText) views:
/// main-world batch synchronization plus the render-world pipeline. Also adds
/// [`SelectionRenderPlugin<String>`] (other content types add their own).
///
/// Requires Bevy's `TextPlugin`, `bevy_ui_render`'s `UiRenderPlugin`
/// (both part of `DefaultPlugins`) and the core plugins to be added first.
///
/// ```no_run
/// use bevy::prelude::*;
/// use bevy_instanced_text_core::{GlyphAtlasPlugin, InstancedTextPlugin};
/// use bevy_instanced_text_render::InstancedTextRenderPlugin;
///
/// App::new()
///     .add_plugins(DefaultPlugins)
///     .add_plugins((GlyphAtlasPlugin, InstancedTextPlugin, InstancedTextRenderPlugin))
///     .run();
/// ```
#[derive(Default)]
pub struct InstancedTextRenderPlugin;

impl Plugin for InstancedTextRenderPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<BatchOf>()
            .register_type::<TextViewBatches>()
            .register_type::<BatchDrawData>()
            .register_type::<BatchTier>()
            .register_type::<SelectedText>();
        sync::register_types(app);

        app.add_plugins(pipeline::InstancedTextPipelinePlugin);

        if !app.is_plugin_added::<SelectionRenderPlugin<String>>() {
            app.add_plugins(SelectionRenderPlugin::<String>::default());
        }

        app.add_systems(
            PostUpdate,
            sync::sync_text_views
                .in_set(TextViewRenderSystems)
                .after(TextLayoutSystems)
                .after(UiSystems::PostLayout)
                .after(UiSystems::Stack)
                .after(VisibilitySystems::VisibilityPropagate),
        );
    }
}
