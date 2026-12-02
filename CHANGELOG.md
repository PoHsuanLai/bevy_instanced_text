# Changelog

## Unreleased

### Fixed

- Layout no longer overflows or aborts on infinite or huge scroll offsets, infinite node heights, or tiny or non-finite line heights; an infinite scroll offset shows the end of the content.
- Font sizes that are NaN, infinite or not positive shape to nothing, and sizes above 1000 px are clamped, instead of hanging or panicking in the rasteriser.
- `\r\n` and lone `\r` line terminators are trimmed consistently (hit-testing, selection, block copy, measurement) and never reach the shaper; other line-break characters inside a row are shaped as blanks of the same byte length.
- `Insert`, `Paste` and `ImeCommit` normalize `\r\n` and `\r` to `\n`, and `allow_newlines: false` rejects every Unicode line break (CR, VT, FF, NEL, U+2028, U+2029).
- A selection left stale by the host shrinking the content no longer makes the first Backspace or Delete a no-op.
- Tabs advance to tab stops (`TAB_WIDTH_CELLS`) when painted, hit-tested, measured and wrapped.
- Double-click selects Unicode (UAX #29) words of any length, via `Selection::expand_word`; `expand_semantic` keeps the configurable escape characters. Word motion and deletion are no longer cut off after 256 characters.
- Grapheme clusters longer than 64 characters move and delete as one unit.
- `CharOffset` arithmetic saturates instead of underflowing.
- Justified rows without a shape measure characters rather than bytes.
- `MonoCellWidth` is now an enum like `LineHeight` (`Px` or `RelativeToFont`, default `RelativeToFont(0.6)`), so the cell pitch follows the view's font size without a sync system.

### Known limitations

- `max_characters` counts Unicode scalar values (`char`s), not grapheme clusters, as Bevy's `EditableText` does.
- No right-to-left or bidirectional caret and selection behaviour: text shapes through Bevy, but caret placement and selection assume left-to-right order.
- No undo or redo, as in Bevy 0.20's `EditableText`.
- `String` content finds a line by scanning for newlines, so a lookup costs O(line index). Large documents should use a rope-backed `TextContent`.

## 0.1.0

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

### Earlier work

An unpublished Bevy 0.18 version lives on the `v0.1-bevy0.18` git branch.
