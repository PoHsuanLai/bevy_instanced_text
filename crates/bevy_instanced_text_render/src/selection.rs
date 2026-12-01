//! Paints [`SelectionState`] ranges into [`TextUnderlays`] for entities carrying
//! [`SelectionHighlight`].

use bevy::prelude::*;
use bevy_instanced_text_core::{
    CornerRadii, DisplayLayout, InstancedText, MonoCellWidth, RowRect, RowSpanX, RowVertical,
    SelectionHighlight, SelectionMode, SelectionState, SourceByte, TextContent, TextEditSystems,
    TextLayoutSystems, TextSelectionColor, TextUnderlays, selection_color,
};

use crate::sync::TextViewRenderSystems;

/// System sets registered by [`SelectionRenderPlugin`].
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum SelectionRenderSystems {
    /// Paints selection highlights into `TextUnderlays`, after layout and
    /// before [`TextViewRenderSystems`].
    RenderSelectionUnderlays,
}

/// Paints selection highlights for content type `T`.
///
/// [`InstancedTextRenderPlugin`](crate::InstancedTextRenderPlugin) adds it for
/// `String`; add it yourself for every other [`TextContent`] you select.
pub struct SelectionRenderPlugin<T: TextContent>(core::marker::PhantomData<T>);

impl<T: TextContent> Default for SelectionRenderPlugin<T> {
    fn default() -> Self {
        Self(core::marker::PhantomData)
    }
}

impl<T: TextContent> Plugin for SelectionRenderPlugin<T> {
    fn build(&self, app: &mut App) {
        app.configure_sets(
            PostUpdate,
            SelectionRenderSystems::RenderSelectionUnderlays
                .after(TextEditSystems::ApplyEdits)
                .after(TextLayoutSystems)
                .before(TextViewRenderSystems),
        )
        .add_systems(
            PostUpdate,
            render_selection_underlays::<T>
                .in_set(SelectionRenderSystems::RenderSelectionUnderlays),
        );
    }
}

fn char_to_byte_offset(s: &str, col_chars: usize) -> usize {
    s.char_indices()
        .nth(col_chars)
        .map(|(bi, _)| bi)
        .unwrap_or(s.len())
}

type HighlightQuery<T> = (
    &'static InstancedText<T>,
    &'static SelectionState,
    &'static DisplayLayout,
    &'static TextSelectionColor,
    &'static MonoCellWidth,
    &'static mut TextUnderlays,
    Option<&'static bevy::text::TextCursorStyle>,
);

type HighlightChanged = Or<(
    Changed<SelectionState>,
    Changed<DisplayLayout>,
    Changed<TextSelectionColor>,
    Changed<bevy::text::TextCursorStyle>,
    Added<SelectionHighlight>,
)>;

/// Paint [`SelectionState`] ranges into [`TextUnderlays`] for entities marked
/// with [`SelectionHighlight`]. Bevy's [`TextCursorStyle`](bevy::text::TextCursorStyle)
/// selection color wins over [`TextSelectionColor`] when present.
pub fn render_selection_underlays<T: TextContent>(
    mut q: Query<HighlightQuery<T>, (With<SelectionHighlight>, HighlightChanged)>,
) {
    for (buffer, sel, layout, sel_color, mono, mut underlays, cursor_style) in &mut q {
        let sel_color = selection_color(cursor_style, Some(sel_color));
        underlays.0.clear();
        let len = buffer.char_count();
        for selection in sel.selections.iter() {
            let (raw_start, raw_end) = selection.range();
            let start = raw_start.0.min(len);
            let end = raw_end.0.min(len);
            if start >= end {
                continue;
            }
            let start_line = buffer.char_to_line(start);
            let end_line = buffer.char_to_line(end);
            let start_col = start - buffer.line_to_char(start_line);
            let end_col = end - buffer.line_to_char(end_line);
            let block_cols = if selection.mode == SelectionMode::Block {
                let (lo, hi) = (start_col.min(end_col), start_col.max(end_col));
                if lo == hi {
                    continue;
                }
                Some((lo, hi))
            } else {
                None
            };
            let (start_byte, end_byte) = if block_cols.is_none() {
                (
                    char_to_byte_offset(&buffer.line(start_line), start_col),
                    char_to_byte_offset(&buffer.line(end_line), end_col),
                )
            } else {
                (0, 0)
            };
            let mut cached_block_bytes: Option<(usize, usize, usize)> = None;

            for line in layout.lines.iter() {
                let brow = line.buffer_row.as_usize();
                if brow < start_line || brow > end_line {
                    continue;
                }
                let virtual_bytes: usize = line
                    .virtual_byte_ranges
                    .iter()
                    .map(|r| r.end.0 - r.start.0)
                    .sum();
                let trimmed_len = line
                    .text
                    .strip_suffix('\n')
                    .unwrap_or(&line.text)
                    .len()
                    .saturating_sub(virtual_bytes);
                let row_src_start = line.buffer_byte_offset.0;
                let row_src_end = row_src_start + trimmed_len;

                let (sel_row_start, sel_row_end, spans_past_eol) =
                    if let Some((col_lo, col_hi)) = block_cols {
                        let (b0, b1) = match cached_block_bytes {
                            Some((r, s, e)) if r == brow => (s, e),
                            _ => {
                                let buf_line = buffer.line(brow);
                                let trimmed = buf_line.strip_suffix('\n').unwrap_or(&buf_line);
                                let s = char_to_byte_offset(trimmed, col_lo);
                                let e = char_to_byte_offset(trimmed, col_hi);
                                cached_block_bytes = Some((brow, s, e));
                                (s, e)
                            }
                        };
                        (b0, b1, false)
                    } else {
                        let s = if brow == start_line { start_byte } else { 0 };
                        let e = if brow == end_line {
                            end_byte
                        } else {
                            usize::MAX
                        };
                        (s, e, brow < end_line && e > row_src_end)
                    };

                let seg_start = sel_row_start.max(row_src_start);
                let seg_end = sel_row_end.min(row_src_end);

                if seg_start > seg_end || (seg_start == seg_end && !spans_past_eol) {
                    continue;
                }

                let local_start = SourceByte(seg_start - row_src_start);
                let local_end = SourceByte(seg_end - row_src_start);
                let x0 = layout
                    .x_at_byte(line.display_row, local_start)
                    .unwrap_or(0.0);
                let mut x1 = if local_end > local_start {
                    layout
                        .x_after_source_range(line.display_row, local_start, local_end)
                        .unwrap_or(x0)
                } else {
                    x0
                };
                if spans_past_eol {
                    x1 += mono.px * 0.5;
                }
                if x1 > x0 {
                    underlays.0.push(RowRect {
                        display_row: line.display_row,
                        horizontal: RowSpanX::new(x0, x1),
                        vertical: RowVertical::GlyphBand,
                        color: sel_color,
                        corners: CornerRadii::ZERO,
                    });
                }
            }
        }
    }
}
