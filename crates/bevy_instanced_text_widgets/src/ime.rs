//! IME support mirroring Bevy's `ImeSystems`.
//!
//! * [`toggle_window_ime`] enables `Window::ime_enabled` while a
//!   [`TextEditable`] view is focused.
//! * [`handle_ime_events`] turns [`Ime`] messages into [`TextEdit`] commands
//!   (`ImeSetCompose` / `ImeCommit`) queued on the focused view, which
//!   [`apply_text_edit_queue`](bevy_instanced_text_core::apply_text_edit_queue) then applies
//!   (committed text goes through the same path as typed text; preedit text is
//!   stored in [`ImePreedit`](bevy_instanced_text_core::ImePreedit), excluded from the content and
//!   drawn inline at the caret by the layout).
//! * [`update_ime_position`] moves the candidate window to the caret.
//! * [`on_focus_lost`] cancels composition, and collapses the selection of a
//!   [`CollapseSelectionOnBlur`] view.
//!
//! Both systems run in `PreUpdate` after `InputSystems` and
//! `InputFocusSystems::Dispatch`; see [`TextInteractionSystems`](crate::TextInteractionSystems).

use bevy::input_focus::{FocusLost, InputFocus};
use bevy::prelude::*;
use bevy::text::RemSize;
use bevy::text::{PreeditCursor, TextEdit, TextReadWriteMode};
use bevy::ui::ui_transform::UiGlobalTransform;
use bevy::ui::{InteractionDisabled, UiScale};
use bevy::window::{Ime, PrimaryWindow};

use bevy_instanced_text_core::{
    SelectableText, SelectionState, TextContent, TextEditQueue, TextEditable,
};

use crate::hit_test::char_offset_to_local_pos;
use crate::observers::HitGeometryQuery;

/// Enable the primary window's IME while an editable view is focused.
///
/// Only turns IME *off* again if this system turned it on, so it does not fight
/// other text inputs (such as Bevy's own `EditableText`) that manage the flag.
pub fn toggle_window_ime(
    input_focus: Res<InputFocus>,
    views: Query<Option<&TextReadWriteMode>, With<TextEditable>>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
    mut enabled_by_us: Local<bool>,
) {
    let want = input_focus
        .get()
        .and_then(|e| views.get(e).ok())
        .is_some_and(|mode| mode.copied().unwrap_or_default() == TextReadWriteMode::Editable);
    let Ok(mut window) = windows.single_mut() else {
        return;
    };
    if want {
        if !window.ime_enabled {
            window.ime_enabled = true;
        }
        *enabled_by_us = true;
    } else if *enabled_by_us {
        if window.ime_enabled {
            window.ime_enabled = false;
        }
        *enabled_by_us = false;
    }
}

type ImeView<T> = (
    HitGeometryQuery<T>,
    &'static SelectionState,
    &'static UiGlobalTransform,
    Option<&'static TextReadWriteMode>,
    Has<InteractionDisabled>,
);

/// Move the primary window's IME candidate window to the caret of the focused
/// editable view.
///
/// The reported position is the bottom-left of the caret, so the candidate box
/// sits below the line being composed. Like Bevy's text input, it is expressed
/// in window logical coordinates.
pub fn update_ime_position<T: TextContent>(
    input_focus: Res<InputFocus>,
    views: Query<ImeView<T>, With<TextEditable>>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
    ui_scale: Option<Res<UiScale>>,
    rem_size: Option<Res<RemSize>>,
) {
    let Some(focused) = input_focus.get() else {
        return;
    };
    let Ok((geom, selection, transform, mode, disabled)) = views.get(focused) else {
        return;
    };
    if mode.copied().unwrap_or_default() != TextReadWriteMode::Editable || disabled {
        return;
    }
    let (Some(layout), Some(target)) = (geom.layout, geom.target_info) else {
        return;
    };
    let inv = geom.computed.inverse_scale_factor();
    if inv <= 0.0 {
        return;
    }
    let rem = rem_size.as_deref().copied().unwrap_or_default();
    let metrics = geom.hit_metrics(rem);
    let head = selection.selections.primary().head_offset();
    let Some(local) = char_offset_to_local_pos(head, geom.buffer, layout, &metrics) else {
        return;
    };
    let Ok(mut window) = windows.single_mut() else {
        return;
    };
    // Node-local logical, top-left origin -> object-centered physical.
    let centered = local / inv - geom.computed.size() * 0.5;
    window.ime_position = transform.affine().transform_point2(centered)
        * ui_scale.map_or(1.0, |s| s.0)
        / target.scale_factor();
}

