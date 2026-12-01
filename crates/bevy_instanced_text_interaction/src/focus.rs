//! Pointer + keyboard observers shared by interactive text views.
//!
//! Selection/focus observers (`on_pointer_press`, `on_pointer_drag`,
//! `on_pointer_release`, `on_pointer_drag_end`, `on_pointer_cancel`,
//! `on_focused_keyboard`) require [`SelectableText`] so
//! plain HUD labels and click-only panels do not steal `InputFocus` or start
//! phantom drags. `on_pointer_scroll` applies to any `InstancedText<T>` without
//! [`DisableScroll`].

use bevy::input::ButtonState;
use bevy::input::keyboard::{KeyCode, KeyboardInput};
use bevy::input::mouse::MouseScrollPixelsPerLine;
use bevy::input_focus::{FocusCause, FocusedInput, InputFocus};
use bevy::picking::events::{
    PointerCancel, PointerDrag, PointerDragEnd, PointerPress, PointerRelease, PointerScroll,
};
use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;
use bevy::ui::ui_transform::UiGlobalTransform;
use bevy::ui::{ComputedNode, ComputedUiTargetCamera, ScrollPosition};
use bevy_instanced_text::{
    ContentMetrics, CornerRadii, DisplayLayout, InstancedText, MonoCellWidth, RectOverlay,
    RowVertical, TextContent, TextUnderlays, resolve_line_height_with,
};

use crate::color::TextSelectionColor;
use crate::interaction_states::{
    DisableScroll, SelectableText, SelectionHighlight, TextViewDragState,
};
use crate::selection::{DEFAULT_SEMANTIC_ESCAPE_CHARS, Selection, SelectionMode};
use crate::text_state::{CursorState, SelectionState};

type ScrollQuery<'w, 's, T> = Query<
    'w,
    's,
    (
        &'static InstancedText<T>,
        &'static mut ScrollPosition,
        &'static ContentMetrics,
        &'static ComputedNode,
        &'static TextFont,
        &'static bevy::text::LineHeight,
        Option<&'static DisplayLayout>,
        Option<&'static bevy::ui::ComputedUiRenderTargetInfo>,
    ),
    (With<DisplayLayout>, Without<DisableScroll>),
>;

type PressQuery<'w, 's, T> = Query<
    'w,
    's,
    (
        &'static mut TextViewDragState,
        &'static InstancedText<T>,
        &'static ScrollPosition,
        &'static TextFont,
        &'static bevy::text::LineHeight,
        &'static MonoCellWidth,
        &'static ComputedNode,
        Option<&'static bevy::ui::ComputedUiRenderTargetInfo>,
        Option<&'static DisplayLayout>,
        Option<&'static mut SelectionState>,
        Option<&'static mut CursorState>,
        Option<&'static InteractionSettings>,
    ),
    (With<DisplayLayout>, With<SelectableText>),
>;

type DragQuery<'w, 's, T> = Query<
    'w,
    's,
    (
        &'static mut TextViewDragState,
        &'static InstancedText<T>,
        &'static ScrollPosition,
        &'static TextFont,
        &'static bevy::text::LineHeight,
        &'static MonoCellWidth,
        &'static ComputedNode,
        &'static UiGlobalTransform,
        Option<&'static ComputedUiTargetCamera>,
        Option<&'static bevy::ui::ComputedUiRenderTargetInfo>,
        Option<&'static DisplayLayout>,
        Option<&'static mut SelectionState>,
        Option<&'static mut CursorState>,
    ),
    (With<DisplayLayout>, With<SelectableText>),
>;

type CopyQuery<'w, 's, T> = Query<
    'w,
    's,
    (&'static SelectionState, &'static InstancedText<T>),
    (With<DisplayLayout>, With<SelectableText>),
>;

fn floor_char_boundary(s: &str, idx: usize) -> usize {
    let clamped = idx.min(s.len());
    (0..=clamped)
        .rev()
        .find(|&i| s.is_char_boundary(i))
        .unwrap_or(0)
}

