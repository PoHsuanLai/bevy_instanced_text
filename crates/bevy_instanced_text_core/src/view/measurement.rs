//! Layout performance tunables ([`LayoutTuning`]) and Bevy UI Taffy `Measure`
//! integration (`measure_text_buffer`).

use bevy::platform::sync::Arc;

use bevy::ecs::system::SystemParam;
use bevy::platform::collections::HashSet;
use bevy::prelude::*;
use bevy::text::{LineBreak, RemSize, TextLayout};
use bevy::ui::{
    AvailableSpace, ComputedUiRenderTargetInfo, ContentSize, Measure, MeasureArgs, NodeMeasure,
};

use super::font::{MonoCellWidth, resolve_line_height_with};
use super::glyph::BufferLine;
use super::text::{InstancedText, LineWidth, TextContent};
use super::text_style::{HiddenLines, TextWrap};

/// Per-view layout performance tunables.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct LayoutTuning {
    /// Extra display rows kept above and below the visible window during layout.
    pub viewport_buffer_lines: u32,
}

impl Default for LayoutTuning {
    fn default() -> Self {
        Self {
            viewport_buffer_lines: 4,
        }
    }
}

#[derive(Clone)]
enum MeasureWrapMode {
    Disabled,
    ExactLines {
        budget_override: Option<f32>,
        indent_px: f32,
        line_cells: Arc<Vec<u32>>,
    },
    ApproxTotal {
        budget_override: Option<f32>,
        indent_px: f32,
        visible_lines: usize,
        total_cells: usize,
    },
}

/// Taffy `Measure` reporting an `InstancedText` node's intrinsic size so flex
/// containers can size `width: auto` / `height: auto` nodes cleanly.
#[derive(Clone)]
struct InstancedTextMeasure {
    intrinsic_height: f32,
    max_content_width: f32,
    min_content_width: f32,
    line_height: f32,
    cell_px: f32,
    wrap: MeasureWrapMode,
}

impl Measure for InstancedTextMeasure {
    fn measure(&mut self, args: MeasureArgs<'_>) -> Vec2 {
        let no_wrap = matches!(self.wrap, MeasureWrapMode::Disabled);
        let width = args
            .known_width
            .unwrap_or_else(|| match args.available_width {
                // Unwrapped lines keep their full width, as Bevy's `Text` does
                // with `LineBreak::NoWrap`. Taffy reports this as the node's
                // content size, which is what Bevy's `Scrollbar` scrolls over.
                AvailableSpace::Definite(_) if no_wrap => self.max_content_width,
                AvailableSpace::Definite(w) => w.min(self.max_content_width),
                AvailableSpace::MinContent => self.min_content_width,
                AvailableSpace::MaxContent => self.max_content_width,
            });
        let height = args.known_height.unwrap_or_else(|| {
            if self.line_height <= 0.0 {
                return self.intrinsic_height;
            }
            let (budget_override, indent_px) = match &self.wrap {
                MeasureWrapMode::Disabled => return self.intrinsic_height,
                MeasureWrapMode::ExactLines {
                    budget_override,
                    indent_px,
                    ..
                }
                | MeasureWrapMode::ApproxTotal {
                    budget_override,
                    indent_px,
                    ..
                } => (*budget_override, *indent_px),
            };
            let budget_px = budget_override
                .or(args.known_width)
                .or(match args.available_width {
                    AvailableSpace::Definite(w) => Some(w),
                    _ => None,
                });
            let Some(budget_px) = budget_px.filter(|w| w.is_finite() && *w > 0.0) else {
                return self.intrinsic_height;
            };
            let cell_px = self.cell_px.max(1.0);
            let cols = (budget_px / cell_px).max(1.0) as usize;
            let indent_cols = (indent_px / cell_px).max(0.0).floor() as usize;
            let cont_cols = cols.saturating_sub(indent_cols).max(1);
            let total_rows: usize = match &self.wrap {
                MeasureWrapMode::Disabled => 0,
                MeasureWrapMode::ExactLines { line_cells, .. } => line_cells
                    .iter()
                    .map(|&c| {
                        let c = c as usize;
                        if c <= cols {
                            1
                        } else {
                            1 + (c - cols).div_ceil(cont_cols)
                        }
                    })
                    .sum(),
                MeasureWrapMode::ApproxTotal {
                    visible_lines,
                    total_cells,
                    ..
                } => total_cells.div_ceil(cols).max(*visible_lines),
            };
            self.line_height * total_rows.max(1) as f32
        });
        Vec2::new(width, height)
    }
}