/// Convert [`Ime`] messages into queued edits on the focused editable view.
pub fn handle_ime_events(
    mut ime: MessageReader<Ime>,
    input_focus: Res<InputFocus>,
    mut views: Query<(&mut TextEditQueue, Option<&TextReadWriteMode>), With<TextEditable>>,
) {
    let target = input_focus.get().and_then(|e| views.get_mut(e).ok());
    let Some((mut queue, mode)) = target else {
        // Drain so stale events are not replayed when focus arrives later.
        ime.read().for_each(drop);
        return;
    };
    if mode.copied().unwrap_or_default() != TextReadWriteMode::Editable {
        ime.read().for_each(drop);
        return;
    }
    for event in ime.read() {
        match event {
            Ime::Preedit { value, cursor, .. } => queue.queue_edit(TextEdit::ImeSetCompose {
                value: value.as_str().into(),
                cursor: cursor.map(|(anchor, focus)| PreeditCursor { anchor, focus }),
            }),
            Ime::Commit { value, .. } => queue.queue_edit(TextEdit::ImeCommit {
                value: value.as_str().into(),
            }),
            // Defensively drop any stale composition around enable/disable.
            Ime::Enabled { .. } | Ime::Disabled { .. } => {
                queue.queue_edit(TextEdit::clear_ime_compose());
            }
        }
    }
}

/// Collapses a [`SelectableText`] view's selection to its caret when the view
/// loses focus, as Bevy's `TextInput` does. Without it a view keeps its
/// selection, for a menu or toolbar that takes focus to act on.
///
/// For form fields, and for many selectable views side by side (the messages
/// of a chat), where each would otherwise keep its own highlight.
#[derive(Component, Clone, Copy, Debug, Default, Reflect)]
#[reflect(Component, Default, Debug)]
pub struct CollapseSelectionOnBlur;

type BlurredView = (
    Option<&'static mut TextEditQueue>,
    &'static mut SelectionState,
    Has<CollapseSelectionOnBlur>,
);

