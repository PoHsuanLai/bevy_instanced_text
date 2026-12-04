# bevy_instanced_text

[![crates.io](https://img.shields.io/crates/v/bevy_instanced_text.svg)](https://crates.io/crates/bevy_instanced_text)
[![docs.rs](https://docs.rs/bevy_instanced_text/badge.svg)](https://docs.rs/bevy_instanced_text)
[![CI](https://github.com/PoHsuanLai/bevy_instanced_text/actions/workflows/ci.yml/badge.svg)](https://github.com/PoHsuanLai/bevy_instanced_text/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](https://github.com/PoHsuanLai/bevy_instanced_text#license)
[![Bevy](https://img.shields.io/badge/Bevy-0.20-blue)](https://bevyengine.org)

GPU-instanced text rendering for [Bevy](https://bevyengine.org). Each text view is one instanced draw call, so editors, terminals and log viewers stay fast at any document size.

https://github.com/user-attachments/assets/08084b48-ad22-4aed-807e-ca3e66f23cf1

## Features

- Drop-in for Bevy UI `Text`: same `Node`, `TextFont`, `TextColor` and `TextLayout`
- Bevy text styling: weight, italics, letter spacing, backgrounds, underline, strikethrough, shadows
- Selection, copy and editing through Bevy's `TextEdit`, with IME and accessibility
- Only visible rows are shaped: frame time stays flat from 1,000 to 1,000,000 lines

## Usage

```rust
use bevy::prelude::*;
use bevy_instanced_text::prelude::*;

App::new()
    .add_plugins((DefaultPlugins, InstancedTextPlugins))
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

### Coming from Bevy `Text`

```diff
  commands.spawn((
-     Text::new("hello world"),
+     InstancedText::<String>::new("hello world"),
      TextFont::from_font_size(16.0),
      Node { width: Val::Px(400.0), ..default() },
  ));
```

Styled runs live on the same entity instead of child `TextSpan`s:

```diff
  let blue = Color::srgb(0.4, 0.6, 1.0);
- commands.spawn(Text::new("normal ")).with_children(|p| {
-     p.spawn((TextSpan::new("bold blue"), TextColor(blue), TextFont { weight: FontWeight::BOLD, ..default() }));
- });
+ let (text, styles) = styled_line([
+     ("normal ", TextStyle::fg(Color::WHITE)),
+     ("bold blue", TextStyle::fg(blue).with_weight(FontWeight::BOLD)),
+ ])?;
+ commands.spawn((InstancedText::<String>::new(text), styles));
```

For selection and editing, add `InstancedTextWidgetsPlugin::<String>::editable()` and tag the view with `TextEditable`.

## Performance

| Lines | `bevy_instanced_text` | Bevy `Text` |
|---:|---:|---:|
| 1,000 | 2.3 ms | 58 ms |
| 10,000 | 2.3 ms | 534 ms |
| 1,000,000 | 2.5 ms | – |

Frame time for the `stress` example (scrolling code plus a live log), Ryzen 9 9950X and RTX 5070 Ti.

## Examples

```sh
cargo run -p examples --example text_view
cargo run -p examples --example text_edit
cargo run --release -p examples --example stress
```

## Bevy compatibility

| `bevy_instanced_text` | Bevy |
|---|---|
| 0.1 | 0.20 |

## Limitations

- No right-to-left caret or selection
- No undo/redo (as in Bevy 0.20)
- Color emoji need a COLRv0 or bitmap font: Bevy 0.20 does not draw COLRv1 fonts such as Fedora's Noto Color Emoji

## License

MIT or Apache-2.0, at your option.
