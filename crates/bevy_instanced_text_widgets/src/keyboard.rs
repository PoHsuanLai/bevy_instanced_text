//! Keyboard to [`TextEdit`] mapping for focused [`TextEditable`] views.
//!
//! Mirrors the standard mapping of Bevy's `bevy_ui_widgets` text input, with
//! the modifiers taken from [`TextInteractionBindings`]. Auto-repeat is
//! delegated to the OS: repeated [`KeyboardInput`] events (`repeat == true`)
//! arrive as ordinary `Pressed` events and are handled like the first press, so
//! no repeat timer is needed here.

use bevy::input::ButtonInput;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::input_focus::{FocusedInput, InputFocus};
use bevy::prelude::*;
use bevy::text::TextEdit;

use crate::bindings::{Modifier, TextInteractionBindings};
use bevy_instanced_text_core::{ImePreedit, TextEditQueue, TextEditable};

/// Leaves Escape to the app on a [`TextEditable`] view: the keyboard handler
/// neither collapses the selection nor blurs the view, and the event keeps
/// bubbling. For editors that use Escape to close popups or drop extra
/// cursors.
#[derive(Component, Clone, Copy, Debug, Default, Reflect)]
#[reflect(Component, Default, Debug)]
pub struct KeepFocusOnEscape;

/// Map one keyboard event to the [`TextEdit`] it should trigger, if any.
///
/// Only `Pressed` events map (this includes OS auto-repeat events). Release
/// events and unmapped keys return `None` so they keep propagating.
pub fn key_to_edit(
    input: &KeyboardInput,
    keys: &ButtonInput<Key>,
    bindings: &TextInteractionBindings,
    allow_newlines: bool,
) -> Option<TextEdit> {
    if !input.state.is_pressed() {
        return None;
    }
    let shift = Modifier::Shift.pressed(keys);
    let alt = Modifier::Alt.pressed(keys);
    let cmd = bindings.command_pressed(keys);
    let word = bindings.word_pressed(keys);
    let line = bindings.line_pressed(keys);
    let ctrl_or_super = Modifier::Control.pressed(keys) || Modifier::Super.pressed(keys);

    match &input.logical_key {
        Key::Copy => Some(TextEdit::Copy),
        Key::Cut => Some(TextEdit::Cut),
        Key::Paste => Some(TextEdit::Paste),
        Key::Character(_) if cmd => {
            if bindings.select_all.matches(input) {
                Some(TextEdit::SelectAll)
            } else if bindings.copy.matches(input) {
                Some(TextEdit::Copy)
            } else if bindings.cut.matches(input) {
                Some(TextEdit::Cut)
            } else if bindings.paste.matches(input) {
                Some(TextEdit::Paste)
            } else {
                None
            }
        }
        Key::Backspace if word => Some(TextEdit::BackspaceWord),
        Key::Delete if word => Some(TextEdit::DeleteWord),
        Key::Backspace if !cmd && !alt => Some(TextEdit::Backspace),
        Key::Delete if !cmd && !alt => Some(TextEdit::Delete),
        Key::ArrowLeft if word => Some(TextEdit::WordLeft(shift)),
        Key::ArrowRight if word => Some(TextEdit::WordRight(shift)),
        Key::ArrowLeft if line => Some(TextEdit::HardLineStart(shift)),
        Key::ArrowRight if line => Some(TextEdit::HardLineEnd(shift)),
        Key::ArrowUp if line => Some(TextEdit::TextStart(shift)),
        Key::ArrowDown if line => Some(TextEdit::TextEnd(shift)),
        Key::ArrowLeft => Some(TextEdit::Left(shift)),
        Key::ArrowRight => Some(TextEdit::Right(shift)),
        Key::ArrowUp => Some(TextEdit::Up(shift)),
        Key::ArrowDown => Some(TextEdit::Down(shift)),
        Key::Home if cmd => Some(TextEdit::TextStart(shift)),
        Key::End if cmd => Some(TextEdit::TextEnd(shift)),
        Key::Home => Some(TextEdit::LineStart(shift)),
        Key::End => Some(TextEdit::LineEnd(shift)),
        Key::Escape => Some(TextEdit::CollapseSelection),
        Key::Enter if allow_newlines && !cmd && !alt => Some(TextEdit::Insert("\n".into())),
        Key::Character(_) | Key::Unidentified(_) | Key::Space if !cmd && !alt && !ctrl_or_super => {
            input
                .text
                .as_ref()
                .filter(|t| !t.is_empty())
                .map(|t| TextEdit::Insert(t.clone()))
        }
        _ => None,
    }
}

