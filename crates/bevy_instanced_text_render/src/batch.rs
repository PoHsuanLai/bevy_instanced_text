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
use bevy_instanced_text_core::view::{
    BoldSynthesis, CornerRadii, DisplayLayout, FontSynthesis, ItalicSynthesis, LayoutRow,
    LineShape, RowByte, RowRect, RowSpanX, RowVertical, ShapedGlyph, StyledRun, TextDecoration,
    line_x_at_byte, row_band_metrics,
};

/// Resolved font faces for one render call.
#[derive(Clone, Debug, Default)]
pub struct FontFaces {
    pub regular: FontSource,
    pub bold: Option<Handle<Font>>,
    pub italic: Option<Handle<Font>>,
    pub bold_italic: Option<Handle<Font>>,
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

/// GPU instance data for one quad (glyph, background band, overlay, or underline).
/// Matches vertex attributes in `text.wesl`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect, bytemuck::Pod, bytemuck::Zeroable)]
#[reflect(Default, Debug, PartialEq)]
#[repr(C)]
pub struct TextQuadInstance {
    pub position: Vec2,
    pub uv_min: Vec2,
    pub uv_max: Vec2,
    pub size: Vec2,
    pub color: [f32; 4],
    pub corner_radii: CornerRadii,
    pub z_index: f32,
    /// Horizontal skew factor for italic simulation (`0.0` = normal).
    pub skew: f32,
    pub _padding: [f32; 2],
}

/// Per-batch render component holding quad instances and the bound atlas image.
/// Backed by `Arc<[TextQuadInstance]>` so transform/clip extraction avoids cloning
/// instance buffers.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct GlyphBatch {
    pub instances: Arc<[TextQuadInstance]>,
    pub atlas_texture: Handle<Image>,
}

/// Per-batch affine, clip rect, and UI camera routing for one text view batch.
#[derive(Component, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Component, Debug, PartialEq)]
pub struct BatchDrawData {
    pub affine: Affine2,
    pub clip: Option<Rect>,
    pub stack_index: u32,
    pub target_camera: Option<Entity>,
    pub sub_order: f32,
}

#[derive(Clone, Debug)]
pub struct TextBatchContext {
    pub content_start_x: f32,
    pub content_end_inset_x: f32,
    pub horizontal_scroll_offset: f32,
    pub font_size: f32,
    pub faces: FontFaces,
    /// Shaping settings (weight/width/style/features/variations/spacing/hinting/smoothing).
    pub shape: ShapeSettings,
    pub justify: bevy::text::Justify,
}

/// Render layer ordering within a text view.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Hash, Reflect)]
#[reflect(Component, Debug, PartialEq)]
pub enum BatchTier {
    Below,
    Text,
    Above,
}

impl BatchTier {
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
pub struct PreparedBatch {
    pub tier: BatchTier,
    pub texture: Handle<Image>,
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
    let mut line_below_bucket = TierBucket::default();

    for line in layout.lines.iter() {
        let line_height = line.line_height.unwrap_or(default_line_height);
        let base_y = line.y_top + line_height * 0.5 + baseline_offset;
        let line_width = line
            .shape
            .as_ref()
            .map_or(line.text.len() as f32 * char_width, |s| s.width);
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
                TextQuadInstance {
                    position: Vec2::new(margin + bg_x_start, line.y_top),
                    uv_min: solid_uv.min,
                    uv_max: solid_uv.max,
                    size: Vec2::new((content_width - bg_x_start).max(0.0), line_height),
                    color: linear_rgba(bg),
                    z_index: 0.0,
                    corner_radii: CornerRadii::uniform(line_corner_radius),
                    skew: 0.0,
                    _padding: [0.0; 2],
                },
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
                        && !r.style.italic
                        && r.style.font.is_none()
                })
            });

        if line.runs.is_empty() {
            let style = RunStyle {
                color: linear_rgba(layout.default_fg),
                skew: 0.0,
                stroke_offset_px: 0.0,
            };
            if let Some(shape) = shape_usable {
                emit_shaped_run_glyphs(
                    &shape.glyphs,
                    RowByte(0)..RowByte(line.text.len()),
                    anchor,
                    style,
                    &mut text_bucket,
                );
            } else {
                emit_unshaped_run_glyphs(
                    line,
                    0..line.text.len(),
                    &RunPaint {
                        anchor,
                        style,
                        face: RunFace {
                            source: ctx.faces.regular.clone(),
                            flags: FontStyleFlags::default(),
                            settings: ctx.shape.clone(),
                        },
                        seg_x_start: 0.0,
                        seg_font_size: ctx.font_size,
                    },
                    atlas,
                    env,
                    &mut text_bucket,
                );
            }
        } else {
            for run in &line.runs {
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
                let italic = run.style.italic;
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
                    settings: ctx.shape.clone(),
                };

                let effective_skew = run.style.skew.unwrap_or(match ctx.faces.synthesis.italic {
                    ItalicSynthesis::Skew(s) if synth_italic => s,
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
                };
                let seg_font_size = ctx.font_size * run.style.font_scale.unwrap_or(1.0);
                let paint = RunPaint {
                    anchor,
                    style,
                    face,
                    seg_x_start,
                    seg_font_size,
                };

                if let Some(bg) = run.style.bg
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

                if !run.style.decoration.is_empty() {
                    emit_run_decoration(
                        run.style.decoration,
                        run.style.fg,
                        RowBand {
                            anchor,
                            line_height,
                            baseline_offset,
                            x_start: seg_x_start,
                            x_end: seg_x_end,
                        },
                        solid_uv,
                        solid_id,
                        &mut text_bucket,
                    );
                }
            }
        }
    }

    let mut batches = Vec::new();
    line_below_bucket.into_batches(BatchTier::Below, solid, env.font_atlas_set, &mut batches);
    text_bucket.into_batches(BatchTier::Text, solid, env.font_atlas_set, &mut batches);
    batches
}

