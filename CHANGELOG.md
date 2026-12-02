# Changelog

## Unreleased

### Changed

- `InstancedText<T>` caches a line index and per-line widths for large contiguous content (such as `String`), so line lookups, edits, measurement and selection no longer scan the whole document. It now implements `TextContent` itself. **Breaking:** its tuple field is private (use `InstancedText::new`, `Deref` and `DerefMut`; `push_str` and `replace_chars` keep the index up to date), and `ReplaceChars<T>` hooks take `&mut InstancedText<T>`.
- `EditableContent::replace_byte_range` lets contiguous content skip `char` to byte conversion.
- The shape cache is a set-associative LRU bounded by bytes as well as entries (`DEFAULT_SHAPE_CACHE_BYTES`, `GlyphAtlas::with_limits`), and ASCII lines are shaped word by word on a miss (`GlyphAtlas::set_shape_by_word`).
- Instance buffers are allocated with 2x headroom and only used bytes are drawn.
- `TextQuadInstance` is packed into 40 bytes (was 80); its fields are no longer public except `position` and `size`, and `TextQuadInstance::new` builds one.

### Fixed

- A view that produces no glyph batches (for example an empty string) is no longer rebuilt every frame, and `GlyphAtlas` is no longer flagged as changed every frame.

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
- `String` content outside `InstancedText` finds a line by scanning for newlines; inside `InstancedText` large documents are indexed.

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
