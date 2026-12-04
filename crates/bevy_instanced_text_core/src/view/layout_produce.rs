//! Wrap-aware layout producer.
//!
//! [`produce_layouts`] walks every `InstancedText<T>` entity whose inputs
//! changed, reads optional [`HiddenLines`] / [`LineStyles`] / [`TextWrap`],
//! shapes visible lines through Bevy's shared text pipeline, soft-wraps when
//! configured, and inserts or updates [`DisplayLayout`].

use bevy::ecs::change_detection::Tick;
use bevy::ecs::system::SystemParam;
use bevy::platform::collections::HashSet;
use bevy::platform::sync::Arc;
use bevy::prelude::*;
use bevy::text::{LineBreak, TextLayout};
use bevy::ui::{ComputedNode, ComputedUiRenderTargetInfo, ScrollPosition};
use core::ops::Range;

use super::display_layout::{DisplayLayout, expand_tabs, tab_expanded_columns, tab_stop_px};
use super::font::{
    DEFAULT_BASELINE_OFFSET_RATIO, MonoCellWidth, font_size_px_with, resolve_line_height_with,
    sanitize_font_px,
};
use super::glyph::{
    BufferLine, DisplayRow, LayoutRow, LineShape, RowByte, ShapedGlyph, SourceByte, StyledRun,
    shaping_text, trim_line_end,
};
use super::measurement::LayoutTuning;
use super::preedit::{PreeditAt, splice_preedit};
use super::text::{ContentMetrics, InstancedText, TextContent};
use super::text_style::{FormattedSpan, HiddenLines, LineStyles, TextWrap};
use crate::atlas::{
    AtlasGeneration, BevyTextParams, FontStyleFlags, GlyphAtlas, ShapeSettings, TextPipelineEnv,
};
use crate::edit::ImePreedit;
use crate::text_state::SelectionState;

/// Default extra rows kept above and below the visible window.
pub const VIEWPORT_BUFFER_LINES: u32 = 4;

/// System set for layout production. Producer systems that write
/// [`LineStyles`] / [`HiddenLines`] should run `.before(TextLayoutSystems)`.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct TextLayoutSystems;

/// Scroll and viewport geometry passed into [`visible_buffer_range`].
#[derive(Clone, Copy, Debug)]
pub struct ViewportScroll {
    /// Vertical scroll offset in logical pixels.
    pub scroll_y: f32,
    /// Height of the viewport in logical pixels.
    pub viewport_height: f32,
    /// Top of the text area within the node, in logical pixels.
    pub text_area_top: f32,
    /// Height of one row in logical pixels.
    pub line_height: f32,
    /// Width of one column in logical pixels.
    pub char_width: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ApproxWrapBudget {
    Unwrapped,
    Wrapped {
        first_chars: usize,
        cont_chars: usize,
    },
}

impl ApproxWrapBudget {
    fn from_wrap(wrap: TextWrap, char_width: f32) -> Self {
        let Some(px) = wrap.width else {
            return Self::Unwrapped;
        };
        let cell_w = char_width.max(1.0);
        let first_chars = (px / cell_w).max(1.0) as usize;
        let indent_chars = (wrap.indent_px / cell_w).max(0.0).floor() as usize;
        let cont_chars = first_chars.saturating_sub(indent_chars).max(1);
        Self::Wrapped {
            first_chars,
            cont_chars,
        }
    }

    fn is_wrapped(self) -> bool {
        matches!(self, Self::Wrapped { .. })
    }

