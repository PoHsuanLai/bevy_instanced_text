//! Pointer + keyboard observers shared by interactive text views.
//!
//! Selection/focus observers (`on_pointer_press`, `on_pointer_drag`,
//! `on_pointer_release`, `on_pointer_drag_end`, `on_pointer_cancel`,
//! `on_copy_shortcut`) require [`SelectableText`] so plain labels do not
//! steal `InputFocus` or start phantom drags. `on_pointer_scroll` applies to any
//! laid-out [`InstancedText<T>`] without [`ScrollDisabled`].

use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::input::mouse::MouseScrollPixelsPerLine;
use bevy::input::{ButtonInput, ButtonState};
use bevy::input_focus::{FocusCause, FocusedInput, InputFocus};
use bevy::picking::events::{
    PointerCancel, PointerDrag, PointerDragEnd, PointerPress, PointerRelease, PointerScroll,
};
use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;
use bevy::text::{RemSize, TextLayout};
use bevy::ui::ui_transform::UiGlobalTransform;
use bevy::ui::{ComputedNode, ComputedUiRenderTargetInfo, ComputedUiTargetCamera, ScrollPosition};
use bevy_instanced_text_core::{
    CharOffset, ContentMetrics, CopySelectionError, CursorBlink, CursorSettings, CursorState,
    DisplayLayout, InstancedText, MonoCellWidth, SelectableText, Selection, SelectionMode,
    SelectionState, TextContent, TextEditable, copy_selection, resolve_line_height_with,
};

use crate::bindings::TextInteractionBindings;
use crate::hit_test::{HitTestMetrics, local_pos_to_char_offset};
use crate::interaction_states::{
    ClickKind, DragPhase, MultiClickSettings, PointerDragState, ScrollDisabled,
};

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
        Option<&'static ComputedUiRenderTargetInfo>,
    ),
    (With<DisplayLayout>, Without<ScrollDisabled>),
>;

#[derive(bevy::ecs::query::QueryData)]
pub struct HitGeometryQuery<T: TextContent> {
    pub(crate) buffer: &'static InstancedText<T>,
    pub(crate) scroll: &'static ScrollPosition,
    pub(crate) font: &'static TextFont,
    pub(crate) lh: &'static bevy::text::LineHeight,
    pub(crate) mono: &'static MonoCellWidth,
    pub(crate) letter_spacing: Option<&'static bevy::text::LetterSpacing>,
    pub(crate) computed: &'static ComputedNode,
    pub(crate) target_info: Option<&'static ComputedUiRenderTargetInfo>,
    pub(crate) layout: Option<&'static DisplayLayout>,
    pub(crate) text_layout: Option<&'static TextLayout>,
}

impl<T: TextContent> HitGeometryQueryItem<'_, '_, T> {
    pub(crate) fn hit_metrics(&self, rem_size: RemSize) -> HitTestMetrics {
        hit_test_metrics(
            self.scroll.0,
            self.font,
            *self.lh,
            *self.mono,
            self.letter_spacing,
            self.computed,
            self.target_info,
            self.layout,
            self.text_layout,
            rem_size,
        )
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Each argument is one component of the view the metrics are read from"
)]
pub(crate) fn hit_test_metrics(
    scroll: Vec2,
    font: &TextFont,
    lh: bevy::text::LineHeight,
    mono: MonoCellWidth,
    letter_spacing: Option<&bevy::text::LetterSpacing>,
    computed: &ComputedNode,
    target_info: Option<&ComputedUiRenderTargetInfo>,
    layout: Option<&DisplayLayout>,
    text_layout: Option<&TextLayout>,
    rem_size: RemSize,
) -> HitTestMetrics {
    let inv = computed.inverse_scale_factor();
    let target_logical = target_info
        .map(|i| i.logical_size())
        .unwrap_or_else(|| computed.size() * inv);
    let line_height = layout
        .map(|l| l.line_height)
        .unwrap_or_else(|| resolve_line_height_with(lh, font.font_size, target_logical, rem_size));
    let inset = computed.content_inset();
    let min_inset = inset.min_inset * inv;
    HitTestMetrics {
        text_area_origin: min_inset,
        scroll,
        line_height,
        cell_width: layout
            .map(|l| l.char_width)
            .unwrap_or_else(|| mono.pitch_for_view(font, letter_spacing, target_logical, rem_size)),
        justify: text_layout.map(|t| t.justify).unwrap_or_default(),
        content_width: ((computed.size().x - inset.min_inset.x - inset.max_inset.x) * inv).max(0.0),
    }
}

