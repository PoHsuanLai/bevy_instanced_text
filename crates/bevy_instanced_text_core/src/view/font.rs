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

/// Largest font size, in logical pixels, that is shaped and rasterised. Larger
/// sizes are clamped to it; Bevy itself only warns above this size, but
/// rasterising far beyond it panics in the glyph rasteriser or exceeds any
/// texture limit.
pub const MAX_FONT_SIZE_PX: f32 = 1000.0;

/// Validate a resolved font size: `None` when it is NaN, infinite or not
/// positive (nothing is drawn, like Bevy for sizes `<= 0`), otherwise the size
/// clamped to [`MAX_FONT_SIZE_PX`].
#[inline]
pub fn sanitize_font_px(font_px: f32) -> Option<f32> {
    (font_px.is_finite() && font_px > 0.0).then(|| font_px.min(MAX_FONT_SIZE_PX))
}

/// Faux-bold synthesis strategy when no bold font face is loaded.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Default, Debug, PartialEq)]
#[non_exhaustive]
pub enum BoldSynthesis {
    /// Draw bold text with the regular face.
    Disabled,
    /// Double-draw glyphs offset horizontally by `offset_px` pixels (~0.6 px).
    FauxStroke {
        /// Horizontal offset of the second draw, in pixels.
        offset_px: f32,
    },
}

impl Default for BoldSynthesis {
    fn default() -> Self {
        Self::FauxStroke { offset_px: 0.6 }
    }
}

/// Faux-italic synthesis strategy when no italic font face is loaded.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Default, Debug, PartialEq)]
#[non_exhaustive]
pub enum ItalicSynthesis {
    /// Draw italic text upright.
    Disabled,
    /// Shear glyphs horizontally by `skew` (~0.21 ≈ 12°).
    Skew(f32),
}

impl Default for ItalicSynthesis {
    fn default() -> Self {
        Self::Skew(0.21)
    }
}

/// Faux bold/italic synthesis settings for when a dedicated font face isn't provided.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(Default, Debug, PartialEq)]
pub struct FontSynthesis {
    /// Bold synthesis strategy.
    pub bold: BoldSynthesis,
    /// Italic synthesis strategy.
    pub italic: ItalicSynthesis,
}

/// Optional component supplying bold and italic face handles for a monospace
/// font family, plus synthesis fallback settings.
#[derive(Component, Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct MonoFontFaces {
    /// Bold face.
    pub bold: Option<Handle<Font>>,
    /// Italic face.
    pub italic: Option<Handle<Font>>,
    /// Bold italic face.
    pub bold_italic: Option<Handle<Font>>,
    /// Synthesis used for any face that is `None`.
    pub synthesis: FontSynthesis,
}

impl MonoFontFaces {
    /// Set the bold face.
    pub fn with_bold(mut self, handle: Handle<Font>) -> Self {
        self.bold = Some(handle);
        self
    }

    /// Set the italic face.
    pub fn with_italic(mut self, handle: Handle<Font>) -> Self {
        self.italic = Some(handle);
        self
    }

    /// Set the bold italic face.
    pub fn with_bold_italic(mut self, handle: Handle<Font>) -> Self {
        self.bold_italic = Some(handle);
        self
    }
}

/// Advance width of one monospace cell, like [`LineHeight`](bevy::text::LineHeight)
/// but for the horizontal axis.
///
/// Used up-front for viewport culling, cursor placement, and wrap budgets.
/// The default, `RelativeToFont(0.6)`, follows the view's font size.
///
/// [`MonoCellWidth::pitch`] gives the full cell *pitch*: the glyph advance
/// **plus** any [`LetterSpacing`](bevy::text::LetterSpacing) set on the view,
/// because Bevy/parley add the spacing to every glyph advance. A
/// [`Px`](Self::Px) width is taken as the full pitch (include the spacing
/// yourself); a [`RelativeToFont`](Self::RelativeToFont) width gets the
/// spacing added.
#[derive(Component, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
pub enum MonoCellWidth {
    /// A fixed cell pitch in logical pixels.
    Px(f32),
    /// A multiple of the view's resolved font size.
    RelativeToFont(f32),
}

impl MonoCellWidth {
    /// A `Px` width of `0.6 em` for `font_size` logical pixels.
    pub fn from_font_size(font_size: f32) -> Self {
        Self::Px(font_size * 0.6)
    }

    /// The glyph advance in logical pixels for a resolved `font_px`, without
    /// letter spacing.
    #[inline]
    pub fn resolve(&self, font_px: f32) -> f32 {
        match *self {
            Self::Px(px) => px,
            Self::RelativeToFont(scale) => scale * font_px,
        }
    }

    /// The full cell pitch for a resolved `font_px` and a resolved letter
    /// spacing (see [`ShapeSettings::letter_spacing_px`](crate::atlas::ShapeSettings::letter_spacing_px)).
    #[inline]
    pub fn pitch(&self, font_px: f32, letter_spacing_px: f32) -> f32 {
        match *self {
            Self::Px(px) => px,
            Self::RelativeToFont(scale) => scale * font_px + letter_spacing_px,
        }
    }
}

