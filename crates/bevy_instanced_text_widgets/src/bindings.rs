//! Configurable keyboard / modifier bindings for text interaction.
//!
//! Like Bevy's own `text_input`, modifier state is read from the logical-key
//! [`ButtonInput<Key>`] resource (so left/right variants are not distinguished
//! and layouts are respected), and shortcut letters are matched against the
//! logical key with a physical-key fallback for non-ASCII layouts.

use bevy::input::ButtonInput;
use bevy::input::keyboard::{Key, KeyCode, KeyboardInput};
use bevy::prelude::*;

/// A keyboard modifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Reflect)]
#[reflect(Debug, PartialEq, Hash)]
pub enum Modifier {
    /// Either Shift key.
    Shift,
    /// Either Control key.
    Control,
    /// Either Alt key (Option on macOS).
    Alt,
    /// Either Super key (Command on macOS, Windows key elsewhere).
    Super,
}

impl Modifier {
    /// The logical [`Key`] tracked in [`ButtonInput<Key>`] for this modifier.
    pub fn key(self) -> Key {
        match self {
            Modifier::Shift => Key::Shift,
            Modifier::Control => Key::Control,
            Modifier::Alt => Key::Alt,
            Modifier::Super => Key::Super,
        }
    }

    /// Whether this modifier is currently held.
    pub fn pressed(self, keys: &ButtonInput<Key>) -> bool {
        keys.pressed(self.key())
    }
}

/// A character shortcut such as the `C` of Copy.
///
/// Matches the logical key when it is an ASCII character (case-insensitive),
/// and falls back to the physical [`KeyCode`] for non-ASCII layouts, exactly
/// like Bevy's text input does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Reflect)]
#[reflect(Debug, PartialEq)]
pub struct Shortcut {
    /// Expected ASCII character (compared case-insensitively).
    pub character: char,
    /// Physical key used when the active layout does not produce ASCII.
    pub key_code: KeyCode,
}

impl Shortcut {
    /// Build a shortcut from a character and its physical fallback key.
    pub const fn new(character: char, key_code: KeyCode) -> Self {
        Self {
            character,
            key_code,
        }
    }

    /// Whether `input` is this shortcut's key (modifiers are checked separately).
    pub fn matches(&self, input: &KeyboardInput) -> bool {
        match &input.logical_key {
            Key::Character(c) if c.is_ascii() => {
                let mut buf = [0u8; 4];
                c.eq_ignore_ascii_case(self.character.encode_utf8(&mut buf))
            }
            Key::Character(_) => input.key_code == self.key_code,
            _ => false,
        }
    }
}

/// Keybindings used by the pointer and keyboard handlers of this crate.
///
/// Insert your own value to rebind; the [`Default`] reproduces the previous
/// hard-coded behavior (either Control or Super acts as the "command" key).
/// Use [`TextInteractionBindings::platform`] for Bevy's platform convention
/// (Command on macOS, Control elsewhere).
#[derive(Resource, Clone, Debug, PartialEq, Eq, Reflect)]
#[reflect(Resource, Default, Debug, PartialEq)]
pub struct TextInteractionBindings {
    /// Modifiers (any of) that make character shortcuts such as copy apply and
    /// that, on pointer press, only focus the view without starting a selection.
    pub command: Vec<Modifier>,
    /// Modifiers (any of) for word-wise movement and deletion.
    pub word: Vec<Modifier>,
    /// Modifiers (any of) that move to line start/end when combined with
    /// Left/Right, and to text start/end when combined with Up/Down.
    pub line: Vec<Modifier>,
    /// Modifiers (any of) that turn a primary press into a block selection.
    pub block_select: Vec<Modifier>,
    /// Modifiers (any of) that turn vertical wheel scrolling into horizontal.
    pub horizontal_scroll: Vec<Modifier>,
    /// Copy shortcut character (with a `command` modifier).
    pub copy: Shortcut,
    /// Cut shortcut character (with a `command` modifier).
    pub cut: Shortcut,
    /// Paste shortcut character (with a `command` modifier).
    pub paste: Shortcut,
    /// Select-all shortcut character (with a `command` modifier).
    pub select_all: Shortcut,
}