fn char_to_byte_offset(s: &str, col_chars: usize) -> usize {
    s.char_indices()
        .nth(col_chars)
        .map(|(bi, _)| bi)
        .unwrap_or(s.len())
}

/// Convert viewport-local logical coordinates `(0,0 at node top-left)` to a
/// character offset in `content`.
#[expect(
    clippy::too_many_arguments,
    reason = "Public hit-testing helper preserving flat explicit inputs"
)]
pub fn screen_to_char_pos<T: TextContent>(
    screen_pos: Vec2,
    content: &T,
    layout: Option<&DisplayLayout>,
    current_scroll_y: f32,
    mono: &MonoCellWidth,
    line_height: f32,
    text_area_left: f32,
    text_area_top: f32,
    scroll_y_override: Option<f32>,
) -> usize {
    screen_to_char_pos_with_scroll_x(
        screen_pos,
        content,
        layout,
        Vec2::new(0.0, current_scroll_y),
        mono,
        line_height,
        text_area_left,
        text_area_top,
        scroll_y_override,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "Internal hit-testing entry taking 2D scroll offset"
)]
fn screen_to_char_pos_with_scroll_x<T: TextContent>(
    screen_pos: Vec2,
    content: &T,
    layout: Option<&DisplayLayout>,
    scroll: Vec2,
    mono: &MonoCellWidth,
    line_height: f32,
    text_area_left: f32,
    text_area_top: f32,
    scroll_y_override: Option<f32>,
) -> usize {
    let relative_x = screen_pos.x - text_area_left + scroll.x;
    let scroll_y = scroll_y_override.unwrap_or(scroll.y);
    let relative_y = screen_pos.y - text_area_top + scroll_y;

    let display_row = if line_height > 0.0 {
        (relative_y / line_height).max(0.0) as usize
    } else {
        0
    };

    let line_count = content.line_count();
    let total_display_rows = layout
        .map(|l| l.total_display_rows as usize)
        .unwrap_or(line_count);
    if display_row >= total_display_rows {
        return content.char_count();
    }

    if let Some(layout) = layout
        && let Some(row) = layout
            .lines
            .iter()
            .find(|l| l.display_row == display_row as u32)
        && let Some(byte_in_row) = layout.byte_at_x(display_row as u32, relative_x - row.x_offset)
    {
        let buffer_line = (row.buffer_row as usize).min(line_count.saturating_sub(1));
        let line_text = content.line(buffer_line);
        let target_byte = floor_char_boundary(&line_text, row.buffer_byte_offset + byte_in_row);
        let chars_into_line = line_text[..target_byte].chars().count();
        return content
            .line_to_char(buffer_line)
            .saturating_add(chars_into_line)
            .min(content.char_count());
    }

    let fallback_line = display_row.min(line_count.saturating_sub(1));
    let line_start_char = content.line_to_char(fallback_line);
    let col = if mono.px > 0.0 {
        (relative_x / mono.px).max(0.0) as usize
    } else {
        0
    };
    let line_len = content.line_len_chars(fallback_line);
    line_start_char + col.min(line_len)
}

/// Extract the primary selection's text in its `SelectionMode`-honored shape.
pub fn selection_text<T: TextContent>(sel: &SelectionState, content: &T) -> Option<String> {
    let (start, end) = sel.primary_range()?;
    let mode = sel.selections.primary().mode;
    let len = content.char_count();
    let start = start.min(len);
    let end = end.min(len);
    if start == end {
        return None;
    }
    let text = match mode {
        SelectionMode::Block => block_slice(content, start, end),
        _ => content.slice_chars(start..end).into_owned(),
    };
    if text.is_empty() { None } else { Some(text) }
}

/// Copy the primary selection's text to the clipboard. Returns `true` if copied.
pub fn copy_selection<T: TextContent>(
    sel: &SelectionState,
    content: &T,
    clipboard: &mut bevy::clipboard::Clipboard,
) -> bool {
    if let Some(text) = selection_text(sel, content) {
        let _ = clipboard.set_text(text);
        true
    } else {
        false
    }
}

