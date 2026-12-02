//! Paints [`SelectionState`] ranges into [`SelectionUnderlays`] for entities carrying
//! [`SelectionHighlight`].

use bevy::input_focus::InputFocus;
use bevy::platform::sync::Arc;
use bevy::prelude::*;
use bevy::text::{TextCursorStyle, TextReadWriteMode};
use bevy_instanced_text_core::{
    CornerRadii, DisplayLayout, DisplayRow, InstancedText, MonoCellWidth, RowRect, RowSpanX,
    RowVertical, SelectionHighlight, SelectionMode, SelectionState, SelectionUnderlays, SourceByte,
    TextContent, TextEditSystems, TextLayoutSystems, TextSelectionColor, selection_color,
};

use crate::batch::{SelectedRowSpan, SelectedText};
use crate::sync::TextViewRenderSystems;

/// System sets registered by [`SelectionRenderPlugin`].
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum SelectionRenderSystems {
    /// Paints selection highlights into `SelectionUnderlays`, after layout and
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
    Entity,
    &'static InstancedText<T>,
    &'static SelectionState,
    &'static DisplayLayout,
    &'static SelectionHighlight,
    &'static TextSelectionColor,
    &'static MonoCellWidth,
    &'static mut SelectionUnderlays,
    Option<&'static TextCursorStyle>,
    Option<&'static TextReadWriteMode>,
    Option<&'static mut SelectedText>,
);

type HighlightChanged = Or<(
    Changed<SelectionState>,
    Changed<DisplayLayout>,
    Changed<SelectionHighlight>,
    Changed<TextSelectionColor>,
    Changed<TextCursorStyle>,
    Changed<TextReadWriteMode>,
)>;

/// One highlighted row segment before corner rounding.
struct SelectionSegment {
    display_row: DisplayRow,
    x0: f32,
    x1: f32,
    band_height: f32,
}

/// Paint [`SelectionState`] ranges into [`SelectionUnderlays`] for entities with
/// [`SelectionHighlight`].
///
/// Follows Bevy's UI text renderer: with a [`TextCursorStyle`], the highlight
/// uses `selection_color` while the view is focused and editable and
/// `unfocused_selection_color` otherwise, and corners are rounded by
/// `selection_radius` (relative to the highlight height, clamped to
/// `0.0..=0.5`) except where they join the neighbouring row. Views in
/// [`TextReadWriteMode::Static`] get no highlight.
pub fn render_selection_underlays<T: TextContent>(
    mut commands: Commands,
    mut q: Query<HighlightQuery<T>>,
    changed: Query<(), (With<SelectionHighlight>, HighlightChanged)>,
    input_focus: Option<Res<InputFocus>>,
    mut last_focus: Local<Option<Entity>>,
) {
    let focus = input_focus.as_ref().and_then(|f| f.get());
    let previous_focus = core::mem::replace(&mut *last_focus, focus);
    let focus_moved = previous_focus != focus;

    for (
        entity,
        buffer,
        sel,
        layout,
        highlight,
        sel_color,
        mono,
        mut underlays,
        cursor_style,
        rw_mode,
        mut selected_text,
    ) in &mut q
    {
        let refocused = focus_moved && (Some(entity) == focus || Some(entity) == previous_focus);
        if !refocused && !changed.contains(entity) {
            continue;
        }
        underlays.0.clear();

        let rw_mode = rw_mode.copied().unwrap_or(TextReadWriteMode::Editable);
        let mut selected_rows: Vec<SelectedRowSpan> = Vec::new();
        let selected_color = cursor_style.and_then(|s| s.selected_text_color);
        if rw_mode != TextReadWriteMode::Static {
            let focused = Some(entity) == focus && rw_mode == TextReadWriteMode::Editable;
            let color = selection_color(cursor_style, Some(sel_color), focused);
            let radius_fraction = cursor_style.map_or(0.0, |s| s.selection_radius.clamp(0.0, 0.5));
            let paint = !color.is_fully_transparent();

            let len = buffer.char_count();
            for selection in sel.selections.iter() {
                let segments = selection_segments(
                    buffer,
                    layout,
                    mono,
                    selection,
                    len,
                    highlight.newline_marker,
                );
                if selected_color.is_some() {
                    selected_rows.extend(segments.iter().map(|s| SelectedRowSpan {
                        display_row: s.display_row,
                        x0: s.x0,
                        x1: s.x1,
                    }));
                }
                if paint {
                    push_rounded_segments(&mut underlays, &segments, color, radius_fraction);
                }
            }
        }

        // Only views that set a selected text color carry `SelectedText`; its
        // changes are the only selection changes that rebuild the glyph batches.
        if let Some(color) = selected_color {
            selected_rows.sort_by_key(|r| r.display_row);
            let next = SelectedText {
                color,
                rows: selected_rows.into(),
            };
            match selected_text.as_mut() {
                Some(existing) => {
                    existing.set_if_neq(next);
                }
                None => {
                    commands.entity(entity).insert(next);
                }
            }
        } else if let Some(existing) = selected_text.as_mut()
            && !existing.rows.is_empty()
        {
            existing.rows = Arc::from([]);
        }
    }
}

