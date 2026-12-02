//! `SelectAllOnFocus` for editable views, with the semantics of Bevy's text input.
//!
//! The marker is Bevy's own [`SelectAllOnFocus`]. When a view carrying it gains
//! focus:
//!
//! * from the keyboard or programmatically (`FocusCause::Navigated` / `Auto`) all
//!   text is selected right away;
//! * from a pointer press (`FocusCause::Pressed`) the selection is deferred until
//!   the primary button is released and only applied if the selection is still
//!   collapsed then (`SelectAllIfCollapsed`), so a drag-selection is kept.
//!
//! As in Bevy, the release does not have to happen over the same entity.

use bevy::ecs::message::MessageReader;
use bevy::input_focus::{FocusCause, FocusGained, FocusLost, InputFocus};
use bevy::picking::events::{PointerCancel, PointerRelease};
use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;
use bevy::text::TextEdit;
use bevy::ui_widgets::SelectAllOnFocus;

use bevy_instanced_text_core::{TextEditQueue, TextEditable};

/// The view whose pointer-press focus is waiting for the matching release.
#[derive(Resource, Default)]
pub(crate) struct QueuedSelectAll(Option<Entity>);

pub(crate) fn on_focus_select_all(
    focus_gained: On<FocusGained>,
    mut views: Query<(&mut TextEditQueue, Has<SelectAllOnFocus>), With<TextEditable>>,
    mut queued: ResMut<QueuedSelectAll>,
) {
    let target = focus_gained.entity;
    let Ok((mut queue, select_all)) = views.get_mut(target) else {
        return;
    };
    if !select_all {
        return;
    }
    match focus_gained.cause {
        FocusCause::Pressed => queued.0 = Some(target),
        FocusCause::Auto | FocusCause::Navigated => queue.queue_edit(TextEdit::SelectAll),
    }
}

/// The queued view lost focus before the release; it must not be selected later.
pub(crate) fn on_focus_lost_clear_queued(
    focus_lost: On<FocusLost>,
    mut queued: ResMut<QueuedSelectAll>,
) {
    if queued.0 == Some(focus_lost.entity) {
        queued.0 = None;
    }
}

/// The press was cancelled, so no matching release will come.
pub(crate) fn on_pointer_cancel_clear_queued(
    _cancel: On<PointerCancel>,
    mut queued: ResMut<QueuedSelectAll>,
) {
    queued.0 = None;
}

