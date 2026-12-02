# Changelog

## 0.2.0

First release on crates.io, targeting Bevy 0.20.

### Crates

- `bevy_instanced_text_core`: content model, layout (`DisplayLayout`), CPU glyph atlas and shaping through Bevy's `TextPipeline`, editing model (`TextEditingPlugin<T>`).
- `bevy_instanced_text_render`: instanced-quad renderer (`InstancedTextRenderPlugin`) and selection highlights (`SelectionRenderPlugin<T>`).
- `bevy_instanced_text_widgets`: keyboard, pointer, IME, focus and accessibility (`InstancedTextWidgetsPlugin<T>`).
- `bevy_instanced_text`: umbrella crate with `render` and `widgets` features (both default).

### Bevy interop

- Honors `TextFont` (weight, width, style, features, variations, smoothing), `LetterSpacing`, `FontHinting`, `TextLayout`, `LineHeight` and `TextColor`.
- Decorations: `TextBackgroundColor`, `Underline` / `UnderlineColor`, `Strikethrough` / `StrikethroughColor` with the font's metrics, and bevy_ui's `TextShadow`.
- Editing is driven by `bevy::text::TextEdit`; `TextReadWriteMode`, `TextCursorStyle` (focused / unfocused selection colors, `selection_radius`, `selected_text_color`) and `SelectAllOnFocus` are honored.
- `TextEditApplied` fires after queued edits change a view's text or selection, with the timing of Bevy's `TextEditChange`.
- Edit constraints: `TextEditable::max_characters`, `allow_newlines` and `TextEditFilter`.
- AccessKit nodes for selectable views; the value is capped at `AccessibleTextSettings::full_text_limit` characters, above which only the visible rows are published.
- Caret movement and deletion step over whole grapheme clusters.

### Before 0.2

The Bevy 0.18 version (0.1) was never published; it lives on the `v0.1-bevy0.18` git branch.
