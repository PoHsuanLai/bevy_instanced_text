//! Generic text view batching — converts [`DisplayLayout`] and below/above
//! [`RowRect`] slices into instanced [`GlyphBatch`] payloads without cloning
//! vertex arrays on transform/clip updates.

use bevy::platform::sync::Arc;
use core::ops::Range;

use bevy::asset::AssetId;
use bevy::math::Affine2;
use bevy::prelude::*;
use bevy::text::{FontAtlasSet, FontSource, FontWeight};
use bevy::ui::ComputedNode;
use bevy::ui::widget::TextShadow;

/// Resolve the strong `Handle<Image>` for an atlas texture in `font_atlas_set`.
fn atlas_image_handle(font_atlas_set: &FontAtlasSet, id: AssetId<Image>) -> Option<Handle<Image>> {
    for atlases in font_atlas_set.values() {
        for atlas in atlases {
            if atlas.texture.id() == id {
                return Some(atlas.texture.clone());
            }
        }
    }
    None
}

use bevy_instanced_text_core::atlas::{
    FontStyleFlags, GlyphAtlas, GlyphInfo, ShapeSettings, SolidQuadTexture, TextPipelineEnv, UvRect,
};
use bevy_instanced_text_core::view::DisplayRow;
use bevy_instanced_text_core::view::{
    BoldSynthesis, CornerRadii, DecorationMetrics, DisplayLayout, FontSynthesis, ItalicSynthesis,
    LayoutRow, LineShape, RowByte, RowRect, RowSpanX, RowVertical, ShapedGlyph, StyledRun,
    TextDecoration, TextStyle, expand_tabs, line_width, line_x_at_byte, row_band_metrics,
    shaping_text, tab_stop_px,
};

/// Resolved font faces for one render call.
#[derive(Clone, Debug, Default)]
pub struct FontFaces {
    /// Face used for regular text.
    pub regular: FontSource,
    /// Bold face, if loaded.
    pub bold: Option<Handle<Font>>,
    /// Italic face, if loaded.
    pub italic: Option<Handle<Font>>,
    /// Bold italic face, if loaded.
    pub bold_italic: Option<Handle<Font>>,
    /// Synthesis applied when a face is missing.
    pub synthesis: FontSynthesis,
}

impl FontFaces {
    /// Single-face shorthand. Bold/italic slots empty, default synthesis enabled.
    pub fn single(regular: Option<Handle<Font>>) -> Self {
        Self {
            regular: regular.map_or_else(FontSource::default, FontSource::Handle),
            bold: None,
            italic: None,
            bold_italic: None,
            synthesis: FontSynthesis::default(),
        }
    }

    fn pick(&self, bold: bool, italic: bool) -> FontSource {
        match (bold, italic) {
            (true, true) => self
                .bold_italic
                .as_ref()
                .or(self.bold.as_ref())
                .or(self.italic.as_ref())
                .map(|h| FontSource::Handle(h.clone()))
                .unwrap_or_else(|| self.regular.clone()),
            (true, false) => self
                .bold
                .as_ref()
                .map(|h| FontSource::Handle(h.clone()))
                .unwrap_or_else(|| self.regular.clone()),
            (false, true) => self
                .italic
                .as_ref()
                .map(|h| FontSource::Handle(h.clone()))
                .unwrap_or_else(|| self.regular.clone()),
            (false, false) => self.regular.clone(),
        }
    }

    fn needs_synth(&self, bold: bool, italic: bool, has_custom_run_font: bool) -> (bool, bool) {
        if has_custom_run_font {
            return (false, false);
        }
        let bold_synth = bold
            && matches!(self.synthesis.bold, BoldSynthesis::FauxStroke { .. })
            && match (bold, italic) {
                (true, true) => self.bold_italic.is_none() && self.bold.is_none(),
                (true, false) => self.bold.is_none(),
                _ => false,
            };
        let italic_synth = italic
            && matches!(self.synthesis.italic, ItalicSynthesis::Skew(_))
            && match (bold, italic) {
                (true, true) => self.bold_italic.is_none() && self.italic.is_none(),
                (false, true) => self.italic.is_none(),
                _ => false,
            };
        (bold_synth, italic_synth)
    }
}

/// CSS-style bold threshold (`>= Semibold` selects bold face/synthesis).
fn run_is_bold(run: &StyledRun) -> bool {
    matches!(run.style.font_weight, Some(w) if w >= FontWeight::SEMIBOLD)
}

/// GPU instance data for one quad (glyph, background band, overlay, or underline),
/// packed into 40 bytes. Matches the vertex attributes in `text.wesl` and
/// `InstancedTextPipeline::specialize`.
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct TextQuadInstance {
    /// Top-left corner in node-local logical pixels.
    pub position: Vec2,
    /// Size in logical pixels.
    pub size: Vec2,
    /// Atlas UV rectangle `[min.x, min.y, max.x, max.y]` as unorm16.
    pub(crate) uv: [u16; 4],
    /// Color as sRGB red, green, blue and linear alpha, unorm8.
    pub(crate) color: [u8; 4],
    /// Corner radii `[tl, tr, bl, br]` in 1/32 pixel.
    pub(crate) corner_radii: [u16; 4],
    /// Draw-order bias and horizontal skew (`0` = upright), as signed 1/4096 units.
    pub(crate) z_skew: [i16; 2],
}

/// Fixed-point scale of [`TextQuadInstance::corner_radii`].
pub(crate) const CORNER_RADIUS_UNITS: f32 = 32.0;
/// Fixed-point scale of the skew in [`TextQuadInstance::z_skew`].
pub(crate) const SKEW_UNITS: f32 = 4096.0;

impl TextQuadInstance {
    /// Pack a quad. `color` is linear RGBA; `skew` is the horizontal shear
    /// factor used for italic simulation (`0.0` = normal).
    pub fn new(
        position: Vec2,
        size: Vec2,
        uv: UvRect,
        color: [f32; 4],
        corner_radii: CornerRadii,
        z_index: f32,
        skew: f32,
    ) -> Self {
        let unorm16 = |v: f32| (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
        let radius = |r: f32| (r.max(0.0) * CORNER_RADIUS_UNITS).round().min(65535.0) as u16;
        let srgb = Srgba::from(LinearRgba::new(color[0], color[1], color[2], color[3]));
        let unorm8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        Self {
            position,
            size,
            uv: [
                unorm16(uv.min.x),
                unorm16(uv.min.y),
                unorm16(uv.max.x),
                unorm16(uv.max.y),
            ],
            color: [
                unorm8(srgb.red),
                unorm8(srgb.green),
                unorm8(srgb.blue),
                unorm8(color[3]),
            ],
            corner_radii: [
                radius(corner_radii.tl),
                radius(corner_radii.tr),
                radius(corner_radii.bl),
                radius(corner_radii.br),
            ],
            z_skew: [
                z_index.round().clamp(-32768.0, 32767.0) as i16,
                (skew * SKEW_UNITS).round().clamp(-32768.0, 32767.0) as i16,
            ],
        }
    }
}

/// Per-batch render component holding quad instances and the bound atlas image.
/// Backed by `Arc<[TextQuadInstance]>` so transform/clip extraction avoids cloning
/// instance buffers.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct GlyphBatch {
    /// The quad instances.
    pub instances: Arc<[TextQuadInstance]>,
    /// The atlas image the instances sample.
    pub atlas_texture: Handle<Image>,
}