type PressQuery<'w, 's, T> = Query<
    'w,
    's,
    (
        &'static mut PointerDragState,
        HitGeometryQuery<T>,
        Option<&'static mut SelectionState>,
        Option<&'static mut CursorState>,
        Option<&'static MultiClickSettings>,
        Option<&'static mut CursorBlink>,
        Option<&'static CursorSettings>,
    ),
    (With<DisplayLayout>, With<SelectableText>),
>;

type DragQuery<'w, 's, T> = Query<
    'w,
    's,
    (
        &'static mut PointerDragState,
        HitGeometryQuery<T>,
        &'static UiGlobalTransform,
        Option<&'static ComputedUiTargetCamera>,
        Option<&'static mut SelectionState>,
        Option<&'static mut CursorState>,
        Option<&'static mut CursorBlink>,
        Option<&'static CursorSettings>,
    ),
    (With<DisplayLayout>, With<SelectableText>),
>;

/// Views whose keyboard handling is only "copy". [`TextEditable`] views get the
/// full keyboard mapping from `on_focused_text_edit_keyboard` instead.
type CopyQuery<'w, 's, T> = Query<
    'w,
    's,
    (&'static SelectionState, &'static InstancedText<T>),
    (
        With<DisplayLayout>,
        With<SelectableText>,
        Without<TextEditable>,
    ),
>;

/// Read-only views handled by [`on_select_all_shortcut`].
type SelectAllQuery<'w, 's, T> = Query<
    'w,
    's,
    (
        &'static InstancedText<T>,
        &'static mut SelectionState,
        Option<&'static mut CursorState>,
    ),
    (
        With<DisplayLayout>,
        With<SelectableText>,
        Without<TextEditable>,
    ),
>;

/// Pointer scroll observer clamping against virtualized [`DisplayLayout`] and
/// [`ContentMetrics`] extents.
pub fn on_pointer_scroll<T: TextContent>(
    mut trigger: On<PointerScroll>,
    mut views: ScrollQuery<T>,
    keyboard: Res<ButtonInput<Key>>,
    bindings: Res<TextInteractionBindings>,
    pixels_per_line: Option<Res<MouseScrollPixelsPerLine>>,
    rem_size: Option<Res<RemSize>>,
) {
    let entity = trigger.event().entity;
    let Ok((buffer, mut scroll, metrics, computed, font, lh, layout, target_info)) =
        views.get_mut(entity)
    else {
        return;
    };

    let ppl = pixels_per_line.as_deref().copied().unwrap_or_default();
    let px_event = trigger.event().to_pixels(&ppl);
    let shift_held = bindings.horizontal_scroll_pressed(&keyboard);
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
    keyboard: Res<ButtonInput<Key>>,
    bindings: Res<TextInteractionBindings>,
    time: Res<Time>,
    mut input_focus: ResMut<InputFocus>,
    rem_size: Option<Res<RemSize>>,
) {
    let entity = trigger.event().entity;
    if trigger.event().button != PointerButton::Primary || trigger.original_event_target() != entity
    {
        return;
    }
    let Ok((mut drag_state, geom, sel, cursor, settings, blink, cursor_settings)) =
        views.get_mut(entity)
    else {
        return;
    };

    let inv = geom.computed.inverse_scale_factor();
    let local_pos = match trigger.event().hit.position {
        Some(p) => (Vec2::new(p.x, p.y) + 0.5) * geom.computed.size() * inv,
        None => return,
    };
    trigger.propagate(false);

    if bindings.command_pressed(&keyboard) {
        input_focus.set(entity, FocusCause::Pressed);
        return;
    }

    let rem = rem_size.as_deref().copied().unwrap_or_default();
    let char_pos = local_pos_to_char_offset(
        local_pos,
        &**geom.buffer,
        geom.layout,
        geom.hit_metrics(rem),
    );

    let alt_held = bindings.block_select_pressed(&keyboard);
    let multi_click = settings.copied().unwrap_or_default();
    let click_kind = drag_state
        .clicks
        .record_press(time.elapsed(), local_pos, &multi_click);

    let mode = if alt_held {
        SelectionMode::Block
    } else {
        match click_kind {
            ClickKind::Single => SelectionMode::Simple,
            ClickKind::Double => SelectionMode::Semantic,
            ClickKind::Triple => SelectionMode::Line,
        }
    };

    if let Some(mut sel) = sel {
        match mode {
            SelectionMode::Semantic => {
                let mut s = Selection::cursor(char_pos);
                s.expand_word(&**geom.buffer);
                sel.selections.clear_secondary();
                sel.selections.replace_primary(s);
            }
            SelectionMode::Line => {
                let mut s = Selection::cursor(char_pos);
                s.expand_to_lines(&**geom.buffer);
                sel.selections.clear_secondary();
                sel.selections.replace_primary(s);
            }
            SelectionMode::Simple | SelectionMode::Block => {
                sel.selections.set_cursor(char_pos);
                sel.selections.primary_mut().mode = mode;
            }
        }
    }
    if let Some(mut cursor) = cursor {
        cursor.position = char_pos;
    }
    if let Some((mut blink, settings)) = blink.zip(cursor_settings) {
        blink.reset_on_move(settings);
    }

    drag_state.drag = DragPhase::Active {
        anchor_offset: char_pos,
        mode,
        last_viewport_pos: trigger.event().pointer.position,
    };
    input_focus.set(entity, FocusCause::Pressed);
}

