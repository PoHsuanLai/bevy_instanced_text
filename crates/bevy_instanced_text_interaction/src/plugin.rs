//! Pointer + keyboard + IME interaction plugin for text-view entities.

use core::marker::PhantomData;

use bevy::clipboard::ClipboardPlugin;
use bevy::input::InputSystems;
use bevy::input_focus::{InputFocus, InputFocusSystems};
use bevy::prelude::*;
use bevy_instanced_text::{TextContent, TextLayoutSystems, TextViewRenderSystems};

use crate::bindings::TextInteractionBindings;
use crate::color::{TextCursorColor, TextSelectionColor};
use crate::cursor::{CursorBlink, CursorSettings, CursorStyle};
use crate::edit::{
    ContentMutator, EditableContent, ReplaceChars, TextEditable, apply_text_edit_queue,
};
use crate::ime::{handle_ime_events, on_focus_lost, toggle_window_ime};
use crate::interaction_states::{
    ClickKind, ClickTracker, DragPhase, LastPress, MultiClickSettings, PointerDragState,
    ScrollDisabled, SelectableText, SelectionHighlight,
};
use crate::keyboard::on_focused_text_edit_keyboard;
use crate::observers::{
    on_copy_shortcut, on_pointer_cancel, on_pointer_drag, on_pointer_drag_end, on_pointer_press,
    on_pointer_release, on_pointer_scroll,
};
use crate::selection::{Selection, SelectionCollection, SelectionId, SelectionMode};
use crate::selection_render::render_selection_underlays;
use crate::text_edit::{
    Anchor, AnchorBias, AnchorId, AnchorSet, CharOffset, EditDelta, EditVersion,
};
use crate::text_state::{CursorState, SelectionState};

/// System sets of this crate, ordered like Bevy's own text input.
///
/// Pointer and keyboard handling are observers: they run immediately when
/// picking / `InputFocusSystems::Dispatch` trigger their events, so they need no
/// set. The systems below are scheduled as follows:
///
/// * `PreUpdate`: [`ImeToggle`](Self::ImeToggle) then [`ImeEvents`](Self::ImeEvents),
///   both after `InputSystems` and `InputFocusSystems::Dispatch`.
/// * `PostUpdate`: [`ApplyEdits`](Self::ApplyEdits) after
///   `InputFocusSystems::FocusChangeEvents` and before the core crate's
///   [`TextLayoutSystems`], then
///   [`RenderSelectionUnderlays`](Self::RenderSelectionUnderlays) after layout and
///   before [`TextViewRenderSystems`].
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum TextInteractionSystems {
    /// Enables / disables `Window::ime_enabled` based on focus.
    ImeToggle,
    /// Converts `Ime` messages into queued `TextEdit` commands.
    ImeEvents,
    /// Applies every [`TextEditQueue`](crate::TextEditQueue) to content + selection.
    ApplyEdits,
    /// Paints selection highlights into `TextUnderlays`.
    RenderSelectionUnderlays,
}

/// Picking, keyboard, clipboard and IME interaction for text-view entities of
/// content type `T`. Pair with [`bevy_instanced_text::InstancedTextPlugins`] for
/// the rendering side.
///
/// # Requirements
///
/// Like `bevy_ui_widgets`, this plugin does not add Bevy's input infrastructure.
/// `DefaultPlugins` provides all of it; with a custom plugin set make sure the
/// app contains `InputPlugin`, `InputFocusPlugin`, `InputDispatchPlugin` and a
/// picking setup that fires UI pointer events (`DefaultPickingPlugins` with Bevy's
/// `ui_picking` feature). The plugin panics in `finish` when
/// [`InputFocus`] is missing. [`ClipboardPlugin`]
/// is added automatically if absent (as `bevy_text` does).
///
/// # Mutation
///
/// [`default`](Default::default) builds a read-only plugin (selection, caret,
/// copy, cursor movement). Use [`editable`](Self::editable) for content types
/// implementing [`EditableContent`] to also apply destructive `TextEdit`
/// commands.
///
/// The plugin is unique per content type: adding it twice for the same `T` is
/// rejected by Bevy.
pub struct InstancedTextInteractionPlugin<T: TextContent> {
    mutator: Option<ReplaceChars<T>>,
    _marker: PhantomData<T>,
}

