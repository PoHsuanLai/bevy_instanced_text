//! Input handling for `bevy_instanced_text` views: keyboard, pointer selection,
//! IME and focus.
//!
//! It talks to `bevy_instanced_text_core` only through its public model: it turns key presses, pointer
//! events and IME messages into [`TextEdit`](bevy::text::TextEdit) commands on a
//! [`TextEditQueue`](bevy_instanced_text_core::TextEditQueue) and into
//! [`SelectionState`](bevy_instanced_text_core::SelectionState) changes.
//!
//! The plugin does not add Bevy's input / focus / picking plugins itself; `DefaultPlugins` supplies them (see
//! [`InstancedTextWidgetsPlugin`] for the exact requirements). Key repeat is
//! left to the OS, like Bevy's own text input. Hit-testing helpers take plain
//! `Vec2` positions, so they work with any picking source.
//!
//! The selection highlight itself is drawn by `bevy_instanced_text_render`; this
//! crate does not depend on it.

#![warn(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]
pub mod a11y;
pub mod bindings;
mod hit_test;
mod ime;
mod interaction_states;
mod keyboard;
mod observers;
mod plugin;
mod scroll;
mod select_all;

pub use a11y::{AccessibleTextSettings, FULL_TEXT_LIMIT};
pub use bindings::{Modifier, Shortcut, TextInteractionBindings};
pub use hit_test::{HitTestMetrics, local_pos_to_char_offset};
pub use interaction_states::{
    ClickKind, ClickTracker, DragPhase, LastPress, MultiClickSettings, PointerDragState,
    ScrollDisabled,
};
pub use keyboard::key_to_edit;
pub use plugin::{InstancedTextWidgetsPlugin, TextInteractionSystems};

pub mod prelude {
    //! Common types for interactive text views.
    pub use crate::{
        ClickKind, ClickTracker, DragPhase, HitTestMetrics, InstancedTextWidgetsPlugin, LastPress,
        Modifier, MultiClickSettings, PointerDragState, ScrollDisabled, TextInteractionBindings,
        TextInteractionSystems, local_pos_to_char_offset,
    };
}
