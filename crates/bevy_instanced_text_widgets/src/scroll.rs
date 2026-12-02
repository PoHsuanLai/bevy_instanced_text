//! Scrolling that follows the selection: keeping the caret of an editable view
//! in sight and auto-scrolling while a pointer selection drag leaves the view.
//!
//! [`scroll_caret_into_view`] reacts to selection changes of [`TextEditable`]
//! views only, so wheel scrolling is left alone while the caret stays put.
//! [`autoscroll_selection_drag`] works for every [`SelectableText`] view. Both
//! write [`ScrollPosition`] and honour [`ScrollDisabled`].

use bevy::picking::events::PointerState;
use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;
use bevy::text::{RemSize, TextLayout};
use bevy::time::Real;
use bevy::ui::ui_transform::UiGlobalTransform;
use bevy::ui::{ComputedNode, ComputedUiRenderTargetInfo, ComputedUiTargetCamera, ScrollPosition};
use bevy_instanced_text_core::{
    CharOffset, ContentMetrics, CursorBlink, CursorSettings, CursorState, DisplayLayout,
    ImePreedit, InstancedText, MonoCellWidth, SelectableText, SelectionState, TextContent,
    TextEditable, caret_position,
};

use crate::hit_test::local_pos_to_char_offset;
use crate::interaction_states::{DragPhase, PointerDragState, ScrollDisabled};
use crate::observers::{extend_drag_selection, hit_test_metrics, viewport_to_local};

/// Speed of a selection drag's autoscroll when the pointer just left the view,
/// in views per second. The speed ramps up to [`AUTOSCROLL_MAX_SPEED`] over
/// [`AUTOSCROLL_RAMP_DISTANCE`] views of distance.
const AUTOSCROLL_BASE_SPEED: f32 = 0.75;
const AUTOSCROLL_MAX_SPEED: f32 = 2.0;
const AUTOSCROLL_RAMP_DISTANCE: f32 = 0.5;

/// How many frames a caret that is outside the laid-out window is chased for.
const MAX_REVEAL_ATTEMPTS: u8 = 8;

/// The text area of a view in node-local logical pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TextArea {
    pub min: Vec2,
    pub size: Vec2,
}

impl TextArea {
    pub(crate) fn of(computed: &ComputedNode) -> Self {
        let inv = computed.inverse_scale_factor();
        let inset = computed.content_inset();
        let min = inset.min_inset * inv;
        let max = inset.max_inset * inv;
        Self {
            min,
            size: (computed.size() * inv - min - max).max(Vec2::ZERO),
        }
    }

    fn max(&self) -> Vec2 {
        self.min + self.size
    }
}

/// Largest sensible [`ScrollPosition`] of a view whose content is
/// `content_width` wide and `total_rows` rows of `line_height` tall.
pub(crate) fn max_scroll(
    area: TextArea,
    content_width: f32,
    total_rows: f32,
    line_height: f32,
) -> Vec2 {
    Vec2::new(
        (content_width - area.size.x).max(0.0),
        (total_rows * line_height - area.size.y).max(0.0),
    )
}

/// Marks an editable view whose caret could not be located in its current
/// layout window yet; the next frames keep scrolling towards it.
#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct RevealCaret {
    attempts: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reveal {
    Done,
    Retry,
}

/// Scroll `scroll` so the caret at `head` is inside `area`, using `layout` to
/// find it. A caret outside the layout window is approached by an estimate and
/// reported as [`Reveal::Retry`], once the new scroll position has produced a
/// layout that contains it.
#[expect(
    clippy::too_many_arguments,
    reason = "Pure geometry helper taking each input of the view explicitly"
)]
fn reveal_caret<T: TextContent>(
    content: &T,
    head: CharOffset,
    preedit: &ImePreedit,
    layout: &DisplayLayout,
    area: TextArea,
    content_width: f32,
    caret_width: f32,
    scroll: &mut Vec2,
) -> Reveal {
    if area.size.x <= 0.0 || area.size.y <= 0.0 || layout.line_height <= 0.0 {
        return Reveal::Done;
    }
    let lh = layout.line_height;
    let max = max_scroll(
        area,
        content_width + caret_width,
        layout.total_display_rows as f32,
        lh,
    );
    let located = caret_position(content, layout, head, preedit)
        .or_else(|| caret_position(content, layout, head, &ImePreedit::default()));
    let Some((display_row, x)) = located else {
        // Not part of the laid-out window: jump to where the row should be and
        // look again once the layout follows.
        let line = content.char_to_line(head.0.min(content.char_count()));
        let lines = content.line_count().max(1);
        let estimated = (line as u64 * layout.total_display_rows as u64 / lines as u64) as f32;
        let target = (estimated * lh + lh * 0.5 - area.size.y * 0.5).clamp(0.0, max.y);
        if (target - scroll.y).abs() < 0.5 {
            return Reveal::Done;
        }
        scroll.y = target;
        return Reveal::Retry;
    };
    let x_offset = layout.find_line(display_row).map_or(0.0, |r| r.x_offset);

    let top = display_row.0 as f32 * lh;
    if top < scroll.y {
        scroll.y = top;
    } else if top + lh > scroll.y + area.size.y {
        scroll.y = top + lh - area.size.y;
    }
    scroll.y = scroll.y.clamp(0.0, max.y.max(top));

    let left = x_offset + x;
    if left < scroll.x {
        scroll.x = left;
    } else if left + caret_width > scroll.x + area.size.x {
        scroll.x = left + caret_width - area.size.x;
    }
    scroll.x = scroll.x.clamp(0.0, max.x);
    Reveal::Done
}