    fn estimate_rows(self, raw_cells: usize, virtual_chars: usize) -> u32 {
        match self {
            Self::Unwrapped => 1,
            Self::Wrapped {
                first_chars,
                cont_chars,
            } => {
                let chars = raw_cells + virtual_chars;
                if chars <= first_chars {
                    1
                } else {
                    1 + (chars - first_chars).div_ceil(cont_chars) as u32
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct LineRowEstimate {
    buffer_line: usize,
    display_rows: u32,
}

fn line_virtual_chars(styles: Option<&LineStyles>, line_idx: usize) -> usize {
    let Ok(line) = BufferLine::try_from(line_idx) else {
        return 0;
    };
    styles.and_then(|s| s.get(line)).map_or(0, |runs| {
        runs.iter()
            .filter(|r| r.is_virtual)
            .map(|r| r.text.chars().count())
            .sum()
    })
}

fn is_buffer_line_visible(hidden: Option<&HiddenLines>, idx: usize) -> bool {
    let Some(hidden) = hidden else {
        return true;
    };
    BufferLine::try_from(idx).is_ok_and(|line| hidden.is_visible(line))
}

/// Inputs that determine the per-line row estimates, by change tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LineRowKey {
    pub content: Tick,
    pub styles: Option<Tick>,
    pub hidden: Option<Tick>,
}

/// Per-line row estimates reused by layouts that only differ in scroll position.
#[derive(Component, Default)]
pub(crate) struct LineRowCache {
    entry: Option<(LineRowKey, ApproxWrapBudget, Arc<[LineRowEstimate]>)>,
}

impl LineRowCache {
    fn get_or_collect(
        &mut self,
        key: LineRowKey,
        wrap_budget: ApproxWrapBudget,
        collect: impl FnOnce() -> Vec<LineRowEstimate>,
    ) -> Arc<[LineRowEstimate]> {
        if let Some((cached_key, cached_budget, rows)) = &self.entry
            && *cached_key == key
            && *cached_budget == wrap_budget
        {
            return Arc::clone(rows);
        }
        let rows: Arc<[LineRowEstimate]> = collect().into();
        self.entry = Some((key, wrap_budget, Arc::clone(&rows)));
        rows
    }
}

/// Walk line counts `O(L)` without repeated `line(i)` scans when contiguous.
fn collect_approx_line_rows(
    buffer: &impl TextContent,
    wrap_budget: ApproxWrapBudget,
    hidden: Option<&HiddenLines>,
    styles: Option<&LineStyles>,
) -> Vec<LineRowEstimate> {
    if let Some(widths) = buffer.line_widths() {
        return widths
            .iter()
            .enumerate()
            .filter(|&(idx, _)| is_buffer_line_visible(hidden, idx))
            .map(|(idx, width)| LineRowEstimate {
                buffer_line: idx,
                display_rows: wrap_budget.estimate_rows(
                    if wrap_budget.is_wrapped() {
                        width.cells as usize
                    } else {
                        0
                    },
                    line_virtual_chars(styles, idx),
                ),
            })
            .collect();
    }
    if let Some(body) = buffer.as_contiguous_str() {
        if body.is_empty() {
            return if is_buffer_line_visible(hidden, 0) {
                vec![LineRowEstimate {
                    buffer_line: 0,
                    display_rows: 1,
                }]
            } else {
                Vec::new()
            };
        }
        let mut out = Vec::with_capacity(buffer.line_count());
        for (idx, line) in body.split('\n').enumerate() {
            if !is_buffer_line_visible(hidden, idx) {
                continue;
            }
            let cells = if wrap_budget.is_wrapped() {
                tab_expanded_columns(trim_line_end(line))
            } else {
                0
            };
            let display_rows = wrap_budget.estimate_rows(cells, line_virtual_chars(styles, idx));
            out.push(LineRowEstimate {
                buffer_line: idx,
                display_rows,
            });
        }
        return out;
    }

    let total = buffer.line_count();
    let mut out = Vec::with_capacity(total);
    for idx in 0..total {
        if !is_buffer_line_visible(hidden, idx) {
            continue;
        }
        let cells = if wrap_budget.is_wrapped() {
            buffer.line_len_chars(idx)
        } else {
            0
        };
        let display_rows = wrap_budget.estimate_rows(cells, line_virtual_chars(styles, idx));
        out.push(LineRowEstimate {
            buffer_line: idx,
            display_rows,
        });
    }
    out
}

/// Smallest line height, in logical pixels, that layout will accept.
const MIN_LINE_HEIGHT_PX: f32 = 0.1;

/// Upper bound on pre-allocated rows for a single layout pass.
const MAX_PREALLOCATED_ROWS: usize = 4096;

fn is_usable_line_height(line_height: f32) -> bool {
    line_height.is_finite() && line_height >= MIN_LINE_HEIGHT_PX
}

/// Replace a non-finite scroll offset: `+inf` scrolls to the end of the
/// content, `-inf` and NaN to the start.
fn sanitize_scroll_y(
    scroll_y: f32,
    total_rows: u32,
    line_height: f32,
    viewport_height: f32,
    text_area_top: f32,
) -> f32 {
    if scroll_y.is_finite() {
        return scroll_y;
    }
    if scroll_y == f32::INFINITY {
        let viewport_height = if viewport_height.is_finite() {
            viewport_height
        } else {
            0.0
        };
        (total_rows as f32 * line_height + text_area_top - viewport_height).max(0.0)
    } else {
        0.0
    }
}

/// The buffer-line range a layout pass will inspect. Shared between
/// [`produce_layouts`] and downstream producer systems (e.g. syntax stylers).
pub fn visible_buffer_range(
    buffer: &impl TextContent,
    viewport: ViewportScroll,
    wrap: TextWrap,
    hidden: Option<&HiddenLines>,
) -> Range<usize> {
    let total = buffer.line_count();
    if total == 0
        || !is_usable_line_height(viewport.line_height)
        || !(viewport.char_width.is_finite() && viewport.char_width > 0.0)
    {
        return 0..0;
    }

    let wrap_budget = ApproxWrapBudget::from_wrap(wrap, viewport.char_width);
    let visible_rows = collect_approx_line_rows(buffer, wrap_budget, hidden, None);
    let total_rows = visible_rows
        .iter()
        .fold(0u32, |acc, e| acc.saturating_add(e.display_rows));

    let scroll_y = sanitize_scroll_y(
        viewport.scroll_y,
        total_rows,
        viewport.line_height,
        viewport.viewport_height,
        viewport.text_area_top,
    );
    let buf_px = viewport.line_height * VIEWPORT_BUFFER_LINES as f32;
    let start_pixels = scroll_y - viewport.text_area_top - buf_px;
    let first_visible_display_row = (start_pixels / viewport.line_height).floor().max(0.0) as u32;
    let visible_count =
        ((viewport.viewport_height + buf_px * 2.0) / viewport.line_height).ceil() as u32;
    let last_visible_display_row = first_visible_display_row.saturating_add(visible_count);

    let mut display_row: u32 = 0;
    let mut idx = 0usize;
    while idx < visible_rows.len()
        && display_row.saturating_add(visible_rows[idx].display_rows) <= first_visible_display_row
    {
        display_row = display_row.saturating_add(visible_rows[idx].display_rows);
        idx += 1;
    }
    let start = visible_rows.get(idx).map_or(total, |e| e.buffer_line);

    while idx < visible_rows.len() && display_row <= last_visible_display_row {
        display_row = display_row.saturating_add(visible_rows[idx].display_rows);
        idx += 1;
    }
    let end = visible_rows.get(idx).map_or(total, |e| e.buffer_line);

    start..end
}

/// The per-entity columns [`produce_layouts`] reads and writes.
#[derive(bevy::ecs::query::QueryData)]
#[query_data(mutable)]
pub struct LayoutQuery<T: TextContent> {
    entity: Entity,
    buffer: Ref<'static, InstancedText<T>>,
    scroll: &'static ScrollPosition,
    metrics: &'static mut ContentMetrics,
    viewport: &'static ComputedNode,
    target_info: Option<&'static ComputedUiRenderTargetInfo>,
    font: &'static TextFont,
    letter_spacing: Option<&'static bevy::text::LetterSpacing>,
    hinting: Option<&'static bevy::text::FontHinting>,
    line_height: &'static bevy::text::LineHeight,
    mono: &'static MonoCellWidth,
    layout: Option<&'static mut DisplayLayout>,
    hidden: Option<Ref<'static, HiddenLines>>,
    styles: Option<Ref<'static, LineStyles>>,
    row_cache: Option<&'static mut LineRowCache>,
    wrap: Option<&'static TextWrap>,
    text_layout: Option<&'static TextLayout>,
    tuning: Option<&'static LayoutTuning>,
    text_color: &'static bevy::text::TextColor,
    preedit: Option<&'static ImePreedit>,
    selection: Option<&'static SelectionState>,
}

type LayoutChanged<T> = Or<(
    Changed<InstancedText<T>>,
    Changed<ScrollPosition>,
    Changed<ComputedNode>,
    Changed<ComputedUiRenderTargetInfo>,
    Changed<TextFont>,
    Changed<bevy::text::LetterSpacing>,
    Changed<bevy::text::FontHinting>,
    Changed<bevy::text::LineHeight>,
    Changed<MonoCellWidth>,
    Changed<HiddenLines>,
    Changed<LineStyles>,
    Changed<TextWrap>,
    Changed<TextLayout>,
    Changed<LayoutTuning>,
    Or<(Changed<bevy::text::TextColor>, Changed<ImePreedit>)>,
)>;

type LayoutQuerySet<'w, 's, T> = ParamSet<
    'w,
    's,
    (
        Query<'static, 'static, LayoutQuery<T>, LayoutChanged<T>>,
        Query<'static, 'static, LayoutQuery<T>>,
    ),
>;

/// Removal detection for the layout inputs, so layouts are rebuilt when a component is removed.
#[derive(SystemParam)]
pub struct RemovedLayoutInputs<'w, 's> {
    hidden: RemovedComponents<'w, 's, HiddenLines>,
    styles: RemovedComponents<'w, 's, LineStyles>,
    wrap: RemovedComponents<'w, 's, TextWrap>,
    tuning: RemovedComponents<'w, 's, LayoutTuning>,
}

/// The engine's layout system. Registered by [`crate::TextContentPlugin<T>`].
pub fn produce_layouts<T: TextContent>(
    mut commands: Commands,
    mut queries: LayoutQuerySet<T>,
    mut removed: RemovedLayoutInputs,
    mut atlas: ResMut<GlyphAtlas>,
    mut text_params: BevyTextParams,
    mut last_atlas_gen: Local<AtlasGeneration>,
) {
    let _span = bevy::prelude::info_span!("produce_layouts").entered();
    let atlas_invalidated =
        *last_atlas_gen != atlas.generation() || text_params.rem_size.is_changed();
    *last_atlas_gen = atlas.generation();

    let mut env = text_params.borrow_env();

    let mut rebuild_row = |mut row: LayoutQueryItem<'_, '_, T>,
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
            .unwrap_or(LineBreak::WordBoundary);
        let mut wrap = row.wrap.copied().unwrap_or_default();
        if matches!(linebreak, LineBreak::NoWrap) {
            wrap.width = None;
        } else if wrap.width.is_none() {
            // Like Bevy's `Text`, wrap to the node's content box. Before UI
            // layout has sized the node there is nothing to wrap to yet.
            let content_width =
                row.viewport.content_box().width() * row.viewport.inverse_scale_factor();
            wrap.width = (content_width > 0.0).then_some(content_width);
        }
        let shape_settings =
            ShapeSettings::from_view(row.font, row.letter_spacing, row.hinting, env.rem_size);
        let preedit = row
            .preedit
            .zip(row.selection)
            .and_then(|(preedit, selection)| {
                PreeditAt::new(
                    &*row.buffer,
                    selection.selections.primary().head_offset(),
                    preedit,
                )
            });
        let key = LineRowKey {
            content: row.buffer.last_changed(),
            styles: row.styles.as_ref().map(|s| s.last_changed()),
            hidden: row.hidden.as_ref().map(|h| h.last_changed()),
        };
        if row.row_cache.is_none() {
            commands.entity(row.entity).insert(LineRowCache::default());
        }
        let new_layout = build_display_layout_with_env(
            &*row.buffer,
            LayoutInputs {
                scroll_y: row.scroll.y,
                font_px,
                line_height,
                char_width: row.mono.pitch_for_view(
                    row.font,
                    row.letter_spacing,
                    viewport_logical,
                    env.rem_size,
                ),
                wrap,
                linebreak,
                default_fg: row.text_color.0,
                font_source: &row.font.font,
                shape_settings: &shape_settings,
                buffer_lines,
                preedit,
                row_cache: row.row_cache.as_deref_mut().map(|cache| (cache, key)),
            },
            &mut row.metrics,
            row.viewport,
            row.hidden.as_deref(),
            row.styles.as_deref(),
            Some((atlas, env)),
        );
        if let Some(ref mut layout) = row.layout {
            **layout = new_layout;
        } else {
            commands.entity(row.entity).insert(new_layout);
        }
    };

    if atlas_invalidated {
        removed.hidden.clear();
        removed.styles.clear();
        removed.wrap.clear();
        removed.tuning.clear();
        for row in queries.p1().iter_mut() {
            rebuild_row(row, &mut atlas, &mut env);
        }
        return;
    }

    let mut dirty_removed: Vec<Entity> = removed
        .hidden
        .read()
        .chain(removed.styles.read())
        .chain(removed.wrap.read())
        .chain(removed.tuning.read())
        .collect();

    if dirty_removed.is_empty() {
        for row in queries.p0().iter_mut() {
            rebuild_row(row, &mut atlas, &mut env);
        }
        return;
    }

    dirty_removed.sort_unstable();
    dirty_removed.dedup();
    let mut rebuilt = HashSet::<Entity>::default();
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
    pub wrap: TextWrap,
    pub linebreak: LineBreak,
    pub default_fg: Color,
    pub font_source: &'a bevy::text::FontSource,
    pub shape_settings: &'a ShapeSettings,
    pub buffer_lines: u32,
    pub preedit: Option<PreeditAt<'a>>,
    /// Cache for the per-line row estimates and the change ticks of the inputs they depend on.
    pub row_cache: Option<(&'a mut LineRowCache, LineRowKey)>,
}

/// Build a [`DisplayLayout`] for the visible viewport.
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
        shape_settings,
        buffer_lines,
        preedit,
        row_cache,
    } = inputs;

    let TextWrap {
        width: wrap_width,
        indent_px: wrap_indent_px,
    } = wrap;
    let valid_font_px = sanitize_font_px(font_px);
    let font_px = valid_font_px.unwrap_or(0.0);
    if valid_font_px.is_none() {
        shaper = None;
    }
    let baseline_offset = font_px * DEFAULT_BASELINE_OFFSET_RATIO;
    let total_buffer_lines = buffer.line_count();

    if !is_usable_line_height(line_height) || total_buffer_lines == 0 {
        metrics.max_content_width = 0.0;
        return DisplayLayout {
            line_height: if line_height.is_finite() {
                line_height
            } else {
                0.0
            },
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

    let effective_wrap = if matches!(linebreak, LineBreak::NoWrap) {
        TextWrap::default()
    } else {
        wrap
    };
    let wrap_budget = ApproxWrapBudget::from_wrap(effective_wrap, char_width);

    let folding_active = hidden.is_some();
    let line_rows = (wrap_budget.is_wrapped() || folding_active).then(|| {
        let collect = || collect_approx_line_rows(buffer, wrap_budget, hidden, styles);
        match row_cache {
            Some((cache, key)) => cache.get_or_collect(key, wrap_budget, collect),
            None => collect().into(),
        }
    });
    let total_display_rows: u32 = match &line_rows {
        Some(rows) => rows
            .iter()
            .fold(0u32, |acc, e| acc.saturating_add(e.display_rows)),
        None => u32::try_from(total_buffer_lines).unwrap_or(u32::MAX),
    };

    let scroll_y = sanitize_scroll_y(
        scroll_y,
        total_display_rows,
        line_height,
        logical.y,
        text_area_top,
    );
    let start_pixels = scroll_y - text_area_top - buf_px;
    let first_visible_display_row = (start_pixels / line_height).floor().max(0.0) as u32;
    let visible_count = ((logical.y + buf_px * 2.0) / line_height).ceil() as u32;
    let last_visible_display_row = first_visible_display_row.saturating_add(visible_count);

    let (start_buffer_line, mut current_display_row) = if let Some(line_rows) = &line_rows {
        let mut disp: u32 = 0;
        let mut idx = 0usize;
        while idx < line_rows.len()
            && disp.saturating_add(line_rows[idx].display_rows) <= first_visible_display_row
        {
            disp = disp.saturating_add(line_rows[idx].display_rows);
            idx += 1;
        }
        let start = line_rows
            .get(idx)
            .map_or(total_buffer_lines, |e| e.buffer_line);
        (start, disp)
    } else {
        let start = (first_visible_display_row as usize).min(total_buffer_lines);
        (start, first_visible_display_row)
    };

    metrics.max_content_width = 0.0;
    let mut shaped_lines: Vec<LayoutRow> = Vec::with_capacity(
        (visible_count as usize)
            .min(total_buffer_lines)
            .min(MAX_PREALLOCATED_ROWS),
    );

    for buffer_line in start_buffer_line..total_buffer_lines {
        if !is_buffer_line_visible(hidden, buffer_line) {
            continue;
        }
        if current_display_row > last_visible_display_row {
            break;
        }
        let Ok(buffer_row) = BufferLine::try_from(buffer_line) else {
            break;
        };

        let styled: &[FormattedSpan] = styles.and_then(|s| s.get(buffer_row)).unwrap_or(&[]);
        let line_bg = styled.iter().find_map(|s| s.style.bg);

        let (mut render_text, mut runs, mut virtual_ranges) = if !styled.is_empty() {
            let mut runs: Vec<StyledRun> = Vec::with_capacity(styled.len());
            let mut byte_cursor = 0usize;
            let mut concat = String::new();
            let mut virtual_ranges: Vec<Range<RowByte>> = Vec::new();
            for r in styled {
                let len = r.text.len();
                if len == 0 {
                    continue;
                }
                concat.push_str(&r.text);
                let byte_range = RowByte(byte_cursor)..RowByte(byte_cursor + len);
                runs.push(StyledRun::new(byte_range.clone(), r.style.clone()));
                if r.is_virtual {
                    virtual_ranges.push(byte_range);
                }
                byte_cursor += len;
            }
            (concat, runs, virtual_ranges)
        } else {
            let raw = buffer.line(buffer_line).into_owned();
            (raw, Vec::new(), Vec::new())
        };
        if let Some(at) = preedit.filter(|at| at.line == buffer_line) {
            splice_preedit(
                &mut render_text,
                &mut runs,
                &mut virtual_ranges,
                at.byte_in_line,
                at.text,
                default_fg,
            );
        }

        let shape: Option<Arc<LineShape>> = if let Some((ref mut atlas, ref mut env)) = shaper {
            let _shape_span = bevy::prelude::info_span!("shape_line").entered();
            let shape_text = shaping_text(&render_text);
            let shaped = atlas.shape_line_with_source(
                &shape_text,
                font_px,
                font_source,
                FontStyleFlags::default(),
                shape_settings,
                env,
            );
            Some(expand_tabs(
                &shaped,
                &shape_text,
                0.0,
                tab_stop_px(char_width),
            ))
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
                        decoration: None,
                        glyphs: row.glyphs,
                        width: row.width,
                        advance: row.width,
                        font_size: shape_font_size,
                    });
                    shaped_lines.push(LayoutRow {
                        display_row: DisplayRow(current_display_row),
                        buffer_row,
                        buffer_byte_offset: row.buffer_byte_offset,
                        is_wrap_continuation: i > 0,
                        y_top: y_top_for(current_display_row),
                        x_offset: if i > 0 { wrap_indent_px } else { 0.0 },
                        text: row.text,
                        runs: row.runs,
                        line_bg,
                        line_height: None,
                        shape: Some(row_shape),
                        virtual_byte_ranges: row.virtual_byte_ranges,
                    });
                    current_display_row = current_display_row.saturating_add(1);
                }
            }
            _ => {
                shaped_lines.push(LayoutRow {
                    display_row: DisplayRow(current_display_row),
                    buffer_row,
                    buffer_byte_offset: SourceByte::ZERO,
                    is_wrap_continuation: false,
                    y_top: y_top_for(current_display_row),
                    x_offset: 0.0,
                    text: render_text,
                    runs,
                    line_bg,
                    line_height: None,
                    shape,
                    virtual_byte_ranges: virtual_ranges,
                });
                current_display_row = current_display_row.saturating_add(1);
            }
        }
    }