struct IntrinsicWidths {
    max_content_width: f32,
    min_content_width: f32,
    visible_lines: usize,
    line_cells: Option<Vec<u32>>,
    total_cells: usize,
}

fn intrinsic_widths<T: TextContent>(
    buffer: &T,
    cell_px: f32,
    hidden: Option<&HiddenLines>,
    collect_line_cells: bool,
) -> IntrinsicWidths {
    let mut max_chars = 0usize;
    let mut min_chars = 0usize;
    let mut visible_lines = 0usize;
    let mut total_cells = 0usize;
    let mut line_cells = if collect_line_cells {
        Some(Vec::new())
    } else {
        None
    };
    let is_visible = |idx: usize| {
        hidden.is_none_or(|hidden| {
            BufferLine::try_from(idx).is_ok_and(|line| hidden.is_visible(line))
        })
    };

    if let Some(widths) = buffer.line_widths() {
        for (idx, width) in widths.iter().enumerate() {
            if !is_visible(idx) {
                continue;
            }
            visible_lines += 1;
            let cells = width.cells as usize;
            total_cells += cells;
            max_chars = max_chars.max(cells);
            min_chars = min_chars.max(width.longest_word as usize);
            if let Some(ref mut list) = line_cells {
                list.push(width.cells);
            }
        }
    } else {
        let mut measure_line = |idx: usize, line: &str| {
            if !is_visible(idx) {
                return;
            }
            let width = LineWidth::of(line);
            visible_lines += 1;
            let cells = width.cells as usize;
            total_cells += cells;
            max_chars = max_chars.max(cells);
            min_chars = min_chars.max(width.longest_word as usize);
            if let Some(ref mut list) = line_cells {
                list.push(width.cells);
            }
        };
        match buffer.as_contiguous_str() {
            Some(body) => {
                for (idx, line) in body.split('\n').enumerate() {
                    measure_line(idx, line);
                }
            }
            None => {
                for i in 0..buffer.line_count() {
                    measure_line(i, &buffer.line(i));
                }
            }
        }
    }
    IntrinsicWidths {
        max_content_width: max_chars as f32 * cell_px,
        min_content_width: min_chars as f32 * cell_px,
        visible_lines: visible_lines.max(1),
        line_cells,
        total_cells,
    }
}

#[derive(bevy::ecs::query::QueryData)]
#[query_data(mutable)]
pub(crate) struct MeasureQuery<T: TextContent> {
    entity: Entity,
    content_size: &'static mut ContentSize,
    buffer: &'static InstancedText<T>,
    line_height: &'static bevy::text::LineHeight,
    font: &'static TextFont,
    mono: &'static MonoCellWidth,
    letter_spacing: Option<&'static bevy::text::LetterSpacing>,
    wrap: Option<&'static TextWrap>,
    text_layout: Option<&'static TextLayout>,
    hidden: Option<&'static HiddenLines>,
    target_info: Option<&'static ComputedUiRenderTargetInfo>,
}

type MeasureChanged<T> = Or<(
    Changed<InstancedText<T>>,
    Changed<bevy::text::LineHeight>,
    Changed<TextFont>,
    Changed<MonoCellWidth>,
    Changed<bevy::text::LetterSpacing>,
    Changed<TextWrap>,
    Changed<TextLayout>,
    Changed<HiddenLines>,
    Changed<ComputedUiRenderTargetInfo>,
    Added<ContentSize>,
)>;

type MeasureQuerySet<'w, 's, T> = ParamSet<
    'w,
    's,
    (
        Query<'static, 'static, MeasureQuery<T>, MeasureChanged<T>>,
        Query<'static, 'static, MeasureQuery<T>>,
    ),
>;

