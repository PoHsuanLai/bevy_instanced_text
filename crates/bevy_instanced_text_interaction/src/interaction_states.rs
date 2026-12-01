//! Per-view interaction markers, click-count tracking, and pointer drag state.

use core::time::Duration;

use bevy::prelude::*;

use crate::selection::SelectionMode;
use crate::text_edit::CharOffset;
use crate::text_state::SelectionState;

/// Opt-in marker enabling pointer press/drag selection, keyboard focus, and
/// `Cmd/Ctrl+C` copy on an [`InstancedText<T>`](bevy_instanced_text::InstancedText)
/// entity.
#[derive(Component, Default, Clone, Copy, Debug, Reflect)]
#[reflect(Component, Default, Debug)]
#[require(PointerDragState, MultiClickSettings, SelectionState)]
pub struct SelectableText;

/// Opt-in marker that paints [`SelectionState`] ranges into
/// [`TextUnderlays`](bevy_instanced_text::TextUnderlays) using
/// [`TextSelectionColor`](crate::TextSelectionColor). Requires [`SelectableText`].
#[derive(Component, Default, Clone, Copy, Debug, Reflect)]
#[reflect(Component, Default, Debug)]
#[require(SelectableText, crate::TextSelectionColor)]
pub struct SelectionHighlight;

/// Opt-out marker disabling [`InstancedTextInteractionPlugin`](crate::InstancedTextInteractionPlugin)'s
/// built-in mouse-wheel scrolling handler on an entity.
#[derive(Component, Default, Clone, Copy, Debug, Reflect)]
#[reflect(Component, Default, Debug)]
pub struct ScrollDisabled;

/// Per-entity multi-click gesture thresholds attached to [`SelectableText`].
#[derive(Clone, Copy, Debug, Component, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct MultiClickSettings {
    pub max_interval: Duration,
    pub max_distance_px: f32,
}

impl Default for MultiClickSettings {
    fn default() -> Self {
        Self {
            max_interval: Duration::from_millis(500),
            max_distance_px: 4.0,
        }
    }
}

/// Click multiplicity classified from press timing and distance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Reflect)]
#[reflect(Default, Debug, PartialEq)]
pub enum ClickKind {
    #[default]
    Single,
    Double,
    Triple,
}

impl ClickKind {
    pub const fn advance(self) -> Self {
        match self {
            Self::Single => Self::Double,
            Self::Double | Self::Triple => Self::Triple,
        }
    }
}

/// Previous press snapshot used to classify single/double/triple clicks.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Debug, PartialEq)]
pub struct LastPress {
    pub at: Duration,
    pub local_pos: Vec2,
    pub kind: ClickKind,
}

/// Multi-click sequence detector.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(Default, Debug, PartialEq)]
pub struct ClickTracker {
    pub last_press: Option<LastPress>,
}

impl ClickTracker {
    /// Record a primary press at `now` (`time.elapsed()`) and `local_pos`,
    /// returning its classified [`ClickKind`].
    pub fn record_press(
        &mut self,
        now: Duration,
        local_pos: Vec2,
        settings: &MultiClickSettings,
    ) -> ClickKind {
        let kind = match self.last_press {
            Some(prev)
                if now.saturating_sub(prev.at) <= settings.max_interval
                    && (local_pos - prev.local_pos).length() <= settings.max_distance_px =>
            {
                prev.kind.advance()
            }
            _ => ClickKind::Single,
        };
        self.last_press = Some(LastPress {
            at: now,
            local_pos,
            kind,
        });
        kind
    }
}

/// Explicit drag-selection state machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(Default, Debug, PartialEq)]
pub enum DragPhase {
    #[default]
    Idle,
    Active {
        anchor_offset: CharOffset,
        mode: SelectionMode,
        last_viewport_pos: Vec2,
    },
}

/// Per-view pointer drag and multi-click state for text selection.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct PointerDragState {
    pub drag: DragPhase,
    pub clicks: ClickTracker,
}

impl PointerDragState {
    pub const fn is_dragging(&self) -> bool {
        matches!(self.drag, DragPhase::Active { .. })
    }

    pub fn end_drag(&mut self) {
        self.drag = DragPhase::Idle;
    }
}
