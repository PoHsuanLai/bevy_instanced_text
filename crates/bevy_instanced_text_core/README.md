# bevy_instanced_text_core

Model, layout, CPU glyph atlas and editing model for [`bevy_instanced_text`](https://crates.io/crates/bevy_instanced_text). It mirrors Bevy's `bevy_text`: no `bevy_render`, no `bevy_input`, no `bevy_window`.

- `InstancedText<T>`, `DisplayLayout`, styling, soft wrap, overlays/underlays.
- `GlyphAtlasPlugin` and the CPU glyph atlas (shaping via Bevy's `TextPipeline`).
- Editing model: `SelectionState`, `CursorState`, anchors, `TextEditQueue`, `TextEditingPlugin<T>`, clipboard copy.

Drawing is in `bevy_instanced_text_render`, input handling in `bevy_instanced_text_widgets`. Most applications depend on the `bevy_instanced_text` umbrella instead.

## Features

| Feature | Default | Effect |
|---|---|---|
| `serialize` | no | `serde` derives for the settings types. |

## License

MIT OR Apache-2.0