/// Drag observer: extend selection while the primary button is held.
pub fn on_pointer_drag<T: TextContent>(
    mut trigger: On<PointerDrag>,
    mut views: DragQuery<T>,
    cameras: Query<&Camera>,
    rem_size: Option<Res<RemSize>>,
) {
    let entity = trigger.event().entity;
    if trigger.event().button != PointerButton::Primary || trigger.original_event_target() != entity
    {
        return;
    }
    let Ok((mut drag_state, geom, ui_transform, target_cam, sel, cursor, blink, cursor_settings)) =
        views.get_mut(entity)
    else {
        return;
    };

    let DragPhase::Active {
        anchor_offset,
        mode,
        ref mut last_viewport_pos,
    } = drag_state.drag
    else {
        return;
    };

    if ui_transform.matrix2.determinant().abs() < 1e-6 {
        return;
    }
    trigger.propagate(false);

    let pointer_pos = trigger.event().pointer.position;
    if (pointer_pos - *last_viewport_pos).length() < 2.0 {
        return;
    }

    let Some(local_pos) = viewport_to_local(
        pointer_pos,
        geom.computed,
        ui_transform,
        target_cam,
        &cameras,
    ) else {
        return;
    };

    let rem = rem_size.as_deref().copied().unwrap_or_default();
    let char_pos = local_pos_to_char_offset(
        local_pos,
        &**geom.buffer,
        geom.layout,
        geom.hit_metrics(rem),
    );

    extend_drag_selection(
        sel,
        cursor,
        blink.zip(cursor_settings),
        &**geom.buffer,
        anchor_offset,
        mode,
        char_pos,
    );
    *last_viewport_pos = pointer_pos;
}

/// Node-local logical position of a pointer at `pointer_pos` (viewport logical
/// pixels), or `None` for a degenerate node transform.
pub(crate) fn viewport_to_local(
    pointer_pos: Vec2,
    computed: &ComputedNode,
    ui_transform: &UiGlobalTransform,
    target_cam: Option<&ComputedUiTargetCamera>,
    cameras: &Query<&Camera>,
) -> Option<Vec2> {
    let inv_scale = computed.inverse_scale_factor();
    let scale = if inv_scale > 0.0 {
        1.0 / inv_scale
    } else {
        debug!("viewport_to_local: non-positive inverse_scale_factor; using 1.0");
        1.0
    };
    let viewport_origin_logical = target_cam
        .and_then(|tc| tc.get())
        .and_then(|cam_e| cameras.get(cam_e).ok())
        .and_then(|cam| cam.logical_viewport_rect())
        .map(|r| r.min)
        .unwrap_or(Vec2::ZERO);
    let cursor_viewport_phys = (pointer_pos - viewport_origin_logical) * scale;
    let local_from_center_phys = ui_transform
        .try_inverse()?
        .transform_point2(cursor_viewport_phys);
    Some((local_from_center_phys + computed.size() * 0.5) * inv_scale)
}

/// Move the primary selection of a drag that started at `anchor_offset` to
/// `char_pos`, and restart the caret blink.
pub(crate) fn extend_drag_selection<T: TextContent>(
    sel: Option<Mut<SelectionState>>,
    cursor: Option<Mut<CursorState>>,
    blink: Option<(Mut<CursorBlink>, &CursorSettings)>,
    content: &T,
    anchor_offset: CharOffset,
    mode: SelectionMode,
    char_pos: CharOffset,
) {
    if let Some(mut sel) = sel {
        if anchor_offset == char_pos && mode == SelectionMode::Simple {
            sel.selections.set_cursor(char_pos);
        } else {
            let mut s = Selection::with_mode(char_pos, anchor_offset, mode);
            match mode {
                SelectionMode::Semantic => {
                    s.expand_word(content);
                }
                SelectionMode::Line => {
                    s.expand_to_lines(content);
                }
                SelectionMode::Simple | SelectionMode::Block => {}
            }
            sel.selections.clear_secondary();
            sel.selections.replace_primary(s);
        }
    }
    if let Some(mut cursor) = cursor {
        cursor.position = char_pos;
    }
    if let Some((mut blink, settings)) = blink {
        blink.reset_on_move(settings);
    }
}