/// Bevy's corner rule: a corner is rounded by up to `radius`, but shrinks to
/// the horizontal overhang past the adjacent row so joined edges stay square.
fn push_rounded_segments(
    underlays: &mut SelectionUnderlays,
    segments: &[SelectionSegment],
    color: Color,
    radius_fraction: f32,
) {
    for (i, seg) in segments.iter().enumerate() {
        let radius = seg.band_height * radius_fraction;
        let mut corners = CornerRadii::uniform(radius);
        if radius > 0.0 {
            let adjacent =
                |other: &SelectionSegment| other.display_row.0.abs_diff(seg.display_row.0) == 1;
            if let Some(prev) = i
                .checked_sub(1)
                .map(|j| &segments[j])
                .filter(|p| adjacent(p))
            {
                if seg.x0 <= prev.x1 {
                    corners.tl = (prev.x0 - seg.x0).clamp(0.0, radius);
                }
                if prev.x0 <= seg.x1 {
                    corners.tr = (seg.x1 - prev.x1).clamp(0.0, radius);
                }
            }
            if let Some(next) = segments.get(i + 1).filter(|n| adjacent(n)) {
                if seg.x0 <= next.x1 {
                    corners.bl = (next.x0 - seg.x0).clamp(0.0, radius);
                }
                if next.x0 <= seg.x1 {
                    corners.br = (seg.x1 - next.x1).clamp(0.0, radius);
                }
            }
        }
        underlays.0.push(RowRect {
            display_row: seg.display_row,
            horizontal: RowSpanX::new(seg.x0, seg.x1),
            vertical: RowVertical::FullRow,
            color,
            corners,
        });
    }
}