/// Per-batch affine, clip rect, and UI camera routing for one text view batch.
#[derive(Component, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Component, Debug, PartialEq)]
#[non_exhaustive]
pub struct BatchDrawData {
    /// Transform from node-local to render space.
    pub affine: Affine2,
    /// Clip rectangle, if any.
    pub clip: Option<Rect>,
    /// UI stacking index.
    pub stack_index: u32,
    /// The camera the batch renders through.
    pub target_camera: Option<Entity>,
    /// Ordering among batches of the same view.
    pub sub_order: f32,
}

/// Everything the batch builder needs to turn a view's layout into instances.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct TextBatchContext {
    /// View-level defaults from Bevy's text decoration components.
    pub view_style: ViewTextStyle,
    /// Selected glyph color and the selected row spans (see [`SelectedText`]).
    pub selected: Option<SelectedText>,
    /// Left edge of the content area.
    pub content_start_x: f32,
    /// Inset from the right edge of the content area.
    pub content_end_inset_x: f32,
    /// Horizontal scroll offset in logical pixels.
    pub horizontal_scroll_offset: f32,
    /// Font size in logical pixels.
    pub font_size: f32,
    /// Resolved font faces.
    pub faces: FontFaces,
    /// Shaping settings (weight/width/style/features/variations/spacing/hinting/smoothing).
    pub shape: ShapeSettings,
    /// Horizontal justification of rows.
    pub justify: bevy::text::Justify,
}

/// View-level text styling resolved from Bevy's own components on an
/// `InstancedText` entity: [`TextBackgroundColor`],
/// [`Underline`] / [`UnderlineColor`],
/// [`Strikethrough`] /
/// [`StrikethroughColor`] and
/// [`TextShadow`].
///
/// Plain data gathered from those components by the sync system (they are not
/// duplicated as components). They act as defaults for every run: a run's own
/// [`TextStyle`] `bg` wins over the view background, and run decoration flags
/// are added to the view's.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct ViewTextStyle {
    /// View-wide background color.
    pub background: Option<Color>,
    /// Whether the view is underlined.
    pub underline: bool,
    /// Color of the view-wide underline.
    pub underline_color: Option<Color>,
    /// Whether the view is struck through.
    pub strikethrough: bool,
    /// Color of the view-wide strikethrough.
    pub strikethrough_color: Option<Color>,
    /// Text shadow.
    pub shadow: Option<TextShadow>,
}

/// One selected horizontal span on a display row, in row-local pixels (the same
/// space as [`RowSpanX::Range`]).
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Debug, PartialEq)]
pub struct SelectedRowSpan {
    /// Row the span is on.
    pub display_row: DisplayRow,
    /// Left edge of the span.
    pub x0: f32,
    /// Right edge of the span.
    pub x1: f32,
}

/// Glyphs inside these spans render in `color` (Bevy's
/// `TextCursorStyle::selected_text_color`). `rows` is sorted by `display_row`.
/// Maintained by the selection renderer for views whose cursor style sets a
/// selected text color; a change rebuilds only the text batches. Bevy has no
/// equivalent component (it keeps selection rects in `TextLayoutInfo`, which
/// this crate does not produce).
#[derive(Component, Clone, Debug, PartialEq, Reflect)]
#[reflect(Component, Debug, PartialEq)]
#[non_exhaustive]
pub struct SelectedText {
    /// Color of selected glyphs.
    pub color: Color,
    /// The selected spans, sorted by display row.
    pub rows: Arc<[SelectedRowSpan]>,
}

/// Render layer ordering within a text view.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Hash, Reflect)]
#[reflect(Component, Debug, PartialEq)]
#[non_exhaustive]
pub enum BatchTier {
    /// Drawn below the text, such as backgrounds.
    Below,
    /// The glyphs themselves.
    Text,
    /// Drawn above the text, such as carets and underlines.
    Above,
}

impl BatchTier {
    /// Sort key; lower tiers draw first.
    pub const fn rank(self) -> u8 {
        match self {
            BatchTier::Below => 0,
            BatchTier::Text => 1,
            BatchTier::Above => 2,
        }
    }
}

/// CPU-prepared batch ready to sync into a [`GlyphBatch`] entity.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct PreparedBatch {
    /// Which tier the batch belongs to.
    pub tier: BatchTier,
    /// The atlas image the instances sample.
    pub texture: Handle<Image>,
    /// The quad instances.
    pub instances: Arc<[TextQuadInstance]>,
}

/// Small linear bucket per `(tier, AssetId<Image>)`.
#[derive(Default)]
struct TierBucket {
    buckets: Vec<(AssetId<Image>, Vec<TextQuadInstance>)>,
}

impl TierBucket {
    #[inline]
    fn push(&mut self, texture: AssetId<Image>, inst: TextQuadInstance) {
        if let Some((last_id, instances)) = self.buckets.last_mut()
            && *last_id == texture
        {
            instances.push(inst);
            return;
        }
        if let Some((_, instances)) = self.buckets.iter_mut().find(|(id, _)| *id == texture) {
            instances.push(inst);
            return;
        }
        self.buckets.push((texture, vec![inst]));
    }

    fn into_batches(
        self,
        tier: BatchTier,
        solid: &SolidQuadTexture,
        font_atlas_set: &FontAtlasSet,
        out: &mut Vec<PreparedBatch>,
    ) {
        let solid_id = solid.texture.id();
        for (id, instances) in self.buckets {
            if instances.is_empty() {
                continue;
            }
            let texture = if id == solid_id {
                solid.texture.clone()
            } else if let Some(handle) = atlas_image_handle(font_atlas_set, id) {
                handle
            } else {
                warn!(
                    "missing atlas image handle for AssetId {id:?}; dropping batch tier {tier:?}"
                );
                continue;
            };
            out.push(PreparedBatch {
                tier,
                texture,
                instances: Arc::from(instances),
            });
        }
    }
}

