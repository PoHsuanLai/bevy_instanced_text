# bevy_instanced_text_core

[![crates.io](https://img.shields.io/crates/v/bevy_instanced_text_core.svg)](https://crates.io/crates/bevy_instanced_text_core)
[![docs.rs](https://docs.rs/bevy_instanced_text_core/badge.svg)](https://docs.rs/bevy_instanced_text_core)

Model, layout, CPU glyph atlas and editing model for [`bevy_instanced_text`](https://crates.io/crates/bevy_instanced_text). No `bevy_render`, no `bevy_input`, no `bevy_window`.

- `InstancedText<T>`, `DisplayLayout`, styling, soft wrap, overlays/underlays.
- `GlyphAtlasPlugin` and the CPU glyph atlas (shaping via Bevy's `TextPipeline`).
- Editing model: `SelectionState`, `CursorState`, anchors, `TextEditQueue`, `TextEditingPlugin<T>`, clipboard copy.

Drawing is in `bevy_instanced_text_render`, input handling in `bevy_instanced_text_widgets`. Most applications depend on the `bevy_instanced_text` umbrella instead.

## Features

| Feature | Default | Effect |
|---|---|---|
| `serialize` | no | `serde` derives for the settings types. |

## Font settings

Shaping honors Bevy's own font components on a view: `TextFont` (`weight`,
`width`, `style`, `font_features`, `font_variations`, `font_smoothing`) plus the
separate `LetterSpacing` and `FontHinting` components. Per-span bold/italic
are layered on top (bold raises the weight to at least `FontWeight::BOLD`,
italic forces `FontStyle::Italic`). All of these are part of the shape-cache
key (`ShapeSettings`), and changing them re-shapes the view. `MonoCellWidth`
is the cell pitch, so add letter spacing with `MonoCellWidth::with_letter_spacing`.

## License

MIT OR Apache-2.0