fn block_slice<T: TextContent>(content: &T, start: usize, end: usize) -> String {
    if start >= end {
        return String::new();
    }
    let start_line = content.char_to_line(start);
    let end_line = content.char_to_line(end);
    let start_col = start - content.line_to_char(start_line);
    let end_col = end - content.line_to_char(end_line);
    let (col_lo, col_hi) = if start_col <= end_col {
        (start_col, end_col)
    } else {
        (end_col, start_col)
    };
    if col_lo == col_hi {
        return String::new();
    }
    let mut out = String::new();
    for line_idx in start_line..=end_line {
        let line = content.line(line_idx);
        let line_str = line.trim_end_matches('\n');
        let line_len = line_str.chars().count();
        let lo = col_lo.min(line_len);
        let hi = col_hi.min(line_len);
        if lo < hi {
            out.extend(line_str.chars().skip(lo).take(hi - lo));
        }
        if line_idx != end_line {
            out.push('\n');
        }
    }
    out
}

/// Pointer scroll observer for text-view entities using Bevy 0.20's
/// [`MouseScrollPixelsPerLine`] and [`PointerScroll::to_pixels`], clamping
/// against virtualized `DisplayLayout` / `ContentMetrics` extents.
pub fn on_pointer_scroll<T: TextContent>(
    mut trigger: On<PointerScroll>,
    mut views: ScrollQuery<T>,
    keyboard: Res<ButtonInput<KeyCode>>,
    pixels_per_line: Option<Res<MouseScrollPixelsPerLine>>,
    rem_size: Option<Res<bevy::text::RemSize>>,
) {
    let entity = trigger.event().entity;
    let Ok((buffer, mut scroll, metrics, computed, font, lh, layout, target_info)) =
        views.get_mut(entity)
    else {
        return;
    };

    let ppl = pixels_per_line.as_deref().copied().unwrap_or_default();
    let px_event = trigger.event().to_pixels(&ppl);
    let shift_held = keyboard.pressed(KeyCode::ShiftLeft) || keyboard.pressed(KeyCode::ShiftRight);
    let (dx, dy) = if shift_held && px_event.x == 0.0 && px_event.y.abs() > 0.0 {
        (px_event.y, 0.0)
    } else {
        (px_event.x, px_event.y)
    };

    let inv = computed.inverse_scale_factor();
    let viewport_size = computed.size() * inv;
    let inset = computed.content_inset();
    let text_area_left = inset.min_inset.x * inv;
    let text_area_right = inset.max_inset.x * inv;
    let text_area_top = inset.min_inset.y * inv;
    let text_area_bottom = inset.max_inset.y * inv;

    let rem = rem_size.as_deref().copied().unwrap_or_default();
    let target_logical = target_info
        .map(|i| i.logical_size())
        .unwrap_or(viewport_size);
    let line_height = layout
        .map(|l| l.line_height)
        .unwrap_or_else(|| resolve_line_height_with(*lh, font.font_size, target_logical, rem));

    let available_width = (viewport_size.x - text_area_left - text_area_right).max(0.0);
    let max_h = (metrics.max_content_width - available_width).max(0.0);

    let total_rows = layout
        .map(|l| l.total_display_rows as f32)
        .unwrap_or_else(|| buffer.line_count() as f32);
    let content_height = total_rows * line_height;
    let available_height = (viewport_size.y - text_area_top - text_area_bottom).max(0.0);
    let max_v = (content_height - available_height).max(0.0);

    let prev = scroll.0;
    if dx.abs() > 0.0 {
        scroll.x = (scroll.x - dx).clamp(0.0, max_h);
    }
    if dy.abs() > 0.0 {
        scroll.y = (scroll.y - dy).clamp(0.0, max_v);
    }
    if scroll.0 != prev {
        trigger.propagate(false);
    }
}