impl<T: TextContent> Default for InstancedTextInteractionPlugin<T> {
    fn default() -> Self {
        Self {
            mutator: None,
            _marker: PhantomData,
        }
    }
}

impl<T: EditableContent> InstancedTextInteractionPlugin<T> {
    /// Like [`default`](Default::default) but lets queued `TextEdit` commands
    /// (typing, deleting, paste, IME commit) mutate the content.
    pub fn editable() -> Self {
        Self {
            mutator: Some(T::replace_chars),
            _marker: PhantomData,
        }
    }
}

impl<T: TextContent> Plugin for InstancedTextInteractionPlugin<T> {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<SharedInteractionPlugin>() {
            app.add_plugins(SharedInteractionPlugin);
        }

        app.insert_resource(ContentMutator::<T>(self.mutator));
        app.add_observer(on_pointer_press::<T>);
        app.add_observer(on_pointer_drag::<T>);
        app.add_observer(on_pointer_scroll::<T>);
        app.add_observer(on_copy_shortcut::<T>);
        app.add_systems(
            PostUpdate,
            (
                apply_text_edit_queue::<T>.in_set(TextInteractionSystems::ApplyEdits),
                render_selection_underlays::<T>
                    .in_set(TextInteractionSystems::RenderSelectionUnderlays),
            ),
        );
    }

    fn finish(&self, app: &mut App) {
        assert!(
            app.world().contains_resource::<InputFocus>(),
            "InstancedTextInteractionPlugin requires InputFocusPlugin (part of DefaultPlugins); \
             add `bevy::input_focus::InputFocusPlugin` and `InputDispatchPlugin`."
        );
    }
}

/// Content-type independent half of the plugin, added once.
struct SharedInteractionPlugin;

impl Plugin for SharedInteractionPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<ClipboardPlugin>() {
            app.add_plugins(ClipboardPlugin);
        }

        // Idempotent; keeps `handle_ime_events` valid in apps without `WindowPlugin`.
        app.add_message::<bevy::window::Ime>();

        app.init_resource::<TextInteractionBindings>();

        app.register_type::<CharOffset>()
            .register_type::<AnchorId>()
            .register_type::<SelectionId>()
            .register_type::<EditVersion>()
            .register_type::<AnchorBias>()
            .register_type::<Anchor>()
            .register_type::<EditDelta>()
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
            .register_type::<TextCursorColor>()
            .register_type::<TextSelectionColor>()
            .register_type::<TextEditable>();

        app.add_observer(on_pointer_release)
            .add_observer(on_pointer_drag_end)
            .add_observer(on_pointer_cancel)
            .add_observer(on_focused_text_edit_keyboard)
            .add_observer(on_focus_lost);

        app.configure_sets(
            PreUpdate,
            (
                TextInteractionSystems::ImeToggle,
                TextInteractionSystems::ImeEvents,
            )
                .chain()
                .after(InputSystems)
                .after(InputFocusSystems::Dispatch),
        )
        .add_systems(
            PreUpdate,
            (
                toggle_window_ime.in_set(TextInteractionSystems::ImeToggle),
                handle_ime_events.in_set(TextInteractionSystems::ImeEvents),
            ),
        );

        app.configure_sets(
            PostUpdate,
            (
                TextInteractionSystems::ApplyEdits
                    .after(InputFocusSystems::FocusChangeEvents)
                    .before(TextLayoutSystems),
                TextInteractionSystems::RenderSelectionUnderlays
                    .after(TextInteractionSystems::ApplyEdits)
                    .after(TextLayoutSystems)
                    .before(TextViewRenderSystems),
            ),
        );
    }
}
