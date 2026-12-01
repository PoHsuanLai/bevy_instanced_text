//! Per-entity edit-affordance colors: the caret and the selection band.
//!
//! Bevy's [`TextCursorStyle`] (used by `EditableText`) is honored when present
//! on the same entity: see [`caret_color`] and [`selection_color`].

use bevy::prelude::*;
use bevy::text::TextCursorStyle;

/// Caret color.
#[derive(Component, Clone, Copy, Debug, Reflect, Deref, DerefMut)]
#[reflect(Component, Default, Debug)]
pub struct TextCursorColor(pub Color);

impl Default for TextCursorColor {
    fn default() -> Self {
        Self(Color::srgb(0.933, 0.933, 0.933))
    }
}

impl<T: Into<Color>> From<T> for TextCursorColor {
    fn from(color: T) -> Self {
        Self(color.into())
    }
}

/// Selection highlight background color.
#[derive(Component, Clone, Copy, Debug, Reflect, Deref, DerefMut)]
#[reflect(Component, Default, Debug)]
pub struct TextSelectionColor(pub Color);

impl Default for TextSelectionColor {
    fn default() -> Self {
        Self(Color::srgba(0.231, 0.373, 0.604, 0.4))
    }
}

impl<T: Into<Color>> From<T> for TextSelectionColor {
    fn from(color: T) -> Self {
        Self(color.into())
    }
}

/// Resolve the caret color: Bevy's [`TextCursorStyle::color`] wins, then
/// [`TextCursorColor`], then the default.
pub fn caret_color(style: Option<&TextCursorStyle>, color: Option<&TextCursorColor>) -> Color {
    style
        .map(|s| s.color)
        .or_else(|| color.map(|c| c.0))
        .unwrap_or_else(|| TextCursorColor::default().0)
}

/// Resolve the selection color: Bevy's [`TextCursorStyle::selection_color`]
/// wins, then [`TextSelectionColor`], then the default.
pub fn selection_color(
    style: Option<&TextCursorStyle>,
    color: Option<&TextSelectionColor>,
) -> Color {
    style
        .map(|s| s.selection_color)
        .or_else(|| color.map(|c| c.0))
        .unwrap_or_else(|| TextSelectionColor::default().0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bevy_cursor_style_takes_precedence_with_fallbacks() {
        let style = TextCursorStyle {
            color: Color::srgb(1.0, 0.0, 0.0),
            selection_color: Color::srgb(0.0, 1.0, 0.0),
            ..default()
        };
        let ours_c = TextCursorColor(Color::srgb(0.0, 0.0, 1.0));
        let ours_s = TextSelectionColor(Color::srgb(0.0, 0.0, 1.0));
        assert_eq!(caret_color(Some(&style), Some(&ours_c)), style.color);
        assert_eq!(caret_color(None, Some(&ours_c)), ours_c.0);
        assert_eq!(caret_color(None, None), TextCursorColor::default().0);
        assert_eq!(
            selection_color(Some(&style), Some(&ours_s)),
            style.selection_color
        );
        assert_eq!(selection_color(None, Some(&ours_s)), ours_s.0);
        assert_eq!(selection_color(None, None), TextSelectionColor::default().0);
    }
}