/// Build all GPU batches (`Below`, `Text`, and `Above`) for one `DisplayLayout`.
#[expect(
    clippy::too_many_arguments,
    reason = "Combines solid quad texture, shaping atlas, and pipeline resources for standalone batch callers"
)]
pub fn build_text_batches(
    layout: &DisplayLayout,
    below: &[RowRect],
    above: &[RowRect],
    viewport: &ComputedNode,
    solid: &SolidQuadTexture,
    atlas: &mut GlyphAtlas,
    env: &mut TextPipelineEnv<'_>,
    ctx: TextBatchContext,
) -> Vec<PreparedBatch> {
    let mut batches = build_overlay_batches(
        BatchTier::Below,
        below,
        layout,
        viewport,
        ctx.content_start_x,
        ctx.content_end_inset_x,
        ctx.horizontal_scroll_offset,
        solid,
        env.font_atlas_set,
    );
    batches.extend(build_layout_glyph_batches(
        layout, viewport, solid, atlas, env, &ctx,
    ));
    batches.extend(build_overlay_batches(
        BatchTier::Above,
        above,
        layout,
        viewport,
        ctx.content_start_x,
        ctx.content_end_inset_x,
        ctx.horizontal_scroll_offset,
        solid,
        env.font_atlas_set,
    ));
    batches
}

/// Build overlay-only batches for `BatchTier::Below` or `BatchTier::Above`
/// without shaping or rebuilding glyph text instances.
#[expect(
    clippy::too_many_arguments,
    reason = "Explicit viewport geometry lets overlay updates run without GlyphAtlas or TextPipelineEnv"
)]
pub fn build_overlay_batches(
    tier: BatchTier,
    rects: &[RowRect],
    layout: &DisplayLayout,
    viewport: &ComputedNode,
    content_start_x: f32,
    content_end_inset_x: f32,
    horizontal_scroll_offset: f32,
    solid: &SolidQuadTexture,
    font_atlas_set: &FontAtlasSet,
) -> Vec<PreparedBatch> {
    if rects.is_empty() {
        return Vec::new();
    }
    let inv = viewport.inverse_scale_factor();
    let logical = viewport.size() * inv;
    let base_line_start_x = content_start_x - horizontal_scroll_offset;
    let content_right_x = logical.x - content_end_inset_x;
    let solid_id = solid.texture.id();
    let mut bucket = TierBucket::default();

    for rect in rects {
        push_overlay_quad(
            rect,
            layout,
            base_line_start_x,
            content_right_x,
            solid.uv,
            solid_id,
            &mut bucket,
        );
    }

    let mut out = Vec::new();
    bucket.into_batches(tier, solid, font_atlas_set, &mut out);
    out
}

/// Build glyph and inline run-background/decoration batches (`Below` run backgrounds
/// + `Text` glyph/decoration quads) without caller-owned underlays/overlays.
pub fn build_layout_glyph_batches(
    layout: &DisplayLayout,
    viewport: &ComputedNode,
    solid: &SolidQuadTexture,
    atlas: &mut GlyphAtlas,
    env: &mut TextPipelineEnv<'_>,
    ctx: &TextBatchContext,
) -> Vec<PreparedBatch> {
    let default_line_height = layout.line_height;
    let char_width = layout.char_width;
    let baseline_offset = layout.baseline_offset;

    let inv = viewport.inverse_scale_factor();
    let logical = viewport.size() * inv;
    let content_width = (logical.x - ctx.content_start_x - ctx.content_end_inset_x).max(0.0);
    let base_line_start_x = ctx.content_start_x - ctx.horizontal_scroll_offset;

    let solid_uv = solid.uv;
    let solid_id = solid.texture.id();
    let mut text_bucket = TierBucket::default();
    let mut shadow_bucket = TierBucket::default();
    let mut line_below_bucket = TierBucket::default();
    let view = &ctx.view_style;
    let shadow = view.shadow.map(|s| (s.offset, linear_rgba(s.color)));
    let selected_color = ctx.selected.as_ref().map(|s| linear_rgba(s.color));
    let selected_rows: &[SelectedRowSpan] = ctx.selected.as_ref().map_or(&[], |s| &s.rows);

    for line in layout.lines.iter() {
        let line_height = line.line_height.unwrap_or(default_line_height);
        let base_y = line.y_top + line_height * 0.5 + baseline_offset;
        let line_width = line_width(line, char_width);
        let justify_offset = match ctx.justify {
            bevy::text::Justify::Left
            | bevy::text::Justify::Start
            | bevy::text::Justify::Justified => 0.0,
            bevy::text::Justify::Center => (content_width - line_width).max(0.0) * 0.5,
            bevy::text::Justify::Right | bevy::text::Justify::End => {
                (content_width - line_width).max(0.0)
            }
        };
        let line_x = base_line_start_x + line.x_offset + justify_offset;

        if let Some(bg) = line.line_bg {
            let margin = ctx.content_start_x;
            let bg_pad = if line.x_offset > 0.0 {
                char_width * 1.5
            } else {
                0.0
            };
            let bg_x_start = (line.x_offset - bg_pad).max(0.0);
            let line_corner_radius = line
                .runs
                .iter()
                .filter(|r| r.style.bg == Some(bg))
                .map(|r| r.style.corner_radius)
                .fold(0.0_f32, f32::max);
            line_below_bucket.push(
                solid_id,
                TextQuadInstance::new(
                    Vec2::new(margin + bg_x_start, line.y_top),
                    Vec2::new((content_width - bg_x_start).max(0.0), line_height),
                    solid_uv,
                    linear_rgba(bg),
                    CornerRadii::uniform(line_corner_radius),
                    0.0,
                    0.0,
                ),
            );
        }

        let anchor = RowAnchor { line_x, base_y };

        let shape_usable = line
            .shape
            .as_ref()
            .filter(|s| (s.font_size - ctx.font_size).abs() < f32::EPSILON)
            .filter(|_| {
                line.runs.iter().all(|r| {
                    r.style.font_scale.is_none_or(|scale| scale == 1.0)
                        && !run_is_bold(r)
                        && !r.style.is_italic()
                        && r.style
                            .font_style
                            .is_none_or(|style| style == ctx.shape.style)
                        && r.style.font.is_none()
                })
            });

        let selected = selected_color.map(|color| {
            let lo = selected_rows.partition_point(|r| r.display_row < line.display_row);
            let hi = selected_rows.partition_point(|r| r.display_row <= line.display_row);
            SelectedRun {
                color,
                spans: &selected_rows[lo..hi],
            }
        });

        // Unstyled rows paint as one run in the default foreground.
        let plain_run;
        let runs: &[StyledRun] = if line.runs.is_empty() {
            plain_run = [StyledRun::new(
                RowByte(0)..RowByte(line.text.len()),
                TextStyle::fg(layout.default_fg),
            )];
            &plain_run
        } else {
            &line.runs
        };

        for run in runs {
            let raw_range = run.byte_range.start.0..run.byte_range.end.0;
            if line.text.get(raw_range.clone()).is_none() {
                warn!(
                    "skipping StyledRun with invalid byte_range {:?} for row len {}",
                    raw_range,
                    line.text.len()
                );
                continue;
            }

            let seg_x_start = line_x_at_byte(line, run.byte_range.start, char_width);
            let seg_x_end = line_x_at_byte(line, run.byte_range.end, char_width);

            let bold = run_is_bold(run);
            let italic = run.style.is_italic();
            let (synth_bold, synth_italic) =
                ctx.faces
                    .needs_synth(bold, italic, run.style.font.is_some());
            let face = RunFace {
                source: if let Some(ref handle) = run.style.font {
                    FontSource::Handle(handle.clone())
                } else {
                    ctx.faces.pick(bold, italic)
                },
                flags: FontStyleFlags {
                    bold: bold && !synth_bold,
                    italic: italic && !synth_italic,
                },
                settings: run_shape_settings(&run.style, &ctx.shape),
            };

            let effective_skew = run.style.skew.unwrap_or(match ctx.faces.synthesis.italic {
                ItalicSynthesis::Skew(s) if synth_italic => run.style.oblique_skew().unwrap_or(s),
                _ => 0.0,
            });
            let stroke_offset_px = match ctx.faces.synthesis.bold {
                BoldSynthesis::FauxStroke { offset_px } if synth_bold && offset_px > 0.0 => {
                    offset_px
                }
                _ => 0.0,
            };
            let style = RunStyle {
                color: linear_rgba(run.style.fg),
                skew: effective_skew,
                stroke_offset_px,
                selected,
                tint_color_glyphs: false,
            };
            let seg_font_size = ctx.font_size * run.style.font_scale.unwrap_or(1.0);
            let paint = RunPaint {
                anchor,
                style,
                face,
                seg_x_start,
                seg_font_size,
                tab_px: tab_stop_px(char_width),
            };

            let decor = resolve_run_decor(&run.style, view);

            if let Some(bg) = decor.background
                && line.line_bg != Some(bg)
            {
                emit_run_with_bg(
                    line,
                    run,
                    &paint,
                    BgBand {
                        seg_x_end,
                        line_height,
                        baseline_offset,
                        color: bg,
                    },
                    solid,
                    atlas,
                    env,
                    shape_usable,
                    RenderTargets {
                        below: &mut line_below_bucket,
                        text: &mut text_bucket,
                    },
                );
            } else {
                emit_run_glyphs_only(
                    line,
                    run,
                    &paint,
                    atlas,
                    env,
                    shape_usable,
                    &mut text_bucket,
                );
            }

            let band = RowBand {
                anchor,
                line_height,
                baseline_offset,
                x_start: seg_x_start,
                x_end: seg_x_end,
            };
            let font_decor = if decor.decoration.is_empty() {
                None
            } else {
                run_decoration_metrics(&paint, atlas, env)
            };
            if !decor.decoration.is_empty() {
                emit_run_decoration(
                    decor.decoration,
                    decor.colors,
                    font_decor,
                    band,
                    solid_uv,
                    solid_id,
                    &mut text_bucket,
                );
            }

            if let Some((offset, color)) = shadow {
                let shadow_anchor = RowAnchor {
                    line_x: anchor.line_x + offset.x,
                    base_y: anchor.base_y + offset.y,
                };
                let shadow_paint = RunPaint {
                    anchor: shadow_anchor,
                    style: RunStyle {
                        color,
                        selected: None,
                        tint_color_glyphs: true,
                        ..paint.style
                    },
                    ..paint
                };
                emit_run_glyphs_only(
                    line,
                    run,
                    &shadow_paint,
                    atlas,
                    env,
                    shape_usable,
                    &mut shadow_bucket,
                );
                if !decor.decoration.is_empty() {
                    emit_run_decoration(
                        decor.decoration,
                        DecorColors::all(color),
                        font_decor,
                        RowBand {
                            anchor: shadow_anchor,
                            ..band
                        },
                        solid_uv,
                        solid_id,
                        &mut shadow_bucket,
                    );
                }
            }
        }
    }

    let mut batches = Vec::new();
    line_below_bucket.into_batches(BatchTier::Below, solid, env.font_atlas_set, &mut batches);
    // Shadows first so they sit under every glyph batch of the text layer.
    shadow_bucket.into_batches(BatchTier::Text, solid, env.font_atlas_set, &mut batches);
    text_bucket.into_batches(BatchTier::Text, solid, env.font_atlas_set, &mut batches);
    batches
}

