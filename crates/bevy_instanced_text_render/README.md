# bevy_instanced_text_render

[![crates.io](https://img.shields.io/crates/v/bevy_instanced_text_render.svg)](https://crates.io/crates/bevy_instanced_text_render)
[![docs.rs](https://docs.rs/bevy_instanced_text_render/badge.svg)](https://docs.rs/bevy_instanced_text_render)

GPU renderer for [`bevy_instanced_text`](https://crates.io/crates/bevy_instanced_text).

- `InstancedTextRenderPlugin` draws each view's glyphs and decorations as instanced quads, kept in sync with UI transforms, clipping, cameras and visibility.
- `SelectionRenderPlugin<T>` draws selection highlights from Bevy's `TextCursorStyle`, including `selected_text_color`.
- Honors `TextBackgroundColor`, `Underline`, `Strikethrough` (with their color components) and `TextShadow` on a view; a span can override the background or opt out with `TextStyle::without_decoration`.

Most applications depend on the `bevy_instanced_text` umbrella instead.

## License

MIT OR Apache-2.0
