//! Shared UI primitives for [`bevy_instanced_text`] views.
//!
//! Provides a content-agnostic multi-cursor selection model, a typed caret blink
//! state machine, clipboard integration via [`bevy::clipboard`], pointer +
//! keyboard observers, and a bridge from Bevy's [`bevy::text::TextEdit`]
//! commands and IME events to the view (see [`edit`] and [`ime`]).
//!
//! The plugin follows `bevy_ui_widgets`: it does not add Bevy's input / focus /
//! picking plugins itself; `DefaultPlugins` supplies them (see
//! [`InstancedTextInteractionPlugin`] for the exact requirements). Key repeat is
//! left to the OS, like Bevy's own text input.

pub mod bindings;
pub mod clipboard;
pub mod color;
pub mod cursor;
pub mod edit;
pub mod hit_test;
pub mod ime;
pub mod interaction_states;
pub mod keyboard;
pub mod observers;
pub mod plugin;
pub mod selection;
pub mod selection_render;
pub mod text_edit;
pub mod text_state;

pub use bevy::clipboard::{Clipboard, ClipboardError, ClipboardPlugin, ClipboardRead};
pub use bindings::{Modifier, Shortcut, TextInteractionBindings};
pub use clipboard::{CopySelectionError, copy_selection, selection_text};
pub use color::{TextCursorColor, TextSelectionColor, caret_color, selection_color};
pub use cursor::{CursorBlink, CursorSettings, CursorStyle, caret_overlay};
pub use edit::{
    ContentMutator, EditOutcome, EditableContent, ImePreedit, ReplaceChars, TextEditQueue,
    TextEditable, apply_text_edit, apply_text_edit_queue,
};
pub use hit_test::{HitTestMetrics, local_pos_to_char_offset};
pub use interaction_states::{
    ClickKind, ClickTracker, DragPhase, LastPress, MultiClickSettings, PointerDragState,
    ScrollDisabled, SelectableText, SelectionHighlight,
};
pub use keyboard::{key_to_edit, on_focused_text_edit_keyboard};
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
    Anchor, AnchorBias, AnchorId, AnchorSet, CharOffset, EditDelta, EditVersion,
    InvalidTextEditError, TextEditKind,
};
pub use text_state::{CursorState, SelectionState};

pub mod prelude {
    //! Common types for spawning interactive text views.
    pub use crate::{
        Anchor, AnchorBias, AnchorId, AnchorSet, CharOffset, ClickKind, ClickTracker, Clipboard,
        ClipboardError, ClipboardPlugin, ClipboardRead, CopySelectionError, CursorBlink,
        CursorSettings, CursorState, CursorStyle, DEFAULT_SEMANTIC_ESCAPE_CHARS, DragPhase,
        EditDelta, EditVersion, EditableContent, HitTestMetrics, ImePreedit,
        InstancedTextInteractionPlugin, InvalidTextEditError, LastPress, Modifier,
        MultiClickSettings, PointerDragState, ScrollDisabled, SelectableText, Selection,
        SelectionCollection, SelectionHighlight, SelectionId, SelectionMode, SelectionState,
        TextCursorColor, TextEditKind, TextEditQueue, TextEditable, TextInteractionBindings,
        TextInteractionSystems, TextSelectionColor, caret_color, caret_overlay, copy_selection,
        local_pos_to_char_offset, selection_color, selection_text,
    };
}