#[derive(Clone, Copy)]
struct RowAnchor {
    line_x: f32,
    base_y: f32,
}

/// Selected spans of one row plus the color glyphs inside them take.
#[derive(Clone, Copy)]
struct SelectedRun<'a> {
    color: [f32; 4],
    spans: &'a [SelectedRowSpan],
}

#[derive(Clone, Copy)]
struct RunStyle<'a> {
    color: [f32; 4],
    skew: f32,
    stroke_offset_px: f32,
    selected: Option<SelectedRun<'a>>,
    /// Tint color glyphs too. Off for the text pass, where they draw untinted;
    /// on for shadows, which take the shadow color.
    tint_color_glyphs: bool,
}

impl RunStyle<'_> {
    /// Color for the glyph whose pen starts at `pen_x` (row-local), following
    /// Bevy: color glyphs are white unless tinted, and a glyph takes the
    /// selected color only when its whole rect lies inside a selected span.
    fn glyph_color(&self, info: &GlyphInfo, pen_x: f32) -> [f32; 4] {
        const EPS: f32 = 0.01;
        if !info.is_alpha_mask && !self.tint_color_glyphs {
            return [1.0; 4];
        }
        let left = pen_x + info.offset.x;
        let right = left + info.size.x;
        match self.selected {
            Some(sel)
                if sel
                    .spans
                    .iter()
                    .any(|s| left >= s.x0 - EPS && right <= s.x1 + EPS) =>
            {
                sel.color
            }
            _ => self.color,
        }
    }
}

fn glyph_quad(
    info: GlyphInfo,
    pen_x: f32,
    anchor: RowAnchor,
    style: RunStyle<'_>,
    color: [f32; 4],
) -> TextQuadInstance {
    let node_x = anchor.line_x + pen_x + info.offset.x;
    let node_y = anchor.base_y - info.offset.y;
    TextQuadInstance::new(
        Vec2::new(node_x, node_y),
        info.size,
        info.uv,
        color,
        CornerRadii::ZERO,
        0.0,
        style.skew,
    )
}

fn push_glyph(
    info: GlyphInfo,
    texture: AssetId<Image>,
    pen_x: f32,
    anchor: RowAnchor,
    style: RunStyle<'_>,
    out: &mut TierBucket,
) {
    let color = style.glyph_color(&info, pen_x);
    out.push(texture, glyph_quad(info, pen_x, anchor, style, color));
    if style.stroke_offset_px > 0.0 {
        out.push(
            texture,
            glyph_quad(info, pen_x + style.stroke_offset_px, anchor, style, color),
        );
    }
}

fn emit_shaped_run_glyphs(
    glyphs: &[ShapedGlyph],
    range: Range<RowByte>,
    anchor: RowAnchor,
    style: RunStyle<'_>,
    out: &mut TierBucket,
) {
    for g in glyphs {
        if g.byte_index < range.start || g.byte_index >= range.end {
            continue;
        }
        push_glyph(
            g.atlas_entry.info,
            g.atlas_entry.texture,
            g.x,
            anchor,
            style,
            out,
        );
    }
}

