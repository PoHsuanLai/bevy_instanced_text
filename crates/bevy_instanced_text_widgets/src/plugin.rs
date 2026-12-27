//! Pointer + keyboard + IME interaction plugin for text-view entities.

use core::marker::PhantomData;

use bevy::input::InputSystems;
use bevy::input_focus::tab_navigation::TabIndex;
use bevy::input_focus::{InputFocus, InputFocusSystems};
use bevy::prelude::*;
use bevy::ui::UiSystems;
use bevy::ui_widgets::ImeSystems;
use bevy_instanced_text_core::{
    EditableContent, InstancedText, ReplaceChars, SelectableText, TextContent, TextEditSystems,
    TextEditingPlugin, TextLayoutSystems,
};

use crate::a11y::AccessibleTextSettings;
use crate::bindings::{Modifier, Shortcut, TextInteractionBindings};
use crate::ime::{handle_ime_events, on_focus_lost, toggle_window_ime, update_ime_position};
use crate::interaction_states::{
    ClickKind, ClickTracker, DragPhase, LastPress, MultiClickSettings, PointerDragState,
    ScrollDisabled,
};
use crate::keyboard::on_focused_text_edit_keyboard;
use crate::observers::{
    on_copy_shortcut, on_pointer_cancel, on_pointer_drag, on_pointer_drag_end, on_pointer_press,
    on_pointer_release, on_pointer_scroll, on_select_all_shortcut,
};
use crate::scroll::{autoscroll_selection_drag, scroll_caret_into_view};
use crate::select_all::{
    QueuedSelectAll, apply_queued_select_all, on_focus_lost_clear_queued, on_focus_select_all,
    on_pointer_cancel_clear_queued,
};

/// System sets for text view input, ordered like Bevy's `ImeSystems`.
///
/// Pointer and keyboard handling are observers: they run immediately when
/// picking / `InputFocusSystems::Dispatch` trigger their events, so they need no
/// set. The systems below are scheduled as follows:
///
/// * `PreUpdate`: [`ImeToggle`](Self::ImeToggle) then [`ImeEvents`](Self::ImeEvents),
///   both after `InputSystems` and `InputFocusSystems::Dispatch`.
/// * `PostUpdate`: [`DragAutoScroll`](Self::DragAutoScroll) before the text
///   layout, then [`CaretScroll`](Self::CaretScroll) and
///   [`ImePosition`](Self::ImePosition) after `UiSystems::PostLayout` and the
///   text layout;
///   [`TextEditSystems::ApplyEdits`] is additionally ordered after
///   `InputFocusSystems::FocusChangeEvents`.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TextInteractionSystems {
    /// Enables / disables `Window::ime_enabled` based on focus.
    ImeToggle,
    /// Converts `Ime` messages into queued `TextEdit` commands.
    ImeEvents,
    /// Sets `Window::ime_position` from the focused view's caret (`PostUpdate`,
    /// after layout).
    ImePosition,
    /// Scrolls editable views so their caret stays visible after the selection
    /// changed (`PostUpdate`, after layout and before
    /// [`ImePosition`](Self::ImePosition)). Views the caret is not in the laid-out
    /// window of are approached over a few frames.
    CaretScroll,
    /// Scrolls views while a pointer selection drag is held outside them and
    /// extends the selection (`PostUpdate`, after
    /// [`TextEditSystems::ApplyEdits`] and before [`TextLayoutSystems`]).
    DragAutoScroll,
}

/// Pointer selection, keyboard, clipboard, IME, focus and accessibility for
/// views of content type `T`.
///
/// # Requirements
///
/// This plugin does not add Bevy's input infrastructure.
/// `DefaultPlugins` provides all of it; with a custom plugin set make sure the
/// app contains `InputPlugin`, `InputFocusPlugin`, `InputDispatchPlugin` and a
/// picking setup that fires UI pointer events (`DefaultPickingPlugins` with Bevy's
/// `ui_picking` feature). The plugin panics in `finish` when
/// [`InputFocus`] is missing. `ClipboardPlugin`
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
///
/// ```no_run
/// use bevy::prelude::*;
/// use bevy_instanced_text_core::{GlyphAtlasPlugin, InstancedTextPlugin};
/// use bevy_instanced_text_widgets::InstancedTextWidgetsPlugin;
///
/// // Selection and copy only; the content is not modified.
/// App::new()
///     .add_plugins(DefaultPlugins)
///     .add_plugins((GlyphAtlasPlugin, InstancedTextPlugin))
///     .add_plugins(InstancedTextWidgetsPlugin::<String>::default())
///     .run();
/// ```
pub struct InstancedTextWidgetsPlugin<T: TextContent> {
    mutator: Option<ReplaceChars<T>>,
    _marker: PhantomData<T>,
}

impl<T: TextContent> Default for InstancedTextWidgetsPlugin<T> {
    fn default() -> Self {
        Self {
            mutator: None,
            _marker: PhantomData,
        }
    }
}