type CaretScrollQuery<'w, 's, T> = Query<
    'w,
    's,
    (
        Entity,
        &'static InstancedText<T>,
        Ref<'static, SelectionState>,
        &'static ImePreedit,
        &'static DisplayLayout,
        &'static ComputedNode,
        &'static ContentMetrics,
        &'static mut ScrollPosition,
        Option<&'static CursorSettings>,
        Option<&'static RevealCaret>,
    ),
    (With<TextEditable>, Without<ScrollDisabled>),
>;

/// Scroll the focused-or-not editable views so their caret stays visible after
/// the selection changed (typing, motions, IME, programmatic selection).
///
/// Runs after layout, so a scroll change shows from the next layout on.
pub(crate) fn scroll_caret_into_view<T: TextContent>(
    mut views: CaretScrollQuery<T>,
    mut commands: Commands,
) {
    for (
        entity,
        content,
        selection,
        preedit,
        layout,
        computed,
        metrics,
        mut scroll,
        settings,
        pending,
    ) in &mut views
    {
        if !selection.is_changed() && pending.is_none() {
            continue;
        }
        let caret_width = settings.map_or(CursorSettings::default().width, |s| s.width);
        let mut target = scroll.0;
        let outcome = reveal_caret(
            &**content,
            selection.selections.primary().head_offset(),
            preedit,
            layout,
            TextArea::of(computed),
            metrics.max_content_width,
            caret_width,
            &mut target,
        );
        if target != scroll.0 {
            scroll.0 = target;
        }
        let attempts = pending.map_or(0, |p| p.attempts) + 1;
        match outcome {
            Reveal::Retry if attempts < MAX_REVEAL_ATTEMPTS => {
                commands.entity(entity).insert(RevealCaret { attempts });
            }
            _ if pending.is_some() => {
                commands.entity(entity).remove::<RevealCaret>();
            }
            _ => {}
        }
    }
}

/// Distance to scroll along one axis for a pointer `overflow` pixels beyond the
/// view: a base speed that ramps up with the distance, in views per second.
fn autoscroll_axis(overflow: f32, view_size: f32, time_delta: f32) -> f32 {
    if overflow == 0.0 || view_size == 0.0 {
        return 0.0;
    }
    let ramp = (overflow.abs() / (view_size * AUTOSCROLL_RAMP_DISTANCE)).min(1.0);
    let speed = AUTOSCROLL_BASE_SPEED + ramp * (AUTOSCROLL_MAX_SPEED - AUTOSCROLL_BASE_SPEED);
    overflow.signum() * view_size * speed * time_delta
}

#[derive(bevy::ecs::query::QueryData)]
#[query_data(mutable)]
pub(crate) struct AutoscrollView<T: TextContent> {
    entity: Entity,
    drag: &'static PointerDragState,
    content: &'static InstancedText<T>,
    scroll: &'static mut ScrollPosition,
    metrics: &'static ContentMetrics,
    computed: &'static ComputedNode,
    ui_transform: &'static UiGlobalTransform,
    layout: &'static DisplayLayout,
    font: &'static TextFont,
    lh: &'static bevy::text::LineHeight,
    mono: &'static MonoCellWidth,
    target_info: Option<&'static ComputedUiRenderTargetInfo>,
    target_cam: Option<&'static ComputedUiTargetCamera>,
    text_layout: Option<&'static TextLayout>,
    preedit: Option<&'static ImePreedit>,
    sel: Option<&'static mut SelectionState>,
    cursor: Option<&'static mut CursorState>,
    blink: Option<&'static mut CursorBlink>,
    settings: Option<&'static CursorSettings>,
}