#[derive(Clone, Copy)]
struct RowAnchor {
    line_x: f32,
    base_y: f32,
}

#[derive(Clone, Copy)]
struct RunStyle {
    color: [f32; 4],
    skew: f32,
    stroke_offset_px: f32,
}

fn glyph_quad(info: GlyphInfo, pen_x: f32, anchor: RowAnchor, style: RunStyle) -> TextQuadInstance {
    let node_x = anchor.line_x + pen_x + info.offset.x;
    let node_y = anchor.base_y - info.offset.y;
    TextQuadInstance {
        position: Vec2::new(node_x, node_y),
        uv_min: info.uv.min,
        uv_max: info.uv.max,
        size: info.size,
        color: style.color,
        z_index: 0.0,
        corner_radii: CornerRadii::ZERO,
        skew: style.skew,
        _padding: [0.0; 2],
    }
}

fn push_glyph(
    info: GlyphInfo,
    texture: AssetId<Image>,
    pen_x: f32,
    anchor: RowAnchor,
    style: RunStyle,
    out: &mut TierBucket,
) {
    out.push(texture, glyph_quad(info, pen_x, anchor, style));
    if style.stroke_offset_px > 0.0 {
        out.push(
            texture,
            glyph_quad(info, pen_x + style.stroke_offset_px, anchor, style),
        );
    }
}

fn emit_shaped_run_glyphs(
    glyphs: &[ShapedGlyph],
    range: Range<RowByte>,
    anchor: RowAnchor,
    style: RunStyle,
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
struct RunPaint {
    anchor: RowAnchor,
    style: RunStyle,
    face: RunFace,
    seg_x_start: f32,
    seg_font_size: f32,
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
    let shape_text = slice.strip_suffix('\n').unwrap_or(slice);
    let shape = atlas.shape_line_with_source(
        shape_text,
        paint.seg_font_size,
        &paint.face.source,
        paint.face.flags,
        &paint.face.settings,
        env,
    );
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
        TextQuadInstance {
            position: Vec2::new(
                paint.anchor.line_x + paint.seg_x_start,
                line.y_top + rb.band_top_y_offset,
            ),
            uv_min: solid.uv.min,
            uv_max: solid.uv.max,
            size: Vec2::new(bg_width, rb.cap_to_descender),
            color: linear_rgba(band.color),
            z_index: 0.0,
            corner_radii: CornerRadii::uniform(run.style.corner_radius),
            skew: 0.0,
            _padding: [0.0; 2],
        },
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
        TextQuadInstance {
            position: Vec2::new(node_x, node_y),
            uv_min: solid_uv.min,
            uv_max: solid_uv.max,
            size: Vec2::new(width, height),
            color: linear_rgba(rect.color),
            z_index: 0.0,
            corner_radii: rect.corners,
            skew: 0.0,
            _padding: [0.0; 2],
        },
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

fn emit_run_decoration(
    decoration: TextDecoration,
    fg: Color,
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
    let thickness = (line_height * 0.07).max(1.0);
    let color = linear_rgba(fg);
    let width = (x_end - x_start).max(1.0);
    let node_x = anchor.line_x + x_start;

    let y_top = anchor.base_y - line_height * 0.5 - baseline_offset;
    let rb = row_band_metrics(line_height, baseline_offset);

    let mut push = |center_y_offset: f32| {
        let node_y = y_top + center_y_offset - thickness * 0.5;
        out.push(
            solid_id,
            TextQuadInstance {
                position: Vec2::new(node_x, node_y),
                uv_min: solid_uv.min,
                uv_max: solid_uv.max,
                size: Vec2::new(width, thickness),
                color,
                z_index: 1.0,
                corner_radii: CornerRadii::ZERO,
                skew: 0.0,
                _padding: [0.0; 2],
            },
        );
    };

    if decoration.contains(TextDecoration::STRIKETHROUGH) {
        push(rb.baseline_y_offset - rb.cap_to_descender * 0.4);
    }
    if decoration.contains(TextDecoration::UNDERLINE) {
        push(rb.baseline_y_offset + thickness);
    }
}