    let visible_rows_start = shaped_lines
        .first()
        .map(|l| l.display_row.0)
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
    }
}

/// Convert a [`RowByte`] offset in a buffer line into [`SourceByte`] before
/// storing [`LayoutRow::buffer_byte_offset`].
fn concat_offset_to_source(concat_byte: RowByte, virtual_ranges: &[Range<RowByte>]) -> SourceByte {
    let mut source = concat_byte.0;
    for r in virtual_ranges {
        if r.end <= concat_byte {
            source -= r.end.0 - r.start.0;
        } else if r.start < concat_byte {
            source -= concat_byte.0 - r.start.0;
            break;
        } else {
            break;
        }
    }
    SourceByte(source)
}

/// One soft-wrap row's worth of post-shape data, ready to be packaged into a
/// [`LayoutRow`].
#[derive(Clone, Debug)]
pub struct WrapRow {
    /// Text of the row.
    pub text: String,
    /// Styled runs covering `text`.
    pub runs: Vec<StyledRun>,
    /// Shaped glyphs of the row.
    pub glyphs: Vec<ShapedGlyph>,
    /// Advance width of the row in logical pixels.
    pub width: f32,
    /// Byte offset within the **source** buffer line where this row's text starts.
    pub buffer_byte_offset: SourceByte,
    /// Virtual byte ranges that fell within this row, rebased to row-local `text`.
    pub virtual_byte_ranges: Vec<Range<RowByte>>,
}

