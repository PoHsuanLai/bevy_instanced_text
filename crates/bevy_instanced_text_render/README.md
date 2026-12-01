# bevy_instanced_text_render

GPU renderer for [`bevy_instanced_text`](https://crates.io/crates/bevy_instanced_text), the counterpart of Bevy's `bevy_ui_render`.

`InstancedTextRenderPlugin` builds instanced glyph/decoration batches from the `DisplayLayout` produced by `bevy_instanced_text_core`, keeps them in sync with UI transforms, clips, cameras and visibility, and draws them in the render world. `SelectionRenderPlugin<T>` paints `SelectionState` ranges into `TextUnderlays`.

Most applications depend on the `bevy_instanced_text` umbrella instead.

## License

MIT OR Apache-2.0
