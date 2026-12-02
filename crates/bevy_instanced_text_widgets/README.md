# bevy_instanced_text_widgets

[![crates.io](https://img.shields.io/crates/v/bevy_instanced_text_widgets.svg)](https://crates.io/crates/bevy_instanced_text_widgets)
[![docs.rs](https://docs.rs/bevy_instanced_text_widgets/badge.svg)](https://docs.rs/bevy_instanced_text_widgets)

Input handling for [`bevy_instanced_text`](https://crates.io/crates/bevy_instanced_text) views: keyboard mapping to `TextEdit` commands, pointer press/drag/multi-click selection, IME, focus and `Cmd/Ctrl+C` copy.

`InstancedTextWidgetsPlugin<T>` also adds the core editing plugin for `T`. It depends on `bevy_instanced_text_core` only, not on the renderer.

## Features

| Feature | Effect |
|---|---|
| `system_clipboard` | OS clipboard via `arboard`. |
| `wayland` | Wayland data-control clipboard protocol. |
| `serialize` | `serde` derives for settings types. |

## Editing events, constraints and accessibility

- `TextEditApplied` (core, an `EntityEvent`) fires once per view per frame when queued edits changed the text or the selection (cursor moves included, as in Bevy).
- `TextEditable { allow_newlines, max_characters }` and the `TextEditFilter` component are enforced for typed, pasted and IME-committed text; rejected insertions are ignored whole, like Bevy's `EditableText`.
- Bevy's `SelectAllOnFocus` works on editable views: keyboard focus selects all at once, pointer focus selects on primary release unless a drag already made a selection.
- `CursorSettings::blink_period` (default 1s, as in Bevy's `EditableText`) sets the blink cycle.
- Every selectable or editable view carries a `bevy::a11y::AccessibilityNode` (role, value, read-only). The value is the full text up to `AccessibleTextSettings::full_text_limit` characters (`FULL_TEXT_LIMIT`, 16 Ki); beyond that only the rows in `DisplayLayout` are published. The node is rewritten only when the value or read-only flag changes. No text selection is published, as in Bevy's text input.

## License

MIT OR Apache-2.0