/// Pointer-press observer: focus the view and start a selection drag.
pub fn on_pointer_press<T: TextContent>(
    mut trigger: On<PointerPress>,
    mut views: PressQuery<T>,
    keyboard: Res<ButtonInput<KeyCode>>,
    time: Res<Time>,
    mut input_focus: ResMut<InputFocus>,
    rem_size: Option<Res<bevy::text::RemSize>>,
) {
    let entity = trigger.event().entity;
    if trigger.event().button != PointerButton::Primary || trigger.original_event_target() != entity
    {
        return;
    }
    let Ok((
        mut drag_state,
        buffer,
        scroll,
        font,
        lh,
        mono,
        computed,
        target_info,
        layout,
        sel,
        cursor,
        settings,
    )) = views.get_mut(entity)
    else {
        return;
    };
    let interaction = settings.copied().unwrap_or_default();

    let inv = computed.inverse_scale_factor();
    let local_pos = match trigger.event().hit.position {
        Some(p) => (Vec2::new(p.x, p.y) + 0.5) * computed.size() * inv,
        None => return,
    };
    trigger.propagate(false);

    let text_area_left = computed.content_inset().min_inset.x * inv;
    let text_area_top = computed.content_inset().min_inset.y * inv;
    let rem = rem_size.as_deref().copied().unwrap_or_default();
    let target_logical = target_info
        .map(|i| i.logical_size())
        .unwrap_or_else(|| computed.size() * inv);
    let line_height = layout
        .map(|l| l.line_height)
        .unwrap_or_else(|| resolve_line_height_with(*lh, font.font_size, target_logical, rem));
    let char_pos = screen_to_char_pos_with_scroll_x(
        local_pos,
        &**buffer,
        layout,
        scroll.0,
        mono,
        line_height,
        text_area_left,
        text_area_top,
        None,
    );

    let alt_held = keyboard.pressed(KeyCode::AltLeft) || keyboard.pressed(KeyCode::AltRight);
    let ctrl_or_cmd_held = keyboard.pressed(KeyCode::ControlLeft)
        || keyboard.pressed(KeyCode::ControlRight)
        || keyboard.pressed(KeyCode::SuperLeft)
        || keyboard.pressed(KeyCode::SuperRight);

    if ctrl_or_cmd_held {
        input_focus.set(entity, FocusCause::Pressed);
        return;
    }

    let now = time.elapsed_secs_f64();
    let near_last = drag_state
        .last_press_pos
        .map(|p| (p - local_pos).length() <= interaction.multi_click_radius_px)
        .unwrap_or(false);
    drag_state.click_count =
        if near_last && (now - drag_state.last_press_time) <= interaction.multi_click_secs {
            (drag_state.click_count + 1).min(3)
        } else {
            1
        };
    drag_state.last_press_time = now;
    drag_state.last_press_pos = Some(local_pos);

    let mode = if alt_held {
        SelectionMode::Block
    } else {
        match drag_state.click_count {
            2 => SelectionMode::Semantic,
            3 => SelectionMode::Line,
            _ => SelectionMode::Simple,
        }
    };
    drag_state.mode = mode;

    if let Some(mut sel) = sel {
        match mode {
            SelectionMode::Semantic => {
                let mut s = Selection::cursor(char_pos);
                s.expand_semantic(&**buffer, DEFAULT_SEMANTIC_ESCAPE_CHARS);
                sel.selections.clear_secondary();
                *sel.selections.primary_mut() = s;
            }
            SelectionMode::Line => {
                let mut s = Selection::cursor(char_pos);
                s.expand_to_lines(&**buffer);
                sel.selections.clear_secondary();
                *sel.selections.primary_mut() = s;
            }
            _ => {
                sel.selections.set_cursor(char_pos);
                sel.selections.primary_mut().mode = mode;
            }
        }
    }
    if let Some(mut cursor) = cursor {
        cursor.cursor_pos = char_pos;
    }
    drag_state.is_dragging = true;
    drag_state.drag_start_pos = Some(char_pos);
    drag_state.last_screen_pos = Some(trigger.event().pointer.position);
    input_focus.set(entity, FocusCause::Pressed);
}

/// Per-entity click-gesture tuning attached to [`SelectableText`].
#[derive(Clone, Copy, Debug, Component, Reflect)]
#[reflect(Component, Default, Debug)]
pub struct InteractionSettings {
    pub multi_click_secs: f64,
    pub multi_click_radius_px: f32,
}

impl Default for InteractionSettings {
    fn default() -> Self {
        Self {
            multi_click_secs: 0.5,
            multi_click_radius_px: 4.0,
        }
    }
}

