//! Per-view interaction markers and pointer drag state.

use bevy::prelude::*;

/// Opt-in marker enabling pointer press/drag selection, keyboard focus, and
/// `Cmd/Ctrl+C` copy on an [`InstancedText<T>`](bevy_instanced_text::InstancedText)
/// entity. Plain labels and click-only panels omit this marker to avoid stealing
/// `InputFocus` on press.
#[derive(Component, Default, Clone, Copy, Debug, Reflect)]
#[reflect(Component, Default, Debug)]
#[require(
    TextViewDragState,
    crate::focus::InteractionSettings,
    crate::SelectionState
)]
pub struct SelectableText;

/// Opt-in marker that paints [`SelectionState`](crate::SelectionState) ranges
/// into [`TextUnderlays`](bevy_instanced_text::TextUnderlays) using
/// [`TextSelectionColor`](crate::TextSelectionColor). Requires [`SelectableText`].
///
/// Editors with custom multi-layer underlay renderers use [`SelectableText`]
/// alone and emit selection rects themselves.
#[derive(Component, Default, Clone, Copy, Debug, Reflect)]
#[reflect(Component, Default, Debug)]
#[require(SelectableText, crate::TextSelectionColor)]
pub struct SelectionHighlight;

/// Opt-out marker disabling `InstancedTextInteractionPlugin`'s built-in
/// mouse-wheel scrolling handler on an entity.
#[derive(Component, Default, Clone, Copy, Debug, Reflect)]
#[reflect(Component, Default, Debug)]
pub struct DisableScroll;

/// Per-view mouse drag tracking for text selection.
#[derive(Component, Default, Reflect)]
#[reflect(Component, Default)]
pub struct TextViewDragState {
    pub is_dragging: bool,
    pub drag_start_pos: Option<usize>,
    pub last_screen_pos: Option<Vec2>,
    /// Selection mode chosen for the active drag. Reset to `Simple` after release.
    pub mode: crate::selection::SelectionMode,
    /// Last press time + position for click-count detection (single /
    /// double / triple click → Simple / Semantic / Line).
    pub last_press_time: f64,
    pub last_press_pos: Option<Vec2>,
    pub click_count: u8,
}