#[derive(Clone)]
struct RunFace {
    source: FontSource,
    flags: FontStyleFlags,
    settings: ShapeSettings,
}

#[derive(Clone)]
struct RunPaint<'a> {
    anchor: RowAnchor,
    style: RunStyle<'a>,
    face: RunFace,
    seg_x_start: f32,
    seg_font_size: f32,
    tab_px: f32,
}

#[derive(Clone, Copy)]
struct BgBand {
    seg_x_end: f32,
    line_height: f32,
    baseline_offset: f32,
    color: Color,
}

struct RenderTargets<'a> {
    below: &'a mut TierBucket,
    text: &'a mut TierBucket,
}

fn emit_unshaped_run_glyphs(
    line: &LayoutRow,
    range: Range<usize>,
    paint: &RunPaint,
    atlas: &mut GlyphAtlas,
    env: &mut TextPipelineEnv<'_>,
    out: &mut TierBucket,
) {
    let Some(slice) = line.text.get(range) else {
        return;
    };
    let shape_text = shaping_text(slice);
    let shaped = atlas.shape_line_with_source(
        &shape_text,
        paint.seg_font_size,
        &paint.face.source,
        paint.face.flags,
        &paint.face.settings,
        env,
    );
    let shape = expand_tabs(&shaped, &shape_text, paint.seg_x_start, paint.tab_px);
    for g in &shape.glyphs {
        push_glyph(
            g.atlas_entry.info,
            g.atlas_entry.texture,
            paint.seg_x_start + g.x,
            paint.anchor,
            paint.style,
            out,
        );
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Internal quad emitter passes independent render targets and atlas state"
)]
fn emit_run_with_bg(
    line: &LayoutRow,
    run: &StyledRun,
    paint: &RunPaint,
    band: BgBand,
    solid: &SolidQuadTexture,
    atlas: &mut GlyphAtlas,
    env: &mut TextPipelineEnv<'_>,
    shape_usable: Option<&Arc<LineShape>>,
    targets: RenderTargets,
) {
    let rb = row_band_metrics(band.line_height, band.baseline_offset);
    let bg_width = (band.seg_x_end - paint.seg_x_start).max(0.0);
    let solid_id = solid.texture.id();
    targets.below.push(
        solid_id,
        TextQuadInstance::new(
            Vec2::new(
                paint.anchor.line_x + paint.seg_x_start,
                line.y_top + rb.band_top_y_offset,
            ),
            Vec2::new(bg_width, rb.cap_to_descender),
            solid.uv,
            linear_rgba(band.color),
            CornerRadii::uniform(run.style.corner_radius),
            0.0,
            0.0,
        ),
    );

    emit_run_glyphs_only(line, run, paint, atlas, env, shape_usable, targets.text);
}

fn emit_run_glyphs_only(
    line: &LayoutRow,
    run: &StyledRun,
    paint: &RunPaint,
    atlas: &mut GlyphAtlas,
    env: &mut TextPipelineEnv<'_>,
    shape_usable: Option<&Arc<LineShape>>,
    out: &mut TierBucket,
) {
    if let Some(shape) = shape_usable {
        emit_shaped_run_glyphs(
            &shape.glyphs,
            run.byte_range.clone(),
            paint.anchor,
            paint.style,
            out,
        );
    } else {
        let raw_range = run.byte_range.start.0..run.byte_range.end.0;
        emit_unshaped_run_glyphs(line, raw_range, paint, atlas, env, out);
    }
}

fn push_overlay_quad(
    rect: &RowRect,
    layout: &DisplayLayout,
    line_start_x: f32,
    content_right_x: f32,
    solid_uv: UvRect,
    solid_id: AssetId<Image>,
    out: &mut TierBucket,
) {
    let Some(line) = layout.find_line(rect.display_row) else {
        return;
    };
    let line_height = line.line_height.unwrap_or(layout.line_height);
    let baseline_offset = layout.baseline_offset;
    let (x0, x1) = match rect.horizontal {
        RowSpanX::Range { start, end } => (start, end),
        RowSpanX::ToLineEnd { start } => (
            start,
            (content_right_x - line_start_x - line.x_offset).max(start + 1.0),
        ),
    };
    let width = (x1 - x0).max(1.0);

    let rb = row_band_metrics(line_height, baseline_offset);
    let (node_y_rel, height) = match rect.vertical {
        RowVertical::GlyphBand => (rb.band_top_y_offset, rb.cap_to_descender),
        RowVertical::FullRow => (0.0, line_height),
        RowVertical::Caret { height_fraction } => {
            let h = (rb.cap_to_descender * height_fraction).max(1.0);
            let center_y = rb.baseline_y_offset - h * 0.25;
            (center_y - h * 0.5, h)
        }
        RowVertical::TopBand { thickness } => (0.0, thickness.max(1.0)),
        RowVertical::BottomBand { thickness } => {
            let t = thickness.max(1.0);
            (line_height - t, t)
        }
        RowVertical::Underline { thickness, gap } => {
            let t = thickness.max(1.0);
            (rb.baseline_y_offset + gap - t * 0.5, t)
        }
        RowVertical::Strikethrough { thickness } => {
            let t = thickness.max(1.0);
            (
                rb.baseline_y_offset - rb.cap_to_descender * 0.4 - t * 0.5,
                t,
            )
        }
    };

    let node_x = line_start_x + line.x_offset + x0;
    let node_y = line.y_top + node_y_rel;

    out.push(
        solid_id,
        TextQuadInstance::new(
            Vec2::new(node_x, node_y),
            Vec2::new(width, height),
            solid_uv,
            linear_rgba(rect.color),
            rect.corners,
            0.0,
            0.0,
        ),
    );
}

fn linear_rgba(color: Color) -> [f32; 4] {
    let l = color.to_linear();
    [l.red, l.green, l.blue, l.alpha]
}

#[derive(Clone, Copy)]
struct RowBand {
    anchor: RowAnchor,
    line_height: f32,
    baseline_offset: f32,
    x_start: f32,
    x_end: f32,
}

/// Underline and strikethrough colors for one run.
#[derive(Clone, Copy, Debug, PartialEq)]
struct DecorColors {
    underline: Color,
    strikethrough: Color,
}

impl DecorColors {
    fn all(color: [f32; 4]) -> Self {
        let c = Color::linear_rgba(color[0], color[1], color[2], color[3]);
        Self {
            underline: c,
            strikethrough: c,
        }
    }
}

/// A run's effective background and decorations after layering the view-level
/// Bevy components under the run's own [`TextStyle`].
#[derive(Clone, Copy, Debug, PartialEq)]
struct RunDecor {
    background: Option<Color>,
    decoration: TextDecoration,
    colors: DecorColors,
}