/// Split a shaped line into pixel-budgeted rows with continuation indent 0.
pub fn wrap_into_rows(
    text: &str,
    runs: &[StyledRun],
    virtual_ranges: &[Range<RowByte>],
    shape: &LineShape,
    budget: f32,
    linebreak: LineBreak,
) -> Vec<WrapRow> {
    wrap_into_rows_with_indent(text, runs, virtual_ranges, shape, budget, 0.0, linebreak)
}

/// Split a shaped line into pixel-budgeted rows, subtracting `indent_px` from
/// continuation row budgets and breaking before a glyph's right edge overflows.
pub fn wrap_into_rows_with_indent(
    text: &str,
    runs: &[StyledRun],
    virtual_ranges: &[Range<RowByte>],
    shape: &LineShape,
    budget: f32,
    indent_px: f32,
    linebreak: LineBreak,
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

        let mut break_idx = shape.glyphs.len();
        for (j, _) in shape.glyphs.iter().enumerate().skip(row_start_idx + 1) {
            let right_edge_x = shape.glyphs.get(j + 1).map_or(shape.width, |next| next.x);
            if right_edge_x - row_origin_x > row_budget {
                break_idx = j;
                break;
            }
        }

        let row_byte_start = if row_start_idx == 0 {
            RowByte::ZERO
        } else {
            shape.glyphs[row_start_idx].byte_index
        };

        if break_idx == shape.glyphs.len() {
            let row_glyphs: Vec<ShapedGlyph> = shape.glyphs[row_start_idx..]
                .iter()
                .map(|g| ShapedGlyph {
                    x: g.x - row_origin_x,
                    byte_index: RowByte(g.byte_index.0 - row_byte_start.0),
                    atlas_entry: g.atlas_entry,
                })
                .collect();
            let sub = row_byte_start..RowByte(text.len());
            rows.push(WrapRow {
                text: text[row_byte_start.0..].to_string(),
                runs: slice_runs(runs, sub.clone()),
                glyphs: row_glyphs,
                width: shape.width - row_origin_x,
                buffer_byte_offset: concat_offset_to_source(row_byte_start, virtual_ranges),
                virtual_byte_ranges: slice_ranges(virtual_ranges, sub),
            });
            break;
        }

        let mut chosen = break_idx;
        if !matches!(linebreak, LineBreak::AnyCharacter) {
            for j in (row_start_idx + 1..break_idx).rev() {
                let g = &shape.glyphs[j];
                if let Some(ch) = text[g.byte_index.0..].chars().next()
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
            RowByte(text.len())
        };
        let row_glyphs: Vec<ShapedGlyph> = shape.glyphs[row_start_idx..chosen]
            .iter()
            .map(|g| ShapedGlyph {
                x: g.x - row_origin_x,
                byte_index: RowByte(g.byte_index.0 - row_byte_start.0),
                atlas_entry: g.atlas_entry,
            })
            .collect();
        let sub = row_byte_start..row_byte_end;
        let row_width = if chosen < shape.glyphs.len() {
            shape.glyphs[chosen].x - row_origin_x
        } else {
            shape.width - row_origin_x
        };
        rows.push(WrapRow {
            text: text[row_byte_start.0..row_byte_end.0].to_string(),
            runs: slice_runs(runs, sub.clone()),
            glyphs: row_glyphs,
            width: row_width,
            buffer_byte_offset: concat_offset_to_source(row_byte_start, virtual_ranges),
            virtual_byte_ranges: slice_ranges(virtual_ranges, sub),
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

/// Clip and rebase a slice of [`RowByte`] ranges to a sub-range.
pub fn slice_ranges(ranges: &[Range<RowByte>], sub: Range<RowByte>) -> Vec<Range<RowByte>> {
    let mut out = Vec::new();
    for r in ranges {
        if r.end <= sub.start || r.start >= sub.end {
            continue;
        }
        let s = r.start.0.max(sub.start.0) - sub.start.0;
        let e = r.end.0.min(sub.end.0) - sub.start.0;
        if s < e {
            out.push(RowByte(s)..RowByte(e));
        }
    }
    out
}

/// Clip and rebase a slice of [`StyledRun`]s to a [`RowByte`] sub-range.
pub fn slice_runs(runs: &[StyledRun], range: Range<RowByte>) -> Vec<StyledRun> {
    let mut out = Vec::new();
    for run in runs {
        if run.byte_range.end <= range.start || run.byte_range.start >= range.end {
            continue;
        }
        let s = run.byte_range.start.0.max(range.start.0) - range.start.0;
        let e = run.byte_range.end.0.min(range.end.0) - range.start.0;
        if s >= e {
            continue;
        }
        out.push(StyledRun::new(RowByte(s)..RowByte(e), run.style.clone()));
    }
    out
}

/// Approximate display-row count for a buffer line.
pub fn approx_display_rows_for_line(
    buffer: &impl TextContent,
    buffer_line: usize,
    wrap_chars: Option<usize>,
) -> Option<u32> {
    if buffer_line >= buffer.line_count() {
        return None;
    }
    let Some(budget) = wrap_chars else {
        return Some(1);
    };
    let len = buffer.line_len_chars(buffer_line);
    Some(if len == 0 {
        1
    } else {
        len.div_ceil(budget) as u32
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::glyph::TextStyle;
    use bevy::platform::collections::HashMap;

    fn test_font() -> TextFont {
        TextFont::from_font_size(14.0)
    }

    fn test_mono() -> MonoCellWidth {
        MonoCellWidth::Px(8.0)
    }

    fn test_line_height() -> f32 {
        21.0
    }

    fn test_computed() -> ComputedNode {
        ComputedNode {
            size: Vec2::new(800.0, 600.0),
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
                char_width: test_mono().resolve(0.0),
                wrap: TextWrap::default(),
                linebreak: LineBreak::WordBoundary,
                default_fg: Color::WHITE,
                font_source: &font.font,
                shape_settings: &ShapeSettings::default(),
                buffer_lines: VIEWPORT_BUFFER_LINES,
                preedit: None,
                row_cache: None,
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
        assert_eq!(before.lines.len(), 4);
        let before_texts = line_texts(&before);
        assert!(before_texts[0].starts_with("hello world"));
        assert!(before_texts[1].starts_with("second line"));

        let after = build("hello\n world\nsecond line\nthird line\n");
        let after_texts = line_texts(&after);
        assert_eq!(after.lines.len(), 5);
        assert!(after_texts[0].starts_with("hello"));
        assert!(!after_texts[0].starts_with("hello world"));
        assert!(after_texts[1].starts_with(" world"));
        assert!(after_texts[2].starts_with("second line"));
    }

    #[test]
    fn backspace_join_merges_lines_in_layout() {
        let before = build("hello\nworld\ntail\n");
        assert_eq!(before.lines.len(), 4);

        let after = build("helloworld\ntail\n");
        let after_texts = line_texts(&after);
        assert_eq!(after.lines.len(), 3);
        assert!(after_texts[0].starts_with("helloworld"));
        assert!(after_texts[1].starts_with("tail"));
        assert!(!after_texts.iter().any(|t| t.starts_with("world")));
    }

    #[test]
    fn produce_layouts_system_rebuilds_after_buffer_change() {
        use crate::atlas::{GlyphAtlas, ShapingScratch};
        use bevy::asset::Assets;
        use bevy::ecs::system::RunSystemOnce;
        use bevy::image::Image;
        use bevy::text::{Font, FontAtlasSet, FontCx, LayoutCx, ScaleCx, TextPipeline};

        let mut world = World::new();
        world.insert_resource(Assets::<Image>::default());
        world.insert_resource(GlyphAtlas::new());
        world.insert_resource(ShapingScratch::default());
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
        assert_eq!(lines1, 4);

        {
            let mut buf = world.get_mut::<InstancedText<String>>(entity).unwrap();
            **buf = String::from("hello\n world\nsecond line\nthird line\n");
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
        let before_rows: Vec<u32> = before.lines.iter().map(|l| l.buffer_row.0).collect();
        assert_eq!(before_rows, vec![0, 1, 2, 3, 4, 5]);

        let after = build("a\nb\nd\ne\n");
        let after_rows: Vec<u32> = after.lines.iter().map(|l| l.buffer_row.0).collect();
        let after_texts = line_texts(&after);
        assert_eq!(after.lines.len(), 5);
        assert_eq!(after_rows, vec![0, 1, 2, 3, 4]);
        assert!(after_texts[2].starts_with('d'));
    }

    #[test]
    fn slice_ranges_clips_and_rebases() {
        let ranges = vec![
            RowByte(2)..RowByte(5),
            RowByte(8)..RowByte(12),
            RowByte(14)..RowByte(16),
        ];
        let out = slice_ranges(&ranges, RowByte(4)..RowByte(14));
        assert_eq!(out, vec![RowByte(0)..RowByte(1), RowByte(4)..RowByte(8)]);
    }

    fn build_with_styles(
        buffer_text: &str,
        by_line: HashMap<BufferLine, Vec<FormattedSpan>>,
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
                char_width: test_mono().resolve(0.0),
                wrap: TextWrap::default(),
                linebreak: LineBreak::WordBoundary,
                default_fg: Color::WHITE,
                font_source: &font.font,
                shape_settings: &ShapeSettings::default(),
                buffer_lines: VIEWPORT_BUFFER_LINES,
                preedit: None,
                row_cache: None,
            },
            &mut metrics,
            &test_computed(),
            None,
            Some(&styles),
            None,
        )
    }

    fn span(text: &str, virtual_: bool) -> FormattedSpan {
        if virtual_ {
            FormattedSpan::virtual_inline(text, TextStyle::fg(Color::WHITE))
        } else {
            FormattedSpan::new(text, TextStyle::fg(Color::WHITE))
        }
    }

    #[test]
    fn virtual_span_recorded_in_layout_row() {
        let mut by_line = HashMap::new();
        by_line.insert(
            BufferLine(0),
            vec![
                span("fn foo(", false),
                span("[: i32 v]", true),
                span(")xy", false),
            ],
        );
        let layout = build_with_styles("fn foo()xy\n", by_line);
        let row = &layout.lines[0];

        assert_eq!(row.text, "fn foo([: i32 v])xy");
        assert_eq!(row.virtual_byte_ranges, vec![RowByte(7)..RowByte(16)]);
        assert_eq!(row.runs.len(), 3);
        assert_eq!(row.runs[0].byte_range, RowByte(0)..RowByte(7));
        assert_eq!(row.runs[1].byte_range, RowByte(7)..RowByte(16));
        assert_eq!(row.runs[2].byte_range, RowByte(16)..RowByte(19));
    }

    #[test]
    fn preedit_is_laid_out_inline_as_an_underlined_virtual_span() {
        use super::super::glyph::TextDecoration;
        let text = "abc\ndef\n";
        let mut metrics = ContentMetrics::default();
        let font = test_font();
        let layout = build_display_layout_with_env(
            &text.to_owned(),
            LayoutInputs {
                scroll_y: 0.0,
                font_px: 14.0,
                line_height: test_line_height(),
                char_width: test_mono().resolve(0.0),
                wrap: TextWrap::default(),
                linebreak: LineBreak::WordBoundary,
                default_fg: Color::WHITE,
                font_source: &font.font,
                shape_settings: &ShapeSettings::default(),
                buffer_lines: VIEWPORT_BUFFER_LINES,
                preedit: Some(PreeditAt {
                    line: 1,
                    byte_in_line: 1,
                    text: "XY",
                }),
                row_cache: None,
            },
            &mut metrics,
            &test_computed(),
            None,
            None,
            None,
        );
        assert_eq!(layout.lines[0].text, "abc\n");
        let row = &layout.lines[1];
        assert_eq!(row.text, "dXYef\n");
        assert_eq!(row.virtual_byte_ranges, vec![RowByte(1)..RowByte(3)]);
        let preedit_run = row
            .runs
            .iter()
            .find(|r| r.byte_range == (RowByte(1)..RowByte(3)))
            .expect("run for the preedit");
        assert!(
            preedit_run
                .style
                .decoration
                .contains(TextDecoration::UNDERLINE)
        );
        // The caret of source byte 1 sits after the composition.
        assert_eq!(row.concat_byte_for_source_byte(SourceByte(1)), RowByte(3));
    }

    #[test]
    fn no_virtuals_means_empty_ranges() {
        let mut by_line = HashMap::new();
        by_line.insert(
            BufferLine(0),
            vec![span("hello", false), span(" world", false)],
        );
        let layout = build_with_styles("hello world\n", by_line);
        assert!(layout.lines[0].virtual_byte_ranges.is_empty());
    }

    #[test]
    fn x_at_byte_past_virtual_lands_past_it() {
        let mut by_line = HashMap::new();
        by_line.insert(
            BufferLine(0),
            vec![span("ab", false), span("XX", true), span("cd", false)],
        );
        let layout = build_with_styles("abcd\n", by_line);

        let x_at_source_2 = layout.x_at_byte(0u32, SourceByte(2)).unwrap();
        let x_at_source_0 = layout.x_at_byte(0u32, SourceByte(0)).unwrap();
        assert_eq!(x_at_source_0, 0.0);
        assert!((x_at_source_2 - 32.0).abs() < 0.01);
    }

    #[test]
    fn x_after_source_range_excludes_trailing_virtual() {
        let mut by_line = HashMap::new();
        by_line.insert(
            BufferLine(0),
            vec![
                span("a", false),
                span("b", false),
                span("XX", true),
                span("c", false),
            ],
        );
        let layout = build_with_styles("abc\n", by_line);

        let x_start = layout.x_at_byte(0u32, SourceByte(1)).unwrap();
        let x_end = layout
            .x_after_source_range(0u32, SourceByte(1), SourceByte(2))
            .unwrap();
        let x_end_naive = layout.x_at_byte(0u32, SourceByte(2)).unwrap();

        assert!((x_start - 8.0).abs() < 0.01);
        assert!((x_end - 16.0).abs() < 0.01);
        assert!((x_end_naive - 32.0).abs() < 0.01);
    }

    #[test]
    fn visible_buffer_range_keeps_partially_scrolled_wrapped_line() {
        let buf = format!("{}\nshort", "a".repeat(80));
        let range = visible_buffer_range(
            &buf,
            ViewportScroll {
                scroll_y: 200.0,
                viewport_height: 100.0,
                text_area_top: 0.0,
                line_height: 20.0,
                char_width: 10.0,
            },
            TextWrap {
                width: Some(100.0),
                indent_px: 0.0,
            },
            None,
        );
        assert_eq!(range.start, 0);
    }

    #[test]
    fn wrap_into_rows_tracks_source_byte_offset_past_virtual_spans() {
        use crate::atlas::{GlyphAtlasEntry, GlyphInfo, UvRect};
        let entry = GlyphAtlasEntry {
            texture: bevy::asset::AssetId::default(),
            info: GlyphInfo {
                uv: UvRect::default(),
                size: Vec2::ZERO,
                offset: Vec2::ZERO,
                is_alpha_mask: true,
            },
        };
        let text = "a[XX]bc";
        let glyphs: Vec<ShapedGlyph> = text
            .char_indices()
            .enumerate()
            .map(|(i, (bi, _))| ShapedGlyph {
                x: i as f32 * 10.0,
                byte_index: RowByte(bi),
                atlas_entry: entry,
            })
            .collect();
        let shape = LineShape {
            decoration: None,
            glyphs,
            width: 70.0,
            advance: 70.0,
            font_size: 16.0,
        };
        let rows = wrap_into_rows_with_indent(
            text,
            &[],
            core::slice::from_ref(&(RowByte(1)..RowByte(5))),
            &shape,
            55.0,
            0.0,
            LineBreak::AnyCharacter,
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].text, "bc");
        assert_eq!(rows[1].buffer_byte_offset, SourceByte(1));
    }

    fn build_with(text: &str, scroll_y: f32, line_height: f32, size: Vec2) -> DisplayLayout {
        let mut metrics = ContentMetrics::default();
        let font = test_font();
        build_display_layout_with_env(
            &text.to_owned(),
            LayoutInputs {
                scroll_y,
                font_px: 14.0,
                line_height,
                char_width: test_mono().resolve(0.0),
                wrap: TextWrap::default(),
                linebreak: LineBreak::WordBoundary,
                default_fg: Color::WHITE,
                font_source: &font.font,
                shape_settings: &ShapeSettings::default(),
                buffer_lines: VIEWPORT_BUFFER_LINES,
                preedit: None,
                row_cache: None,
            },
            &mut metrics,
            &ComputedNode {
                size,
                inverse_scale_factor: 1.0,
                ..ComputedNode::default()
            },
            None,
            None,
            None,
        )
    }

    fn many_lines(n: usize) -> String {
        (0..n).map(|i| format!("line {i}\n")).collect()
    }

    #[test]
    fn huge_scroll_does_not_overflow_row_math() {
        let text = many_lines(100);
        for scroll in [f32::MAX, 1.0e30, 4.0e9 * 21.0] {
            let layout = build_with(&text, scroll, 21.0, Vec2::new(800.0, 600.0));
            assert!(layout.lines.len() <= 100);
        }
    }

    #[test]
    fn infinite_scroll_shows_end_of_content() {
        let text = many_lines(100);
        let layout = build_with(&text, f32::INFINITY, 21.0, Vec2::new(800.0, 600.0));
        assert!(layout.lines.iter().any(|l| l.text.starts_with("line 99")));
        let nan = build_with(&text, f32::NAN, 21.0, Vec2::new(800.0, 600.0));
        assert!(nan.lines.iter().any(|l| l.text.starts_with("line 0")));
    }

    #[test]
    fn visible_buffer_range_survives_infinite_scroll() {
        let text = many_lines(100);
        let range = visible_buffer_range(
            &text,
            ViewportScroll {
                scroll_y: f32::INFINITY,
                viewport_height: 600.0,
                text_area_top: 0.0,
                line_height: 21.0,
                char_width: 8.0,
            },
            TextWrap::default(),
            None,
        );
        assert!(range.end >= 100 && range.start < 100);
    }

    #[test]
    fn degenerate_node_and_line_heights_do_not_allocate_unbounded() {
        let text = many_lines(10);
        let inf_node = build_with(&text, 0.0, 21.0, Vec2::splat(f32::INFINITY));
        assert_eq!(inf_node.lines.len(), 11);
        let tiny = build_with(&text, 0.0, 1.0e-12, Vec2::new(800.0, 600.0));
        assert!(tiny.lines.is_empty());
        let nan = build_with(&text, 0.0, f32::NAN, Vec2::new(800.0, 600.0));
        assert!(nan.lines.is_empty());
        let inf = build_with(&text, 0.0, f32::INFINITY, Vec2::new(800.0, 600.0));
        assert!(inf.lines.is_empty());
    }

    #[test]
    fn line_row_cache_reuses_estimates_until_an_input_changes() {
        let calls = core::cell::Cell::new(0);
        let collect = || {
            calls.set(calls.get() + 1);
            Vec::new()
        };
        let key = LineRowKey {
            content: Tick::new(1),
            styles: None,
            hidden: None,
        };
        let wrapped = ApproxWrapBudget::Wrapped {
            first_chars: 10,
            cont_chars: 10,
        };
        let mut cache = LineRowCache::default();
        cache.get_or_collect(key, wrapped, collect);
        cache.get_or_collect(key, wrapped, collect);
        assert_eq!(calls.get(), 1, "same inputs reuse the estimates");
        cache.get_or_collect(
            LineRowKey {
                content: Tick::new(2),
                ..key
            },
            wrapped,
            collect,
        );
        assert_eq!(calls.get(), 2, "content change recomputes");
        cache.get_or_collect(
            LineRowKey {
                content: Tick::new(2),
                styles: Some(Tick::new(2)),
                hidden: None,
            },
            wrapped,
            collect,
        );
        assert_eq!(calls.get(), 3, "styles change recomputes");
        cache.get_or_collect(
            LineRowKey {
                content: Tick::new(2),
                styles: Some(Tick::new(2)),
                hidden: None,
            },
            ApproxWrapBudget::Unwrapped,
            collect,
        );
        assert_eq!(calls.get(), 4, "wrap budget change recomputes");
    }

    #[test]
    fn cached_row_estimates_give_the_same_wrapped_layout() {
        let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa\n".repeat(40);
        let font = test_font();
        let mut cache = LineRowCache::default();
        let key = LineRowKey {
            content: Tick::new(1),
            styles: None,
            hidden: None,
        };
        for scroll_y in [0.0, 300.0, 900.0] {
            let build = |row_cache| {
                build_display_layout_with_env(
                    &text,
                    LayoutInputs {
                        scroll_y,
                        font_px: 14.0,
                        line_height: test_line_height(),
                        char_width: test_mono().resolve(0.0),
                        wrap: TextWrap {
                            width: Some(120.0),
                            indent_px: 0.0,
                        },
                        linebreak: LineBreak::WordBoundary,
                        default_fg: Color::WHITE,
                        font_source: &font.font,
                        shape_settings: &ShapeSettings::default(),
                        buffer_lines: VIEWPORT_BUFFER_LINES,
                        preedit: None,
                        row_cache,
                    },
                    &mut ContentMetrics::default(),
                    &test_computed(),
                    None,
                    None,
                    None,
                )
            };
            let cached = build(Some((&mut cache, key)));
            let plain = build(None);
            assert_eq!(cached.total_display_rows, plain.total_display_rows);
            assert_eq!(cached.visible_rows, plain.visible_rows);
            assert_eq!(cached.lines.len(), plain.lines.len());
        }
    }
}
