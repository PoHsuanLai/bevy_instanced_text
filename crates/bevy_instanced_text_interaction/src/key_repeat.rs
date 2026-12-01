//! Generic key-repeat plumbing for action enums driven by Bevy [`Time`].

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// Held-action timing knobs. Both delays in milliseconds.
#[derive(Clone, Debug, Reflect, Serialize, Deserialize)]
#[reflect(Default, Debug)]
pub struct KeyRepeatSettings {
    /// Delay between initial press and first auto-repeat.
    pub initial_delay_ms: u64,
    /// Delay between subsequent auto-repeats.
    pub repeat_delay_ms: u64,
}

impl Default for KeyRepeatSettings {
    fn default() -> Self {
        Self {
            initial_delay_ms: 500,
            repeat_delay_ms: 50,
        }
    }
}

/// Per-input-manager key-repeat state tracking elapsed seconds (`Time::elapsed_secs_f64()`).
#[derive(Component, Reflect)]
#[reflect(Component)]
pub struct KeyRepeatState<A: Send + Sync + Clone + Copy + Reflect + 'static> {
    pub current_action: Option<A>,
    pub press_start_secs: Option<f64>,
    pub last_repeat_secs: Option<f64>,
}

impl<A: Send + Sync + Clone + Copy + Reflect + 'static> Default for KeyRepeatState<A> {
    fn default() -> Self {
        Self {
            current_action: None,
            press_start_secs: None,
            last_repeat_secs: None,
        }
    }
}

impl<A: Send + Sync + Clone + Copy + Reflect + 'static> KeyRepeatState<A> {
    /// Mark `action` as freshly pressed at `now_secs` (`time.elapsed_secs_f64()`).
    pub fn arm(&mut self, action: A, now_secs: f64) {
        self.current_action = Some(action);
        self.press_start_secs = Some(now_secs);
        self.last_repeat_secs = None;
    }

    /// Fire the held action when its repeat interval elapses at `now_secs`.
    pub fn tick(&mut self, now_secs: f64, settings: &KeyRepeatSettings) -> Option<A> {
        let action = self.current_action?;
        let press_start = self.press_start_secs?;
        let initial = settings.initial_delay_ms as f64 / 1000.0;
        let interval = settings.repeat_delay_ms as f64 / 1000.0;
        if now_secs - press_start < initial {
            return None;
        }
        let should_repeat = match self.last_repeat_secs {
            Some(last) => now_secs - last >= interval,
            None => true,
        };
        if should_repeat {
            self.last_repeat_secs = Some(now_secs);
            Some(action)
        } else {
            None
        }
    }

    /// Action no longer held — stop tracking.
    pub fn release(&mut self) {
        self.current_action = None;
        self.press_start_secs = None;
        self.last_repeat_secs = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Reflect)]
    enum Action {
        Left,
    }

    #[test]
    fn deterministic_repeat_timing_over_f64_seconds() {
        let settings = KeyRepeatSettings {
            initial_delay_ms: 500,
            repeat_delay_ms: 50,
        };
        let mut state = KeyRepeatState::default();
        state.arm(Action::Left, 1.0);
        assert_eq!(state.tick(1.4, &settings), None);
        assert_eq!(state.tick(1.5, &settings), Some(Action::Left));
        assert_eq!(state.tick(1.52, &settings), None);
        assert_eq!(state.tick(1.56, &settings), Some(Action::Left));
        state.release();
        assert_eq!(state.tick(2.0, &settings), None);
    }
}