pub(crate) fn apply_queued_select_all(
    mut releases: MessageReader<PointerRelease>,
    mut queued: ResMut<QueuedSelectAll>,
    input_focus: Res<InputFocus>,
    mut views: Query<&mut TextEditQueue, With<SelectAllOnFocus>>,
) {
    let Some(target) = queued.0 else {
        // Nothing waiting; don't let old releases satisfy a later press.
        releases.clear();
        return;
    };
    if input_focus.get() != Some(target) {
        queued.0 = None;
        releases.clear();
        return;
    }
    for release in releases.read() {
        if release.button == PointerButton::Primary
            && let Ok(mut queue) = views.get_mut(target)
        {
            queue.queue_edit(TextEdit::SelectAllIfCollapsed);
            queued.0 = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::input_focus::InputFocus;
    use bevy::picking::backend::HitData;
    use bevy::picking::events::Pointer;
    use bevy::picking::pointer::{Location, PointerId};
    use bevy_instanced_text_core::{InstancedText, SelectionState};

    fn app() -> (App, Entity) {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<InputFocus>()
            .init_resource::<QueuedSelectAll>()
            .add_message::<PointerRelease>()
            .add_observer(on_focus_select_all)
            .add_observer(on_focus_lost_clear_queued)
            .add_observer(on_pointer_cancel_clear_queued)
            .add_systems(Update, apply_queued_select_all);
        let view = app
            .world_mut()
            .spawn((
                InstancedText::<String>::new("hello"),
                TextEditable::default(),
                SelectionState::default(),
                SelectAllOnFocus,
            ))
            .id();
        (app, view)
    }

    fn pending(app: &App, e: Entity) -> Vec<TextEdit> {
        app.world()
            .get::<TextEditQueue>(e)
            .unwrap()
            .pending()
            .to_vec()
    }

    fn focus(app: &mut App, e: Entity, cause: FocusCause) {
        app.world_mut().resource_mut::<InputFocus>().set(e, cause);
        // Focus events are normally produced by Bevy's dispatch system.
        app.world_mut().trigger(FocusGained { entity: e, cause });
    }

    fn release(app: &mut App, e: Entity, button: PointerButton) {
        app.world_mut().write_message(PointerRelease {
            entity: e,
            pointer: Pointer::new(
                PointerId::Mouse,
                Location {
                    target: bevy::camera::NormalizedRenderTarget::None {
                        width: 1,
                        height: 1,
                    },
                    position: Vec2::ZERO,
                },
            ),
            button,
            hit: HitData::new(Entity::PLACEHOLDER, 0.0, None, None),
        });
    }

    #[test]
    fn keyboard_focus_selects_all_immediately() {
        let (mut app, view) = app();
        focus(&mut app, view, FocusCause::Navigated);
        assert_eq!(pending(&app, view), [TextEdit::SelectAll]);
    }

    #[test]
    fn pointer_focus_waits_for_primary_release_and_keeps_drag_selections() {
        let (mut app, view) = app();
        focus(&mut app, view, FocusCause::Pressed);
        app.update();
        assert!(pending(&app, view).is_empty());
        release(&mut app, view, PointerButton::Secondary);
        app.update();
        assert!(pending(&app, view).is_empty());
        release(&mut app, view, PointerButton::Primary);
        app.update();
        // Applied as "if collapsed", so a selection made by dragging survives.
        assert_eq!(pending(&app, view), [TextEdit::SelectAllIfCollapsed]);
        // One-shot: a later release does nothing.
        app.world_mut()
            .get_mut::<TextEditQueue>(view)
            .unwrap()
            .clear();
        release(&mut app, view, PointerButton::Primary);
        app.update();
        assert!(pending(&app, view).is_empty());
    }

    #[test]
    fn losing_focus_drops_the_queued_select_all() {
        let (mut app, view) = app();
        focus(&mut app, view, FocusCause::Pressed);
        app.world_mut().resource_mut::<InputFocus>().clear();
        app.world_mut().trigger(FocusLost { entity: view });
        release(&mut app, view, PointerButton::Primary);
        app.update();
        assert!(pending(&app, view).is_empty());
        // Even when focus returns without a new press, the old one is gone.
        app.world_mut()
            .resource_mut::<InputFocus>()
            .set(view, FocusCause::Pressed);
        release(&mut app, view, PointerButton::Primary);
        app.update();
        assert!(pending(&app, view).is_empty());
    }

    #[test]
    fn unfocused_target_is_not_selected_even_without_focus_lost_event() {
        let (mut app, view) = app();
        focus(&mut app, view, FocusCause::Pressed);
        app.world_mut().resource_mut::<InputFocus>().clear();
        release(&mut app, view, PointerButton::Primary);
        app.update();
        assert!(pending(&app, view).is_empty());
    }

    #[test]
    fn cancelled_press_drops_the_queued_select_all() {
        let (mut app, view) = app();
        focus(&mut app, view, FocusCause::Pressed);
        app.world_mut().trigger(PointerCancel {
            entity: view,
            pointer: Pointer::new(
                PointerId::Mouse,
                Location {
                    target: bevy::camera::NormalizedRenderTarget::None {
                        width: 1,
                        height: 1,
                    },
                    position: Vec2::ZERO,
                },
            ),
            hit: HitData::new(Entity::PLACEHOLDER, 0.0, None, None),
        });
        release(&mut app, view, PointerButton::Primary);
        app.update();
        assert!(pending(&app, view).is_empty());
    }

    #[test]
    fn views_without_the_marker_are_untouched() {
        let (mut app, view) = app();
        app.world_mut()
            .entity_mut(view)
            .remove::<SelectAllOnFocus>();
        focus(&mut app, view, FocusCause::Navigated);
        assert!(pending(&app, view).is_empty());
    }
}