/// Highlight segments of one selection, in display-row order.
fn selection_segments<T: TextContent>(
    buffer: &InstancedText<T>,
    layout: &DisplayLayout,
    mono: &MonoCellWidth,
    selection: &bevy_instanced_text_core::Selection,
    len: usize,
    newline_marker: bool,
) -> Vec<SelectionSegment> {
    let mut segments = Vec::new();
    let (raw_start, raw_end) = selection.range();
    let start = raw_start.0.min(len);
    let end = raw_end.0.min(len);
    if start >= end {
        return segments;
    }
    let start_line = buffer.char_to_line(start);
    let end_line = buffer.char_to_line(end);
    let start_col = start - buffer.line_to_char(start_line);
    let end_col = end - buffer.line_to_char(end_line);
    let block_cols = if selection.mode == SelectionMode::Block {
        let (lo, hi) = (start_col.min(end_col), start_col.max(end_col));
        if lo == hi {
            return segments;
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
        let newline_marked = spans_past_eol && newline_marker;

        let seg_start = sel_row_start.max(row_src_start);
        let seg_end = sel_row_end.min(row_src_end);

        if seg_start > seg_end || (seg_start == seg_end && !newline_marked) {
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
        if newline_marked {
            x1 += mono.px * 0.5;
        }
        if x1 > x0 {
            let line_height = line.line_height.unwrap_or(layout.line_height);
            segments.push(SelectionSegment {
                display_row: line.display_row,
                x0,
                x1,
                band_height: line_height,
            });
        }
    }
    segments
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ui::ComputedNode;
    use bevy_instanced_text_core::TextUnderlays;

    fn seg(row: u32, x0: f32, x1: f32) -> SelectionSegment {
        SelectionSegment {
            display_row: DisplayRow(row),
            x0,
            x1,
            band_height: 10.0,
        }
    }

    #[test]
    fn corners_round_except_where_rows_join() {
        // Row 0 starts mid-line and runs to x=100; row 1 spans 0..40.
        let segments = [seg(0, 30.0, 100.0), seg(1, 0.0, 40.0)];
        let mut underlays = SelectionUnderlays::default();
        push_rounded_segments(&mut underlays, &segments, Color::WHITE, 0.5);
        let [top, bottom] = &underlays.0[..] else {
            panic!("expected two rects");
        };
        // Free corners keep the full radius (0.5 * band height).
        assert_eq!((top.corners.tl, top.corners.tr), (5.0, 5.0));
        assert_eq!((bottom.corners.bl, bottom.corners.br), (5.0, 5.0));
        // Row 1 starts left of row 0: row 0's bottom-left sits on row 1 (square),
        // while row 1's top-left overhangs by 30 > radius (rounded).
        assert_eq!(top.corners.bl, 0.0);
        assert_eq!(bottom.corners.tl, 5.0);
        // Row 0 overhangs row 1 on the right by 60 > radius.
        assert_eq!(top.corners.br, 5.0);
        assert_eq!(bottom.corners.tr, 0.0);
    }

    #[test]
    fn square_corners_without_radius_and_across_gaps() {
        let segments = [seg(0, 0.0, 10.0), seg(5, 0.0, 10.0)];
        let mut underlays = SelectionUnderlays::default();
        push_rounded_segments(&mut underlays, &segments, Color::WHITE, 0.0);
        assert!(underlays.0.iter().all(|r| r.corners == CornerRadii::ZERO));
    }

    fn highlighted_rows(highlight: SelectionHighlight) -> Vec<RowRect> {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::image::ImagePlugin::default(),
            bevy::text::TextPlugin,
            bevy_instanced_text_core::GlyphAtlasPlugin,
            bevy_instanced_text_core::InstancedTextPlugin,
            SelectionRenderPlugin::<String>::default(),
        ));
        let mut selection = SelectionState::default();
        selection.selections.set_selection(3usize, 0usize);
        let entity = app
            .world_mut()
            .spawn((
                InstancedText::<String>::new("\n\n\n"),
                highlight,
                selection,
                ComputedNode {
                    size: Vec2::new(200.0, 100.0),
                    inverse_scale_factor: 1.0,
                    ..default()
                },
            ))
            .id();
        app.update();
        app.update();
        assert!(
            !app.world()
                .get::<DisplayLayout>(entity)
                .unwrap()
                .lines
                .is_empty(),
            "layout should have produced rows"
        );
        app.world()
            .get::<SelectionUnderlays>(entity)
            .unwrap()
            .0
            .clone()
    }

    #[test]
    fn selected_text_color_populates_selected_rows() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::image::ImagePlugin::default(),
            bevy::text::TextPlugin,
            bevy_instanced_text_core::GlyphAtlasPlugin,
            bevy_instanced_text_core::InstancedTextPlugin,
            SelectionRenderPlugin::<String>::default(),
        ));
        let mut selection = SelectionState::default();
        selection.selections.set_selection(3usize, 0usize);
        let spawn = |app: &mut App, style: TextCursorStyle| {
            app.world_mut()
                .spawn((
                    InstancedText::<String>::new("\n\n\n"),
                    SelectionHighlight::default(),
                    selection.clone(),
                    style,
                    ComputedNode {
                        size: Vec2::new(200.0, 100.0),
                        inverse_scale_factor: 1.0,
                        ..default()
                    },
                ))
                .id()
        };
        let with = spawn(
            &mut app,
            TextCursorStyle {
                selected_text_color: Some(Color::WHITE),
                ..default()
            },
        );
        let without = spawn(&mut app, TextCursorStyle::default());
        app.update();
        app.update();
        let selected = app.world().get::<SelectedText>(with).unwrap();
        assert_eq!(selected.color, Color::WHITE);
        // No font is loaded, so only the newline markers give the rows width.
        assert_eq!(selected.rows.len(), 3);
        assert!(selected.rows[0].x1 > selected.rows[0].x0);
        assert!(app.world().get::<SelectedText>(without).is_none());
    }

    #[test]
    fn newline_marker_controls_empty_line_highlight() {
        assert_eq!(highlighted_rows(SelectionHighlight::default()).len(), 3);
        assert!(highlighted_rows(SelectionHighlight::WITHOUT_NEWLINE_MARKER).is_empty());
    }

    #[test]
    fn selection_never_overwrites_host_underlays() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::image::ImagePlugin::default(),
            bevy::text::TextPlugin,
            bevy_instanced_text_core::GlyphAtlasPlugin,
            bevy_instanced_text_core::InstancedTextPlugin,
            SelectionRenderPlugin::<String>::default(),
        ));
        let host = TextUnderlays(vec![RowRect {
            display_row: DisplayRow(0),
            horizontal: RowSpanX::new(0.0, 50.0),
            vertical: RowVertical::FullRow,
            color: Color::WHITE,
            corners: CornerRadii::default(),
        }]);
        let mut selection = SelectionState::default();
        selection.selections.set_selection(3usize, 0usize);
        let entity = app
            .world_mut()
            .spawn((
                InstancedText::<String>::new("abc\ndef"),
                SelectionHighlight::default(),
                selection,
                host.clone(),
                ComputedNode {
                    size: Vec2::new(200.0, 100.0),
                    inverse_scale_factor: 1.0,
                    ..default()
                },
            ))
            .id();
        app.update();
        app.update();
        // Move the selection so the highlight repaints.
        app.world_mut()
            .get_mut::<SelectionState>(entity)
            .unwrap()
            .selections
            .set_selection(5usize, 0usize);
        app.update();
        let world = app.world();
        assert_eq!(world.get::<TextUnderlays>(entity), Some(&host));
        assert!(
            !world
                .get::<SelectionUnderlays>(entity)
                .unwrap()
                .0
                .is_empty()
        );
    }

    #[test]
    fn highlight_spans_full_rows_so_lines_join() {
        let rows = highlighted_rows(SelectionHighlight::default());
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|r| r.vertical == RowVertical::FullRow));
    }
}
