# bevy_instanced_text_widgets

[![crates.io](https://img.shields.io/crates/v/bevy_instanced_text_widgets.svg)](https://crates.io/crates/bevy_instanced_text_widgets)
[![docs.rs](https://docs.rs/bevy_instanced_text_widgets/badge.svg)](https://docs.rs/bevy_instanced_text_widgets)

Input for [`bevy_instanced_text`](https://crates.io/crates/bevy_instanced_text) views: keyboard to `TextEdit` commands, pointer and multi-click selection, IME, focus, copy and accessibility. `InstancedTextWidgetsPlugin<T>` also adds the core editing plugin for `T`.

- `TextEditApplied` fires once per frame on a view whose text or selection changed.
- `TextEditable { allow_newlines, max_characters }` and `TextEditFilter` reject disallowed insertions whole.
- Bevy's `SelectAllOnFocus` and `TextReadWriteMode` are honored.
- Each selectable view gets an `AccessibilityNode`; text beyond `AccessibleTextSettings::full_text_limit` (16 Ki chars) publishes only the visible rows.

## Features

| Feature | Effect |
|---|---|
| `system_clipboard` | OS clipboard. |
| `wayland` | Wayland clipboard protocol. |
| `serialize` | `serde` derives for settings types. |

## License

MIT OR Apache-2.0
