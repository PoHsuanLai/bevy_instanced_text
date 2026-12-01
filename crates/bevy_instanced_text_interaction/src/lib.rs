//! Shared UI primitives for [`bevy_instanced_text`] views.
//!
//! Provides a content-agnostic multi-cursor selection model, typed blink &
//! key-repeat state machines, clipboard integration via [`bevy::clipboard`],
//! and pointer + keyboard observers.

pub mod clipboard;
pub mod color;
pub mod cursor;
pub mod hit_test;
pub mod interaction_states;
pub mod key_repeat;
pub mod observers;
pub mod plugin;
pub mod selection;
pub mod selection_render;
pub mod text_edit;
pub mod text_state;

pub use bevy::clipboard::{Clipboard, ClipboardError, ClipboardPlugin, ClipboardRead};
pub use clipboard::{CopySelectionError, copy_selection, selection_text};
pub use color::{TextCursorColor, TextSelectionColor};
pub use cursor::{CursorBlink, CursorSettings, CursorStyle, caret_overlay};
pub use hit_test::{HitTestMetrics, local_pos_to_char_offset};
pub use interaction_states::{
    ClickKind, ClickTracker, DragPhase, LastPress, MultiClickSettings, PointerDragState,
    ScrollDisabled, SelectableText, SelectionHighlight,
};
pub use key_repeat::{KeyRepeatSettings, KeyRepeatState};
pub use observers::{
    on_copy_shortcut, on_pointer_cancel, on_pointer_drag, on_pointer_drag_end, on_pointer_press,
    on_pointer_release, on_pointer_scroll,
};
pub use plugin::{InstancedTextInteractionPlugin, TextInteractionSystems};
pub use selection::{
    DEFAULT_SEMANTIC_ESCAPE_CHARS, Selection, SelectionCollection, SelectionId, SelectionMode,
};
pub use selection_render::render_selection_underlays;
pub use text_edit::{
    Anchor, AnchorBias, AnchorId, AnchorSet, CharOffset, EditVersion, InvalidTextEditError,
    TextEdit, TextEditKind,
};
pub use text_state::{CursorState, SelectionState};

pub mod prelude {
    //! Common types for spawning interactive text views.
    pub use crate::{
        Anchor, AnchorBias, AnchorId, AnchorSet, CharOffset, ClickKind, ClickTracker, Clipboard,
        ClipboardError, ClipboardPlugin, ClipboardRead, CopySelectionError, CursorBlink,
        CursorSettings, CursorState, CursorStyle, DEFAULT_SEMANTIC_ESCAPE_CHARS, DragPhase,
        EditVersion, HitTestMetrics, InstancedTextInteractionPlugin, InvalidTextEditError,
        KeyRepeatSettings, KeyRepeatState, LastPress, MultiClickSettings, PointerDragState,
        ScrollDisabled, SelectableText, Selection, SelectionCollection, SelectionHighlight,
        SelectionId, SelectionMode, SelectionState, TextCursorColor, TextEdit, TextEditKind,
        TextInteractionSystems, TextSelectionColor, caret_overlay, copy_selection,
        local_pos_to_char_offset, selection_text,
    };
}