/// Drag observer: extend selection while the primary button is held.
pub fn on_pointer_drag<T: TextContent>(
    trigger: On<PointerDrag>,
    mut views: DragQuery<T>,
    cameras: Query<&Camera>,
    rem_size: Option<Res<bevy::text::RemSize>>,
) {
    let entity = trigger.event().entity;
    if trigger.event().button != PointerButton::Primary || trigger.original_event_target() != entity
    {
        return;
    }
    let Ok((
        mut drag_state,
        buffer,
        scroll,
        font,
        lh,
        mono,
        computed,
        ui_transform,
        target_cam,
        target_info,
        layout,
        sel,
        cursor,
    )) = views.get_mut(entity)
    else {
        return;
    };
    if !drag_state.is_dragging || ui_transform.matrix2.determinant().abs() < 1e-6 {
        return;
    }

    let cursor_pos = trigger.event().pointer.position;
    if let Some(last_pos) = drag_state.last_screen_pos
        && (cursor_pos - last_pos).length() < 2.0
    {
        return;
    }

    let inv_scale = computed.inverse_scale_factor();
    let scale = if inv_scale > 0.0 {
        1.0 / inv_scale
    } else {
        1.0
    };
    let viewport_origin_logical = target_cam
        .and_then(|tc| tc.get())
        .and_then(|cam_e| cameras.get(cam_e).ok())
        .and_then(|cam| cam.logical_viewport_rect())
        .map(|r| r.min)
        .unwrap_or(Vec2::ZERO);
    let cursor_viewport_phys = (cursor_pos - viewport_origin_logical) * scale;
    let local_from_center_phys = ui_transform
        .inverse()
        .transform_point2(cursor_viewport_phys);
    let local_pos = (local_from_center_phys + computed.size() * 0.5) * inv_scale;

    let text_area_left = computed.content_inset().min_inset.x * inv_scale;
    let text_area_top = computed.content_inset().min_inset.y * inv_scale;
    let rem = rem_size.as_deref().copied().unwrap_or_default();
    let target_logical = target_info
        .map(|i| i.logical_size())
        .unwrap_or_else(|| computed.size() * inv_scale);
    let line_height = layout
        .map(|l| l.line_height)
        .unwrap_or_else(|| resolve_line_height_with(*lh, font.font_size, target_logical, rem));
    let char_pos = screen_to_char_pos_with_scroll_x(
        local_pos,
        &**buffer,
        layout,
        scroll.0,
        mono,
        line_height,
        text_area_left,
        text_area_top,
        None,
    );

    if let (Some(mut sel), Some(start)) = (sel, drag_state.drag_start_pos) {
        let mode = drag_state.mode;
        if start == char_pos && mode == SelectionMode::Simple {
            sel.selections.set_cursor(char_pos);
        } else {
            let mut s = Selection::with_mode(char_pos, start, mode);
            match mode {
                SelectionMode::Semantic => {
                    s.expand_semantic(&**buffer, DEFAULT_SEMANTIC_ESCAPE_CHARS);
                }
                SelectionMode::Line => {
                    s.expand_to_lines(&**buffer);
                }
                _ => {}
            }
            sel.selections.clear_secondary();
            *sel.selections.primary_mut() = s;
        }
    }
    if let Some(mut cursor) = cursor {
        cursor.cursor_pos = char_pos;
    }
    drag_state.last_screen_pos = Some(cursor_pos);
}

fn end_drag_on_entity(
    entity: Entity,
    views: &mut Query<&mut TextViewDragState, (With<DisplayLayout>, With<SelectableText>)>,
) {
    if let Ok(mut drag_state) = views.get_mut(entity) {
        drag_state.is_dragging = false;
        drag_state.mode = SelectionMode::Simple;
    }
}

/// Release observer: clear drag state when released inside the view.
pub fn on_pointer_release(
    trigger: On<PointerRelease>,
    mut views: Query<&mut TextViewDragState, (With<DisplayLayout>, With<SelectableText>)>,
) {
    if trigger.event().button != PointerButton::Primary {
        return;
    }
    end_drag_on_entity(trigger.event().entity, &mut views);
}

