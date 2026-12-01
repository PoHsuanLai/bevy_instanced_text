//! Generic key-repeat state machine driven by Bevy [`Time`] deltas.

use core::time::Duration;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// Held-action timing knobs.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Reflect, Serialize, Deserialize)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct KeyRepeatSettings {
    /// Delay between initial press and first auto-repeat.
    pub initial_delay: Duration,
    /// Interval between subsequent auto-repeats.
    pub repeat_interval: Duration,
}

impl Default for KeyRepeatSettings {
    fn default() -> Self {
        Self {
            initial_delay: Duration::from_millis(500),
            repeat_interval: Duration::from_millis(50),
        }
    }
}

/// Key-repeat state machine: `Idle` → `InitialDelay` → `Repeating`.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
#[reflect(Component, Default)]
pub enum KeyRepeatState<A: Send + Sync + Clone + Copy + Reflect + 'static> {
    #[default]
    Idle,
    InitialDelay {
        action: A,
        elapsed: Duration,
    },
    Repeating {
        action: A,
        elapsed: Duration,
    },
}

impl<A: Send + Sync + Clone + Copy + Reflect + 'static> KeyRepeatState<A> {
    /// Arm `action` as freshly pressed.
    pub fn arm(&mut self, action: A) {
        *self = Self::InitialDelay {
            action,
            elapsed: Duration::ZERO,
        };
    }

    /// Advance the repeat state by `delta` and return `Some(action)` when a
    /// repeat fires.
    pub fn tick(&mut self, delta: Duration, settings: &KeyRepeatSettings) -> Option<A> {
        match *self {
            Self::Idle => None,
            Self::InitialDelay { action, elapsed } => {
                let next = elapsed.saturating_add(delta);
                if next >= settings.initial_delay {
                    *self = Self::Repeating {
                        action,
                        elapsed: next - settings.initial_delay,
                    };
                    Some(action)
                } else {
                    *self = Self::InitialDelay {
                        action,
                        elapsed: next,
                    };
                    None
                }
            }
            Self::Repeating { action, elapsed } => {
                let next = elapsed.saturating_add(delta);
                if next >= settings.repeat_interval {
                    *self = Self::Repeating {
                        action,
                        elapsed: if settings.repeat_interval.is_zero() {
                            Duration::ZERO
                        } else {
                            Duration::from_nanos(
                                (next.as_nanos() % settings.repeat_interval.as_nanos()) as u64,
                            )
                        },
                    };
                    Some(action)
                } else {
                    *self = Self::Repeating {
                        action,
                        elapsed: next,
                    };
                    None
                }
            }
        }
    }

    /// Action no longer held — reset to `Idle`.
    pub fn release(&mut self) {
        *self = Self::Idle;
    }

    /// Active held action, if any.
    pub fn active_action(&self) -> Option<A> {
        match *self {
            Self::Idle => None,
            Self::InitialDelay { action, .. } | Self::Repeating { action, .. } => Some(action),
        }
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
    fn arm_delays_then_repeats_at_interval() {
        let settings = KeyRepeatSettings {
            initial_delay: Duration::from_millis(500),
            repeat_interval: Duration::from_millis(50),
        };
        let mut state = KeyRepeatState::default();
        state.arm(Action::Left);

        assert_eq!(state.tick(Duration::from_millis(400), &settings), None);
        assert_eq!(
            state.tick(Duration::from_millis(100), &settings),
            Some(Action::Left)
        );
        assert_eq!(state.tick(Duration::from_millis(30), &settings), None);
        assert_eq!(
            state.tick(Duration::from_millis(20), &settings),
            Some(Action::Left)
        );

        state.release();
        assert_eq!(state, KeyRepeatState::Idle);
        assert_eq!(state.tick(Duration::from_millis(1000), &settings), None);
    }
}
