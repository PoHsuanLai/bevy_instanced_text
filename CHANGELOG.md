# Changelog

## 0.1.3

One behaviour change: a selection now outlasts focus. See Changed.

### Added

- `CollapseSelectionOnBlur`: a view that carries it collapses its selection to the caret when it loses focus, as every view did before.

### Changed

- Views keep their selection when they lose focus, so a context menu or toolbar that takes focus can act on it. An unfocused selection is drawn in `TextCursorStyle::unfocused_selection_color`. Losing focus still cancels an IME composition, and Escape still collapses an editable view's selection. Add `CollapseSelectionOnBlur` to form fields, and to selectable views shown side by side: selecting in one no longer clears the others.

## 0.1.2

Additions for editors built on `TextEditable`; nothing breaks.

### Added

- `apply_visual_motion(selection, edit, content, layout)`: the display-row `Up` / `Down` / `LineStart` / `LineEnd` step for one `Selection`, so an editor with several selections can move each by display row under soft wrap. It returns `None` for other commands or rows outside the layout; fall back to `apply_text_edit` then, and also after an edit until the next layout pass, since a stale layout isn't detected.
- `Selection::preferred_x`: the horizontal position `Up` / `Down` keep, per selection, like the `h_pos` of a parley `Selection`. It is dropped once anything else moves the head.
- `KeepFocusOnEscape`: on a `TextEditable` view, Escape neither collapses the selection nor blurs the view, and keeps bubbling to the app's own handlers.

## 0.1.1

Still targets Bevy 0.20. The minor version tracks Bevy's (0.1 = Bevy 0.20), so this release also carries breaking changes; see Changed and Removed.

### Added

- `TextStyle::underline_color` / `strikethrough_color` (`with_underline_color`, `with_strikethrough_color`): a run's own decorations take their own color, falling back to its `fg`, as a Bevy `TextSpan`'s `UnderlineColor` / `StrikethroughColor` fall back to its `TextColor`. A white run can now carry a red squiggle.
- `TextStyle::font_style: Option<FontStyle>` (`with_font_style`, `is_italic`), mirroring a `TextSpan`'s `TextFont::style`. `None` keeps the view's style; `Some(FontStyle::Normal)` is upright even in an italic view. A synthesized `Oblique(Some(degrees))` leans by that angle. Replaces the `italic` flag.

### Changed

These match Bevy's `Text` and change how existing views look:

- Views wrap to their node's content width unless `TextLayout` uses `LineBreak::NoWrap`, like `Text`. `TextWrap::width` now overrides that width instead of switching wrapping on. Code and log views should add `TextLayout::no_wrap()`.
- `InstancedText` requires `LineHeight::default()` (`RelativeToFont(1.2)`, was 1.5) and `FontHinting::Enabled`, as `Text` does.
- Unwrapped views report their widest line as the UI node's content width, as Bevy's `Text` does, so Bevy's `Scrollbar` gets a horizontal range. A `width: auto` unwrapped view now grows to its widest line.
- `SelectableText` requires `TabIndex`, so selectable and editable views are in Tab order.

### Fixed

- Clicking a selectable or editable view keeps it focused. Bevy's `PointerFocusPlugin` (in `DefaultPlugins`) cleared focus on every press, since only entities with a `TabIndex` accept it.
- A focused editable view keeps the window's IME on next to Bevy's `TextInputPlugin`, which turned it off every frame while no `EditableText` was focused.
- Views clip to their own content box, as Bevy clips an `EditableText`. Rows laid out past the edges and long unwrapped lines no longer draw outside the node.
- The scroll range UI layout sees matches the rows the view draws.
- `TextDecoration::SQUIGGLE` is drawn: a zigzag spanning the run at the underline position, in the run's underline color. It replaces the view's `Underline` on that run. It was accepted but never rendered.

### Removed

- `TextStyle::italic`: use `font_style: Some(FontStyle::Italic)` (`.italic()` still works) and `is_italic()`.
- `font_size_px`, `row_metrics` and `From<FontSize> for FontSizePx`: they resolved `Vw`/`Vh`/`Rem` font sizes against a fixed 1280×720 viewport (for `row_metrics`, the node size) and the default `RemSize`. Use `font_size_px_with` / `resolve_line_height_with` with the view's render-target size and `RemSize`, and `RowMetricsParam` or `row_metrics_with_baseline`. `FALLBACK_VIEWPORT` names the viewport assumed before a view has a render target.

### Known limitations

- Color emoji need a COLRv0 or bitmap (CBDT/sbix) font: Bevy 0.20 does not rasterize COLRv1 fonts such as Fedora's Noto Color Emoji.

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
- Edit constraints: `TextEditable::max_characters`, `allow_newlines` (rejects every Unicode line break) and `TextEditFilter`.
- AccessKit nodes for selectable views; the value is capped at `AccessibleTextSettings::full_text_limit` characters, above which only the visible rows are published.
- `MonoCellWidth` works like `LineHeight`: `Px` or `RelativeToFont` (default `0.6` em).

### Editing

- Caret movement and deletion step over whole grapheme clusters; Up/Down and Home/End follow wrapped display rows and keep the preferred column.
- The caret scrolls into view while typing and moving; dragging a selection past the edge auto-scrolls.
- IME composition text is drawn inline, underlined, at the caret.
- Double-click selects Unicode (UAX #29) words; `expand_semantic` keeps configurable separators for terminal-style selection.
- Pasted and typed `\r\n` and `\r` are normalized to `\n`; CRLF content is hit-tested, selected and copied without splitting the terminator. Tabs advance to tab stops.

### Performance

- One instanced draw call per view, 40-byte instances, buffers with 2x headroom.
- `InstancedText<T>` caches a line index and per-line widths for large contiguous content (such as `String`), patched incrementally by `push_str` and `replace_chars`, so lookups, edits, measurement and selection don't scan the whole document.
- Shape cache: set-associative LRU bounded by entries and bytes; plain ASCII lines are shaped word by word (`GlyphAtlas::set_shape_by_word`), except views with explicit font features or variations.
- Only visible rows are laid out; wrapped row estimates are cached between scrolls.
- Degenerate input is handled: infinite scroll offsets, huge or non-finite sizes and font sizes (clamped to 1000 px) don't panic, hang or over-allocate.

### Known limitations

- `max_characters` counts Unicode scalar values (`char`s), not grapheme clusters, as Bevy's `EditableText` does.
- No right-to-left or bidirectional caret and selection behaviour.
- No undo or redo, as in Bevy 0.20's `EditableText`.
- On a soft wrap inside a word, the caret at the row end is shown at the start of the next row (no caret affinity).
- Content types other than `InstancedText`'s indexed contiguous storage (for example a custom `TextContent`) should provide their own efficient line lookup, such as a rope.
