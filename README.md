# bevy_instanced_text

[![crates.io](https://img.shields.io/crates/v/bevy_instanced_text.svg)](https://crates.io/crates/bevy_instanced_text)
[![docs.rs](https://docs.rs/bevy_instanced_text/badge.svg)](https://docs.rs/bevy_instanced_text)
[![CI](https://github.com/PoHsuanLai/bevy_instanced_text/actions/workflows/ci.yml/badge.svg)](https://github.com/PoHsuanLai/bevy_instanced_text/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](https://github.com/PoHsuanLai/bevy_instanced_text#license)
[![Bevy](https://img.shields.io/badge/Bevy-0.20-blue)](https://bevyengine.org)

GPU-instanced text rendering for [Bevy](https://bevyengine.org): each view is drawn in **one instanced draw call**, so it scales to editor-, terminal- and log-sized text. Selection, editing, IME and accessibility included.

## Quick start

```rust
use bevy::prelude::*;
use bevy_instanced_text::prelude::*;

App::new()
    .add_plugins(DefaultPlugins)
    .add_plugins(InstancedTextPlugins)
    .add_systems(Startup, |mut commands: Commands| {
        commands.spawn(Camera2d);
        commands.spawn((
            InstancedText::<String>::new("hello world"),
            TextFont::from_font_size(16.0),
            Node { width: Val::Px(400.0), height: Val::Px(40.0), ..default() },
        ));
    })
    .run();
```

Coming from Bevy UI, the swap is one line:

```diff
- Text::new("hello world"),
+ InstancedText::<String>::new("hello world"),
```

Demo: `cargo run -p examples --example text_view`, `cargo run --release -p examples --example stress`.

## Performance

![InstancedText vs Bevy Text: a scrolling 100,000-line code pane and a live log](examples/assets/demo/stress.gif)

| Lines | InstancedText | Bevy `Text` |
|---:|---:|---:|
| 1,000 | 2.96 ms / 338 FPS | 61.5 ms / 16 FPS |
| 10,000 | 5.09 ms / 196 FPS | 541 ms / 2 FPS |
| 100,000 | 2.53 ms / 396 FPS | no frame after 9 min |
| 1,000,000 | 5.50 ms / 182 FPS | not run |

Mean frame time with a scrolling code pane and a log appending 300 lines per frame. Measured on an AMD Ryzen 9 9950X, GeForce RTX 5070 Ti, Linux/Wayland, release build, vsync off, with a loaded machine (load average about 15). InstancedText shapes only the visible rows, while Bevy `Text` lays out the whole block, so this shows how each scales with document size rather than like-for-like shaping work. Reproduce with `STRESS_BENCH=1 cargo run --release -p examples --example stress`.

## Crates

| Crate | Contents |
|---|---|
| [`bevy_instanced_text`](crates/bevy_instanced_text) | Umbrella; `render` and `widgets` features (default). Start here. |
| [`bevy_instanced_text_core`](crates/bevy_instanced_text_core) | Content model, layout, glyph atlas, editing model. |
| [`bevy_instanced_text_render`](crates/bevy_instanced_text_render) | Instanced renderer and selection highlights. |
| [`bevy_instanced_text_widgets`](crates/bevy_instanced_text_widgets) | Keyboard, pointer, IME, focus and accessibility. |

## Compared with Bevy UI `Text`

| | Bevy UI `Text` | `bevy_instanced_text` |
|---|---|---|
| Content | `Text(String)` | `InstancedText<T>` (any `T: TextContent`) |
| Font, color, justify, line break, line height | `TextFont`, `TextColor`, `TextLayout`, `LineHeight` | same components |
| Styled runs | child `TextSpan` entities | `LineStyles` on the same entity |
| Draw calls | one quad per glyph | one instanced call per view |

Styled text uses runs instead of child entities. `styled_line` builds the string and its styling from one source:

```rust
let (text, styles) = styled_line([
    ("normal ", TextStyle::fg(Color::WHITE)),
    ("bold blue", TextStyle::fg(Color::srgb(0.4, 0.6, 1.0)).with_weight(FontWeight::BOLD)),
])?;
commands.spawn((InstancedText::<String>::new(text), styles, TextFont::from_font_size(16.0)));
```

Highlighters and terminals can write `LineStyles` directly.

## Features

- **Bevy styling:** `TextFont` (weight, width, style, features, variations), `LetterSpacing`, `FontHinting`, `TextBackgroundColor`, `Underline`, `Strikethrough` and `TextShadow`.
- **Selection:** `SelectableText` / `SelectionHighlight`, styled by Bevy's `TextCursorStyle`, with copy via Bevy's clipboard (`system_clipboard` feature for the OS clipboard).
- **Editing:** `TextEditable` views take `bevy::text::TextEdit` commands, with keyboard and IME input mapped for you, plus `TextReadWriteMode`, `SelectAllOnFocus`, `max_characters` and `TextEditFilter`.
- **Accessibility:** AccessKit nodes for every selectable view.

Add `InstancedTextWidgetsPlugin::<T>::default()` for selection and input; it relies on the focus and picking plugins in `DefaultPlugins`. See the [docs](https://docs.rs/bevy_instanced_text) for multiple cameras, custom content types and configuration.

## When to use it

When text is the workload: code editors, terminals, log viewers, chat transcripts, large tables. For a few HUD labels, Bevy's `Text` is simpler.

## Bevy compatibility

| `bevy_instanced_text` | Bevy |
|---|---|
| 0.1 | 0.20 |

An unpublished Bevy 0.18 version lives on the `v0.1-bevy0.18` branch.

## Known limitations

- `max_characters` counts Unicode scalar values (`char`s), not grapheme clusters, as Bevy's `EditableText` does.
- No right-to-left or bidirectional caret and selection behaviour: text shapes through Bevy, but caret placement and selection assume left-to-right order.
- No undo or redo, as in Bevy 0.20's `EditableText`.
- `String` content finds a line by scanning for newlines, so a lookup costs O(line index). Large documents should use a rope-backed `TextContent`.

## License

MIT or Apache-2.0, at your option.