/// The view's decorations apply to runs that neither draw that decoration
/// themselves nor opt out of it; the view's decoration colors apply only to the
/// decorations it contributes. A run's own decorations use its own decoration
/// colors, falling back to its text color, as a Bevy `TextSpan`'s
/// `UnderlineColor` / `StrikethroughColor` fall back to its `TextColor`. A
/// run's squiggle sits where the underline goes, so it replaces the view's
/// underline on that run.
fn resolve_run_decor(style: &TextStyle, view: &ViewTextStyle) -> RunDecor {
    let mut from_view = TextDecoration::empty();
    from_view.set(TextDecoration::UNDERLINE, view.underline);
    from_view.set(TextDecoration::STRIKETHROUGH, view.strikethrough);
    from_view &= !(style.decoration | style.without_decoration);
    if style.decoration.contains(TextDecoration::SQUIGGLE) {
        from_view.remove(TextDecoration::UNDERLINE);
    }
    let color = |flag, view_color: Option<Color>, run_color: Option<Color>| {
        if from_view.contains(flag) {
            view_color.unwrap_or(style.fg)
        } else {
            run_color.unwrap_or(style.fg)
        }
    };
    RunDecor {
        background: style.bg.or(view.background),
        decoration: style.decoration | from_view,
        colors: DecorColors {
            underline: color(
                TextDecoration::UNDERLINE,
                view.underline_color,
                style.underline_color,
            ),
            strikethrough: color(
                TextDecoration::STRIKETHROUGH,
                view.strikethrough_color,
                style.strikethrough_color,
            ),
        },
    }
}

/// The run font's underline and strikethrough metrics. Shapes a one-letter
/// probe, so each face, size and settings combination is shaped once and then
/// served from the shape cache.
fn run_decoration_metrics(
    paint: &RunPaint,
    atlas: &mut GlyphAtlas,
    env: &mut TextPipelineEnv<'_>,
) -> Option<DecorationMetrics> {
    atlas
        .shape_line_with_source(
            "x",
            paint.seg_font_size,
            &paint.face.source,
            paint.face.flags,
            &paint.face.settings,
            env,
        )
        .decoration
}

/// Underline and strikethrough quads for one run. With the font's metrics the
/// decoration's top sits `offset` above the baseline and is `size` thick, as in
/// Bevy; without them (font not loaded yet) it falls back to row proportions.
fn emit_run_decoration(
    decoration: TextDecoration,
    colors: DecorColors,
    font: Option<DecorationMetrics>,
    band: RowBand,
    solid_uv: UvRect,
    solid_id: AssetId<Image>,
    out: &mut TierBucket,
) {
    let RowBand {
        anchor,
        line_height,
        baseline_offset,
        x_start,
        x_end,
    } = band;
    let width = (x_end - x_start).max(1.0);
    let node_x = anchor.line_x + x_start;
    let baseline_y = anchor.base_y;

    // (top y, thickness) per decoration.
    let (strike, under) = match font {
        Some(m) if m.underline_size > 0.0 && m.strikethrough_size > 0.0 => (
            (baseline_y - m.strikethrough_offset, m.strikethrough_size),
            (baseline_y - m.underline_offset, m.underline_size),
        ),
        _ => {
            let t = (line_height * 0.07).max(1.0);
            let rb = row_band_metrics(line_height, baseline_offset);
            (
                (baseline_y - rb.cap_to_descender * 0.4 - t * 0.5, t),
                (baseline_y + t * 0.5, t),
            )
        }
    };

    let mut push = |(node_y, thickness): (f32, f32), color: Color| {
        let color = linear_rgba(color);
        out.push(
            solid_id,
            TextQuadInstance::new(
                Vec2::new(node_x, node_y),
                Vec2::new(width, thickness),
                solid_uv,
                color,
                CornerRadii::ZERO,
                1.0,
                0.0,
            ),
        );
    };

    if decoration.contains(TextDecoration::STRIKETHROUGH) {
        push(strike, colors.strikethrough);
    }
    if decoration.contains(TextDecoration::UNDERLINE) {
        push(under, colors.underline);
    }
    if decoration.contains(TextDecoration::SQUIGGLE) {
        emit_squiggle(
            node_x,
            width,
            under,
            linear_rgba(colors.underline),
            solid_uv,
            solid_id,
            out,
        );
    }
}

/// The shape settings for a run: a run's own `font_style` replaces the view's,
/// as a Bevy `TextSpan`'s `TextFont::style` does.
fn run_shape_settings(style: &TextStyle, view: &ShapeSettings) -> ShapeSettings {
    match style.font_style {
        Some(font_style) if font_style != view.style => view.clone().with_style(font_style),
        _ => view.clone(),
    }
}

/// Upper bound on squiggle segments per run, so a pathological run width can't
/// flood the batch.
const MAX_SQUIGGLE_SEGMENTS: usize = 4096;

