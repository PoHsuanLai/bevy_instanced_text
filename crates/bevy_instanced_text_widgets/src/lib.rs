//! Pointer, keyboard, IME, focus and accessibility for `bevy_instanced_text`
//! views.
//!
//! Like Bevy's `TextInput`, input becomes Bevy's `TextEdit` commands, queued on
//! the view's [`TextEditQueue`](bevy_instanced_text_core::TextEditQueue).
//! Shortcuts are configured with [`TextInteractionBindings`].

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
pub use ime::CollapseSelectionOnBlur;
pub use interaction_states::{
    ClickKind, ClickTracker, DragPhase, LastPress, MultiClickSettings, PointerDragState,
    ScrollDisabled,
};
pub use keyboard::{KeepFocusOnEscape, key_to_edit};
pub use plugin::{InstancedTextWidgetsPlugin, TextInteractionSystems};

pub mod prelude {
    //! Common types for interactive text views.
    pub use crate::{
        ClickKind, ClickTracker, CollapseSelectionOnBlur, DragPhase, HitTestMetrics,
        InstancedTextWidgetsPlugin, KeepFocusOnEscape, LastPress, Modifier, MultiClickSettings,
        PointerDragState, ScrollDisabled, TextInteractionBindings, TextInteractionSystems,
        local_pos_to_char_offset,
    };
}