fn end_drag_on_entity(
    entity: Entity,
    views: &mut Query<&mut PointerDragState, (With<DisplayLayout>, With<SelectableText>)>,
) {
    if let Ok(mut drag_state) = views.get_mut(entity) {
        drag_state.end_drag();
    }
}

/// Release observer: clear drag state when released inside the view.
pub fn on_pointer_release(
    trigger: On<PointerRelease>,
    mut views: Query<&mut PointerDragState, (With<DisplayLayout>, With<SelectableText>)>,
) {
    if trigger.event().button != PointerButton::Primary {
        return;
    }
    end_drag_on_entity(trigger.event().entity, &mut views);
}

/// Drag-end observer: clear drag state even if the pointer released outside the node.
pub fn on_pointer_drag_end(
    trigger: On<PointerDragEnd>,
    mut views: Query<&mut PointerDragState, (With<DisplayLayout>, With<SelectableText>)>,
) {
    if trigger.event().button != PointerButton::Primary {
        return;
    }
    end_drag_on_entity(trigger.event().entity, &mut views);
}

/// Pointer-cancel observer: clear drag state on pointer cancellation.
pub fn on_pointer_cancel(
    trigger: On<PointerCancel>,
    mut views: Query<&mut PointerDragState, (With<DisplayLayout>, With<SelectableText>)>,
) {
    end_drag_on_entity(trigger.event().entity, &mut views);
}

/// Focused-keyboard observer: copy the active selection on the bound copy shortcut
/// ([`TextInteractionBindings::copy`] with a command modifier).
pub fn on_copy_shortcut<T: TextContent>(
    trigger: On<FocusedInput<KeyboardInput>>,
    views: CopyQuery<T>,
    keyboard: Res<ButtonInput<Key>>,
    bindings: Res<TextInteractionBindings>,
    mut clipboard: ResMut<bevy::clipboard::Clipboard>,
) {
    let entity = trigger.event().focused_entity;
    let Ok((sel, buffer)) = views.get(entity) else {
        return;
    };

    let event = &trigger.event().input;
    // OS auto-repeat events arrive as `Pressed` with `repeat == true` and are
    // accepted like the first press.
    if event.state != ButtonState::Pressed
        || !bindings.copy.matches(event)
        || !bindings.command_pressed(&keyboard)
    {
        return;
    }

    match copy_selection(sel, &**buffer, &mut clipboard) {
        Ok(()) | Err(CopySelectionError::EmptySelection) => {}
        Err(CopySelectionError::Clipboard(err)) => {
            warn!("clipboard copy failed: {err}");
        }
    }
}

