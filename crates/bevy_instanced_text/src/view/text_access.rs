//! Wrap-aware layout producer.
//!
//! [`produce_layouts`] walks every `InstancedText<T>` entity whose inputs
//! changed, reads optional [`HiddenLines`] / [`LineStyles`] / [`TextBounds`],
//! shapes visible lines through Bevy's shared text pipeline, soft-wraps when
//! configured, and writes [`DisplayLayout`].

use bevy::prelude::*;
use bevy::text::TextLayout;
use bevy::ui::{ComputedNode, ComputedUiRenderTargetInfo, ScrollPosition};
use std::sync::Arc;

use super::font::{
    DEFAULT_BASELINE_OFFSET_RATIO, MonoCellWidth, font_size_px_with, resolve_line_height_with,
};
use super::glyph::{LineShape, ShapedGlyph, ShapedLine, TextFormat};
use super::pipeline::DisplayLayout;
use super::text::{ContentMetrics, InstancedText, TextContent};
use super::text_style::{FormattedSpan, HiddenLines, LineStyles, TextBounds};
use crate::gpu::{BevyTextParams, GlyphAtlas, TextPipelineEnv};

/// Default extra rows kept above and below the visible window.
pub const VIEWPORT_BUFFER_LINES: u32 = 4;

/// System set for layout production. Producer systems that write
/// `LineStyles` / `HiddenLines` should run `.before(LayoutProduceSet)`.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct LayoutProduceSet;

/// Shared approximate character-per-row budget for fast O(L) viewport estimation.
fn approx_wrap_chars(wrap_width: Option<f32>, char_width: f32) -> Option<usize> {
    wrap_width.map(|px| (px / char_width.max(1.0)).max(1.0) as usize)
}

fn estimate_wrapped_rows(
    first_budget: Option<usize>,
    cont_budget: usize,
    raw_cells: usize,
    virtual_chars: usize,
) -> u32 {
    let Some(budget) = first_budget else {
        return 1;
    };
    let chars = raw_cells + virtual_chars;
    if chars <= budget {
        1
    } else {
        1 + (chars - budget).div_ceil(cont_budget) as u32
    }
}

fn line_virtual_chars(styles: Option<&LineStyles>, line_idx: usize) -> usize {
    styles
        .and_then(|s| s.get(line_idx as u32))
        .map_or(0, |runs| {
            runs.iter()
                .filter(|r| r.is_virtual)
                .map(|r| r.text.chars().count())
                .sum()
        })
}

/// Walk line counts `O(L)` without repeated `line(i)` scans when contiguous.
fn collect_approx_line_rows(
    buffer: &impl TextContent,
    wrap_chars: Option<usize>,
    cont_wrap_chars: usize,
    hidden: Option<&HiddenLines>,
    styles: Option<&LineStyles>,
) -> Vec<(usize, u32)> {
    let is_visible =
        |buffer_line: usize| -> bool { hidden.map(|h| h.is_visible(buffer_line)).unwrap_or(true) };
    if let Some(body) = buffer.as_contiguous_str() {
        if body.is_empty() {
            return if is_visible(0) {
                vec![(0, 1)]
            } else {
                Vec::new()
            };
        }
        let mut out = Vec::with_capacity(buffer.line_count());
        for (idx, line) in body.split('\n').enumerate() {
            if !is_visible(idx) {
                continue;
            }
            let cells = if wrap_chars.is_some() {
                line.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum()
            } else {
                0
            };
            let rows = estimate_wrapped_rows(
                wrap_chars,
                cont_wrap_chars,
                cells,
                line_virtual_chars(styles, idx),
            );
            out.push((idx, rows));
        }
        return out;
    }

    let total = buffer.line_count();
    let mut out = Vec::with_capacity(total);
    for idx in 0..total {
        if !is_visible(idx) {
            continue;
        }
        let cells = if wrap_chars.is_some() {
            buffer.line_len_chars(idx)
        } else {
            0
        };
        let rows = estimate_wrapped_rows(
            wrap_chars,
            cont_wrap_chars,
            cells,
            line_virtual_chars(styles, idx),
        );
        out.push((idx, rows));
    }
    out
}