/// Cancel composition when a view loses focus, and collapse the selection of
/// a [`CollapseSelectionOnBlur`] view.
///
/// Editable views queue the collapse so it is ordered with their other edits;
/// read-only [`SelectableText`] views have no edit queue and collapse directly.
pub fn on_focus_lost(trigger: On<FocusLost>, mut views: Query<BlurredView, With<SelectableText>>) {
    let Ok((queue, mut selection, collapse)) = views.get_mut(trigger.entity) else {
        return;
    };
    match queue {
        Some(mut queue) => {
            queue.queue_edit(TextEdit::clear_ime_compose());
            if collapse {
                queue.queue_edit(TextEdit::CollapseSelection);
            }
        }
        None => {
            if collapse && selection.selections.iter().any(|s| !s.is_empty()) {
                selection.selections.collapse_all_to_head();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_instanced_text_core::ImePreedit;

    fn app() -> (App, Entity, Entity) {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<InputFocus>()
            .add_message::<Ime>()
            .add_systems(Update, (toggle_window_ime, handle_ime_events).chain());
        let window = app
            .world_mut()
            .spawn((Window::default(), PrimaryWindow))
            .id();
        let view = app.world_mut().spawn(TextEditable::default()).id();
        (app, window, view)
    }

    #[test]
    fn window_ime_follows_focus_without_clobbering_foreign_state() {
        let (mut app, window, view) = app();
        app.update();
        assert!(!app.world().get::<Window>(window).unwrap().ime_enabled);

        app.world_mut()
            .resource_mut::<InputFocus>()
            .set(view, bevy::input_focus::FocusCause::Pressed);
        app.update();
        assert!(app.world().get::<Window>(window).unwrap().ime_enabled);

        app.world_mut().resource_mut::<InputFocus>().clear();
        app.update();
        assert!(!app.world().get::<Window>(window).unwrap().ime_enabled);

        // Something else enabled IME: we must leave it alone.
        app.world_mut()
            .get_mut::<Window>(window)
            .unwrap()
            .ime_enabled = true;
        app.update();
        assert!(app.world().get::<Window>(window).unwrap().ime_enabled);
    }

    #[test]
    fn ime_messages_become_queued_edits_for_the_focused_view_only() {
        let (mut app, window, view) = app();
        app.world_mut()
            .resource_mut::<InputFocus>()
            .set(view, bevy::input_focus::FocusCause::Pressed);
        app.world_mut().write_message(Ime::Preedit {
            window,
            value: "ni".into(),
            cursor: Some((0, 2)),
        });
        app.world_mut().write_message(Ime::Commit {
            window,
            value: "你".into(),
        });
        app.update();
        let queue = app.world().get::<TextEditQueue>(view).unwrap();
        assert_eq!(
            queue.pending(),
            &[
                TextEdit::ImeSetCompose {
                    value: "ni".into(),
                    cursor: Some(PreeditCursor {
                        anchor: 0,
                        focus: 2
                    }),
                },
                TextEdit::ImeCommit {
                    value: "你".into()
                },
            ]
        );
        assert!(app.world().get::<ImePreedit>(view).is_some());

        // No focus: events are drained, nothing queued.
        app.world_mut()
            .get_mut::<TextEditQueue>(view)
            .unwrap()
            .clear();
        app.world_mut().resource_mut::<InputFocus>().clear();
        app.world_mut().write_message(Ime::Commit {
            window,
            value: "x".into(),
        });
        app.update();
        assert!(app.world().get::<TextEditQueue>(view).unwrap().is_empty());
    }

    #[test]
    fn focus_lost_keeps_the_selection_and_cancels_composition() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins).add_observer(on_focus_lost);
        let mut selected = SelectionState::default();
        selected.selections.set_selection(4usize, 1usize);
        let editable = app
            .world_mut()
            .spawn((TextEditable::default(), selected.clone()))
            .id();
        let read_only = app.world_mut().spawn((SelectableText, selected)).id();
        for entity in [editable, read_only] {
            app.world_mut().trigger(FocusLost { entity });
        }
        app.world_mut().flush();

        assert_eq!(
            app.world()
                .get::<TextEditQueue>(editable)
                .unwrap()
                .pending(),
            &[TextEdit::clear_ime_compose()]
        );
        for entity in [editable, read_only] {
            let selection = app.world().get::<SelectionState>(entity).unwrap();
            let primary = selection.selections.primary();
            assert_eq!((primary.head_offset().0, primary.anchor_offset().0), (4, 1));
        }
    }

    #[test]
    fn focus_lost_collapses_marked_editable_and_read_only_selections() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins).add_observer(on_focus_lost);
        let mut selected = SelectionState::default();
        selected.selections.set_selection(4usize, 1usize);
        let editable = app
            .world_mut()
            .spawn((
                TextEditable::default(),
                selected.clone(),
                CollapseSelectionOnBlur,
            ))
            .id();
        let read_only = app
            .world_mut()
            .spawn((SelectableText, selected, CollapseSelectionOnBlur))
            .id();
        for entity in [editable, read_only] {
            app.world_mut().trigger(FocusLost { entity });
        }
        app.world_mut().flush();

        assert_eq!(
            app.world()
                .get::<TextEditQueue>(editable)
                .unwrap()
                .pending(),
            &[TextEdit::clear_ime_compose(), TextEdit::CollapseSelection]
        );
        let primary = app
            .world()
            .get::<SelectionState>(read_only)
            .unwrap()
            .selections
            .primary()
            .clone();
        assert!(primary.is_empty());
        assert_eq!(primary.head_offset().0, 4);
    }

    #[test]
    fn ime_position_tracks_the_caret_in_window_coordinates() {
        use bevy::sprite::BorderRect;
        use bevy::ui::{ComputedNode, ScrollPosition};
        use bevy_instanced_text_core::{
            BufferLine, DisplayLayout, DisplayRow, InstancedText, LayoutRow, SourceByte,
        };

        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<InputFocus>()
            .init_resource::<UiScale>()
            .add_systems(Update, update_ime_position::<String>);
        let window = app
            .world_mut()
            .spawn((Window::default(), PrimaryWindow))
            .id();
        let layout = DisplayLayout {
            total_display_rows: 1,
            visible_rows: 0..1,
            line_height: 20.0,
            char_width: 10.0,
            lines: bevy::platform::sync::Arc::new(vec![LayoutRow {
                display_row: DisplayRow(0),
                buffer_row: BufferLine(0),
                buffer_byte_offset: SourceByte::ZERO,
                is_wrap_continuation: false,
                // As the layout producer places it: inset 2, no vertical scroll.
                y_top: 2.0,
                x_offset: 0.0,
                text: "hello".into(),
                runs: Vec::new(),
                line_bg: None,
                line_height: None,
                shape: None,
                virtual_byte_ranges: Vec::new(),
            }]),
            ..default()
        };
        let mut selection = SelectionState::default();
        selection.selections.set_cursor(2usize);
        let view = app
            .world_mut()
            .spawn((
                InstancedText::<String>::new("hello"),
                TextEditable::default(),
                selection,
                layout,
                ComputedNode {
                    size: Vec2::new(200.0, 100.0),
                    inverse_scale_factor: 1.0,
                    padding: BorderRect {
                        min_inset: Vec2::new(4.0, 2.0),
                        max_inset: Vec2::ZERO,
                    },
                    ..default()
                },
                // Node top-left at (50, 20).
                UiGlobalTransform::from_xy(150.0, 70.0),
                ComputedUiRenderTargetInfo::default(),
                ScrollPosition(Vec2::new(5.0, 0.0)),
            ))
            .id();
        let ime_position = |app: &App| app.world().get::<Window>(window).unwrap().ime_position;

        // Not focused: untouched.
        app.update();
        assert_eq!(ime_position(&app), Vec2::ZERO);

        app.world_mut()
            .resource_mut::<InputFocus>()
            .set(view, bevy::input_focus::FocusCause::Pressed);
        app.update();
        // inset (4, 2) - scroll 5 + caret x 20 -> 19; bottom of the row -> 22.
        assert_eq!(ime_position(&app), Vec2::new(50.0 + 19.0, 20.0 + 22.0));
    }
}