/// Drag-end observer: clear drag state even if the pointer released outside the node.
pub fn on_pointer_drag_end(
    trigger: On<PointerDragEnd>,
    mut views: Query<&mut TextViewDragState, (With<DisplayLayout>, With<SelectableText>)>,
) {
    if trigger.event().button != PointerButton::Primary {
        return;
    }
    end_drag_on_entity(trigger.event().entity, &mut views);
}

/// Pointer-cancel observer: clear drag state on pointer cancellation.
pub fn on_pointer_cancel(
    trigger: On<PointerCancel>,
    mut views: Query<&mut TextViewDragState, (With<DisplayLayout>, With<SelectableText>)>,
) {
    end_drag_on_entity(trigger.event().entity, &mut views);
}

/// Focused-keyboard observer: copy selection on `Cmd/Ctrl+C`.
pub fn on_focused_keyboard<T: TextContent>(
    trigger: On<FocusedInput<KeyboardInput>>,
    views: CopyQuery<T>,
    keyboard: Res<ButtonInput<KeyCode>>,
    mut clipboard: ResMut<bevy::clipboard::Clipboard>,
) {
    let entity = trigger.event().focused_entity;
    let Ok((sel, buffer)) = views.get(entity) else {
        return;
    };

    let event = &trigger.event().input;
    if event.state != ButtonState::Pressed || event.key_code != KeyCode::KeyC {
        return;
    }
    let ctrl = keyboard.pressed(KeyCode::SuperLeft)
        || keyboard.pressed(KeyCode::SuperRight)
        || keyboard.pressed(KeyCode::ControlLeft)
        || keyboard.pressed(KeyCode::ControlRight);
    if !ctrl {
        return;
    }

    copy_selection(sel, &**buffer, &mut clipboard);
}

type HighlightRow<'w, 's, T> = (
    &'static InstancedText<T>,
    &'static SelectionState,
    &'static DisplayLayout,
    &'static TextSelectionColor,
    &'static MonoCellWidth,
    &'static mut TextUnderlays,
);

type HighlightChanged = Or<(
    Changed<SelectionState>,
    Changed<DisplayLayout>,
    Changed<TextSelectionColor>,
    Added<SelectionHighlight>,
)>;