/// The buffer-line range a layout pass will touch. Shared between
/// `produce_layouts` and downstream producer systems (e.g. syntax stylers).
#[expect(
    clippy::too_many_arguments,
    reason = "Public helper kept flat for downstream syntax/terminal callers"
)]
pub fn visible_buffer_range(
    buffer: &impl TextContent,
    scroll_y: f32,
    viewport_height: f32,
    text_area_top: f32,
    line_height: f32,
    char_width: f32,
    wrap: TextBounds,
    hidden: Option<&HiddenLines>,
) -> std::ops::Range<usize> {
    let total = buffer.line_count();
    if total == 0 || line_height <= 0.0 || char_width <= 0.0 {
        return 0..0;
    }

    let buf_px = line_height * VIEWPORT_BUFFER_LINES as f32;
    let start_pixels = scroll_y - text_area_top - buf_px;
    let first_visible_display_row = (start_pixels / line_height).floor().max(0.0) as u32;
    let visible_count = ((viewport_height + buf_px * 2.0) / line_height).ceil() as u32;
    let last_visible_display_row = first_visible_display_row + visible_count;

    let first_budget = approx_wrap_chars(wrap.width, char_width);
    let indent_chars = (wrap.indent_px / char_width.max(1.0)).max(0.0).floor() as usize;
    let cont_budget = first_budget.map_or(1, |b| b.saturating_sub(indent_chars).max(1));
    let visible_rows = collect_approx_line_rows(buffer, first_budget, cont_budget, hidden, None);

    let mut display_row: u32 = 0;
    let mut idx = 0usize;
    while idx < visible_rows.len() && display_row + visible_rows[idx].1 <= first_visible_display_row
    {
        display_row += visible_rows[idx].1;
        idx += 1;
    }
    let start = visible_rows
        .get(idx)
        .map(|&(line, _)| line)
        .unwrap_or(total);

    while idx < visible_rows.len() && display_row <= last_visible_display_row {
        display_row += visible_rows[idx].1;
        idx += 1;
    }
    let end = visible_rows
        .get(idx)
        .map(|&(line, _)| line)
        .unwrap_or(total);

    start..end
}

/// The per-entity columns `produce_layouts` reads/writes.
#[derive(bevy::ecs::query::QueryData)]
#[query_data(mutable)]
pub struct LayoutRow<T: TextContent> {
    entity: Entity,
    buffer: &'static InstancedText<T>,
    scroll: &'static ScrollPosition,
    metrics: &'static mut ContentMetrics,
    viewport: &'static ComputedNode,
    target_info: Option<&'static ComputedUiRenderTargetInfo>,
    font: &'static TextFont,
    line_height: &'static bevy::text::LineHeight,
    mono: &'static MonoCellWidth,
    layout: &'static mut DisplayLayout,
    hidden: Option<&'static HiddenLines>,
    styles: Option<&'static LineStyles>,
    wrap: Option<&'static TextBounds>,
    text_layout: Option<&'static TextLayout>,
    tuning: Option<&'static super::measurement::LayoutTuning>,
    text_color: &'static bevy::text::TextColor,
}

type LayoutChanged<T> = Or<(
    Changed<InstancedText<T>>,
    Changed<ScrollPosition>,
    Changed<ComputedNode>,
    Changed<ComputedUiRenderTargetInfo>,
    Changed<TextFont>,
    Changed<bevy::text::LineHeight>,
    Changed<MonoCellWidth>,
    Changed<HiddenLines>,
    Changed<LineStyles>,
    Changed<TextBounds>,
    Changed<TextLayout>,
    Changed<LayoutTuning>,
    Changed<bevy::text::TextColor>,
)>;

use super::measurement::LayoutTuning;

type LayoutQuerySet<'w, 's, T> = ParamSet<
    'w,
    's,
    (
        Query<'static, 'static, LayoutRow<T>, LayoutChanged<T>>,
        Query<'static, 'static, LayoutRow<T>>,
    ),
>;

/// The engine's layout system. Registered by [`crate::TextContentPlugin<T>`].
#[expect(
    clippy::too_many_arguments,
    reason = "Reads RemovedComponents filters alongside BevyTextParams"
)]
pub fn produce_layouts<T: TextContent>(
    mut queries: LayoutQuerySet<T>,
    mut removed_hidden: RemovedComponents<HiddenLines>,
    mut removed_styles: RemovedComponents<LineStyles>,
    mut removed_bounds: RemovedComponents<TextBounds>,
    mut removed_tuning: RemovedComponents<LayoutTuning>,
    mut atlas: ResMut<GlyphAtlas>,
    mut text_params: BevyTextParams,
    mut last_atlas_gen: Local<u64>,
) {
    let _span = bevy::prelude::info_span!("produce_layouts").entered();
    let atlas_invalidated =
        *last_atlas_gen != atlas.generation || text_params.rem_size.is_changed();
    *last_atlas_gen = atlas.generation;

    let mut env = text_params.as_env();

    let rebuild_row = |mut row: LayoutRowItem<'_, '_, T>,
                       atlas: &mut GlyphAtlas,
                       env: &mut TextPipelineEnv<'_>| {
        let viewport_logical = row
            .target_info
            .map(|i| i.logical_size())
            .unwrap_or_else(|| {
                let inv = row.viewport.inverse_scale_factor();
                row.viewport.size() * inv
            });
        let font_px = font_size_px_with(row.font.font_size, viewport_logical, env.rem_size);
        let line_height = resolve_line_height_with(
            *row.line_height,
            row.font.font_size,
            viewport_logical,
            env.rem_size,
        );
        let buffer_lines = row
            .tuning
            .map(|t| t.viewport_buffer_lines)
            .unwrap_or(VIEWPORT_BUFFER_LINES);
        let linebreak = row
            .text_layout
            .map(|t| t.linebreak)
            .unwrap_or(bevy::text::LineBreak::WordBoundary);
        let mut wrap = row.wrap.copied().unwrap_or_default();
        if matches!(linebreak, bevy::text::LineBreak::NoWrap) {
            wrap.width = None;
        }
        let new_layout = build_display_layout_with_env(
            &**row.buffer,
            LayoutInputs {
                scroll_y: row.scroll.y,
                font_px,
                line_height,
                char_width: row.mono.px,
                wrap,
                linebreak,
                default_fg: row.text_color.0,
                font_source: &row.font.font,
                buffer_lines,
            },
            &mut row.metrics,
            row.viewport,
            row.hidden,
            row.styles,
            Some((atlas, env)),
        );
        *row.layout = new_layout;
    };

    if atlas_invalidated {
        removed_hidden.clear();
        removed_styles.clear();
        removed_bounds.clear();
        removed_tuning.clear();
        for row in queries.p1().iter_mut() {
            rebuild_row(row, &mut atlas, &mut env);
        }
        return;
    }

    let mut dirty_removed: Vec<Entity> = Vec::new();
    dirty_removed.extend(removed_hidden.read());
    dirty_removed.extend(removed_styles.read());
    dirty_removed.extend(removed_bounds.read());
    dirty_removed.extend(removed_tuning.read());

    if dirty_removed.is_empty() {
        for row in queries.p0().iter_mut() {
            rebuild_row(row, &mut atlas, &mut env);
        }
        return;
    }

    dirty_removed.sort_unstable();
    dirty_removed.dedup();
    // Some entities had optional layout components removed; iterate filtered first, then removed.
    let mut rebuilt = bevy::platform::collections::HashSet::<Entity>::default();
    for row in queries.p0().iter_mut() {
        rebuilt.insert(row.entity);
        rebuild_row(row, &mut atlas, &mut env);
    }
    let mut all_q = queries.p1();
    for entity in dirty_removed {
        if rebuilt.contains(&entity) {
            continue;
        }
        if let Ok(row) = all_q.get_mut(entity) {
            rebuild_row(row, &mut atlas, &mut env);
        }
    }
}

