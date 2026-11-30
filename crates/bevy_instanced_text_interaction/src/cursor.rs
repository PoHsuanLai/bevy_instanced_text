//! Cursor appearance + caret/blink helpers.

use bevy::prelude::*;
use bevy_instanced_text::{CornerRadii, RectOverlay, RowVertical};
use serde::{Deserialize, Serialize};

use crate::key_repeat::KeyRepeatSettings;

/// Per-entity cursor appearance + key-repeat timing.
///
/// ```rust,ignore
/// commands.spawn((
///     TextEditor,
///     CursorSettings { blink_rate: 0.0, ..default() },
/// ));
/// ```
#[derive(Clone, Debug, Component, Serialize, Deserialize, Reflect)]
#[reflect(Component, Default, Debug)]
pub struct CursorSettings {
    pub style: CursorStyle,
    /// In pixels; for `Line` / `Block` widths.
    pub width: f32,
    /// Fraction of line height for `Line` / `Block` carets (ignored by `Underline`
    /// and `UnderlineThin`).
    pub height_multiplier: f32,
    /// Blink cycles per second; `<= 0.0` disables blinking.
    pub blink_rate: f32,
    /// Seconds the caret stays solid after cursor movement before blinking resumes.
    pub blink_pause_secs: f64,
    pub key_repeat: KeyRepeatSettings,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
#[reflect(Debug, PartialEq)]
pub enum CursorStyle {
    #[default]
    Line,
    Block,
    Underline,
    LineThin,
    BlockOutline,
    UnderlineThin,
}

impl Default for CursorSettings {
    fn default() -> Self {
        Self {
            style: CursorStyle::Line,
            width: 2.0,
            height_multiplier: 1.0,
            blink_rate: 0.5,
            blink_pause_secs: 0.5,
            key_repeat: KeyRepeatSettings::default(),
        }
    }
}

/// Per-entity blink-phase timestamp (`Time::elapsed_secs_f64()`).
#[derive(Component, Default, Reflect)]
#[reflect(Component, Default)]
pub struct BlinkPhase {
    pub last_change_secs: f64,
}

/// Returns whether the caret should be drawn this frame.
pub fn cursor_blink_visible(
    blink_rate: f32,
    pause_secs: f64,
    now_secs: f64,
    last_move_secs: f64,
) -> bool {
    if blink_rate <= 0.0 {
        return true;
    }
    let time_since_move = now_secs - last_move_secs;
    if time_since_move < pause_secs {
        return true;
    }
    let blink_time = (time_since_move - pause_secs) as f32;
    let phase = (blink_time * blink_rate) % 1.0;
    phase < 0.5
}

/// Build a caret `RectOverlay` for the given display row + horizontal pixel.
pub fn caret_overlay(
    display_row: u32,
    x_left: f32,
    settings: &CursorSettings,
    color: Color,
) -> RectOverlay {
    let x_right = x_left + caret_width(settings);
    RectOverlay {
        display_row,
        x_range: x_left..x_right,
        vertical: caret_vertical(settings),
        color,
        z: 1,
        corners: CornerRadii::ZERO,
    }
}

fn caret_width(settings: &CursorSettings) -> f32 {
    match settings.style {
        CursorStyle::Line | CursorStyle::LineThin => settings.width,
        CursorStyle::Block
        | CursorStyle::BlockOutline
        | CursorStyle::Underline
        | CursorStyle::UnderlineThin => settings.width.max(1.0),
    }
}

fn caret_vertical(settings: &CursorSettings) -> RowVertical {
    match settings.style {
        CursorStyle::Line
        | CursorStyle::LineThin
        | CursorStyle::Block
        | CursorStyle::BlockOutline => RowVertical::Caret {
            height_fraction: settings.height_multiplier,
        },
        CursorStyle::Underline => RowVertical::BottomBand { thickness: 2.0 },
        CursorStyle::UnderlineThin => RowVertical::BottomBand { thickness: 1.0 },
    }
}
