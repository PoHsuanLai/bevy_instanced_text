# bevy_instanced_text

[![crates.io](https://img.shields.io/crates/v/bevy_instanced_text.svg)](https://crates.io/crates/bevy_instanced_text)
[![docs.rs](https://docs.rs/bevy_instanced_text/badge.svg)](https://docs.rs/bevy_instanced_text)
[![CI](https://github.com/PoHsuanLai/bevy_instanced_text/actions/workflows/ci.yml/badge.svg)](https://github.com/PoHsuanLai/bevy_instanced_text/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](https://github.com/PoHsuanLai/bevy_instanced_text)
[![Bevy](https://img.shields.io/badge/Bevy-0.20-blue)](https://bevyengine.org)

GPU-instanced text rendering for Bevy: each `InstancedText<T>` view on a UI `Node` is drawn in one instanced draw call. This umbrella crate re-exports [`bevy_instanced_text_core`](https://crates.io/crates/bevy_instanced_text_core) at the root, plus the `render` and `widgets` crates behind features.

[![A 100,000-line syntax-highlighted view and a live log at about 370 FPS (click for the video)](https://raw.githubusercontent.com/PoHsuanLai/bevy_instanced_text/main/examples/assets/demo/stress.png)](https://github.com/user-attachments/assets/08084b48-ad22-4aed-807e-ca3e66f23cf1)

## Quick start

```rust,no_run
use bevy::prelude::*;
use bevy_instanced_text::prelude::*;

fn main() {
    App::new()
        .add_plugins(DefaultPlugins)
        .add_plugins(InstancedTextPlugins)
        .add_systems(Startup, |mut commands: Commands| {
            commands.spawn(Camera2d);
            commands.spawn((
                InstancedText::<String>::new("hello world"),
                TextFont::from_font_size(16.0),
                Node { width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() },
            ));
        })
        .run();
}
```

## Key types

| Type | Role |
|---|---|
| `InstancedText<T>` | The content, for any `T: TextContent` (`String` built in). |
| `LineStyles` | Per-line styled runs: colors, weight, italic, backgrounds, decorations. |
| `MonoFontFaces` | Optional bold / italic faces and synthesis policy. |
| `HiddenLines` | Buffer lines to skip, e.g. folded regions. |
| `TextWrap` | Soft-wrap width and continuation indent. |
| `TextUnderlays` / `TextOverlays` | Rectangles drawn under / over the glyphs. |
| `DisplayLayout` | The shaped, laid-out rows; use it for hit-testing and overlay placement. |

Scrolling uses Bevy's `ScrollPosition`.

## Plugins

`InstancedTextPlugins` adds the atlas, layout and (with `render`) renderer plugins; it needs `DefaultPlugins` (or at least `TextPlugin` and `ImagePlugin`). Add `InstancedTextWidgetsPlugin::<T>::default()` for selection and input, and one `TextContentPlugin::<T>` per content type other than `String`.

## Cargo features

| Feature | Default | Effect |
|---|---|---|
| `render` | yes | The GPU renderer. Disable for layout-only builds. |
| `widgets` | yes | Keyboard, pointer, IME, focus and accessibility. |
| `system_clipboard` | no | OS clipboard (implies `widgets`). |
| `wayland` | no | Wayland clipboard protocol (implies `widgets`). |
| `serialize` | no | `serde` derives for settings types. |

## Bevy compatibility

| `bevy_instanced_text` | Bevy |
|---|---|
| 0.1 | 0.20 |

## License

MIT OR Apache-2.0