/// Focused-keyboard observer feeding [`TextEditQueue`] for [`TextEditable`] views.
///
/// While an IME composition is active the keyboard belongs to the IME: the event
/// is consumed without queueing anything. Escape collapses the selection and
/// blurs the view, and keeps bubbling like Bevy's text input; with
/// [`KeepFocusOnEscape`] it only bubbles.
pub fn on_focused_text_edit_keyboard(
    mut trigger: On<FocusedInput<KeyboardInput>>,
    mut views: Query<(
        &mut TextEditQueue,
        &TextEditable,
        &ImePreedit,
        Has<KeepFocusOnEscape>,
    )>,
    keys: Res<ButtonInput<Key>>,
    bindings: Res<TextInteractionBindings>,
    mut input_focus: ResMut<InputFocus>,
) {
    let Ok((mut queue, editable, preedit, keep_focus_on_escape)) =
        views.get_mut(trigger.event().focused_entity)
    else {
        return;
    };
    if preedit.is_composing() {
        trigger.propagate(false);
        return;
    }
    let input = &trigger.event().input;
    let Some(edit) = key_to_edit(input, &keys, &bindings, editable.allow_newlines) else {
        return;
    };
    let is_escape = input.logical_key == Key::Escape;
    if is_escape && keep_focus_on_escape {
        return;
    }
    queue.queue_edit(edit);
    if is_escape {
        input_focus.clear();
    } else {
        trigger.propagate(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::input::ButtonState;
    use bevy::input::keyboard::KeyCode;

    fn event(logical: Key, code: KeyCode, text: Option<&str>, repeat: bool) -> KeyboardInput {
        KeyboardInput {
            key_code: code,
            logical_key: logical,
            state: ButtonState::Pressed,
            text: text.map(Into::into),
            repeat,
            window: Entity::PLACEHOLDER,
        }
    }

    fn keys(held: &[Key]) -> ButtonInput<Key> {
        let mut k = ButtonInput::default();
        for h in held {
            k.press(h.clone());
        }
        k
    }

    #[test]
    fn typing_and_navigation_map_like_bevy() {
        let b = TextInteractionBindings::default();
        let none = keys(&[]);
        let a = event(Key::Character("a".into()), KeyCode::KeyA, Some("a"), false);
        assert_eq!(
            key_to_edit(&a, &none, &b, true),
            Some(TextEdit::Insert("a".into()))
        );
        let left = event(Key::ArrowLeft, KeyCode::ArrowLeft, None, false);
        assert_eq!(
            key_to_edit(&left, &none, &b, true),
            Some(TextEdit::Left(false))
        );
        assert_eq!(
            key_to_edit(&left, &keys(&[Key::Shift]), &b, true),
            Some(TextEdit::Left(true))
        );
        assert_eq!(
            key_to_edit(&left, &keys(&[Key::Control]), &b, true),
            Some(TextEdit::WordLeft(false))
        );
        let enter = event(Key::Enter, KeyCode::Enter, None, false);
        assert_eq!(
            key_to_edit(&enter, &none, &b, true),
            Some(TextEdit::Insert("\n".into()))
        );
        assert_eq!(key_to_edit(&enter, &none, &b, false), None);
    }

    #[test]
    fn command_shortcuts_follow_the_bindings() {
        let mut b = TextInteractionBindings::default();
        let c = event(Key::Character("c".into()), KeyCode::KeyC, Some("c"), false);
        assert_eq!(
            key_to_edit(&c, &keys(&[Key::Control]), &b, true),
            Some(TextEdit::Copy)
        );
        assert_eq!(
            key_to_edit(&c, &keys(&[Key::Super]), &b, true),
            Some(TextEdit::Copy)
        );
        // Rebind: only Alt is the command key now.
        b.command = vec![Modifier::Alt];
        assert_eq!(key_to_edit(&c, &keys(&[Key::Control]), &b, true), None);
        assert_eq!(
            key_to_edit(&c, &keys(&[Key::Alt]), &b, true),
            Some(TextEdit::Copy)
        );
    }

    #[test]
    fn os_auto_repeat_events_are_handled_like_first_presses() {
        let b = TextInteractionBindings::default();
        let first = event(Key::Backspace, KeyCode::Backspace, None, false);
        let repeat = event(Key::Backspace, KeyCode::Backspace, None, true);
        let none = keys(&[]);
        assert_eq!(
            key_to_edit(&first, &none, &b, true),
            Some(TextEdit::Backspace)
        );
        assert_eq!(
            key_to_edit(&repeat, &none, &b, true),
            Some(TextEdit::Backspace)
        );
    }

    #[test]
    fn releases_are_ignored() {
        let b = TextInteractionBindings::default();
        let mut e = event(Key::ArrowLeft, KeyCode::ArrowLeft, None, false);
        e.state = ButtonState::Released;
        assert_eq!(key_to_edit(&e, &keys(&[]), &b, true), None);
    }
}
