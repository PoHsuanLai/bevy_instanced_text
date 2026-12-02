# bevy_instanced_text

[![crates.io](https://img.shields.io/crates/v/bevy_instanced_text.svg)](https://crates.io/crates/bevy_instanced_text)
[![docs.rs](https://docs.rs/bevy_instanced_text/badge.svg)](https://docs.rs/bevy_instanced_text)
[![CI](https://github.com/PoHsuanLai/bevy_instanced_text/actions/workflows/ci.yml/badge.svg)](https://github.com/PoHsuanLai/bevy_instanced_text/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](https://github.com/PoHsuanLai/bevy_instanced_text)
[![Bevy](https://img.shields.io/badge/Bevy-0.20-blue)](https://bevyengine.org)

GPU-instanced text rendering for Bevy. Spawn an `InstancedText<T>` on a Bevy UI `Node` and the plugin renders it via one instanced draw call per view.

This is the umbrella crate. It re-exports `bevy_instanced_text_core` (model, layout, CPU atlas, editing model) at the root, `bevy_instanced_text_render` as `render` and `bevy_instanced_text_widgets` (keyboard, pointer, IME) as `widgets`.

## Quick start

```rust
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
                Node {
                    width: Val::Vw(100.0),
                    height: Val::Vh(100.0),
                    ..default()
                },
                TextFont::default(),
            ));
        })
        .run();
}
```

## Key types

| Type | Role |
|---|---|
| `InstancedText<T>` | The content. Generic over any `T: TextContent` — `String` is implemented out of the box for simple labels; downstream crates plug in rope-backed and grid-backed types. Auto-cascades every renderer component a view needs. |
| `TextFont` | Per-entity font handle, size, hinting. Re-exported from `bevy::text`. |
| `MonoFontFaces` | Optional bold/italic/bold-italic faces and font-synthesis policy for one-font-per-style layouts. |
| `LineStyles` | Per-line styled runs (colors, bold, italic, inline backgrounds). Producers write this; the engine reads it. |
| `HiddenLines` | Which buffer lines to skip (e.g. folded regions). |
| `TextWrap` | Optional soft-wrap budget in pixels and continuation indent. |
| `TextUnderlays` / `TextOverlays` | Decoration rectangles (`RowRect`) written by the host each frame. Mutate via `Changed<T>`. |
| `DisplayLayout` | The renderer's immutable per-frame snapshot — shaped lines, glyph positions, computed line height. Read for hit-testing and overlay placement. |
| `ContentMetrics` | Widest shaped line's pixel width, useful for sizing external scroll UI. |

## Scroll

Scroll state is `bevy::ui::ScrollPosition` — write to it to move the viewport; the engine reads it. Smooth scroll, scrollbars, and stick-to-bottom behavior belong in the host.

## Layout production

The engine's `produce_layouts` system walks changed `InstancedText<T>` views each frame, reads optional `HiddenLines` / `LineStyles` / `TextWrap`, shapes the visible window via Bevy's shared text pipeline (`TextPipeline` + `FontAtlasSet`, backed by `parley`), soft-wraps if needed, and writes `DisplayLayout`. Hosts producing styled content write `LineStyles` before `TextLayoutSystems`; the engine reads it within the set.

## Hit-testing and overlay placement

Use `DisplayLayout::buffer_to_display`, `x_at_byte`, and `RowMetricsParam` / `BufferAnchorParam` system params to resolve `(line, LineColumn)` or `char_index` to node-local pixel coordinates — handle soft wrap and folds correctly.

## Plugins

`InstancedTextPlugins` bundles `GlyphAtlasPlugin` + `InstancedTextPlugin` + `InstancedTextRenderPlugin` (with the `render` feature). Input plugins are generic over the content type and added explicitly: `InstancedTextWidgetsPlugin::<String>::default()`. Add constituents individually for fine-grained control. Add one `TextContentPlugin::<T>` per `T: TextContent` you spawn — `InstancedTextPlugin` already registers it for `String`.

`GlyphAtlasPlugin` does not own Bevy's text resources (`TextPipeline`, `FontAtlasSet`, `FontCx`, ...): it requires Bevy's `TextPlugin` (part of `DefaultPlugins`) to be added first and panics with a clear message otherwise. It also creates `SolidQuadTexture` at plugin build time, so `ImagePlugin` must precede it too.

The glyph raster scale follows the `ComputedUiRenderTargetInfo` scale factor of the text views (the maximum among them, since the atlas is shared) rather than the primary window. All atlas maintenance systems live in the public `GlyphAtlasSystems` set, ordered after Bevy's font loading and before `TextLayoutSystems`.

`RowMetrics::pick_row_from_normalized` / `pick_column_from_normalized` take a plain normalized node-space `Vec2` (e.g. `HitData::position.truncate()`), so the core crate has no `bevy_picking` dependency. `RowMetricsParam::get_or_panic` was removed; use `try_get` / `get`.

## Cargo features

| Feature | Default | Effect |
|---|---|---|
| `render` | yes | `bevy_instanced_text_render`: `InstancedTextRenderPlugin`, the shader and the render-world pipeline (`bevy_render`, `bevy_core_pipeline`, `bevy_ui_render`, `bevy_mesh`). Disable for a headless layout/shaping-only build. |
| `widgets` | yes | `bevy_instanced_text_widgets`: `InstancedTextWidgetsPlugin<T>`, keyboard, pointer, IME, focus. |
| `system_clipboard` | no | OS clipboard via `arboard` (implies `widgets`). |
| `wayland` | no | Wayland data-control clipboard protocol (implies `widgets`). |
| `serialize` | no | `serde` derives for the settings types. |

## Bevy compatibility

| `bevy_instanced_text` | Bevy |
|---|---|
| 0.2 | 0.20 |
| 0.1 | 0.18 |

## License

MIT OR Apache-2.0
