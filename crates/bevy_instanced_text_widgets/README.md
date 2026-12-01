# bevy_instanced_text_widgets

Input handling for [`bevy_instanced_text`](https://crates.io/crates/bevy_instanced_text) views, the counterpart of Bevy's `bevy_ui_widgets`: keyboard mapping to `TextEdit` commands, pointer press/drag/multi-click selection, IME, focus and `Cmd/Ctrl+C` copy.

`InstancedTextWidgetsPlugin<T>` (formerly `InstancedTextInteractionPlugin<T>`, kept as a deprecated alias) also adds the core editing plugin for `T`. It depends on `bevy_instanced_text_core` only, not on the renderer.

## Features

| Feature | Effect |
|---|---|
| `system_clipboard` | OS clipboard via `arboard`. |
| `wayland` | Wayland data-control clipboard protocol. |
| `serialize` | `serde` derives for settings types. |

## License

MIT OR Apache-2.0
