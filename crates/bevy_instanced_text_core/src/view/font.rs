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
    Disabled,
    /// Double-draw glyphs offset horizontally by `offset_px` pixels (~0.6 px).
    FauxStroke {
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
    pub bold: BoldSynthesis,
    pub italic: ItalicSynthesis,
}

/// Optional component supplying bold and italic face handles for a monospace
/// font family, plus synthesis fallback settings.
#[derive(Component, Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct MonoFontFaces {
    pub bold: Option<Handle<Font>>,
    pub italic: Option<Handle<Font>>,
    pub bold_italic: Option<Handle<Font>>,
    pub synthesis: FontSynthesis,
}

impl MonoFontFaces {
    pub fn with_bold(mut self, handle: Handle<Font>) -> Self {
        self.bold = Some(handle);
        self
    }

    pub fn with_italic(mut self, handle: Handle<Font>) -> Self {
        self.italic = Some(handle);
        self
    }

    pub fn with_bold_italic(mut self, handle: Handle<Font>) -> Self {
        self.bold_italic = Some(handle);
        self
    }
}

/// Advance width of one monospace cell in logical pixels.
///
/// Used up-front for viewport culling, cursor placement, and wrap budgets.
///
/// The default (`0.0`) is a placeholder: while a view keeps it,
/// [`sync_auto_cell_width`] derives the pitch from the view's [`TextFont`]
/// size (`0.6 em`, plus any [`LetterSpacing`](bevy::text::LetterSpacing)) and
/// keeps it up to date as the font size changes. Spawning the view with, or
/// later setting, any other value makes it explicit and stops the automatic
/// updates; re-insert `MonoCellWidth::default()` and [`AutoCellWidth::default()`]
/// to hand control back.
///
/// This is the full cell *pitch*: the glyph advance **plus** any
/// [`LetterSpacing`](bevy::text::LetterSpacing) set on the view, because
/// Bevy/parley add the spacing to every glyph advance. Wrap budgets, hit
/// testing and unshaped fallbacks use this value directly, so when the view
/// has non-zero letter spacing build it with
/// [`MonoCellWidth::with_letter_spacing`].
#[derive(Component, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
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

impl MonoCellWidth {
    /// Add a resolved letter spacing (logical px, see
    /// [`ShapeSettings::letter_spacing_px`](crate::atlas::ShapeSettings::letter_spacing_px))
    /// to the cell pitch.
    pub fn with_letter_spacing(self, letter_spacing_px: f32) -> Self {
        Self {
            px: self.px + letter_spacing_px,
        }
    }
}

impl Default for MonoCellWidth {
    fn default() -> Self {
        Self { px: 0.0 }
    }
}

/// Marks a view whose [`MonoCellWidth`] is derived from its font size by
/// [`sync_auto_cell_width`]. Required by `InstancedText`; removed as soon as
/// the cell width is set explicitly.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct AutoCellWidth {
    derived: Option<f32>,
}

#[derive(bevy::ecs::query::QueryData)]
#[query_data(mutable)]
pub struct AutoCellWidthQuery {
    entity: Entity,
    font: &'static TextFont,
    letter_spacing: Option<&'static bevy::text::LetterSpacing>,
    node: &'static bevy::ui::ComputedNode,
    target_info: Option<&'static bevy::ui::ComputedUiRenderTargetInfo>,
    mono: &'static mut MonoCellWidth,
    auto: &'static mut AutoCellWidth,
}

/// Keep [`MonoCellWidth`] at `0.6 em` of the view's font size (plus letter
/// spacing) for views that have not set it explicitly.
pub fn sync_auto_cell_width(
    mut commands: Commands,
    rem_size: Res<RemSize>,
    mut views: Query<AutoCellWidthQuery>,
) {
    for view in &mut views {
        let AutoCellWidthQueryItem {
            entity,
            font,
            letter_spacing,
            node,
            target_info,
            mut mono,
            mut auto,
        } = view;
        let explicit = match auto.derived {
            None => mono.px != 0.0,
            Some(last) => mono.px != last,
        };
        if explicit {
            commands.entity(entity).remove::<AutoCellWidth>();
            continue;
        }
        let viewport = target_info.map_or_else(
            || node.size() * node.inverse_scale_factor(),
            |i| i.logical_size(),
        );
        let font_px = font_size_px_with(font.font_size, viewport, *rem_size);
        let Some(font_px) = sanitize_font_px(font_px) else {
            continue;
        };
        let spacing = match letter_spacing.copied().unwrap_or_default() {
            bevy::text::LetterSpacing::Px(px) => px,
            bevy::text::LetterSpacing::Rem(rem) => rem * rem_size.0,
        };
        let derived = MonoCellWidth::from_font_size(font_px)
            .with_letter_spacing(spacing)
            .px;
        if auto.derived != Some(derived) {
            auto.derived = Some(derived);
        }
        if mono.px != derived {
            mono.px = derived;
        }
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
/// Shared by `RowMetrics::row_glyph_band_with_height` and the render crate's batch
/// builder. Low-level: exposed for `bevy_instanced_text_render`.
#[derive(Clone, Copy, Debug)]
pub struct RowBandMetrics {
    pub baseline_y_offset: f32,
    pub cap_to_descender: f32,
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

    fn synced_cell_width(world: &mut World, entity: Entity) -> f32 {
        use bevy::ecs::system::RunSystemOnce;
        world.run_system_once(sync_auto_cell_width).unwrap();
        world.get::<MonoCellWidth>(entity).unwrap().px
    }

    #[test]
    fn cell_width_follows_font_size_until_set_explicitly() {
        use crate::view::text::InstancedText;
        let mut world = World::new();
        world.insert_resource(RemSize::default());
        let font = |size| TextFont::from_font_size(size);
        let auto = world
            .spawn((InstancedText::<String>::new("x"), font(20.0)))
            .id();
        let explicit = world
            .spawn((
                InstancedText::<String>::new("x"),
                font(20.0),
                MonoCellWidth { px: 9.0 },
            ))
            .id();
        assert!((synced_cell_width(&mut world, auto) - 12.0).abs() < 1e-4);
        assert_eq!(synced_cell_width(&mut world, explicit), 9.0);

        world.entity_mut(auto).insert(font(30.0));
        world.entity_mut(explicit).insert(font(30.0));
        assert!((synced_cell_width(&mut world, auto) - 18.0).abs() < 1e-4);
        assert_eq!(synced_cell_width(&mut world, explicit), 9.0);
        assert!(world.get::<AutoCellWidth>(explicit).is_none());

        world.get_mut::<MonoCellWidth>(auto).unwrap().px = 7.0;
        world.entity_mut(auto).insert(font(40.0));
        assert_eq!(synced_cell_width(&mut world, auto), 7.0);
    }

    #[test]
    fn cell_pitch_includes_letter_spacing() {
        let cell = MonoCellWidth::from_font_size(10.0).with_letter_spacing(1.5);
        assert!((cell.px - 7.5).abs() < 1e-6);
    }
}