impl<T: EditableContent> InstancedTextWidgetsPlugin<T> {
    /// Like [`default`](Default::default) but lets queued `TextEdit` commands
    /// (typing, deleting, paste, IME commit) mutate the content.
    ///
    /// Views must also carry `TextEditable` to receive keyboard input.
    ///
    /// ```no_run
    /// use bevy::prelude::*;
    /// use bevy_instanced_text_core::{
    ///     GlyphAtlasPlugin, InstancedText, InstancedTextPlugin, TextEditable,
    /// };
    /// use bevy_instanced_text_widgets::InstancedTextWidgetsPlugin;
    ///
    /// App::new()
    ///     .add_plugins(DefaultPlugins)
    ///     .add_plugins((GlyphAtlasPlugin, InstancedTextPlugin))
    ///     .add_plugins(InstancedTextWidgetsPlugin::<String>::editable())
    ///     .add_systems(Startup, |mut commands: Commands| {
    ///         commands.spawn((
    ///             InstancedText::<String>::new("edit me"),
    ///             TextEditable::default(),
    ///             Node::default(),
    ///         ));
    ///     })
    ///     .run();
    /// ```
    pub fn editable() -> Self {
        Self {
            mutator: Some(InstancedText::<T>::replace_chars),
            _marker: PhantomData,
        }
    }
}

impl<T: TextContent> Plugin for InstancedTextWidgetsPlugin<T> {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<SharedInteractionPlugin>() {
            app.add_plugins(SharedInteractionPlugin);
        }

        // The editing model (queue application, clipboard, reflected types).
        // Skipped if the app already added it, e.g. to customize it.
        if !app.is_plugin_added::<TextEditingPlugin<T>>() {
            app.add_plugins(TextEditingPlugin::<T>::with_mutator(self.mutator));
        }

        crate::a11y::build::<T>(app);

        app.add_systems(
            PostUpdate,
            update_ime_position::<T>
                .in_set(TextInteractionSystems::ImePosition)
                .after(UiSystems::PostLayout)
                .after(TextLayoutSystems),
        );

        app.add_systems(
            PostUpdate,
            (
                scroll_caret_into_view::<T>
                    .in_set(TextInteractionSystems::CaretScroll)
                    .after(TextLayoutSystems),
                autoscroll_selection_drag::<T>
                    .in_set(TextInteractionSystems::DragAutoScroll)
                    .after(TextEditSystems::ApplyEdits)
                    .before(TextLayoutSystems),
            ),
        );

        app.add_observer(on_pointer_press::<T>);
        app.add_observer(on_pointer_drag::<T>);
        app.add_observer(on_pointer_scroll::<T>);
        app.add_observer(on_copy_shortcut::<T>);
        app.add_observer(on_select_all_shortcut::<T>);
    }

    fn finish(&self, app: &mut App) {
        assert!(
            app.world().contains_resource::<InputFocus>(),
            "InstancedTextWidgetsPlugin requires InputFocusPlugin (part of DefaultPlugins); \
             add `bevy::input_focus::InputFocusPlugin` and `InputDispatchPlugin`."
        );
    }
}

/// Content-type independent half of the plugin, added once.
struct SharedInteractionPlugin;

impl Plugin for SharedInteractionPlugin {
    fn build(&self, app: &mut App) {
        // Idempotent; keeps `handle_ime_events` valid in apps without `WindowPlugin`.
        app.add_message::<bevy::window::Ime>();
        app.add_message::<bevy::picking::events::PointerRelease>();

        // Pointer state every selectable view carries.
        app.register_required_components::<SelectableText, PointerDragState>();
        app.register_required_components::<SelectableText, MultiClickSettings>();
        // Focusable like Bevy's feathers text input: `PointerFocusPlugin` (in
        // `DefaultPlugins`) clears focus on a press unless the pressed entity
        // has a `TabIndex`. It also puts the view in Tab order.
        app.register_required_components::<SelectableText, TabIndex>();

        app.init_resource::<TextInteractionBindings>();
        app.init_resource::<QueuedSelectAll>();
        app.add_observer(on_focus_select_all)
            .add_observer(on_focus_lost_clear_queued)
            .add_observer(on_pointer_cancel_clear_queued);
        // After focus changes are dispatched, before queued edits are applied, so a
        // press and its release in one frame still resolve in order.
        app.add_systems(
            PostUpdate,
            apply_queued_select_all
                .after(InputFocusSystems::FocusChangeEvents)
                .before(TextEditSystems::ApplyEdits),
        );

        app.register_type::<TextInteractionBindings>()
            .register_type::<Modifier>()
            .register_type::<Shortcut>()
            .register_type::<AccessibleTextSettings>()
            .register_type::<ScrollDisabled>()
            .register_type::<crate::KeepFocusOnEscape>()
            .register_type::<crate::CollapseSelectionOnBlur>()
            .register_type::<PointerDragState>()
            .register_type::<DragPhase>()
            .register_type::<ClickTracker>()
            .register_type::<ClickKind>()
            .register_type::<LastPress>()
            .register_type::<MultiClickSettings>();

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
        // Bevy's `TextInputPlugin` sets `ime_enabled` every frame from whether an
        // `EditableText` is focused; run after it so a focused view keeps IME on.
        .configure_sets(
            PreUpdate,
            TextInteractionSystems::ImeToggle.after(ImeSystems::ToggleWindowIMEInput),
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
                TextEditSystems::ApplyEdits.after(InputFocusSystems::FocusChangeEvents),
                TextInteractionSystems::CaretScroll.before(TextInteractionSystems::ImePosition),
            ),
        );
    }
}