impl Default for TextInteractionBindings {
    fn default() -> Self {
        Self {
            command: vec![Modifier::Control, Modifier::Super],
            word: vec![Modifier::Control, Modifier::Alt],
            line: vec![Modifier::Super],
            block_select: vec![Modifier::Alt],
            horizontal_scroll: vec![Modifier::Shift],
            copy: Shortcut::new('c', KeyCode::KeyC),
            cut: Shortcut::new('x', KeyCode::KeyX),
            paste: Shortcut::new('v', KeyCode::KeyV),
            select_all: Shortcut::new('a', KeyCode::KeyA),
        }
    }
}

impl TextInteractionBindings {
    /// Bevy's platform convention: Command + Option-for-words on macOS,
    /// Control everywhere else.
    pub fn platform() -> Self {
        let mac = cfg!(target_os = "macos");
        Self {
            command: vec![if mac {
                Modifier::Super
            } else {
                Modifier::Control
            }],
            word: vec![if mac {
                Modifier::Alt
            } else {
                Modifier::Control
            }],
            line: if mac { vec![Modifier::Super] } else { vec![] },
            ..Self::default()
        }
    }

    fn any(mods: &[Modifier], keys: &ButtonInput<Key>) -> bool {
        mods.iter().any(|m| m.pressed(keys))
    }

    /// Whether a `command` modifier is held.
    pub fn command_pressed(&self, keys: &ButtonInput<Key>) -> bool {
        Self::any(&self.command, keys)
    }

    /// Whether a `word` modifier is held.
    pub fn word_pressed(&self, keys: &ButtonInput<Key>) -> bool {
        Self::any(&self.word, keys)
    }

    /// Whether a `line` modifier is held.
    pub fn line_pressed(&self, keys: &ButtonInput<Key>) -> bool {
        Self::any(&self.line, keys)
    }

    /// Whether a `block_select` modifier is held.
    pub fn block_select_pressed(&self, keys: &ButtonInput<Key>) -> bool {
        Self::any(&self.block_select, keys)
    }

    /// Whether a `horizontal_scroll` modifier is held.
    pub fn horizontal_scroll_pressed(&self, keys: &ButtonInput<Key>) -> bool {
        Self::any(&self.horizontal_scroll, keys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys_with(held: &[Key]) -> ButtonInput<Key> {
        let mut keys = ButtonInput::<Key>::default();
        for k in held {
            keys.press(k.clone());
        }
        keys
    }

    #[test]
    fn defaults_preserve_previous_hard_coded_behavior() {
        let b = TextInteractionBindings::default();
        // Either Control or Super is "command" (old copy / press-focus behavior).
        assert!(b.command_pressed(&keys_with(&[Key::Control])));
        assert!(b.command_pressed(&keys_with(&[Key::Super])));
        assert!(!b.command_pressed(&keys_with(&[Key::Shift])));
        // Alt = block select, Shift = horizontal scroll.
        assert!(b.block_select_pressed(&keys_with(&[Key::Alt])));
        assert!(b.horizontal_scroll_pressed(&keys_with(&[Key::Shift])));
        assert_eq!(b.copy, Shortcut::new('c', KeyCode::KeyC));
    }

    #[test]
    fn platform_bindings_use_a_single_command_modifier() {
        let b = TextInteractionBindings::platform();
        assert_eq!(b.command.len(), 1);
        let expected = if cfg!(target_os = "macos") {
            Modifier::Super
        } else {
            Modifier::Control
        };
        assert_eq!(b.command, vec![expected]);
    }

    #[test]
    fn rebinding_changes_what_counts_as_pressed() {
        let b = TextInteractionBindings {
            command: vec![Modifier::Alt],
            ..default()
        };
        assert!(b.command_pressed(&keys_with(&[Key::Alt])));
        assert!(!b.command_pressed(&keys_with(&[Key::Control])));
    }

    #[test]
    fn shortcut_matches_ascii_case_insensitively_and_falls_back_to_physical() {
        let s = Shortcut::new('c', KeyCode::KeyC);
        let input = |logical: Key, code: KeyCode| KeyboardInput {
            key_code: code,
            logical_key: logical,
            state: bevy::input::ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        };
        assert!(s.matches(&input(Key::Character("C".into()), KeyCode::KeyC)));
        assert!(!s.matches(&input(Key::Character("d".into()), KeyCode::KeyD)));
        // Non-ASCII layout (e.g. Cyrillic "с"): physical key decides.
        assert!(s.matches(&input(Key::Character("с".into()), KeyCode::KeyC)));
        assert!(!s.matches(&input(Key::Enter, KeyCode::KeyC)));
    }
}
