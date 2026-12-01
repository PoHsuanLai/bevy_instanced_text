//! Generic text view rendering — produces `GlyphInstance` batches from a
//! `DisplayLayout` plus below/above overlay slices.

use std::sync::Arc;

use bevy::asset::AssetId;
use bevy::prelude::*;
use bevy::text::{FontAtlasSet, FontSource};
use bevy::ui::ComputedNode;

use crate::gpu::{GlyphAtlas, TextPipelineEnv};

use super::font::{FontSynthesis, row_band_metrics};
use super::glyph::{ShapedLine, TextDecoration, TextFormat};
use super::overlay::RectOverlay;
use super::pipeline::{DisplayLayout, line_x_at_byte};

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
    /// Single-face shorthand. Bold/italic slots empty, synthesis on.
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
            && self.synthesis.weight
            && match (bold, italic) {
                (true, true) => self.bold_italic.is_none() && self.bold.is_none(),
                (true, false) => self.bold.is_none(),
                _ => false,
            };
        let italic_synth = italic
            && self.synthesis.style
            && match (bold, italic) {
                (true, true) => self.bold_italic.is_none() && self.italic.is_none(),
                (false, true) => self.italic.is_none(),
                _ => false,
            };
        (bold_synth, italic_synth)
    }
}

/// CSS-style bold threshold (`>= 600` is semibold/bold).
fn run_is_bold(run: &TextFormat) -> bool {
    matches!(run.font_weight, Some(w) if w >= 600)
}

/// Glyph instance data for GPU rendering. Matches vertex locations in `text.wesl`.
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct GlyphInstance {
    pub position: Vec2,
    pub uv_min: Vec2,
    pub uv_max: Vec2,
    pub size: Vec2,
    pub color: [f32; 4],
    /// Per-corner radii in pixels: `[top_left, top_right, bottom_left, bottom_right]`.
    pub corner_radii: [f32; 4],
    pub z_index: f32,
    /// Horizontal skew factor for italic simulation (`0.0` = normal).
    pub skew: f32,
    pub _padding: [f32; 2],
}

/// Per-batch render component holding glyph instances and bound atlas image.
#[derive(Component, Clone)]
pub struct GlyphBatchComponent {
    pub instances: Vec<GlyphInstance>,
    pub atlas_texture: Handle<Image>,
}

/// Per-batch affine + clip + UI camera routing for one text view batch.
#[derive(Component, Clone, Copy, Debug)]
pub struct BatchTransform {
    /// 2×3 affine, row-major: `[m00, m01, t0, m10, m11, t1]`.
    pub affine: [f32; 6],
    pub clip: Option<Rect>,
    pub stack_index: u32,
    pub target_camera: Option<Entity>,
    pub sub_order: f32,
}