/// Focused-keyboard observer: select all text of a read-only [`SelectableText`]
/// view on the bound select-all shortcut ([`TextInteractionBindings::select_all`]
/// with a command modifier). [`TextEditable`] views apply `TextEdit::SelectAll`
/// through their edit queue instead.
pub fn on_select_all_shortcut<T: TextContent>(
    trigger: On<FocusedInput<KeyboardInput>>,
    mut views: SelectAllQuery<T>,
    keyboard: Res<ButtonInput<Key>>,
    bindings: Res<TextInteractionBindings>,
) {
    let entity = trigger.event().focused_entity;
    let Ok((buffer, mut sel, cursor)) = views.get_mut(entity) else {
        return;
    };
    let event = &trigger.event().input;
    if event.state != ButtonState::Pressed
        || !bindings.select_all.matches(event)
        || !bindings.command_pressed(&keyboard)
    {
        return;
    }
    let len = buffer.char_count();
    sel.selections.set_selection(len, 0usize);
    if let Some(mut cursor) = cursor {
        cursor.position = CharOffset(len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::picking::backend::HitData;
    use bevy::picking::pointer::{Location, PointerId};
    use bevy_instanced_text_core::SelectionHighlight;

    #[test]
    fn selectable_text_receives_focus_and_releases_on_drag_end_while_labels_do_not() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::image::ImagePlugin::default(),
            bevy::text::TextPlugin,
            bevy::input::InputPlugin,
            bevy::input_focus::InputFocusPlugin,
            bevy::input_focus::InputDispatchPlugin,
            bevy::picking::PickingPlugin,
            bevy_instanced_text_core::GlyphAtlasPlugin,
            bevy_instanced_text_core::InstancedTextPlugin,
            crate::InstancedTextWidgetsPlugin::<String>::default(),
        ));
        app.update();

        let selectable = app
            .world_mut()
            .spawn((
                InstancedText::<String>::new("hello world"),
                SelectionHighlight::default(),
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
        assert_eq!(app.world().resource::<InputFocus>().get(), None);

        // Clicking SelectableText acquires focus and starts drag, cleared by PointerDragEnd.
        app.world_mut().commands().trigger(press_event(selectable));
        app.update();
        assert_eq!(app.world().resource::<InputFocus>().get(), Some(selectable));
        assert!(
            app.world()
                .get::<PointerDragState>(selectable)
                .unwrap()
                .is_dragging()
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
                .get::<PointerDragState>(selectable)
                .unwrap()
                .is_dragging()
        );
    }

    #[test]
    fn pointer_press_and_drag_restart_the_caret_blink() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::image::ImagePlugin::default(),
            bevy::text::TextPlugin,
            bevy::input::InputPlugin,
            bevy::input_focus::InputFocusPlugin,
            bevy::input_focus::InputDispatchPlugin,
            bevy::picking::PickingPlugin,
            bevy_instanced_text_core::GlyphAtlasPlugin,
            bevy_instanced_text_core::InstancedTextPlugin,
            crate::InstancedTextWidgetsPlugin::<String>::editable(),
        ));
        app.update();
        let view = app
            .world_mut()
            .spawn((
                InstancedText::<String>::new("hello world"),
                TextEditable::default(),
                ComputedNode {
                    size: Vec2::new(200.0, 40.0),
                    inverse_scale_factor: 1.0,
                    ..default()
                },
            ))
            .id();
        app.update();
        let hidden = CursorBlink::Blinking {
            elapsed: core::time::Duration::from_millis(300),
            visible: false,
        };
        let expected = CursorBlink::PauseAfterMove {
            remaining: app.world().get::<CursorSettings>(view).unwrap().blink_pause,
        };
        *app.world_mut().get_mut::<CursorBlink>(view).unwrap() = hidden;
        let pointer = bevy::picking::events::Pointer::new(
            bevy::picking::pointer::PointerId::Mouse,
            bevy::picking::pointer::Location {
                target: bevy::camera::NormalizedRenderTarget::None {
                    width: 800,
                    height: 600,
                },
                position: Vec2::new(50.0, 10.0),
            },
        );
        app.world_mut().commands().trigger(PointerPress {
            entity: view,
            pointer,
            button: PointerButton::Primary,
            hit: bevy::picking::backend::HitData::new(
                view,
                0.0,
                Some(Vec3::new(0.0, 0.0, 0.0)),
                None,
            ),
            count: 1,
        });
        app.update();
        assert_eq!(*app.world().get::<CursorBlink>(view).unwrap(), expected);
    }

    #[test]
    fn read_only_selectable_views_select_all_on_the_shortcut() {
        use bevy::input::keyboard::KeyCode;
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<ButtonInput<Key>>()
            .init_resource::<TextInteractionBindings>()
            .add_observer(on_select_all_shortcut::<String>);
        let make = |app: &mut App, editable: bool| {
            let mut e = app.world_mut().spawn((
                InstancedText::<String>::new("héllo"),
                SelectableText,
                DisplayLayout::default(),
                SelectionState::default(),
                CursorState::default(),
            ));
            if editable {
                e.insert(TextEditable::default());
            }
            e.id()
        };
        let read_only = make(&mut app, false);
        let editable = make(&mut app, true);
        app.world_mut()
            .resource_mut::<ButtonInput<Key>>()
            .press(Key::Control);
        let key = |entity| {
            FocusedInput::new(
                entity,
                KeyboardInput {
                    key_code: KeyCode::KeyA,
                    logical_key: Key::Character("a".into()),
                    state: ButtonState::Pressed,
                    text: None,
                    repeat: false,
                    window: Entity::PLACEHOLDER,
                },
                Entity::PLACEHOLDER,
            )
        };
        app.world_mut().trigger(key(read_only));
        app.world_mut().trigger(key(editable));
        let sel = |app: &App, e| {
            let p = app
                .world()
                .get::<SelectionState>(e)
                .unwrap()
                .selections
                .primary()
                .clone();
            (p.anchor_offset().0, p.head_offset().0)
        };
        assert_eq!(sel(&app, read_only), (0, 5));
        assert_eq!(
            app.world().get::<CursorState>(read_only).unwrap().position,
            CharOffset(5)
        );
        // Editable views go through their edit queue instead.
        assert_eq!(sel(&app, editable), (0, 0));
    }
}
