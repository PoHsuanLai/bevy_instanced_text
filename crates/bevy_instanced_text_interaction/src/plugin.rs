//! Pointer + keyboard interaction plugin for text-view entities.

use std::marker::PhantomData;

use bevy::input_focus::{InputDispatchPlugin, InputFocusPlugin};
use bevy::picking::DefaultPickingPlugins;
use bevy::prelude::*;
use bevy_instanced_text::{LayoutProduceSet, TextContent, TextViewRenderSet};

use crate::focus::{
    on_focused_keyboard, on_pointer_cancel, on_pointer_drag, on_pointer_drag_end, on_pointer_press,
    on_pointer_release, on_pointer_scroll, render_selection_underlays,
};
use crate::interaction_states::{
    DisableScroll, SelectableText, SelectionHighlight, TextViewDragState,
};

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

        let key = std::any::TypeId::of::<T>();
        let already = app
            .world()
            .get_resource::<RegisteredContentTypes>()
            .map(|r| r.0.contains(&key))
            .unwrap_or(false);
        if !already {
            app.add_observer(on_pointer_press::<T>);
            app.add_observer(on_pointer_drag::<T>);
            app.add_observer(on_pointer_scroll::<T>);
            app.add_observer(on_focused_keyboard::<T>);
            app.add_systems(
                PostUpdate,
                render_selection_underlays::<T>
                    .after(LayoutProduceSet)
                    .before(TextViewRenderSet),
            );
            app.world_mut()
                .get_resource_or_insert_with(RegisteredContentTypes::default)
                .0
                .push(key);
        }

        if app
            .world()
            .get_resource::<GlobalInteractionInitialized>()
            .is_none()
        {
            app.register_type::<SelectableText>()
                .register_type::<SelectionHighlight>()
                .register_type::<DisableScroll>()
                .register_type::<TextViewDragState>()
                .register_type::<crate::focus::InteractionSettings>()
                .register_type::<crate::cursor::CursorSettings>()
                .register_type::<crate::cursor::CursorStyle>()
                .register_type::<crate::cursor::BlinkPhase>()
                .register_type::<crate::selection::SelectionMode>()
                .register_type::<crate::key_repeat::KeyRepeatSettings>()
                .register_type::<crate::color::TextCursorColor>()
                .register_type::<crate::color::TextSelectionColor>();

            app.add_observer(on_pointer_release)
                .add_observer(on_pointer_drag_end)
                .add_observer(on_pointer_cancel)
                .insert_resource(GlobalInteractionInitialized);
        }
    }
}

#[derive(Resource, Default)]
struct RegisteredContentTypes(Vec<std::any::TypeId>);

#[derive(Resource)]
struct GlobalInteractionInitialized;