/// Paint [`SelectionState`] ranges into [`TextUnderlays`] for entities marked
/// with [`SelectionHighlight`].
pub fn render_selection_underlays<T: TextContent>(
    mut q: Query<HighlightRow<T>, (With<SelectionHighlight>, HighlightChanged)>,
) {
    for (buffer, sel, layout, sel_color, mono, mut underlays) in &mut q {
        underlays.0.clear();
        let len = buffer.char_count();
        for selection in sel.selections.iter() {
            let (raw_start, raw_end) = selection.range();
            let start = raw_start.min(len);
            let end = raw_end.min(len);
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
                let brow = line.buffer_row as usize;
                if brow < start_line || brow > end_line {
                    continue;
                }
                let virtual_bytes: usize = line
                    .virtual_byte_ranges
                    .iter()
                    .map(|r| r.end - r.start)
                    .sum();
                let trimmed_len = line
                    .text
                    .strip_suffix('\n')
                    .unwrap_or(&line.text)
                    .len()
                    .saturating_sub(virtual_bytes);
                let row_src_start = line.buffer_byte_offset;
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

                let local_start = seg_start - row_src_start;
                let local_end = seg_end - row_src_start;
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
                    underlays.0.push(RectOverlay {
                        display_row: line.display_row,
                        x_range: x0..x1,
                        vertical: RowVertical::Full,
                        color: sel_color.0,
                        z: -1,
                        corners: CornerRadii::ZERO,
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::picking::backend::HitData;
    use bevy::picking::pointer::{Location, PointerId};

    #[test]
    fn screen_to_char_pos_handles_stale_layout_utf8_and_horizontal_scroll() {
        let content = String::from("▶ alpha\n");
        let mono = MonoCellWidth { px: 10.0 };
        let pos = screen_to_char_pos_with_scroll_x(
            Vec2::new(20.0, 5.0),
            &content,
            None,
            Vec2::new(30.0, 0.0),
            &mono,
            20.0,
            0.0,
            0.0,
            None,
        );
        // rel_x = 20 + 30 = 50px -> col 5 on 7-char line.
        assert_eq!(pos, 5);

        // Even with a stale oversized byte index in a mismatched layout, no panic occurs.
        let stale_layout = DisplayLayout {
            total_display_rows: 2,
            lines: std::sync::Arc::new(vec![bevy_instanced_text::ShapedLine {
                display_row: 0,
                buffer_row: 0,
                buffer_byte_offset: 100,
                is_wrap_continuation: false,
                y_top: 0.0,
                x_offset: 0.0,
                text: "stale".to_string(),
                runs: Vec::new(),
                line_bg: None,
                line_height: None,
                padding_top: 0.0,
                padding_bottom: 0.0,
                shape: None,
                virtual_byte_ranges: Vec::new(),
            }]),
            ..Default::default()
        };
        let safe = screen_to_char_pos(
            Vec2::new(20.0, 5.0),
            &content,
            Some(&stale_layout),
            0.0,
            &mono,
            20.0,
            0.0,
            0.0,
            None,
        );
        assert!(safe <= content.char_count());
    }

    #[test]
    fn selectable_text_receives_focus_and_releases_on_drag_end_while_labels_do_not() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::image::ImagePlugin::default(),
            bevy::input::InputPlugin,
            bevy::input_focus::InputFocusPlugin,
            bevy::input_focus::InputDispatchPlugin,
            bevy::picking::PickingPlugin,
            bevy_instanced_text::GlyphAtlasPlugin,
            bevy_instanced_text::InstancedTextPlugin,
            crate::InstancedTextInteractionPlugin::<String>::default(),
        ));
        app.update();

        let selectable = app
            .world_mut()
            .spawn((
                InstancedText::<String>::new("hello world"),
                SelectionHighlight,
                ComputedNode {
                    size: Vec2::new(200.0, 40.0),
                    inverse_scale_factor: 1.0,
                    ..default()
                },
            ))
            .id();
        let label = app
            .world_mut()
            .spawn((
                InstancedText::<String>::new("static label"),
                ComputedNode {
                    size: Vec2::new(200.0, 40.0),
                    inverse_scale_factor: 1.0,
                    ..default()
                },
            ))
            .id();

        let make_pointer = |pos: Vec2| {
            bevy::picking::events::Pointer::new(
                PointerId::Mouse,
                Location {
                    target: bevy::camera::NormalizedRenderTarget::None {
                        width: 800,
                        height: 600,
                    },
                    position: pos,
                },
            )
        };
        let press_event = |entity| PointerPress {
            entity,
            pointer: make_pointer(Vec2::new(50.0, 10.0)),
            button: PointerButton::Primary,
            hit: HitData::new(entity, 0.0, Some(Vec3::new(0.0, 0.0, 0.0)), None),
            count: 1,
        };

        // Clicking plain label must NOT steal InputFocus.
        app.world_mut().commands().trigger(press_event(label));
        app.update();
        assert_eq!(
            app.world().resource::<InputFocus>().get(),
            None,
            "plain InstancedText without SelectableText must not steal InputFocus"
        );

        // Clicking SelectableText acquires focus and starts drag, cleared by PointerDragEnd.
        app.world_mut().commands().trigger(press_event(selectable));
        app.update();
        assert_eq!(app.world().resource::<InputFocus>().get(), Some(selectable));
        assert!(
            app.world()
                .get::<TextViewDragState>(selectable)
                .unwrap()
                .is_dragging
        );

        app.world_mut().commands().trigger(PointerDragEnd {
            entity: selectable,
            pointer: make_pointer(Vec2::new(300.0, 300.0)),
            button: PointerButton::Primary,
            distance: Vec2::new(250.0, 290.0),
        });
        app.update();
        assert!(
            !app.world()
                .get::<TextViewDragState>(selectable)
                .unwrap()
                .is_dragging
        );
    }
}
