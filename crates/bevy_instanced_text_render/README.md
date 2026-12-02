# bevy_instanced_text_render

GPU renderer for [`bevy_instanced_text`](https://crates.io/crates/bevy_instanced_text).

`InstancedTextRenderPlugin` builds instanced glyph/decoration batches from the `DisplayLayout` produced by `bevy_instanced_text_core`, keeps them in sync with UI transforms, clips, cameras and visibility, and draws them in the render world. `SelectionRenderPlugin<T>` paints `SelectionState` ranges into `SelectionUnderlays`, drawn above the host's `TextUnderlays`.

Most applications depend on the `bevy_instanced_text` umbrella instead.

## License

MIT OR Apache-2.0

Bevy's own text styling components apply to the whole view as defaults: `TextBackgroundColor`, `Underline` / `UnderlineColor`, `Strikethrough` / `StrikethroughColor` (colors default to the run's text color) and bevy_ui's `TextShadow` (a second glyph pass, with decorations, drawn under the text). A span's `TextStyle::bg` overrides the view background and span decoration flags add to the view's. With `TextCursorStyle::selected_text_color` set, glyphs inside a selection render in that color; only the text batches rebuild when the selection changes. Decoration thickness and position come from the row's line height, not font metrics as in Bevy.