pub(crate) struct LayoutInputs<'a> {
    pub scroll_y: f32,
    pub font_px: f32,
    pub line_height: f32,
    pub char_width: f32,
    pub wrap: TextBounds,
    pub linebreak: bevy::text::LineBreak,
    pub default_fg: Color,
    pub font_source: &'a bevy::text::FontSource,
    pub buffer_lines: u32,
}

/// Build a `DisplayLayout` for the visible viewport.
pub(crate) fn build_display_layout_with_env(
    buffer: &impl TextContent,
    inputs: LayoutInputs<'_>,
    metrics: &mut ContentMetrics,
    viewport: &ComputedNode,
    hidden: Option<&HiddenLines>,
    styles: Option<&LineStyles>,
    mut shaper: Option<(&mut GlyphAtlas, &mut TextPipelineEnv<'_>)>,
) -> DisplayLayout {
    let LayoutInputs {
        scroll_y,
        font_px,
        line_height,
        char_width,
        wrap,
        linebreak,
        default_fg,
        font_source,
        buffer_lines,
    } = inputs;

    let TextBounds {
        width: wrap_width,
        indent_px: wrap_indent_px,
    } = wrap;
    let baseline_offset = font_px * DEFAULT_BASELINE_OFFSET_RATIO;
    let total_buffer_lines = buffer.line_count();

    if line_height <= 0.0 || total_buffer_lines == 0 {
        metrics.max_content_width = 0.0;
        return DisplayLayout {
            line_height,
            char_width,
            baseline_offset,
            default_fg,
            ..DisplayLayout::default()
        };
    }

    let inv = viewport.inverse_scale_factor();
    let logical = viewport.size() * inv;
    let text_area_top = viewport.content_inset().min_inset.y * inv;
    let buf_px = line_height * buffer_lines as f32;
    let start_pixels = scroll_y - text_area_top - buf_px;
    let first_visible_display_row = (start_pixels / line_height).floor().max(0.0) as u32;
    let visible_count = ((logical.y + buf_px * 2.0) / line_height).ceil() as u32;
    let last_visible_display_row = first_visible_display_row + visible_count;

    let first_budget = approx_wrap_chars(wrap_width, char_width);
    let indent_chars = (wrap_indent_px / char_width.max(1.0)).max(0.0).floor() as usize;
    let cont_budget = first_budget.map_or(1, |b| b.saturating_sub(indent_chars).max(1));

    // Compute visible start buffer line & total display rows in one O(L) pass
    // without allocating when wrap & folding are absent.
    let folding_active = hidden.is_some();
    let (start_buffer_line, mut current_display_row, total_display_rows) = if first_budget.is_some()
        || folding_active
    {
        let line_rows = collect_approx_line_rows(buffer, first_budget, cont_budget, hidden, styles);
        let total_rows: u32 = line_rows.iter().map(|&(_, r)| r).sum();
        let mut disp: u32 = 0;
        let mut idx = 0usize;
        while idx < line_rows.len() && disp + line_rows[idx].1 <= first_visible_display_row {
            disp += line_rows[idx].1;
            idx += 1;
        }
        let start = line_rows
            .get(idx)
            .map(|&(line, _)| line)
            .unwrap_or(total_buffer_lines);
        (start, disp, total_rows)
    } else {
        let start = (first_visible_display_row as usize).min(total_buffer_lines);
        (start, first_visible_display_row, total_buffer_lines as u32)
    };

    metrics.max_content_width = 0.0;
    let mut shaped_lines: Vec<ShapedLine> = Vec::with_capacity(visible_count as usize);
    let line_visible =
        |buffer_line: usize| -> bool { hidden.map(|h| h.is_visible(buffer_line)).unwrap_or(true) };

    for buffer_line in start_buffer_line..total_buffer_lines {
        if !line_visible(buffer_line) {
            continue;
        }
        if current_display_row > last_visible_display_row {
            break;
        }

        let styled: &[FormattedSpan] = styles
            .and_then(|s| s.get(buffer_line as u32))
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let line_bg = styled.iter().find_map(|s| s.format.bg);

        let (render_text, runs, virtual_ranges) = if !styled.is_empty() {
            let mut runs: Vec<TextFormat> = Vec::with_capacity(styled.len());
            let mut byte_cursor = 0usize;
            let mut concat = String::new();
            let mut virtual_ranges: Vec<core::ops::Range<usize>> = Vec::new();
            for r in styled {
                let len = r.text.len();
                if len == 0 {
                    continue;
                }
                concat.push_str(&r.text);
                let mut format = r.format.clone();
                format.byte_range = byte_cursor..byte_cursor + len;
                runs.push(format);
                if r.is_virtual {
                    virtual_ranges.push(byte_cursor..byte_cursor + len);
                }
                byte_cursor += len;
            }
            (concat, runs, virtual_ranges)
        } else {
            let raw = buffer.line(buffer_line).into_owned();
            (raw, Vec::new(), Vec::new())
        };

        let shape: Option<Arc<LineShape>> = if let Some((ref mut atlas, ref mut env)) = shaper {
            let _shape_span = bevy::prelude::info_span!("shape_line").entered();
            let shape_text = render_text.strip_suffix('\n').unwrap_or(&render_text);
            Some(atlas.shape_line_source(shape_text, font_px, font_source, false, false, env))
        } else {
            None
        };

        let measured_width = shape
            .as_ref()
            .map(|s| s.width)
            .unwrap_or_else(|| buffer.line_len_chars(buffer_line) as f32 * char_width);
        if measured_width > metrics.max_content_width {
            metrics.max_content_width = measured_width;
        }

        let y_top_for = |display_row: u32| -> f32 {
            text_area_top - scroll_y + display_row as f32 * line_height
        };

        let wrap_split = match (wrap_width, shape.as_ref()) {
            (Some(budget), Some(s)) if s.width > budget => Some(wrap_into_rows_with_indent(
                &render_text,
                &runs,
                &virtual_ranges,
                s,
                budget,
                wrap_indent_px,
                linebreak,
            )),
            _ => None,
        };

        match wrap_split {
            Some(rows) if !rows.is_empty() => {
                let shape_font_size = shape.as_ref().map(|s| s.font_size).unwrap_or(font_px);
                for (i, row) in rows.into_iter().enumerate() {
                    if current_display_row > last_visible_display_row {
                        break;
                    }
                    let row_shape = Arc::new(LineShape {
                        glyphs: row.glyphs,
                        width: row.width,
                        font_size: shape_font_size,
                    });
                    shaped_lines.push(ShapedLine {
                        display_row: current_display_row,
                        buffer_row: buffer_line as u32,
                        buffer_byte_offset: row.buffer_byte_offset,
                        is_wrap_continuation: i > 0,
                        y_top: y_top_for(current_display_row),
                        x_offset: if i > 0 { wrap_indent_px } else { 0.0 },
                        text: row.text,
                        runs: row.runs,
                        line_bg,
                        line_height: None,
                        padding_top: 0.0,
                        padding_bottom: 0.0,
                        shape: Some(row_shape),
                        virtual_byte_ranges: row.virtual_byte_ranges,
                    });
                    current_display_row += 1;
                }
            }
            _ => {
                shaped_lines.push(ShapedLine {
                    display_row: current_display_row,
                    buffer_row: buffer_line as u32,
                    buffer_byte_offset: 0,
                    is_wrap_continuation: false,
                    y_top: y_top_for(current_display_row),
                    x_offset: 0.0,
                    text: render_text,
                    runs,
                    line_bg,
                    line_height: None,
                    padding_top: 0.0,
                    padding_bottom: 0.0,
                    shape,
                    virtual_byte_ranges: virtual_ranges,
                });
                current_display_row += 1;
            }
        }
    }

    let visible_rows_start = shaped_lines
        .first()
        .map(|l| l.display_row)
        .unwrap_or(current_display_row);
    let visible_rows_end = current_display_row;

    DisplayLayout {
        lines: Arc::new(shaped_lines),
        visible_rows: visible_rows_start..visible_rows_end,
        total_display_rows,
        line_height,
        char_width,
        baseline_offset,
        default_fg,
        version: 0,
        scroll_version: 0,
    }
}

/// Convert a concat-byte offset in a buffer line into source bytes before
/// storing `ShapedLine.buffer_byte_offset`.
fn concat_offset_to_source(
    concat_byte: usize,
    virtual_ranges: &[core::ops::Range<usize>],
) -> usize {
    let mut source = concat_byte;
    for r in virtual_ranges {
        if r.end <= concat_byte {
            source -= r.end - r.start;
        } else if r.start < concat_byte {
            source -= concat_byte - r.start;
            break;
        } else {
            break;
        }
    }
    source
}

/// One soft-wrap row's worth of post-shape data, ready to be packaged into a
/// `ShapedLine`.
#[derive(Clone, Debug)]
pub struct WrapRow {
    pub text: String,
    pub runs: Vec<TextFormat>,
    pub glyphs: Vec<ShapedGlyph>,
    pub width: f32,
    /// Byte offset within the **source** buffer line where this row's text starts.
    pub buffer_byte_offset: usize,
    /// Virtual byte ranges that fell within this row, rebased to row-local `text`.
    pub virtual_byte_ranges: Vec<core::ops::Range<usize>>,
}

/// Split a shaped line into pixel-budgeted rows with continuation indent 0.
pub fn wrap_into_rows(
    text: &str,
    runs: &[TextFormat],
    virtual_ranges: &[core::ops::Range<usize>],
    shape: &LineShape,
    budget: f32,
    linebreak: bevy::text::LineBreak,
) -> Vec<WrapRow> {
    wrap_into_rows_with_indent(text, runs, virtual_ranges, shape, budget, 0.0, linebreak)
}

/// Split a shaped line into pixel-budgeted rows, subtracting `indent_px` from
/// continuation row budgets and breaking before a glyph's right edge overflows.
pub fn wrap_into_rows_with_indent(
    text: &str,
    runs: &[TextFormat],
    virtual_ranges: &[core::ops::Range<usize>],
    shape: &LineShape,
    budget: f32,
    indent_px: f32,
    linebreak: bevy::text::LineBreak,
) -> Vec<WrapRow> {
    if shape.glyphs.is_empty() || text.is_empty() {
        return Vec::new();
    }

    let mut rows: Vec<WrapRow> = Vec::new();
    let mut row_start_idx: usize = 0;
    let mut row_start_x: f32 = 0.0;

    while row_start_idx < shape.glyphs.len() {
        let row_origin_x = row_start_x;
        let row_budget = if rows.is_empty() {
            budget
        } else {
            (budget - indent_px).max(1.0)
        };

        // Find the first glyph whose right edge overflows `row_budget`.
        let mut break_idx = shape.glyphs.len();
        for (j, _) in shape.glyphs.iter().enumerate().skip(row_start_idx + 1) {
            let right_edge_x = shape.glyphs.get(j + 1).map_or(shape.width, |next| next.x);
            if right_edge_x - row_origin_x > row_budget {
                break_idx = j;
                break;
            }
        }

        let row_byte_start = if row_start_idx == 0 {
            0
        } else {
            shape.glyphs[row_start_idx].byte_index
        };

        if break_idx == shape.glyphs.len() {
            let row_glyphs: Vec<ShapedGlyph> = shape.glyphs[row_start_idx..]
                .iter()
                .map(|g| ShapedGlyph {
                    x: g.x - row_origin_x,
                    byte_index: g.byte_index - row_byte_start,
                    cache_key: g.cache_key,
                })
                .collect();
            let row_text = text[row_byte_start..].to_string();
            let row_runs = slice_runs(runs, row_byte_start..text.len());
            let row_virtuals = slice_ranges(virtual_ranges, row_byte_start..text.len());
            let row_width = shape.width - row_origin_x;
            rows.push(WrapRow {
                text: row_text,
                runs: row_runs,
                glyphs: row_glyphs,
                width: row_width,
                buffer_byte_offset: concat_offset_to_source(row_byte_start, virtual_ranges),
                virtual_byte_ranges: row_virtuals,
            });
            break;
        }

        let mut chosen = break_idx;
        if !matches!(linebreak, bevy::text::LineBreak::AnyCharacter) {
            for j in (row_start_idx + 1..break_idx).rev() {
                let g = &shape.glyphs[j];
                if let Some(ch) = text[g.byte_index..].chars().next()
                    && (ch == ' ' || ch == '\t')
                {
                    chosen = j + 1;
                    break;
                }
            }
        }

        if chosen <= row_start_idx {
            chosen = (row_start_idx + 1).min(shape.glyphs.len());
        }

        // Never split inside a multi-glyph cluster sharing the same `byte_index`:
        // rewind to the cluster start when inside the row, or advance past it if
        // doing so would collapse the row.
        if chosen < shape.glyphs.len() {
            let split_byte = shape.glyphs[chosen].byte_index;
            if split_byte == shape.glyphs[row_start_idx].byte_index {
                while chosen < shape.glyphs.len() && shape.glyphs[chosen].byte_index == split_byte {
                    chosen += 1;
                }
            } else if shape.glyphs[chosen - 1].byte_index == split_byte {
                let mut cluster_start = chosen - 1;
                while cluster_start > row_start_idx
                    && shape.glyphs[cluster_start - 1].byte_index == split_byte
                {
                    cluster_start -= 1;
                }
                if cluster_start > row_start_idx {
                    chosen = cluster_start;
                } else {
                    while chosen < shape.glyphs.len()
                        && shape.glyphs[chosen].byte_index == split_byte
                    {
                        chosen += 1;
                    }
                }
            }
        }

        let row_byte_end = if chosen < shape.glyphs.len() {
            shape.glyphs[chosen].byte_index
        } else {
            text.len()
        };
        let row_glyphs: Vec<ShapedGlyph> = shape.glyphs[row_start_idx..chosen]
            .iter()
            .map(|g| ShapedGlyph {
                x: g.x - row_origin_x,
                byte_index: g.byte_index - row_byte_start,
                cache_key: g.cache_key,
            })
            .collect();
        let row_text = text[row_byte_start..row_byte_end].to_string();
        let row_runs = slice_runs(runs, row_byte_start..row_byte_end);
        let row_virtuals = slice_ranges(virtual_ranges, row_byte_start..row_byte_end);
        let row_width = if chosen < shape.glyphs.len() {
            shape.glyphs[chosen].x - row_origin_x
        } else {
            shape.width - row_origin_x
        };
        rows.push(WrapRow {
            text: row_text,
            runs: row_runs,
            glyphs: row_glyphs,
            width: row_width,
            buffer_byte_offset: concat_offset_to_source(row_byte_start, virtual_ranges),
            virtual_byte_ranges: row_virtuals,
        });

        row_start_idx = chosen;
        row_start_x = if chosen < shape.glyphs.len() {
            shape.glyphs[chosen].x
        } else {
            shape.width
        };
    }

    rows
}

/// Clip and rebase a slice of byte ranges to a byte sub-range.
pub fn slice_ranges(
    ranges: &[std::ops::Range<usize>],
    sub: std::ops::Range<usize>,
) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    for r in ranges {
        if r.end <= sub.start || r.start >= sub.end {
            continue;
        }
        let s = r.start.max(sub.start) - sub.start;
        let e = r.end.min(sub.end) - sub.start;
        if s < e {
            out.push(s..e);
        }
    }
    out
}