impl MonoCellWidth {
    /// The full cell pitch of a view with `font` and `letter_spacing`, given
    /// the viewport used to resolve its font size. An unusable font size
    /// (see [`sanitize_font_px`]) yields `0.0` for a relative width.
    pub fn pitch_for_view(
        &self,
        font: &TextFont,
        letter_spacing: Option<&bevy::text::LetterSpacing>,
        viewport_size: Vec2,
        rem_size: RemSize,
    ) -> f32 {
        let font_px = sanitize_font_px(font_size_px_with(font.font_size, viewport_size, rem_size));
        match (*self, font_px) {
            (Self::RelativeToFont(_), None) => 0.0,
            (_, font_px) => self.pitch(
                font_px.unwrap_or_default(),
                letter_spacing_px(letter_spacing, rem_size),
            ),
        }
    }
}

/// Resolve a view's optional [`LetterSpacing`](bevy::text::LetterSpacing) to
/// logical pixels.
#[inline]
pub fn letter_spacing_px(
    letter_spacing: Option<&bevy::text::LetterSpacing>,
    rem_size: RemSize,
) -> f32 {
    match letter_spacing.copied().unwrap_or_default() {
        bevy::text::LetterSpacing::Px(px) => px,
        bevy::text::LetterSpacing::Rem(rem) => rem * rem_size.0,
    }
}

impl Default for MonoCellWidth {
    fn default() -> Self {
        Self::RelativeToFont(0.6)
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
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontSizePx(pub f32);

impl From<f32> for FontSizePx {
    fn from(v: f32) -> Self {
        FontSizePx(v)
    }
}

/// Resolves `Vw`/`Vh`/`VMin`/`VMax`/`Rem` sizes against the fixed
/// [`FALLBACK_VIEWPORT`] and `RemSize::default()`, not the real render target.
/// Use [`resolve_line_height_with`] for those sizes.
impl From<FontSize> for FontSizePx {
    fn from(v: FontSize) -> Self {
        FontSizePx(font_size_px_with(v, FALLBACK_VIEWPORT, RemSize::default()))
    }
}

/// Viewport assumed by the fixed-viewport fallbacks when no render target is
/// known.
pub const FALLBACK_VIEWPORT: Vec2 = Vec2::new(1280.0, 720.0);

/// Resolve a Bevy 0.20 [`FontSize`] to logical pixels with a fixed 1280×720
/// viewport and `RemSize::default()`.
#[deprecated(
    since = "0.1.1",
    note = "resolves viewport and rem sizes against a fixed 1280×720 viewport; use `font_size_px_with` with the view's `ComputedUiRenderTargetInfo::logical_size()` and the `RemSize` resource"
)]
#[inline]
pub fn font_size_px(font_size: FontSize) -> f32 {
    font_size_px_with(font_size, FALLBACK_VIEWPORT, RemSize::default())
}

/// Resolve a Bevy 0.20 [`FontSize`] using an explicit viewport size and [`RemSize`].
#[inline]
pub fn font_size_px_with(font_size: FontSize, viewport_size: Vec2, rem_size: RemSize) -> f32 {
    font_size.eval(viewport_size, rem_size)
}

/// Canonical vertical text-band metrics within a display row.
/// Shared by `RowMetrics::row_glyph_band_with_height` and the render crate's batch
/// builder. Low-level: exposed for `bevy_instanced_text_render`.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct RowBandMetrics {
    /// Baseline distance from the row top.
    pub baseline_y_offset: f32,
    /// Distance from the cap height to the descender line.
    pub cap_to_descender: f32,
    /// Distance from the row top to the top of the glyph band.
    pub band_top_y_offset: f32,
}

/// Compute the [`RowBandMetrics`] for a row. Low-level helper shared with the render crate.
#[inline]
pub fn row_band_metrics(line_height: f32, baseline_offset: f32) -> RowBandMetrics {
    let baseline_y_offset = line_height * 0.5 + baseline_offset;
    let cap_to_descender = baseline_y_offset + baseline_offset * 0.6;
    let text_band_above_baseline = cap_to_descender * 0.25;
    let center_y_offset = baseline_y_offset - text_band_above_baseline;
    let band_top_y_offset = center_y_offset - cap_to_descender * 0.5;
    RowBandMetrics {
        baseline_y_offset,
        cap_to_descender,
        band_top_y_offset,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_width_follows_font_size_unless_fixed() {
        let relative = MonoCellWidth::default();
        let fixed = MonoCellWidth::Px(9.0);
        assert!((relative.resolve(20.0) - 12.0).abs() < 1e-4);
        assert_eq!(fixed.resolve(20.0), 9.0);
        assert!((relative.resolve(30.0) - 18.0).abs() < 1e-4);
        assert_eq!(fixed.resolve(30.0), 9.0);
    }

    #[test]
    fn relative_pitch_includes_letter_spacing() {
        let pitch = MonoCellWidth::default().pitch(10.0, 1.5);
        assert!((pitch - 7.5).abs() < 1e-6);
        assert_eq!(MonoCellWidth::Px(9.0).pitch(10.0, 1.5), 9.0);
    }
}
