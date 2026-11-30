//! Font configuration components for `InstancedText<T>` entities.
//!
//! Uses `bevy::text::TextFont` for font source + size, `bevy::text::LineHeight`
//! for row height (same as Bevy's text pipeline). Companion components carry
//! monospace-specific extensions:
//! - [`MonoFontFaces`] — bold/italic face handles and synthesis settings.
//! - [`MonoCellWidth`] — character advance width (no Bevy equivalent).

use bevy::prelude::*;
use bevy::text::{FontSize, RemSize};

/// Default baseline-offset ratio (~32% of font size) matching typographic layout defaults.
pub const DEFAULT_BASELINE_OFFSET_RATIO: f32 = 0.32;

/// Faux bold/italic synthesis settings for when a dedicated font face isn't provided.
///
/// `bold_stroke_px`: x-offset used to double-draw glyphs for faux bold (~0.6 px).
/// `italic_skew`: shear slope for faux italic (~0.21 ≈ 12°).
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Default, Debug)]
pub struct FontSynthesis {
    pub weight: bool,
    pub style: bool,
    pub bold_stroke_px: f32,
    pub italic_skew: f32,
}

impl Default for FontSynthesis {
    fn default() -> Self {
        Self {
            weight: true,
            style: true,
            bold_stroke_px: 0.6,
            italic_skew: 0.21,
        }
    }
}

/// Bold and italic face handles for a monospace font family, plus synthesis
/// fallback settings.
#[derive(Component, Clone, Debug, Default, Reflect)]
#[reflect(Component, Default, Debug)]
pub struct MonoFontFaces {
    pub font_bold: Option<Handle<Font>>,
    pub font_italic: Option<Handle<Font>>,
    pub font_bold_italic: Option<Handle<Font>>,
    pub font_synthesis: FontSynthesis,
}

impl MonoFontFaces {
    pub fn with_bold(mut self, handle: Handle<Font>) -> Self {
        self.font_bold = Some(handle);
        self
    }

    pub fn with_italic(mut self, handle: Handle<Font>) -> Self {
        self.font_italic = Some(handle);
        self
    }

    pub fn with_bold_italic(mut self, handle: Handle<Font>) -> Self {
        self.font_bold_italic = Some(handle);
        self
    }
}

/// Advance width of one monospace cell in logical pixels.
///
/// Used up-front for viewport culling, cursor placement, and wrap budgets.
/// Defaults to `14.0 * 0.6 = 8.4` logical px.
#[derive(Component, Clone, Copy, Debug, Reflect)]
#[reflect(Component, Default, Debug)]
pub struct MonoCellWidth {
    pub px: f32,
}

impl MonoCellWidth {
    pub fn from_font_size(font_size: f32) -> Self {
        Self {
            px: font_size * 0.6,
        }
    }
}

impl Default for MonoCellWidth {
    fn default() -> Self {
        Self::from_font_size(14.0)
    }
}

/// Resolve `LineHeight` to pixels given a `font_size` (`f32` or [`FontSize`]
/// evaluated with default fallback context).
#[inline]
pub fn resolve_line_height(
    line_height: bevy::text::LineHeight,
    font_size: impl Into<FontSizePx>,
) -> f32 {
    let font_size = font_size.into().0;
    match line_height {
        bevy::text::LineHeight::Px(px) => px,
        bevy::text::LineHeight::RelativeToFont(scale) => scale * font_size,
    }
}

/// Resolve `LineHeight` using an explicit viewport size and `RemSize` for
/// `Vw`/`Vh`/`Rem` font sizes.
#[inline]
pub fn resolve_line_height_with(
    line_height: bevy::text::LineHeight,
    font_size: FontSize,
    viewport_size: Vec2,
    rem_size: RemSize,
) -> f32 {
    let px = font_size_px_with(font_size, viewport_size, rem_size);
    resolve_line_height(line_height, px)
}

/// Newtype wrapper enabling [`resolve_line_height`] to accept both a raw `f32`
/// and Bevy 0.20's [`FontSize`] enum.
pub struct FontSizePx(pub f32);

impl From<f32> for FontSizePx {
    fn from(v: f32) -> Self {
        FontSizePx(v)
    }
}

impl From<FontSize> for FontSizePx {
    fn from(v: FontSize) -> Self {
        FontSizePx(font_size_px(v))
    }
}

/// Resolve a Bevy 0.20 [`FontSize`] to logical pixels with a fallback
/// 1280×720 viewport and `RemSize::default()`. Prefer [`font_size_px_with`]
/// when the ECS `RemSize` and render-target size are available.
#[inline]
pub fn font_size_px(font_size: FontSize) -> f32 {
    font_size_px_with(font_size, Vec2::new(1280.0, 720.0), RemSize::default())
}

/// Resolve a Bevy 0.20 [`FontSize`] using an explicit viewport size and [`RemSize`].
#[inline]
pub fn font_size_px_with(font_size: FontSize, viewport_size: Vec2, rem_size: RemSize) -> f32 {
    font_size.eval(viewport_size, rem_size)
}

/// Canonical vertical text-band metrics within a display row.
/// Shared by `RowMetrics::row_glyph_band_with_height` and `render.rs`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RowBandMetrics {
    pub baseline_y_off: f32,
    pub cap_to_descender: f32,
    pub band_top_y_off: f32,
}

#[inline]
pub(crate) fn row_band_metrics(line_height: f32, baseline_offset: f32) -> RowBandMetrics {
    let baseline_y_off = line_height * 0.5 + baseline_offset;
    let cap_to_descender = baseline_y_off + baseline_offset * 0.6;
    let text_band_above_baseline = cap_to_descender * 0.25;
    let center_y_off = baseline_y_off - text_band_above_baseline;
    let band_top_y_off = center_y_off - cap_to_descender * 0.5;
    RowBandMetrics {
        baseline_y_off,
        cap_to_descender,
        band_top_y_off,
    }
}
