//! Cursor appearance, typed blink state machine, and caret overlay helpers.
//!
//! Key repeat is not configured here: like Bevy's own text input, keyboard
//! handling relies on OS auto-repeat (`KeyboardInput::repeat` events). When an
//! entity also carries Bevy's `TextCursorStyle`, its colors take precedence over
//! [`TextCursorColor`](crate::TextCursorColor) /
//! [`TextSelectionColor`](crate::TextSelectionColor); see [`caret_color`](crate::caret_color).

use core::time::Duration;

use crate::view::{CornerRadii, DisplayRow, RowRect, RowSpanX, RowVertical};
use bevy::prelude::*;

/// Per-entity cursor appearance configuration.
#[derive(Clone, Copy, Debug, Component, Reflect)]
#[cfg_attr(feature = "serialize", derive(serde::Serialize, serde::Deserialize))]
#[reflect(Component, Default, Debug)]
pub struct CursorSettings {
    /// Caret geometry.
    pub style: CursorStyle,
    /// Width in logical pixels for vertical/block carets.
    pub width: f32,
    /// Fraction of row band height for `Line` / `Block` carets.
    pub height_multiplier: f32,
    /// Full blink period, on then off (`None` disables blinking and keeps the
    /// caret solid). Like `EditableText::cursor_blink_period` in Bevy, whose
    /// default of one second this shares: the caret is visible for the first
    /// half of each period.
    pub blink_period: Option<Duration>,
    /// Duration the caret stays solid after cursor movement before blinking resumes.
    pub blink_pause: Duration,
}

/// Visual geometry of a rendered caret.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
#[cfg_attr(feature = "serialize", derive(serde::Serialize, serde::Deserialize))]
#[reflect(Default, Debug, PartialEq)]
#[non_exhaustive]
pub enum CursorStyle {
    /// A thin vertical bar before the character.
    #[default]
    Line,
    /// A box covering the whole character cell.
    Block,
    /// A bar along the bottom of the character cell.
    Underline,
    /// A thinner bar along the bottom of the character cell.
    UnderlineThin,
}

impl CursorSettings {
    /// Time the caret stays on (and then off) within one blink period.
    pub fn blink_half_period(&self) -> Option<Duration> {
        self.blink_period.map(|p| p / 2)
    }
}

impl Default for CursorSettings {
    fn default() -> Self {
        Self {
            style: CursorStyle::Line,
            width: 2.0,
            height_multiplier: 1.0,
            blink_period: Some(Duration::from_secs(1)),
            blink_pause: Duration::from_millis(500),
        }
    }
}

/// Explicit cursor blink state machine.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
pub enum CursorBlink {
    /// Blinking disabled — caret stays continuously visible.
    #[default]
    Solid,
    /// Cursor recently moved; caret stays visible until `remaining` elapses.
    PauseAfterMove {
        /// Time left before blinking resumes.
        remaining: Duration,
    },
    /// Actively blinking across half-period toggles.
    Blinking {
        /// Time since the last visibility toggle.
        elapsed: Duration,
        /// Whether the caret is currently drawn.
        visible: bool,
    },
}

impl CursorBlink {
    /// Reset blink phase after cursor movement according to `settings`.
    pub fn reset_on_move(&mut self, settings: &CursorSettings) {
        if settings.blink_period.is_none() {
            *self = Self::Solid;
        } else if !settings.blink_pause.is_zero() {
            *self = Self::PauseAfterMove {
                remaining: settings.blink_pause,
            };
        } else {
            *self = Self::Blinking {
                elapsed: Duration::ZERO,
                visible: true,
            };
        }
    }

    /// Advance the blink state machine by `delta`.
    pub fn tick(&mut self, delta: Duration, settings: &CursorSettings) {
        let Some(half_period) = settings.blink_half_period().filter(|d| !d.is_zero()) else {
            *self = Self::Solid;
            return;
        };

        match *self {
            Self::Solid => {
                *self = Self::PauseAfterMove {
                    remaining: settings.blink_pause,
                };
            }
            Self::PauseAfterMove { remaining } => {
                if delta >= remaining {
                    let overflow = delta - remaining;
                    let toggles = overflow.as_nanos() / half_period.as_nanos();
                    let rem =
                        Duration::from_nanos((overflow.as_nanos() % half_period.as_nanos()) as u64);
                    *self = Self::Blinking {
                        elapsed: rem,
                        visible: toggles.is_multiple_of(2),
                    };
                } else {
                    *self = Self::PauseAfterMove {
                        remaining: remaining - delta,
                    };
                }
            }
            Self::Blinking { elapsed, visible } => {
                let total = elapsed.saturating_add(delta);
                let flips = total.as_nanos() / half_period.as_nanos();
                let rem = Duration::from_nanos((total.as_nanos() % half_period.as_nanos()) as u64);
                *self = Self::Blinking {
                    elapsed: rem,
                    visible: if flips.is_multiple_of(2) {
                        visible
                    } else {
                        !visible
                    },
                };
            }
        }
    }