#[derive(SystemParam)]
pub(crate) struct RemovedMeasureInputs<'w, 's> {
    wrap: RemovedComponents<'w, 's, TextWrap>,
    text_layout: RemovedComponents<'w, 's, TextLayout>,
    hidden: RemovedComponents<'w, 's, HiddenLines>,
}

pub(crate) fn measure_text_buffer<T: TextContent>(
    mut queries: MeasureQuerySet<T>,
    mut removed: RemovedMeasureInputs,
    rem_size: Option<Res<RemSize>>,
) {
    let rem = rem_size.as_deref().copied().unwrap_or_default();
    let rem_changed = rem_size.as_ref().is_some_and(|r| r.is_changed());

    let apply = |mut row: MeasureQueryItem<'_, '_, T>| {
        let viewport_logical = row
            .target_info
            .map(|i| i.logical_size())
            .unwrap_or(super::font::FALLBACK_VIEWPORT);
        let lh =
            resolve_line_height_with(*row.line_height, row.font.font_size, viewport_logical, rem);
        let cell_px = row
            .mono
            .pitch_for_view(row.font, row.letter_spacing, viewport_logical, rem);
        let text_wrap = row.wrap.copied().unwrap_or_default();
        // Layout soft-wraps only at `TextWrap::width`, so the measure does too;
        // otherwise it would report wrapped rows the view never draws.
        let wrap_enabled = text_wrap.width.is_some()
            && row
                .text_layout
                .is_none_or(|tl| !matches!(tl.linebreak, LineBreak::NoWrap));
        const EXACT_CELLS_LINE_THRESHOLD: usize = 8192;
        let collect_cells = wrap_enabled && row.buffer.line_count() <= EXACT_CELLS_LINE_THRESHOLD;
        let widths = intrinsic_widths(row.buffer, cell_px, row.hidden, collect_cells);
        let wrap = if !wrap_enabled {
            MeasureWrapMode::Disabled
        } else if let Some(line_cells) = widths.line_cells {
            MeasureWrapMode::ExactLines {
                budget_override: text_wrap.width,
                indent_px: text_wrap.indent_px,
                line_cells: Arc::new(line_cells),
            }
        } else {
            MeasureWrapMode::ApproxTotal {
                budget_override: text_wrap.width,
                indent_px: text_wrap.indent_px,
                visible_lines: widths.visible_lines,
                total_cells: widths.total_cells,
            }
        };
        row.content_size
            .set(NodeMeasure::Custom(Box::new(InstancedTextMeasure {
                intrinsic_height: lh * widths.visible_lines as f32,
                max_content_width: widths.max_content_width,
                min_content_width: widths.min_content_width,
                line_height: lh,
                cell_px,
                wrap,
            })));
    };

    if rem_changed {
        removed.wrap.clear();
        removed.text_layout.clear();
        removed.hidden.clear();
        for row in queries.p1().iter_mut() {
            apply(row);
        }
        return;
    }

    let mut dirty_removed: Vec<Entity> = removed
        .wrap
        .read()
        .chain(removed.text_layout.read())
        .chain(removed.hidden.read())
        .collect();
    dirty_removed.sort_unstable();
    dirty_removed.dedup();

    let mut applied = HashSet::<Entity>::default();
    for row in queries.p0().iter_mut() {
        applied.insert(row.entity);
        apply(row);
    }
    let mut all_q = queries.p1();
    for entity in dirty_removed {
        if applied.contains(&entity) {
            continue;
        }
        if let Ok(row) = all_q.get_mut(entity) {
            apply(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intrinsic_width_max_is_widest_line() {
        let buffer = String::from("short\nfourteen chars\nmid");
        let widths = intrinsic_widths(&buffer, 10.0, None, false);
        assert_eq!(widths.max_content_width, 140.0);
    }

    #[test]
    fn intrinsic_width_min_is_longest_word() {
        let buffer = String::from("a soft wrapping budget");
        let widths = intrinsic_widths(&buffer, 10.0, None, false);
        assert_eq!(widths.min_content_width, 80.0);
    }

    #[test]
    fn intrinsic_width_ignores_trailing_newline() {
        let buffer = String::from("abcd\n");
        let widths = intrinsic_widths(&buffer, 10.0, None, false);
        assert_eq!(widths.max_content_width, 40.0);
    }
}
