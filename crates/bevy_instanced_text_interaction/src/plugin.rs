//! Pointer + keyboard interaction plugin for text-view entities.

use core::marker::PhantomData;

use bevy::input_focus::{InputDispatchPlugin, InputFocusPlugin};
use bevy::picking::DefaultPickingPlugins;
use bevy::prelude::*;
use bevy_instanced_text::{TextContent, TextLayoutSystems, TextViewRenderSystems};

use crate::color::{TextCursorColor, TextSelectionColor};
use crate::cursor::{CursorBlink, CursorSettings, CursorStyle};
use crate::interaction_states::{
    ClickKind, ClickTracker, DragPhase, LastPress, MultiClickSettings, PointerDragState,
    ScrollDisabled, SelectableText, SelectionHighlight,
};
use crate::key_repeat::KeyRepeatSettings;
use crate::observers::{
    on_copy_shortcut, on_pointer_cancel, on_pointer_drag, on_pointer_drag_end, on_pointer_press,
    on_pointer_release, on_pointer_scroll,
};
use crate::selection::{Selection, SelectionCollection, SelectionId, SelectionMode};
use crate::selection_render::render_selection_underlays;
use crate::text_edit::{
    Anchor, AnchorBias, AnchorId, AnchorSet, CharOffset, EditVersion, TextEdit,
};
use crate::text_state::{CursorState, SelectionState};

/// System set for [`InstancedTextInteractionPlugin`] PostUpdate systems.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum TextInteractionSystems {
    RenderSelectionUnderlays,
}

/// Non-generic shared setup plugin registered once regardless of how many `T: TextContent`
/// instances of [`InstancedTextInteractionPlugin<T>`] are added.
struct InstancedTextInteractionBasePlugin;

impl Plugin for InstancedTextInteractionBasePlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<bevy::picking::PickingPlugin>() {
            app.add_plugins(DefaultPickingPlugins);
        }
        if !app.is_plugin_added::<InputFocusPlugin>() {
            app.add_plugins(InputFocusPlugin);
        }
        if !app.is_plugin_added::<InputDispatchPlugin>() {
            app.add_plugins(InputDispatchPlugin);
        }
        if !app.is_plugin_added::<bevy::clipboard::ClipboardPlugin>() {
            app.add_plugins(bevy::clipboard::ClipboardPlugin);
        }

        app.register_type::<CharOffset>()
            .register_type::<AnchorId>()
            .register_type::<SelectionId>()
            .register_type::<EditVersion>()
            .register_type::<AnchorBias>()
            .register_type::<Anchor>()
            .register_type::<TextEdit>()
            .register_type::<AnchorSet>()
            .register_type::<Selection>()
            .register_type::<SelectionCollection>()
            .register_type::<SelectionMode>()
            .register_type::<SelectableText>()
            .register_type::<SelectionHighlight>()
            .register_type::<ScrollDisabled>()
            .register_type::<PointerDragState>()
            .register_type::<DragPhase>()
            .register_type::<ClickTracker>()
            .register_type::<ClickKind>()
            .register_type::<LastPress>()
            .register_type::<MultiClickSettings>()
            .register_type::<CursorSettings>()
            .register_type::<CursorStyle>()
            .register_type::<CursorBlink>()
            .register_type::<CursorState>()
            .register_type::<SelectionState>()
            .register_type::<KeyRepeatSettings>()
            .register_type::<TextCursorColor>()
            .register_type::<TextSelectionColor>();

        app.add_observer(on_pointer_release)
            .add_observer(on_pointer_drag_end)
            .add_observer(on_pointer_cancel);
    }
}

/// Picking + keyboard interaction for text-view entities of content type `T`.
/// Pair with [`bevy_instanced_text::InstancedTextPlugins`] for the rendering side.
pub struct InstancedTextInteractionPlugin<T: TextContent>(PhantomData<T>);

impl<T: TextContent> Default for InstancedTextInteractionPlugin<T> {
    fn default() -> Self {
        Self(PhantomData)
    }
}

impl<T: TextContent> Plugin for InstancedTextInteractionPlugin<T> {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<InstancedTextInteractionBasePlugin>() {
            app.add_plugins(InstancedTextInteractionBasePlugin);
        }

        let key = core::any::TypeId::of::<T>();
        let already = app
            .world()
            .get_resource::<RegisteredContentTypes>()
            .is_some_and(|r| r.0.contains(&key));
        if !already {
            app.add_observer(on_pointer_press::<T>);
            app.add_observer(on_pointer_drag::<T>);
            app.add_observer(on_pointer_scroll::<T>);
            app.add_observer(on_copy_shortcut::<T>);
            app.add_systems(
                PostUpdate,
                render_selection_underlays::<T>
                    .in_set(TextInteractionSystems::RenderSelectionUnderlays)
                    .after(TextLayoutSystems)
                    .before(TextViewRenderSystems),
            );
            app.world_mut()
                .get_resource_or_insert_with(RegisteredContentTypes::default)
                .0
                .push(key);
        }
    }
}

#[derive(Resource, Default)]
struct RegisteredContentTypes(Vec<core::any::TypeId>);