    /// Whether the caret should currently be painted.
    pub const fn is_visible(&self) -> bool {
        match *self {
            Self::Solid | Self::PauseAfterMove { .. } => true,
            Self::Blinking { visible, .. } => visible,
        }
    }
}

/// Build a caret [`RowRect`] for the given `display_row` and line-local `x_left`.
pub fn caret_overlay(
    display_row: impl Into<DisplayRow>,
    x_left: f32,
    settings: &CursorSettings,
    color: Color,
) -> RowRect {
    let x_right = x_left + caret_width(settings);
    RowRect {
        display_row: display_row.into(),
        horizontal: RowSpanX::new(x_left, x_right),
        vertical: caret_vertical(settings),
        color,
        corners: CornerRadii::ZERO,
    }
}

fn caret_width(settings: &CursorSettings) -> f32 {
    match settings.style {
        CursorStyle::Line => settings.width,
        CursorStyle::Block | CursorStyle::Underline | CursorStyle::UnderlineThin => {
            settings.width.max(1.0)
        }
    }
}

fn caret_vertical(settings: &CursorSettings) -> RowVertical {
    match settings.style {
        CursorStyle::Line | CursorStyle::Block => RowVertical::Caret {
            height_fraction: settings.height_multiplier,
        },
        CursorStyle::Underline => RowVertical::BottomBand { thickness: 2.0 },
        CursorStyle::UnderlineThin => RowVertical::BottomBand { thickness: 1.0 },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_blink_pauses_then_oscillates() {
        let settings = CursorSettings::default();
        let mut blink = CursorBlink::default();
        blink.reset_on_move(&settings);
        assert!(blink.is_visible());

        blink.tick(Duration::from_millis(400), &settings);
        assert!(blink.is_visible());

        // Cross 500ms pause: enters Blinking visible=true; wait +500ms to toggle off.
        blink.tick(Duration::from_millis(100), &settings);
        assert!(blink.is_visible());
        blink.tick(Duration::from_millis(500), &settings);
        assert!(!blink.is_visible());
        blink.tick(Duration::from_millis(500), &settings);
        assert!(blink.is_visible());
    }

    #[test]
    fn default_period_matches_bevy_and_custom_period_is_honored() {
        assert_eq!(
            CursorSettings::default().blink_period,
            Some(Duration::from_secs(1))
        );
        // 2s period: 1s on, 1s off after the 500ms post-move pause.
        let settings = CursorSettings {
            blink_period: Some(Duration::from_secs(2)),
            ..default()
        };
        assert_eq!(settings.blink_half_period(), Some(Duration::from_secs(1)));
        let mut blink = CursorBlink::default();
        blink.reset_on_move(&settings);
        blink.tick(Duration::from_millis(500), &settings);
        blink.tick(Duration::from_millis(999), &settings);
        assert!(blink.is_visible());
        blink.tick(Duration::from_millis(2), &settings);
        assert!(!blink.is_visible());
        blink.tick(Duration::from_millis(1000), &settings);
        assert!(blink.is_visible());
        // A shorter period toggles sooner than the default.
        let fast = CursorSettings {
            blink_period: Some(Duration::from_millis(200)),
            blink_pause: Duration::ZERO,
            ..default()
        };
        let mut blink = CursorBlink::default();
        blink.reset_on_move(&fast);
        blink.tick(Duration::from_millis(100), &fast);
        assert!(!blink.is_visible());
    }

    #[test]
    fn disabled_blink_stays_solid() {
        let settings = CursorSettings {
            blink_period: None,
            ..default()
        };
        let mut blink = CursorBlink::default();
        blink.reset_on_move(&settings);
        blink.tick(Duration::from_secs(10), &settings);
        assert_eq!(blink, CursorBlink::Solid);
        assert!(blink.is_visible());
    }
}
