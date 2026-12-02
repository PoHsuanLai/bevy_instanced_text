//! Per-view interaction markers, click-count tracking, and pointer drag state.

use core::time::Duration;

use bevy::prelude::*;

use bevy_instanced_text_core::{CharOffset, SelectionMode};

/// Opt-out marker disabling [`InstancedTextWidgetsPlugin`](crate::InstancedTextWidgetsPlugin)'s
/// built-in mouse-wheel scrolling handler on an entity.
#[derive(Component, Default, Clone, Copy, Debug, Reflect)]
#[reflect(Component, Default, Debug)]
pub struct ScrollDisabled;

/// Per-entity multi-click gesture thresholds attached to [`SelectableText`](bevy_instanced_text_core::SelectableText).
#[derive(Clone, Copy, Debug, Component, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct MultiClickSettings {
    /// Longest gap between presses that still counts as a multi-click.
    pub max_interval: Duration,
    /// Furthest the pointer may move between presses, in logical pixels.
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
    /// A single click.
    #[default]
    Single,
    /// A double click.
    Double,
    /// A triple click.
    Triple,
}

impl ClickKind {
    /// The next click kind in a sequence, saturating at triple.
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
    /// Time of the press, from `Time::elapsed`.
    pub at: Duration,
    /// Press position in node-local logical pixels.
    pub local_pos: Vec2,
    /// Classified kind of the press.
    pub kind: ClickKind,
}

/// Multi-click sequence detector.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(Default, Debug, PartialEq)]
pub struct ClickTracker {
    /// The previous press, if any.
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
    /// No drag in progress.
    #[default]
    Idle,
    /// A drag is in progress.
    Active {
        /// Offset where the drag started.
        anchor_offset: CharOffset,
        /// Selection mode the drag extends in.
        mode: SelectionMode,
        /// Latest pointer position in viewport coordinates.
        last_viewport_pos: Vec2,
    },
}

/// Per-view pointer drag and multi-click state for text selection.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct PointerDragState {
    /// Current drag phase.
    pub drag: DragPhase,
    /// Multi-click tracking.
    pub clicks: ClickTracker,
}

impl PointerDragState {
    /// Whether a drag is in progress.
    pub const fn is_dragging(&self) -> bool {
        matches!(self.drag, DragPhase::Active { .. })
    }

    /// End the current drag.
    pub fn end_drag(&mut self) {
        self.drag = DragPhase::Idle;
    }
}