/// Clip and rebase a slice of runs to a byte sub-range.
pub fn slice_runs(runs: &[TextFormat], range: std::ops::Range<usize>) -> Vec<TextFormat> {
    let mut out = Vec::new();
    for run in runs {
        if run.byte_range.end <= range.start || run.byte_range.start >= range.end {
            continue;
        }
        let s = run.byte_range.start.max(range.start) - range.start;
        let e = run.byte_range.end.min(range.end) - range.start;
        if s >= e {
            continue;
        }
        out.push(TextFormat {
            byte_range: s..e,
            fg: run.fg,
            bg: run.bg,
            font_scale: run.font_scale,
            skew: run.skew,
            corner_radius: run.corner_radius,
            font_weight: run.font_weight,
            italic: run.italic,
            font: run.font.clone(),
            decoration: run.decoration,
            link: run.link.clone(),
        });
    }
    out
}

/// Approximate display-row count for a buffer line.
pub fn approx_display_rows_for_line(
    buffer: &impl TextContent,
    buffer_line: usize,
    wrap_chars: Option<usize>,
) -> u32 {
    let Some(budget) = wrap_chars else {
        return 1;
    };
    if buffer_line >= buffer.line_count() {
        return 1;
    }
    let len = buffer.line_len_chars(buffer_line);
    if len == 0 {
        1
    } else {
        len.div_ceil(budget) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::platform::collections::HashMap;

    fn test_font() -> TextFont {
        TextFont::from_font_size(14.0)
    }

    fn test_mono() -> MonoCellWidth {
        MonoCellWidth { px: 8.0 }
    }

    fn test_line_height() -> f32 {
        21.0
    }

    fn test_computed() -> ComputedNode {
        ComputedNode {
            size: bevy::math::Vec2::new(800.0, 600.0),
            inverse_scale_factor: 1.0,
            ..ComputedNode::default()
        }
    }

    fn build(text: &str) -> DisplayLayout {
        let mut metrics = ContentMetrics::default();
        let font = test_font();
        build_display_layout_with_env(
            &text.to_owned(),
            LayoutInputs {
                scroll_y: 0.0,
                font_px: 14.0,
                line_height: test_line_height(),
                char_width: test_mono().px,
                wrap: TextBounds::default(),
                linebreak: bevy::text::LineBreak::WordBoundary,
                default_fg: Color::WHITE,
                font_source: &font.font,
                buffer_lines: VIEWPORT_BUFFER_LINES,
            },
            &mut metrics,
            &test_computed(),
            None,
            None,
            None,
        )
    }

    fn line_texts(layout: &DisplayLayout) -> Vec<String> {
        layout.lines.iter().map(|l| l.text.clone()).collect()
    }

    #[test]
    fn newline_in_middle_splits_line_in_layout() {
        let before = build("hello world\nsecond line\nthird line\n");
        assert_eq!(before.lines.len(), 4, "before: 4 lines (trailing \\n)");
        let before_texts = line_texts(&before);
        assert!(before_texts[0].starts_with("hello world"));
        assert!(before_texts[1].starts_with("second line"));

        let after = build("hello\n world\nsecond line\nthird line\n");
        let after_texts = line_texts(&after);
        assert_eq!(after.lines.len(), 5, "after: split adds one row, total 5");
        assert!(after_texts[0].starts_with("hello"));
        assert!(!after_texts[0].starts_with("hello world"));
        assert!(after_texts[1].starts_with(" world"));
        assert!(after_texts[2].starts_with("second line"));
    }

    #[test]
    fn backspace_join_merges_lines_in_layout() {
        let before = build("hello\nworld\ntail\n");
        assert_eq!(before.lines.len(), 4, "'hello', 'world', 'tail', ''");

        let after = build("helloworld\ntail\n");
        let after_texts = line_texts(&after);
        assert_eq!(after.lines.len(), 3, "join reduces line count by 1");
        assert!(after_texts[0].starts_with("helloworld"));
        assert!(after_texts[1].starts_with("tail"));
        assert!(!after_texts.iter().any(|t| t.starts_with("world")));
    }

    #[test]
    fn produce_layouts_system_rebuilds_after_buffer_change() {
        use crate::gpu::GlyphAtlas;
        use bevy::asset::Assets;
        use bevy::ecs::system::RunSystemOnce;
        use bevy::image::Image;
        use bevy::prelude::*;
        use bevy::text::{Font, FontAtlasSet, FontCx, LayoutCx, ScaleCx, TextPipeline};

        let mut world = World::new();
        let mut images = Assets::<Image>::default();
        let atlas = GlyphAtlas::new(&mut images);
        world.insert_resource(images);
        world.insert_resource(atlas);
        world.insert_resource(Assets::<Font>::default());
        world.insert_resource(TextPipeline::default());
        world.insert_resource(FontAtlasSet::default());
        world.insert_resource(FontCx::default());
        world.insert_resource(LayoutCx::default());
        world.insert_resource(ScaleCx::default());
        world.insert_resource(RemSize::default());

        let entity = world
            .spawn((
                InstancedText::<String>::new("hello world\nsecond line\nthird line\n"),
                test_computed(),
                test_font(),
                test_mono(),
                bevy::text::LineHeight::Px(test_line_height()),
            ))
            .id();

        world.run_system_once(produce_layouts::<String>).unwrap();
        let lines1 = world.get::<DisplayLayout>(entity).unwrap().lines.len();
        assert_eq!(lines1, 4, "initial layout: 4 rows");

        {
            let mut buf = world.get_mut::<InstancedText<String>>(entity).unwrap();
            buf.0 = String::from("hello\n world\nsecond line\nthird line\n");
        }

        world.run_system_once(produce_layouts::<String>).unwrap();
        let layout2 = world.get::<DisplayLayout>(entity).unwrap();
        assert_eq!(layout2.lines.len(), 5);
        let texts: Vec<&str> = layout2.lines.iter().map(|l| l.text.as_str()).collect();
        assert!(texts[0].starts_with("hello"));
        assert!(texts[1].starts_with(" world"));
    }

    #[test]
    fn buffer_rows_reindex_after_line_removal() {
        let before = build("a\nb\nc\nd\ne\n");
        let before_rows: Vec<u32> = before.lines.iter().map(|l| l.buffer_row).collect();
        assert_eq!(before_rows, vec![0, 1, 2, 3, 4, 5]);

        let after = build("a\nb\nd\ne\n");
        let after_rows: Vec<u32> = after.lines.iter().map(|l| l.buffer_row).collect();
        let after_texts = line_texts(&after);
        assert_eq!(after.lines.len(), 5);
        assert_eq!(after_rows, vec![0, 1, 2, 3, 4]);
        assert!(after_texts[2].starts_with('d'));
    }

    #[test]
    fn slice_ranges_clips_and_rebases() {
        let ranges = vec![2..5, 8..12, 14..16];
        let out = slice_ranges(&ranges, 4..14);
        assert_eq!(out, vec![0..1, 4..8]);
    }

    fn build_with_styles(
        buffer_text: &str,
        by_line: HashMap<u32, Vec<FormattedSpan>>,
    ) -> DisplayLayout {
        let styles = LineStyles::new(by_line);
        let mut metrics = ContentMetrics::default();
        let font = test_font();
        build_display_layout_with_env(
            &buffer_text.to_owned(),
            LayoutInputs {
                scroll_y: 0.0,
                font_px: 14.0,
                line_height: test_line_height(),
                char_width: test_mono().px,
                wrap: TextBounds::default(),
                linebreak: bevy::text::LineBreak::WordBoundary,
                default_fg: Color::WHITE,
                font_source: &font.font,
                buffer_lines: VIEWPORT_BUFFER_LINES,
            },
            &mut metrics,
            &test_computed(),
            None,
            Some(&styles),
            None,
        )
    }

    fn span(text: &str, virtual_: bool) -> FormattedSpan {
        FormattedSpan {
            text: text.to_string(),
            format: TextFormat::fg(0..0, Color::WHITE),
            is_virtual: virtual_,
        }
    }

    #[test]
    fn virtual_span_recorded_in_shaped_line() {
        let mut by_line = HashMap::new();
        by_line.insert(
            0u32,
            vec![
                span("fn foo(", false),
                span("[: i32 v]", true),
                span(")xy", false),
            ],
        );
        let layout = build_with_styles("fn foo()xy\n", by_line);
        let row = &layout.lines[0];

        assert_eq!(row.text, "fn foo([: i32 v])xy");
        assert_eq!(row.virtual_byte_ranges, vec![7..16]);
        assert_eq!(row.runs.len(), 3);
        assert_eq!(row.runs[0].byte_range, 0..7);
        assert_eq!(row.runs[1].byte_range, 7..16);
        assert_eq!(row.runs[2].byte_range, 16..19);
    }

    #[test]
    fn no_virtuals_means_empty_ranges() {
        let mut by_line = HashMap::new();
        by_line.insert(0u32, vec![span("hello", false), span(" world", false)]);
        let layout = build_with_styles("hello world\n", by_line);
        assert!(layout.lines[0].virtual_byte_ranges.is_empty());
    }

    #[test]
    fn x_at_byte_past_virtual_lands_past_it() {
        let mut by_line = HashMap::new();
        by_line.insert(
            0u32,
            vec![span("ab", false), span("XX", true), span("cd", false)],
        );
        let layout = build_with_styles("abcd\n", by_line);

        let x_at_source_2 = layout.x_at_byte(0, 2).unwrap();
        let x_at_source_0 = layout.x_at_byte(0, 0).unwrap();
        assert_eq!(x_at_source_0, 0.0);
        assert!((x_at_source_2 - 32.0).abs() < 0.01);
    }

    #[test]
    fn x_after_source_range_excludes_trailing_virtual() {
        let mut by_line = HashMap::new();
        by_line.insert(
            0,
            vec![
                span("a", false),
                span("b", false),
                span("XX", true),
                span("c", false),
            ],
        );
        let layout = build_with_styles("abc\n", by_line);

        let x_start = layout.x_at_byte(0, 1).unwrap();
        let x_end = layout.x_after_source_range(0, 1, 2).unwrap();
        let x_end_naive = layout.x_at_byte(0, 2).unwrap();

        assert!((x_start - 8.0).abs() < 0.01);
        assert!((x_end - 16.0).abs() < 0.01);
        assert!((x_end_naive - 32.0).abs() < 0.01);
    }

    #[test]
    fn visible_buffer_range_keeps_partially_scrolled_wrapped_line() {
        // Line 0 is 30 chars -> wraps into 3 display rows at 10 chars/row (100px budget, 10px cell).
        // Scroll so first visible display row = 6 > 4 (line 0 starts at row 0, spans 0..3 -> Wait: make line 0 80 chars = 8 rows!).
        let buf = format!("{}\nshort", "a".repeat(80));
        // With line_height=20 and buf_px=80, scroll_y = 200 -> start_pixels = 120 -> first_visible_display_row = 6.
        // Line 0 covers display rows 0..8, so row 6 is inside line 0 -> range must start at line 0, not skip to 1.
        let range = visible_buffer_range(
            &buf,
            200.0,
            100.0,
            0.0,
            20.0,
            10.0,
            TextBounds {
                width: Some(100.0),
                indent_px: 0.0,
            },
            None,
        );
        assert_eq!(range.start, 0);
    }

    #[test]
    fn wrap_into_rows_tracks_source_byte_offset_past_virtual_spans() {
        use crate::gpu::{GlyphInfo, GlyphKey};
        let key = GlyphKey {
            texture: bevy::asset::AssetId::default(),
            info: GlyphInfo {
                uv_min: Vec2::ZERO,
                uv_max: Vec2::ZERO,
                size: Vec2::ZERO,
                offset: Vec2::ZERO,
                advance: 0.0,
            },
        };
        // Concat text: "a[XX]bc" (source: "abc"). Virtual [1..5] ("`[XX]`").
        // Each char 10px wide -> 7 chars = 70px. Budget 55px -> wraps after "[XX]".
        let text = "a[XX]bc";
        let glyphs: Vec<ShapedGlyph> = text
            .char_indices()
            .enumerate()
            .map(|(i, (bi, _))| ShapedGlyph {
                x: i as f32 * 10.0,
                byte_index: bi,
                cache_key: key,
            })
            .collect();
        let shape = LineShape {
            glyphs,
            width: 70.0,
            font_size: 16.0,
        };
        let rows = wrap_into_rows_with_indent(
            text,
            &[],
            std::slice::from_ref(&(1..5)),
            &shape,
            55.0,
            0.0,
            bevy::text::LineBreak::AnyCharacter,
        );
        assert_eq!(rows.len(), 2);
        // Concat byte start of row 1 is 5 ("bc"), minus 4 virtual bytes = source byte 1.
        assert_eq!(rows[1].text, "bc");
        assert_eq!(rows[1].buffer_byte_offset, 1);
    }
}
