//! Shared UI primitives for [`bevy_instanced_text`] views.
//!
//! Provides a content-agnostic multi-cursor selection model, blinking caret
//! helpers, clipboard integration via [`bevy::clipboard`], and pointer +
//! keyboard observers.

pub mod color;
pub mod cursor;
pub mod focus;
pub mod interaction_states;
pub mod key_repeat;
pub mod plugin;
pub mod selection;
pub mod text_edit;
pub mod text_state;

pub use bevy::clipboard::{Clipboard, ClipboardError, ClipboardPlugin, ClipboardRead};
pub use color::{TextCursorColor, TextSelectionColor};
pub use cursor::{BlinkPhase, CursorSettings, CursorStyle, caret_overlay, cursor_blink_visible};
pub use focus::{
    InteractionSettings, copy_selection, on_focused_keyboard, on_pointer_cancel, on_pointer_drag,
    on_pointer_drag_end, on_pointer_press, on_pointer_release, on_pointer_scroll,
    render_selection_underlays, screen_to_char_pos, selection_text,
};
pub use interaction_states::{
    DisableScroll, SelectableText, SelectionHighlight, TextViewDragState,
};
pub use key_repeat::{KeyRepeatSettings, KeyRepeatState};
pub use plugin::InstancedTextInteractionPlugin;
pub use selection::{DEFAULT_SEMANTIC_ESCAPE_CHARS, Selection, SelectionCollection, SelectionMode};
pub use text_edit::{Anchor, AnchorBias, AnchorSet, TextEdit};
pub use text_state::{CursorState, SelectionState};

pub mod prelude {
    //! Common types for spawning interactive text views.
    pub use crate::{
        Anchor, AnchorBias, AnchorSet, BlinkPhase, Clipboard, ClipboardError, ClipboardPlugin,
        ClipboardRead, CursorSettings, CursorState, CursorStyle, DEFAULT_SEMANTIC_ESCAPE_CHARS,
        DisableScroll, InstancedTextInteractionPlugin, InteractionSettings, KeyRepeatSettings,
        KeyRepeatState, SelectableText, Selection, SelectionCollection, SelectionHighlight,
        SelectionMode, SelectionState, TextCursorColor, TextEdit, TextSelectionColor,
        TextViewDragState, caret_overlay, copy_selection, cursor_blink_visible, screen_to_char_pos,
        selection_text,
    };
}