/// Keep scrolling, and keep extending the selection, while a pointer selection
/// drag is held outside the view, proportionally to how far outside it is.
///
/// Runs before layout so the scroll shows in the same frame.
pub(crate) fn autoscroll_selection_drag<T: TextContent>(
    time: Res<Time<Real>>,
    pointer_state: Option<Res<PointerState>>,
    cameras: Query<&Camera>,
    rem_size: Option<Res<RemSize>>,
    mut views: Query<AutoscrollView<T>, (With<SelectableText>, Without<ScrollDisabled>)>,
) {
    let Some(pointer_state) = pointer_state else {
        return;
    };
    let rem = rem_size.as_deref().copied().unwrap_or_default();
    for view in &mut views {
        let AutoscrollViewItem {
            entity,
            drag,
            content,
            mut scroll,
            metrics,
            computed,
            ui_transform,
            layout,
            font,
            lh,
            mono,
            target_info,
            target_cam,
            text_layout,
            preedit,
            sel,
            cursor,
            blink,
            settings,
        } = view;
        let DragPhase::Active {
            anchor_offset,
            mode,
            ..
        } = drag.drag
        else {
            continue;
        };
        if preedit.is_some_and(ImePreedit::is_composing) {
            continue;
        }
        let Some(pointer) = pointer_state
            .pointer_buttons
            .iter()
            .filter(|((_, button), _)| *button == PointerButton::Primary)
            .find_map(|(_, state)| state.dragging.get(&entity).map(|d| d.latest_pos))
        else {
            continue;
        };
        let Some(local) = viewport_to_local(pointer, computed, ui_transform, target_cam, &cameras)
        else {
            continue;
        };
        let area = TextArea::of(computed);
        let clamped = local.clamp(area.min, area.max());
        let overflow = local - clamped;
        if overflow == Vec2::ZERO {
            continue;
        }
        let dt = time.delta_secs();
        let delta = Vec2::new(
            autoscroll_axis(overflow.x, area.size.x, dt),
            autoscroll_axis(overflow.y, area.size.y, dt),
        );
        let max = max_scroll(
            area,
            metrics.max_content_width,
            layout.total_display_rows as f32,
            layout.line_height,
        );
        let target = (scroll.0 + delta).clamp(Vec2::ZERO, max);
        if target == scroll.0 {
            continue;
        }
        scroll.0 = target;

        let hit = hit_test_metrics(
            target,
            font,
            *lh,
            *mono,
            computed,
            target_info,
            Some(layout),
            text_layout,
            rem,
        );
        let char_pos = local_pos_to_char_offset(clamped, &**content, Some(layout), hit);
        extend_drag_selection(
            sel,
            cursor,
            blink.zip(settings),
            &**content,
            anchor_offset,
            mode,
            char_pos,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::picking::events::DragEntry;
    use bevy::picking::pointer::PointerId;
    use bevy::platform::sync::Arc;
    use bevy::time::TimeUpdateStrategy;
    use bevy_instanced_text_core::{BufferLine, DisplayRow, LayoutRow, SelectionMode, SourceByte};
    use core::time::Duration;

    /// Monospace layout (10px cells, 20px rows) of `text`, one row per line,
    /// with only the display rows in `window` laid out.
    fn layout_for(text: &str, window: core::ops::Range<u32>) -> DisplayLayout {
        let lines: Vec<LayoutRow> = text
            .split('\n')
            .enumerate()
            .filter(|(i, _)| window.contains(&(*i as u32)))
            .map(|(i, line)| LayoutRow {
                display_row: DisplayRow(i as u32),
                buffer_row: BufferLine(i as u32),
                buffer_byte_offset: SourceByte::ZERO,
                is_wrap_continuation: false,
                y_top: i as f32 * 20.0,
                x_offset: 0.0,
                text: line.to_string(),
                runs: Vec::new(),
                line_bg: None,
                line_height: None,
                shape: None,
                virtual_byte_ranges: Vec::new(),
            })
            .collect();
        DisplayLayout {
            lines: Arc::new(lines),
            visible_rows: window,
            total_display_rows: text.split('\n').count() as u32,
            line_height: 20.0,
            char_width: 10.0,
            ..default()
        }
    }

    fn area() -> TextArea {
        TextArea {
            min: Vec2::ZERO,
            size: Vec2::new(100.0, 60.0),
        }
    }

    fn reveal(text: &str, head: usize, window: core::ops::Range<u32>, scroll: &mut Vec2) -> Reveal {
        reveal_caret(
            &text.to_string(),
            CharOffset(head),
            &ImePreedit::default(),
            &layout_for(text, window),
            area(),
            200.0,
            2.0,
            scroll,
        )
    }

    const TEXT: &str = "0\n1\n2\n3\n4\n5\n6\n7\n8\n9";

    #[test]
    fn caret_below_the_view_scrolls_down_just_enough() {
        let mut scroll = Vec2::ZERO;
        // Line 5 starts at char 10: rows 0..3 are visible, row 5 spans 100..120.
        assert_eq!(reveal(TEXT, 10, 0..10, &mut scroll), Reveal::Done);
        assert_eq!(scroll, Vec2::new(0.0, 60.0));
    }

    #[test]
    fn caret_above_the_view_scrolls_up_and_a_visible_caret_leaves_scroll_alone() {
        let mut scroll = Vec2::new(0.0, 100.0);
        reveal(TEXT, 2, 0..10, &mut scroll);
        assert_eq!(scroll.y, 20.0, "row 1 aligned to the top edge");
        let mut scroll = Vec2::new(0.0, 20.0);
        reveal(TEXT, 4, 0..10, &mut scroll);
        assert_eq!(scroll, Vec2::new(0.0, 20.0), "row 2 is already visible");
    }

    #[test]
    fn caret_beyond_the_right_edge_scrolls_horizontally() {
        let text = "abcdefghijklmnopqrstuvwxyz";
        let mut scroll = Vec2::ZERO;
        reveal(text, 20, 0..1, &mut scroll);
        // x = 200, plus the 2px caret, against a 100px wide area.
        assert_eq!(scroll.x, 102.0);
        let mut back = Vec2::new(102.0, 0.0);
        reveal(text, 2, 0..1, &mut back);
        assert_eq!(back.x, 20.0);
    }

    #[test]
    fn caret_outside_the_layout_window_is_approached_then_found() {
        let mut scroll = Vec2::ZERO;
        // Only rows 0..2 are laid out; line 8 (char 16) is not part of it.
        assert_eq!(reveal(TEXT, 16, 0..2, &mut scroll), Reveal::Retry);
        assert!(scroll.y > 100.0, "jumped towards row 8: {scroll:?}");
        // With a window around the new position the caret is located precisely.
        assert_eq!(reveal(TEXT, 16, 5..10, &mut scroll), Reveal::Done);
        assert!(scroll.y <= 160.0 && scroll.y + 60.0 >= 180.0, "{scroll:?}");
    }

    #[test]
    fn the_preedit_cursor_is_kept_in_view() {
        let text = "ab";
        let mut layout = layout_for(text, 0..1);
        // "a" + composition "WXYZ" + "b": the preedit cursor sits after `WX`.
        let row = &layout.lines[0];
        let row = LayoutRow {
            text: "aWXYZb".into(),
            virtual_byte_ranges: vec![
                bevy_instanced_text_core::RowByte(1)..bevy_instanced_text_core::RowByte(5),
            ],
            ..row.clone()
        };
        layout.lines = Arc::new(vec![row]);
        let preedit = ImePreedit {
            value: "WXYZ".into(),
            cursor: Some((2, 2)),
        };
        let mut scroll = Vec2::ZERO;
        let narrow = TextArea {
            size: Vec2::new(25.0, 60.0),
            ..area()
        };
        reveal_caret(
            &text.to_string(),
            CharOffset(1),
            &preedit,
            &layout,
            narrow,
            100.0,
            2.0,
            &mut scroll,
        );
        // Caret at x = 30 (after `aWX`), 2px wide, in a 25px wide area.
        assert_eq!(scroll.x, 7.0);
    }

    #[test]
    fn autoscroll_speed_is_zero_inside_then_ramps_and_caps() {
        // Same feel as Bevy's text input.
        assert_eq!(autoscroll_axis(0.0, 100.0, 1.0), 0.0);
        assert_eq!(autoscroll_axis(25.0, 100.0, 1.0), 137.5);
        assert_eq!(autoscroll_axis(-25.0, 100.0, 1.0), -137.5);
        assert_eq!(autoscroll_axis(50.0, 100.0, 1.0), 200.0);
        assert_eq!(autoscroll_axis(-400.0, 100.0, 1.0), -200.0);
        let one = autoscroll_axis(30.0, 100.0, 1.0 / 30.0);
        let two = autoscroll_axis(30.0, 100.0, 1.0 / 60.0) * 2.0;
        assert!((one - two).abs() < 1e-4, "frame rate independent");
    }

    fn view_app(text: &str) -> (App, Entity) {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                100,
            )))
            .init_resource::<PointerState>()
            .add_systems(
                PostUpdate,
                (
                    autoscroll_selection_drag::<String>,
                    scroll_caret_into_view::<String>,
                ),
            );
        let e = app
            .world_mut()
            .spawn((
                InstancedText::<String>::new(text),
                SelectableText,
                layout_for(text, 0..text.split('\n').count() as u32),
                ComputedNode {
                    size: Vec2::new(100.0, 60.0),
                    inverse_scale_factor: 1.0,
                    ..default()
                },
                ContentMetrics {
                    max_content_width: 100.0,
                    ..default()
                },
                SelectionState::default(),
                CursorState::default(),
                PointerDragState::default(),
            ))
            .id();
        app.update();
        (app, e)
    }

    fn drag_pointer_to(app: &mut App, entity: Entity, pos: Vec2) {
        app.world_mut()
            .resource_mut::<PointerState>()
            .get_mut(PointerId::Mouse, PointerButton::Primary)
            .dragging
            .insert(
                entity,
                DragEntry {
                    start_pos: Vec2::ZERO,
                    latest_pos: pos,
                },
            );
    }

    #[test]
    fn a_drag_held_below_the_view_scrolls_and_extends_the_selection() {
        let (mut app, e) = view_app(TEXT);
        app.world_mut().get_mut::<PointerDragState>(e).unwrap().drag = DragPhase::Active {
            anchor_offset: CharOffset(0),
            mode: SelectionMode::Simple,
            last_viewport_pos: Vec2::ZERO,
        };
        // The node is centred on the origin: its bottom edge is at y = 30.
        drag_pointer_to(&mut app, e, Vec2::new(0.0, 60.0));
        app.update();
        app.update();
        let scroll = app.world().get::<ScrollPosition>(e).unwrap().0;
        assert!(scroll.y > 0.0, "scrolled down: {scroll:?}");
        assert_eq!(scroll.x, 0.0);
        let head = app
            .world()
            .get::<SelectionState>(e)
            .unwrap()
            .selections
            .primary()
            .head_offset()
            .0;
        assert!(head > 0, "selection grew with the drag");
        let later = {
            for _ in 0..30 {
                app.update();
            }
            app.world().get::<ScrollPosition>(e).unwrap().y
        };
        assert_eq!(
            later, 140.0,
            "stops at the last row (10 rows of 20px - 60px)"
        );
    }

    #[test]
    fn dragging_inside_the_view_or_without_a_drag_does_not_scroll() {
        let (mut app, e) = view_app(TEXT);
        drag_pointer_to(&mut app, e, Vec2::new(0.0, 60.0));
        app.update();
        assert_eq!(app.world().get::<ScrollPosition>(e).unwrap().0, Vec2::ZERO);
        app.world_mut().get_mut::<PointerDragState>(e).unwrap().drag = DragPhase::Active {
            anchor_offset: CharOffset(0),
            mode: SelectionMode::Simple,
            last_viewport_pos: Vec2::ZERO,
        };
        drag_pointer_to(&mut app, e, Vec2::new(0.0, 10.0));
        app.update();
        assert_eq!(app.world().get::<ScrollPosition>(e).unwrap().0, Vec2::ZERO);
    }

    #[test]
    fn caret_follow_only_reacts_to_selection_changes_of_editable_views() {
        let (mut app, e) = view_app(TEXT);
        // Read-only view: moving the selection does not scroll.
        app.world_mut()
            .get_mut::<SelectionState>(e)
            .unwrap()
            .selections
            .set_cursor(18usize);
        app.update();
        assert_eq!(app.world().get::<ScrollPosition>(e).unwrap().0, Vec2::ZERO);

        app.world_mut()
            .entity_mut(e)
            .insert(TextEditable::default());
        app.update();
        // The user wheel-scrolls away; with the caret unmoved it stays there.
        app.world_mut().get_mut::<ScrollPosition>(e).unwrap().y = 20.0;
        app.update();
        app.update();
        assert_eq!(app.world().get::<ScrollPosition>(e).unwrap().y, 20.0);
        // Moving the caret reveals it again.
        app.world_mut()
            .get_mut::<SelectionState>(e)
            .unwrap()
            .selections
            .set_cursor(0usize);
        app.update();
        assert_eq!(app.world().get::<ScrollPosition>(e).unwrap().y, 0.0);
        app.world_mut()
            .get_mut::<SelectionState>(e)
            .unwrap()
            .selections
            .set_cursor(10usize);
        app.update();
        assert_eq!(app.world().get::<ScrollPosition>(e).unwrap().y, 60.0);
    }
}
