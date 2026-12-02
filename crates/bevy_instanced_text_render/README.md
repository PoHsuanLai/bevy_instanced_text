# bevy_instanced_text_render

[![crates.io](https://img.shields.io/crates/v/bevy_instanced_text_render.svg)](https://crates.io/crates/bevy_instanced_text_render)
[![docs.rs](https://docs.rs/bevy_instanced_text_render/badge.svg)](https://docs.rs/bevy_instanced_text_render)

GPU renderer for [`bevy_instanced_text`](https://crates.io/crates/bevy_instanced_text).

`InstancedTextRenderPlugin` builds instanced glyph/decoration batches from the `DisplayLayout` produced by `bevy_instanced_text_core`, keeps them in sync with UI transforms, clips, cameras and visibility, and draws them in the render world. `SelectionRenderPlugin<T>` paints `SelectionState` ranges into `SelectionUnderlays`, drawn above the host's `TextUnderlays`.

Bevy's own text styling components apply to the whole view as defaults: `TextBackgroundColor`, `Underline` / `UnderlineColor`, `Strikethrough` / `StrikethroughColor` (colors default to the run's text color) and bevy_ui's `TextShadow` (a second glyph pass, with decorations, drawn under the text). A span's `TextStyle::bg` overrides the view background, span decoration flags add to the view's, and `TextStyle::without_decoration` opts a span out of them; the view's decoration colors apply only to the decorations it adds. With `TextCursorStyle::selected_text_color` set, glyphs inside a selection render in that color; only the text batches rebuild when the selection changes. Underline and strikethrough take their position and thickness from the font, as in Bevy. Color glyphs (emoji) draw untinted, and `selected_text_color` applies to glyphs that lie entirely inside the selection.

Most applications depend on the `bevy_instanced_text` umbrella instead.

## License

MIT OR Apache-2.0