pub struct RenderContext {
    pub content_start_x: f32,
    pub content_end_inset_x: f32,
    pub horizontal_scroll_offset: f32,
    pub font_size: f32,
    pub faces: FontFaces,
    pub justify: bevy::text::Justify,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchTier {
    Below,
    Text,
    Above,
}

impl BatchTier {
    pub fn rank(self) -> u8 {
        match self {
            BatchTier::Below => 0,
            BatchTier::Text => 1,
            BatchTier::Above => 2,
        }
    }
}

pub struct GlyphBatch {
    pub tier: BatchTier,
    pub texture: Handle<Image>,
    pub instances: Vec<GlyphInstance>,
}

pub struct RenderOutput {
    pub batches: Vec<GlyphBatch>,
}

/// Small linear bucket per `(tier, AssetId<Image>)` — avoids per-glyph `HashMap`
/// hashing and `Handle::clone()` refcount churn; handles are resolved once in
/// `into_batches`.
#[derive(Default)]
struct TierBucket {
    buckets: Vec<(AssetId<Image>, Vec<GlyphInstance>)>,
}

impl TierBucket {
    #[inline]
    fn push(&mut self, texture: AssetId<Image>, inst: GlyphInstance) {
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
        solid_id: AssetId<Image>,
        solid_handle: &Handle<Image>,
        font_atlas_set: &FontAtlasSet,
        out: &mut Vec<GlyphBatch>,
    ) {
        for (id, instances) in self.buckets {
            if instances.is_empty() {
                continue;
            }
            let texture = if id == solid_id {
                solid_handle.clone()
            } else if let Some(handle) = crate::gpu::atlas_image_handle(font_atlas_set, id) {
                handle
            } else {
                continue;
            };
            out.push(GlyphBatch {
                tier,
                texture,
                instances,
            });
        }
    }
}

/// Render a `DisplayLayout` into glyph instances grouped by tier and texture.
pub fn render_layout(
    layout: &DisplayLayout,
    below: &[RectOverlay],
    above: &[RectOverlay],
    viewport: &ComputedNode,
    atlas: &mut GlyphAtlas,
    env: &mut TextPipelineEnv<'_>,
    ctx: RenderContext,
) -> RenderOutput {
    let RenderContext {
        content_start_x,
        content_end_inset_x,
        horizontal_scroll_offset,
        font_size,
        faces,
        justify,
    } = ctx;
    let default_line_height = layout.line_height;
    let char_width = layout.char_width;
    let baseline_offset = layout.baseline_offset;

    let inv = viewport.inverse_scale_factor();
    let logical = viewport.size() * inv;
    let content_width = (logical.x - content_start_x - content_end_inset_x).max(0.0);
    let base_line_start_x = content_start_x - horizontal_scroll_offset;

    let solid_uv = atlas.solid_uv;
    let solid_id = atlas.texture.id();
    let solid_handle = atlas.texture.clone();
    let mut text_bucket = TierBucket::default();
    let mut below_bucket = TierBucket::default();
    let mut above_bucket = TierBucket::default();

    for rect in below {
        push_overlay_quad(
            rect,
            layout,
            base_line_start_x,
            logical.x - content_end_inset_x,
            solid_uv,
            solid_id,
            &mut below_bucket,
        );
    }

    for line in layout.lines.iter() {
        let line_height = line.line_height.unwrap_or(default_line_height);
        let base_y = line.y_top + line_height * 0.5 + baseline_offset;
        let line_width = line
            .shape
            .as_ref()
            .map_or(line.text.len() as f32 * char_width, |s| s.width);
        let justify_offset = match justify {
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
            let margin = content_start_x;
            let bg_pad = if line.x_offset > 0.0 {
                char_width * 1.5
            } else {
                0.0
            };
            let bg_x_start = (line.x_offset - bg_pad).max(0.0);
            let line_corner_radius = line
                .runs
                .iter()
                .filter(|r| r.bg == Some(bg))
                .map(|r| r.corner_radius)
                .fold(0.0_f32, f32::max);
            below_bucket.push(
                solid_id,
                GlyphInstance {
                    position: Vec2::new(margin + bg_x_start, line.y_top),
                    uv_min: solid_uv.uv_min,
                    uv_max: solid_uv.uv_max,
                    size: Vec2::new((content_width - bg_x_start).max(0.0), line_height),
                    color: linear_rgba(bg),
                    z_index: 0.0,
                    corner_radii: [line_corner_radius; 4],
                    skew: 0.0,
                    _padding: [0.0; 2],
                },
            );
        }

        let anchor = RowAnchor { line_x, base_y };

        let shape_usable = line
            .shape
            .as_ref()
            .filter(|s| (s.font_size - font_size).abs() < f32::EPSILON)
            .filter(|_| {
                line.runs.iter().all(|r| {
                    (r.font_scale == 0.0 || r.font_scale == 1.0)
                        && !run_is_bold(r)
                        && !r.italic
                        && r.font.is_none()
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
                    0..line.text.len(),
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
                            source: faces.regular.clone(),
                            bold: false,
                            italic: false,
                        },
                        seg_x_start: 0.0,
                        seg_font_size: font_size,
                    },
                    atlas,
                    env,
                    &mut text_bucket,
                );
            }
        } else {
            for run in &line.runs {
                if line.text.get(run.byte_range.clone()).is_none() {
                    continue;
                }

                let seg_x_start = line_byte_to_x(line, run.byte_range.start, char_width);
                let seg_x_end = line_byte_to_x(line, run.byte_range.end, char_width);

                let bold = run_is_bold(run);
                let italic = run.italic;
                let (synth_bold, synth_italic) =
                    faces.needs_synth(bold, italic, run.font.is_some());
                let face = RunFace {
                    source: if let Some(ref handle) = run.font {
                        FontSource::Handle(handle.clone())
                    } else {
                        faces.pick(bold, italic)
                    },
                    bold: bold && !synth_bold,
                    italic: italic && !synth_italic,
                };

                let effective_skew = if synth_italic && run.skew == 0.0 {
                    faces.synthesis.italic_skew
                } else {
                    run.skew
                };
                let style = RunStyle {
                    color: linear_rgba(run.fg),
                    skew: effective_skew,
                    stroke_offset_px: if synth_bold {
                        faces.synthesis.bold_stroke_px
                    } else {
                        0.0
                    },
                };
                let seg_font_size = if run.font_scale > 0.0 {
                    font_size * run.font_scale
                } else {
                    font_size
                };
                let paint = RunPaint {
                    anchor,
                    style,
                    face,
                    seg_x_start,
                    seg_font_size,
                };

                if let Some(bg) = run.bg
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
                        atlas,
                        env,
                        shape_usable,
                        RenderTargets {
                            below: &mut below_bucket,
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

                if !run.decoration.is_empty() {
                    emit_run_decoration(
                        run.decoration,
                        run.fg,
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

    for rect in above {
        push_overlay_quad(
            rect,
            layout,
            base_line_start_x,
            logical.x - content_end_inset_x,
            solid_uv,
            solid_id,
            &mut above_bucket,
        );
    }

    let mut batches = Vec::new();
    below_bucket.into_batches(
        BatchTier::Below,
        solid_id,
        &solid_handle,
        env.font_atlas_set,
        &mut batches,
    );
    text_bucket.into_batches(
        BatchTier::Text,
        solid_id,
        &solid_handle,
        env.font_atlas_set,
        &mut batches,
    );
    above_bucket.into_batches(
        BatchTier::Above,
        solid_id,
        &solid_handle,
        env.font_atlas_set,
        &mut batches,
    );

    RenderOutput { batches }
}

fn line_byte_to_x(line: &ShapedLine, byte: usize, char_width: f32) -> f32 {
    line_x_at_byte(line, byte, char_width)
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

fn glyph_quad(
    info: crate::gpu::GlyphInfo,
    pen_x: f32,
    anchor: RowAnchor,
    style: RunStyle,
) -> GlyphInstance {
    let node_x = anchor.line_x + pen_x + info.offset.x;
    let node_y = anchor.base_y - info.offset.y;
    GlyphInstance {
        position: Vec2::new(node_x, node_y),
        uv_min: info.uv_min,
        uv_max: info.uv_max,
        size: info.size,
        color: style.color,
        z_index: 0.0,
        corner_radii: [0.0; 4],
        skew: style.skew,
        _padding: [0.0; 2],
    }
}

fn push_glyph(
    info: crate::gpu::GlyphInfo,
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
    glyphs: &[super::glyph::ShapedGlyph],
    range: std::ops::Range<usize>,
    anchor: RowAnchor,
    style: RunStyle,
    out: &mut TierBucket,
) {
    for g in glyphs {
        if g.byte_index < range.start || g.byte_index >= range.end {
            continue;
        }
        push_glyph(
            g.cache_key.info,
            g.cache_key.texture,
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
    bold: bool,
    italic: bool,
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
    line: &ShapedLine,
    range: std::ops::Range<usize>,
    paint: &RunPaint,
    atlas: &mut GlyphAtlas,
    env: &mut TextPipelineEnv<'_>,
    out: &mut TierBucket,
) {
    let Some(slice) = line.text.get(range) else {
        return;
    };
    let shape_text = slice.strip_suffix('\n').unwrap_or(slice);
    let shape = atlas.shape_line_source(
        shape_text,
        paint.seg_font_size,
        &paint.face.source,
        paint.face.bold,
        paint.face.italic,
        env,
    );
    for g in &shape.glyphs {
        push_glyph(
            g.cache_key.info,
            g.cache_key.texture,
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
    line: &ShapedLine,
    run: &TextFormat,
    paint: &RunPaint,
    band: BgBand,
    atlas: &mut GlyphAtlas,
    env: &mut TextPipelineEnv<'_>,
    shape_usable: Option<&Arc<super::glyph::LineShape>>,
    targets: RenderTargets,
) {
    let rb = row_band_metrics(band.line_height, band.baseline_offset);
    let bg_w = (band.seg_x_end - paint.seg_x_start).max(0.0);
    let solid_id = atlas.texture.id();
    targets.below.push(
        solid_id,
        GlyphInstance {
            position: Vec2::new(
                paint.anchor.line_x + paint.seg_x_start,
                line.y_top + rb.band_top_y_off,
            ),
            uv_min: atlas.solid_uv.uv_min,
            uv_max: atlas.solid_uv.uv_max,
            size: Vec2::new(bg_w, rb.cap_to_descender),
            color: linear_rgba(band.color),
            z_index: 0.0,
            corner_radii: [run.corner_radius; 4],
            skew: 0.0,
            _padding: [0.0; 2],
        },
    );

    emit_run_glyphs_only(line, run, paint, atlas, env, shape_usable, targets.text);
}

fn emit_run_glyphs_only(
    line: &ShapedLine,
    run: &TextFormat,
    paint: &RunPaint,
    atlas: &mut GlyphAtlas,
    env: &mut TextPipelineEnv<'_>,
    shape_usable: Option<&Arc<super::glyph::LineShape>>,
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
        emit_unshaped_run_glyphs(line, run.byte_range.clone(), paint, atlas, env, out);
    }
}

fn push_overlay_quad(
    rect: &RectOverlay,
    layout: &DisplayLayout,
    line_start_x: f32,
    content_right_x: f32,
    solid_uv: crate::gpu::GlyphInfo,
    solid_id: AssetId<Image>,
    out: &mut TierBucket,
) {
    let Some(line) = layout.find_line(rect.display_row) else {
        return;
    };
    let line_height = line.line_height.unwrap_or(layout.line_height);
    let baseline_offset = layout.baseline_offset;
    let x0 = rect.x_range.start;
    let x1 = if rect.x_range.end >= f32::MAX / 2.0 {
        (content_right_x - line_start_x - line.x_offset).max(x0 + 1.0)
    } else {
        rect.x_range.end
    };
    let width = (x1 - x0).max(1.0);

    let rb = row_band_metrics(line_height, baseline_offset);
    let (node_y_rel, height) = match rect.vertical {
        super::overlay::RowVertical::Full => (rb.band_top_y_off, rb.cap_to_descender),
        super::overlay::RowVertical::FullLeaded => (0.0, line_height),
        super::overlay::RowVertical::Caret { height_fraction } => {
            let h = (rb.cap_to_descender * height_fraction).max(1.0);
            let center_y = rb.baseline_y_off - h * 0.25;
            (center_y - h * 0.5, h)
        }
        super::overlay::RowVertical::TopBand { thickness } => (0.0, thickness.max(1.0)),
        super::overlay::RowVertical::BottomBand { thickness } => {
            let t = thickness.max(1.0);
            (line_height - t, t)
        }
        super::overlay::RowVertical::UnderBaseline { thickness, gap }
        | super::overlay::RowVertical::Underline { thickness, gap } => {
            let t = thickness.max(1.0);
            (rb.baseline_y_off + gap - t * 0.5, t)
        }
        super::overlay::RowVertical::Strikethrough { thickness } => {
            let t = thickness.max(1.0);
            (rb.baseline_y_off - rb.cap_to_descender * 0.4 - t * 0.5, t)
        }
    };

    let node_x = line_start_x + line.x_offset + x0;
    let node_y = line.y_top + node_y_rel;

    out.push(
        solid_id,
        GlyphInstance {
            position: Vec2::new(node_x, node_y),
            uv_min: solid_uv.uv_min,
            uv_max: solid_uv.uv_max,
            size: Vec2::new(width, height),
            color: linear_rgba(rect.color),
            z_index: 0.0,
            corner_radii: [
                rect.corners.tl,
                rect.corners.tr,
                rect.corners.bl,
                rect.corners.br,
            ],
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
    solid_uv: crate::gpu::GlyphInfo,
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

    let mut push = |center_y_off: f32| {
        let node_y = y_top + center_y_off - thickness * 0.5;
        out.push(
            solid_id,
            GlyphInstance {
                position: Vec2::new(node_x, node_y),
                uv_min: solid_uv.uv_min,
                uv_max: solid_uv.uv_max,
                size: Vec2::new(width, thickness),
                color,
                z_index: 1.0,
                corner_radii: [0.0; 4],
                skew: 0.0,
                _padding: [0.0; 2],
            },
        );
    };

    if decoration.contains(TextDecoration::STRIKETHROUGH) {
        push(rb.baseline_y_off - rb.cap_to_descender * 0.4);
    }
    if decoration.contains(TextDecoration::UNDERLINE) {
        push(rb.baseline_y_off + thickness);
    }
}
