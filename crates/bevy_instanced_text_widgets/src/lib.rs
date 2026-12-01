//! Input handling for `bevy_instanced_text` views: keyboard, pointer selection,
//! IME and focus.
//!
//! # Why input lives outside the core crate
//!
//! This crate is the counterpart of Bevy's `bevy_ui_widgets`, and exists for the
//! same reason Bevy keeps text input out of `bevy_text`: the model, layout and
//! editing commands (`bevy_instanced_text_core`) must stay usable without a
//! window, a keyboard or a picking backend (headless tools, servers, tests,
//! alternative input stacks). Everything that listens to `bevy_input`,
//! `bevy_input_focus`, `bevy_picking` or `bevy_window` therefore lives here, and
//! talks to the core only through its public model: it turns key presses, pointer
//! events and IME messages into [`TextEdit`](bevy::text::TextEdit) commands on a
//! [`TextEditQueue`](bevy_instanced_text_core::TextEditQueue) and into
//! [`SelectionState`](bevy_instanced_text_core::SelectionState) changes.
//!
//! The plugin follows `bevy_ui_widgets`: it does not add Bevy's input / focus /
//! picking plugins itself; `DefaultPlugins` supplies them (see
//! [`InstancedTextWidgetsPlugin`] for the exact requirements). Key repeat is
//! left to the OS, like Bevy's own text input. Hit-testing helpers take plain
//! `Vec2` positions, so they work with any picking source.
//!
//! The selection highlight itself is drawn by `bevy_instanced_text_render`; this
//! crate does not depend on it.

pub mod bindings;
pub mod hit_test;
pub mod ime;
pub mod interaction_states;
pub mod keyboard;
pub mod observers;
pub mod plugin;

pub use bindings::{Modifier, Shortcut, TextInteractionBindings};
pub use hit_test::{HitTestMetrics, local_pos_to_char_offset};
pub use interaction_states::{
    ClickKind, ClickTracker, DragPhase, LastPress, MultiClickSettings, PointerDragState,
    ScrollDisabled,
};
pub use keyboard::{key_to_edit, on_focused_text_edit_keyboard};
pub use observers::{
    on_copy_shortcut, on_pointer_cancel, on_pointer_drag, on_pointer_drag_end, on_pointer_press,
    on_pointer_release, on_pointer_scroll,
};
#[allow(deprecated)]
pub use plugin::InstancedTextInteractionPlugin;
pub use plugin::{InstancedTextWidgetsPlugin, TextInteractionSystems};

pub mod prelude {
    //! Common types for interactive text views.
    #[allow(deprecated)]
    pub use crate::InstancedTextInteractionPlugin;
    pub use crate::{
        ClickKind, ClickTracker, DragPhase, HitTestMetrics, InstancedTextWidgetsPlugin, LastPress,
        Modifier, MultiClickSettings, PointerDragState, ScrollDisabled, TextInteractionBindings,
        TextInteractionSystems, local_pos_to_char_offset,
    };
}