/// A wavy underline as a zigzag of sheared quads (`/\/\`), starting at the
/// underline's top edge. Each segment rises or falls `amplitude` over about
/// `amplitude` horizontally (about 45°) with a stroke `thickness` thick.
fn emit_squiggle(
    x: f32,
    width: f32,
    (top, thickness): (f32, f32),
    color: [f32; 4],
    solid_uv: UvRect,
    solid_id: AssetId<Image>,
    out: &mut TierBucket,
) {
    let thickness = thickness.max(1.0);
    let amplitude = (thickness * 2.5).max(2.0);
    // Stretch the segments slightly so the zigzag spans the run exactly.
    let segments = ((width / amplitude).round() as usize).clamp(1, MAX_SQUIGGLE_SEGMENTS);
    let step = width.max(0.0) / segments as f32;
    // Horizontal stroke width of a 45° segment with the given thickness.
    let stroke = thickness * core::f32::consts::SQRT_2;
    for i in 0..segments {
        let x0 = x + i as f32 * step;
        // The shader shifts a quad's top edge by `skew * height` relative to
        // its bottom edge: rising segments start at `x0`, falling ones end there.
        let (left, skew) = if i % 2 == 0 {
            (x0, step / amplitude)
        } else {
            (x0 + step, -step / amplitude)
        };
        out.push(
            solid_id,
            TextQuadInstance::new(
                Vec2::new(left, top),
                Vec2::new(stroke, amplitude),
                solid_uv,
                color,
                CornerRadii::ZERO,
                1.0,
                skew,
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack_color(linear: [f32; 4]) -> [u8; 4] {
        TextQuadInstance::new(
            Vec2::ZERO,
            Vec2::ZERO,
            UvRect::default(),
            linear,
            CornerRadii::ZERO,
            0.0,
            0.0,
        )
        .color
    }
    use bevy::text::{FontStyle, RemSize};
    use bevy_instanced_text_core::atlas::GlyphAtlasEntry;

    const RED: Color = Color::srgb(1.0, 0.0, 0.0);
    const GREEN: Color = Color::srgb(0.0, 1.0, 0.0);
    const BLUE: Color = Color::srgb(0.0, 0.0, 1.0);

    fn all_instances(bucket: &TierBucket) -> Vec<TextQuadInstance> {
        bucket
            .buckets
            .iter()
            .flat_map(|(_, v)| v.iter().copied())
            .collect()
    }

    #[test]
    fn view_style_is_default_and_run_style_overrides() {
        let view = ViewTextStyle {
            background: Some(RED),
            underline: true,
            underline_color: Some(GREEN),
            ..default()
        };
        let plain = resolve_run_decor(&TextStyle::fg(BLUE), &view);
        assert_eq!(plain.background, Some(RED));
        assert_eq!(plain.decoration, TextDecoration::UNDERLINE);
        assert_eq!(plain.colors.underline, GREEN);
        // Strikethrough color falls back to the text color.
        assert_eq!(plain.colors.strikethrough, BLUE);

        let own = resolve_run_decor(
            &TextStyle::fg(BLUE).with_bg(BLUE),
            &ViewTextStyle {
                strikethrough: true,
                ..view
            },
        );
        assert_eq!(own.background, Some(BLUE));
        assert_eq!(
            own.decoration,
            TextDecoration::UNDERLINE | TextDecoration::STRIKETHROUGH
        );

        let none = resolve_run_decor(&TextStyle::fg(BLUE), &ViewTextStyle::default());
        assert_eq!(none.background, None);
        assert!(none.decoration.is_empty());
    }

    #[test]
    fn runs_opt_out_of_view_decorations_and_keep_their_own_colors() {
        let view = ViewTextStyle {
            underline: true,
            underline_color: Some(GREEN),
            strikethrough: true,
            strikethrough_color: Some(RED),
            ..default()
        };
        let opted_out = resolve_run_decor(
            &TextStyle::fg(BLUE).without_decoration(TextDecoration::UNDERLINE),
            &view,
        );
        assert_eq!(opted_out.decoration, TextDecoration::STRIKETHROUGH);
        assert_eq!(opted_out.colors.strikethrough, RED);

        // A run's own underline is drawn in its text color, not the view's.
        let own = resolve_run_decor(
            &TextStyle::fg(BLUE).with_decoration(TextDecoration::UNDERLINE),
            &view,
        );
        assert_eq!(
            own.decoration,
            TextDecoration::UNDERLINE | TextDecoration::STRIKETHROUGH
        );
        assert_eq!(own.colors.underline, BLUE);
        assert_eq!(own.colors.strikethrough, RED);
    }

    #[test]
    fn runs_color_their_own_decorations() {
        // Like a Bevy `TextSpan` with `UnderlineColor` / `StrikethroughColor`.
        let run = TextStyle::fg(BLUE)
            .with_decoration(TextDecoration::SQUIGGLE | TextDecoration::STRIKETHROUGH)
            .with_underline_color(RED)
            .with_strikethrough_color(GREEN);
        let decor = resolve_run_decor(&run, &ViewTextStyle::default());
        assert_eq!(decor.colors.underline, RED);
        assert_eq!(decor.colors.strikethrough, GREEN);

        // The view's color still wins for the decorations the view contributes.
        let view = ViewTextStyle {
            strikethrough: true,
            strikethrough_color: Some(GREEN),
            ..default()
        };
        let decor = resolve_run_decor(&TextStyle::fg(BLUE).with_underline_color(RED), &view);
        assert_eq!(decor.decoration, TextDecoration::STRIKETHROUGH);
        assert_eq!(decor.colors.strikethrough, GREEN);
    }

    #[test]
    fn run_font_style_overrides_the_view_style() {
        let font = TextFont {
            style: FontStyle::Italic,
            ..default()
        };
        let view = ShapeSettings::from_view(&font, None, None, RemSize::default());

        let inherit = run_shape_settings(&TextStyle::fg(BLUE), &view);
        assert_eq!(inherit.style, FontStyle::Italic);
        let upright = run_shape_settings(
            &TextStyle::fg(BLUE).with_font_style(FontStyle::Normal),
            &view,
        );
        assert_eq!(upright.style, FontStyle::Normal);
        let oblique = run_shape_settings(
            &TextStyle::fg(BLUE).with_font_style(FontStyle::Oblique(Some(10.0))),
            &view,
        );
        assert_eq!(oblique.style, FontStyle::Oblique(Some(10.0)));
    }

    #[test]
    fn squiggle_replaces_the_view_underline_and_keeps_its_color() {
        let view = ViewTextStyle {
            underline: true,
            underline_color: Some(GREEN),
            ..default()
        };
        let decor = resolve_run_decor(
            &TextStyle::fg(BLUE)
                .with_decoration(TextDecoration::SQUIGGLE)
                .with_underline_color(RED),
            &view,
        );
        assert_eq!(decor.decoration, TextDecoration::SQUIGGLE);
        assert_eq!(decor.colors.underline, RED);

        // Without its own color, the squiggle takes the run's text color.
        let decor = resolve_run_decor(
            &TextStyle::fg(BLUE).with_decoration(TextDecoration::SQUIGGLE),
            &view,
        );
        assert_eq!(decor.colors.underline, BLUE);
    }

    #[test]
    fn squiggle_is_a_zigzag_under_the_run() {
        let mut bucket = TierBucket::default();
        emit_run_decoration(
            TextDecoration::SQUIGGLE,
            DecorColors {
                underline: RED,
                strikethrough: GREEN,
            },
            Some({
                let mut m = DecorationMetrics::default();
                m.underline_offset = -2.0;
                m.underline_size = 1.0;
                m.strikethrough_offset = 4.0;
                m.strikethrough_size = 1.0;
                m
            }),
            RowBand {
                anchor: RowAnchor {
                    line_x: 0.0,
                    base_y: 30.0,
                },
                line_height: 20.0,
                baseline_offset: 0.0,
                x_start: 0.0,
                x_end: 25.0,
            },
            UvRect {
                min: Vec2::ZERO,
                max: Vec2::ONE,
            },
            AssetId::<Image>::default(),
            &mut bucket,
        );
        let quads = all_instances(&bucket);
        // Amplitude 2.5 × thickness, so a 25 px run holds 10 segments.
        assert_eq!(quads.len(), 10);
        let skew = |q: &TextQuadInstance| f32::from(q.z_skew[1]) / SKEW_UNITS;
        for (i, q) in quads.iter().enumerate() {
            // Every segment starts at the underline's top edge and alternates
            // rising and falling.
            assert_eq!(q.position.y, 32.0);
            assert_eq!(q.size.y, 2.5);
            let expected = if i % 2 == 0 { 1.0 } else { -1.0 };
            assert!(
                (skew(q) - expected).abs() < 1e-3,
                "segment {i} skew {}",
                skew(q)
            );
            assert_eq!(
                q.color,
                TextQuadInstance::new(
                    Vec2::ZERO,
                    Vec2::ONE,
                    UvRect {
                        min: Vec2::ZERO,
                        max: Vec2::ONE
                    },
                    linear_rgba(RED),
                    CornerRadii::ZERO,
                    0.0,
                    0.0
                )
                .color
            );
        }
        // Rising segments start where the previous falling one ended.
        assert_eq!(quads[0].position.x, 0.0);
        assert_eq!(quads[1].position.x, 5.0);
        assert_eq!(quads[2].position.x, 5.0);
    }

    #[test]
    fn decorations_follow_font_metrics_from_the_baseline() {
        let mut bucket = TierBucket::default();
        emit_run_decoration(
            TextDecoration::UNDERLINE | TextDecoration::STRIKETHROUGH,
            DecorColors::all([1.0; 4]),
            Some({
                let mut m = DecorationMetrics::default();
                m.underline_offset = -2.0;
                m.underline_size = 1.5;
                m.strikethrough_offset = 4.0;
                m.strikethrough_size = 1.25;
                m
            }),
            RowBand {
                anchor: RowAnchor {
                    line_x: 0.0,
                    base_y: 30.0,
                },
                line_height: 20.0,
                baseline_offset: 0.0,
                x_start: 0.0,
                x_end: 10.0,
            },
            UvRect {
                min: Vec2::ZERO,
                max: Vec2::ONE,
            },
            AssetId::<Image>::default(),
            &mut bucket,
        );
        let quads = all_instances(&bucket);
        // Top = baseline - offset, height = the font's size (Bevy's rule).
        assert_eq!((quads[0].position.y, quads[0].size.y), (26.0, 1.25));
        assert_eq!((quads[1].position.y, quads[1].size.y), (32.0, 1.5));
    }

    #[test]
    fn decoration_quads_use_their_own_colors() {
        let solid_id = AssetId::<Image>::default();
        let mut bucket = TierBucket::default();
        emit_run_decoration(
            TextDecoration::UNDERLINE | TextDecoration::STRIKETHROUGH,
            DecorColors {
                underline: GREEN,
                strikethrough: RED,
            },
            None,
            RowBand {
                anchor: RowAnchor {
                    line_x: 0.0,
                    base_y: 10.0,
                },
                line_height: 20.0,
                baseline_offset: 0.0,
                x_start: 5.0,
                x_end: 25.0,
            },
            UvRect {
                min: Vec2::ZERO,
                max: Vec2::ONE,
            },
            solid_id,
            &mut bucket,
        );
        let quads = all_instances(&bucket);
        assert_eq!(quads.len(), 2);
        // Strikethrough is pushed first and sits above the underline.
        assert_eq!(quads[0].color, pack_color(linear_rgba(RED)));
        assert_eq!(quads[1].color, pack_color(linear_rgba(GREEN)));
        assert!(quads[0].position.y < quads[1].position.y);
        assert!(
            quads
                .iter()
                .all(|q| q.size.x == 20.0 && q.position.x == 5.0)
        );
    }

    fn shaped(x: f32, byte: usize) -> ShapedGlyph {
        ShapedGlyph {
            x,
            byte_index: RowByte(byte),
            atlas_entry: GlyphAtlasEntry {
                texture: AssetId::default(),
                info: GlyphInfo::new(
                    UvRect {
                        min: Vec2::ZERO,
                        max: Vec2::ONE,
                    },
                    Vec2::splat(8.0),
                    Vec2::ZERO,
                ),
            },
        }
    }

    #[test]
    fn selected_glyphs_take_selected_color() {
        let glyphs: Vec<_> = (0..4).map(|i| shaped(i as f32 * 10.0, i)).collect();
        let spans = [SelectedRowSpan {
            display_row: DisplayRow(0),
            x0: 10.0,
            x1: 30.0,
        }];
        let style = RunStyle {
            color: linear_rgba(BLUE),
            skew: 0.0,
            stroke_offset_px: 0.0,
            selected: Some(SelectedRun {
                color: linear_rgba(RED),
                spans: &spans,
            }),
            tint_color_glyphs: false,
        };
        let mut bucket = TierBucket::default();
        emit_shaped_run_glyphs(
            &glyphs,
            RowByte(0)..RowByte(4),
            RowAnchor {
                line_x: 0.0,
                base_y: 0.0,
            },
            style,
            &mut bucket,
        );
        let colors: Vec<_> = all_instances(&bucket).iter().map(|q| q.color).collect();
        let (blue, red) = (pack_color(linear_rgba(BLUE)), pack_color(linear_rgba(RED)));
        assert_eq!(colors, [blue, red, red, blue]);
    }

    #[test]
    fn partly_selected_and_color_glyphs_keep_their_colors() {
        let spans = [SelectedRowSpan {
            display_row: DisplayRow(0),
            x0: 0.0,
            x1: 25.0,
        }];
        let selected = SelectedRun {
            color: linear_rgba(RED),
            spans: &spans,
        };
        let style = RunStyle {
            color: linear_rgba(BLUE),
            skew: 0.0,
            stroke_offset_px: 0.0,
            selected: Some(selected),
            tint_color_glyphs: false,
        };
        let mask = shaped(0.0, 0).atlas_entry.info;
        let mut emoji = mask;
        emoji.is_alpha_mask = false;
        // Whole rect inside: selected. Rect crossing the span end: not.
        assert_eq!(style.glyph_color(&mask, 10.0), linear_rgba(RED));
        assert_eq!(style.glyph_color(&mask, 20.0), linear_rgba(BLUE));
        // Color glyphs draw untinted, selected or not; shadows tint them.
        assert_eq!(style.glyph_color(&emoji, 0.0), [1.0; 4]);
        let shadow = RunStyle {
            tint_color_glyphs: true,
            selected: None,
            ..style
        };
        assert_eq!(shadow.glyph_color(&emoji, 0.0), linear_rgba(BLUE));
    }

    #[test]
    fn quad_instance_is_packed_and_round_trips_within_quantization() {
        assert_eq!(size_of::<TextQuadInstance>(), 40);
        let quad = TextQuadInstance::new(
            Vec2::new(1.5, 2.5),
            Vec2::new(10.0, 20.0),
            UvRect {
                min: Vec2::new(0.25, 0.5),
                max: Vec2::new(0.75, 1.0),
            },
            linear_rgba(Color::srgba(0.8, 0.4, 0.1, 0.5)),
            CornerRadii {
                tl: 4.0,
                tr: 2.5,
                bl: 0.0,
                br: 8.125,
            },
            1.0,
            0.21,
        );
        let unorm16 = |v: u16| f32::from(v) / 65535.0;
        assert_eq!(
            quad.uv.map(unorm16),
            [0.25, 0.5, 0.75, 1.0].map(|v: f32| unorm16((v * 65535.0).round() as u16))
        );
        assert!((unorm16(quad.uv[0]) - 0.25).abs() < 1e-4);
        // Color is stored sRGB-encoded: the bytes are the original 8-bit sRGB values.
        assert_eq!(quad.color, [204, 102, 26, 128]);
        assert_eq!(
            quad.corner_radii
                .map(|r| f32::from(r) / CORNER_RADIUS_UNITS),
            [4.0, 2.5, 0.0, 8.125]
        );
        assert_eq!(quad.z_skew[0], 1);
        assert!((f32::from(quad.z_skew[1]) / SKEW_UNITS - 0.21).abs() < 1e-3);
    }
}
