# bevy_instanced_text_core

[![crates.io](https://img.shields.io/crates/v/bevy_instanced_text_core.svg)](https://crates.io/crates/bevy_instanced_text_core)
[![docs.rs](https://docs.rs/bevy_instanced_text_core/badge.svg)](https://docs.rs/bevy_instanced_text_core)

Content model, layout, glyph atlas and editing model for [`bevy_instanced_text`](https://crates.io/crates/bevy_instanced_text). No rendering or input.

- `InstancedText<T>`, `DisplayLayout`, styled runs, soft wrap, underlays and overlays.
- `GlyphAtlasPlugin`: shaping through Bevy's `TextPipeline`, honoring `TextFont`, `LetterSpacing` and `FontHinting`.
- Editing: `SelectionState`, `CursorState`, `CharAnchor`, `TextEditQueue`, `TextEditingPlugin<T>`.

Most applications depend on the `bevy_instanced_text` umbrella instead.

## Features

| Feature | Default | Effect |
|---|---|---|
| `serialize` | no | `serde` derives for settings types. |
| `system_clipboard` | no | OS clipboard. |

## License

MIT OR Apache-2.0
