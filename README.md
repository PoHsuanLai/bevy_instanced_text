# bevy_instanced_text

[![crates.io](https://img.shields.io/crates/v/bevy_instanced_text.svg)](https://crates.io/crates/bevy_instanced_text)
[![docs.rs](https://docs.rs/bevy_instanced_text/badge.svg)](https://docs.rs/bevy_instanced_text)
[![CI](https://github.com/PoHsuanLai/bevy_instanced_text/actions/workflows/ci.yml/badge.svg)](https://github.com/PoHsuanLai/bevy_instanced_text/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](https://github.com/PoHsuanLai/bevy_instanced_text#license)
[![Bevy](https://img.shields.io/badge/Bevy-0.20-blue)](https://bevyengine.org)

GPU-instanced text rendering for the [Bevy](https://bevyengine.org) game engine, plus the editing model and input layer (selection, clipboard, caret, picking, IME) that sit on top.

It is designed to mirror Bevy UI's `Text` API as closely as possible, so moving a label, log panel, or text-heavy widget over is mostly a one-line swap. You keep spawning a `Node`, you keep using Bevy's own `TextFont` / `TextColor` / `TextLayout` components — only the content component changes. The engine then shapes and draws the whole view in **one instanced GPU draw call** instead of one quad per glyph, which is what makes it scale to editor- and terminal-sized content.

| Crate | What it is |
|---|---|
| **[`bevy_instanced_text`](crates/bevy_instanced_text)** | Umbrella: re-exports the crates below behind the `render` and `widgets` features (both default). Start here. |
| **[`bevy_instanced_text_core`](crates/bevy_instanced_text_core)** | Model, layout, CPU glyph atlas, editing model (`SelectionState`, `TextEditQueue`, clipboard copy). No render, no input. |
| **[`bevy_instanced_text_render`](crates/bevy_instanced_text_render)** | Instanced batch building, the GPU pipeline and selection underlays. |
| **[`bevy_instanced_text_widgets`](crates/bevy_instanced_text_widgets)** | Keyboard, pointer selection, IME and focus handling. Content-agnostic, no rope dependency. |

Downstream crates — rope-backed editor primitives, the full code editor, the terminal widget — live in [bevscode](https://github.com/PoHsuanLai/bevscode).

## Migrating from Bevy UI `Text`

The component that holds the string changes from `Text` to `InstancedText` (a generic `InstancedText<T>`; use `InstancedText<String>` for plain strings). **Everything else stays the same** — you spawn the same `Node`, and you style it with the exact same Bevy components (`TextFont`, `TextColor`, `TextLayout`), because this crate reads Bevy's own components rather than reinventing them.

### A basic label

```diff
  commands.spawn((
-     Text::new("hello world"),
+     InstancedText::<String>::new("hello world"),
      TextFont::from_font_size(16.0),
      TextColor(Color::WHITE),
      Node { width: Val::Px(400.0), height: Val::Px(40.0), ..default() },
  ));
```

`TextContent` is implemented for `String`, so the content swap is a one-line
change. The turbofish `::<String>` names the backing store explicitly at the
spawn site. `TextFont`, `TextColor`, and `Node` are unchanged because the
engine reads Bevy's own components.

The only addition required at the app level is the plugin and a `Camera2d`:

```diff
  App::new()
      .add_plugins(DefaultPlugins)
+     .add_plugins(InstancedTextPlugins)
      .add_systems(Startup, |mut commands: Commands| {
+         commands.spawn(Camera2d);
          commands.spawn((
-             Text::new("hello world"),
+             InstancedText::<String>::new("hello world"),
              TextFont::from_font_size(16.0),
              TextColor(Color::WHITE),
              Node { width: Val::Px(400.0), height: Val::Px(40.0), ..default() },
          ));
      })
      .run();
```

### Side-by-side

**Bevy UI**

```rust
use bevy::prelude::*;

fn setup(mut commands: Commands) {
    commands.spawn((
        Text::new("hello world\nsecond line"),
        TextFont::from_font_size(16.0),
        TextColor(Color::srgb(0.9, 0.9, 0.9)),
        TextLayout::justify(Justify::Center),
        Node { width: Val::Px(400.0), height: Val::Px(80.0), ..default() },
    ));
}
```

**bevy_instanced_text**

```rust
use bevy::prelude::*;
use bevy_instanced_text::prelude::*;

fn setup(mut commands: Commands) {
    commands.spawn((
        InstancedText::<String>::new("hello world\nsecond line"), // ← swap Text → InstancedText
        TextFont::from_font_size(16.0),                 // ← same component
        TextColor(Color::srgb(0.9, 0.9, 0.9)),          // ← same component
        TextLayout::justify(Justify::Center),           // ← same component
        Node { width: Val::Px(400.0), height: Val::Px(80.0), ..default() },
    ));
}
```

## What maps directly, and what's different

| Concern | Bevy UI `Text` | `bevy_instanced_text` | Same? |
|---|---|---|---|
| The string | `Text(String)` | `InstancedText<String>` (any `T: TextContent`) | swap component |
| Font, size, line height | `TextFont` + `LineHeight` | `TextFont` + `LineHeight` | identical |
| Foreground color | `TextColor` | `TextColor` | identical |
| Justify | `TextLayout.justify` | `TextLayout.justify` | identical |
| Line break (`NoWrap`/`WordBoundary`/`AnyCharacter`) | `TextLayout.linebreak` | `TextLayout.linebreak` | honored |
| Auto-inserted style components | `#[require(...)]` | required components | spawn the buffer alone |
| Sizing / padding / `width: auto` | `Node` + intrinsic measure | `Node` + intrinsic measure | equivalent |
| Hit-testing & picking | Bevy UI | Bevy UI | identical |
| Per-run styling | child `TextSpan` entities | `LineStyles` + `FormattedSpan` / `TextStyle` | different model |
| Bold / italic faces | font synthesis | `MonoFontFaces` (optional explicit faces) | different model |
| Draw calls | one quad per glyph | **one instanced call per view** | the whole point |

Wrap width itself comes from the `TextWrap` component (a pixel budget);
`TextLayout.linebreak` then decides how to use it — `NoWrap` disables wrapping
regardless of `TextWrap`, `WordBoundary` breaks at whitespace, `AnyCharacter`
breaks at the exact overflowing glyph.

### The two real differences

**1. Rich / multi-style text uses a run model instead of child entities.**

Bevy UI builds styled text from a tree of child `TextSpan` entities. This crate keeps the whole view in one component and attaches per-line styling as a `LineStyles` map — keyed by `BufferLine` — of styled spans. For hand-authored labels, the `styled_line` / `styled_lines` helpers build both the buffer string and its styling from one source, so the text and the runs can't drift:

```rust
// Bevy UI: child spans
commands.spawn(Text::new("normal ")).with_children(|p| {
    p.spawn((TextSpan::new("bold blue"), TextColor(Color::srgb(0.4, 0.6, 1.0))));
});

// bevy_instanced_text: one entity, text derived from the runs
let (text, styles) = styled_line([
    ("normal ", TextStyle::fg(Color::WHITE)),
    ("bold blue", TextStyle::fg(Color::srgb(0.4, 0.6, 1.0)).with_weight(FontWeight::BOLD)),
])?;
commands.spawn((
    InstancedText::<String>::new(text),   // `text` IS the runs, concatenated
    styles,
    TextFont::from_font_size(16.0),
));
```

`TextStyle::fg(color)` is a foreground-only starter — chain `.italic()`, `.with_bg(..)`, `.with_weight(..)`, etc. Multi-line styling uses `styled_lines([line0_runs, line1_runs, ..])`, joining lines with `\n`.

Under the hood `LineStyles` is a flat `bevy::platform::collections::HashMap<BufferLine, Vec<FormattedSpan>>`; the engine concatenates each line's span texts and computes their byte ranges itself. High-throughput producers (syntax highlighters, terminals) write that map directly via `LineStyles::new` — this flat model is what lets the engine batch a whole document into one draw, with no per-span entities to walk.

**2. You add the plugin and a `Camera2d`.**

Glyphs render as GPU instances through a `Camera2d`. A single `Camera2d` covers a full-window view; split-pane setups give each camera a `Camera::viewport` and tag UI containers or views with `UiTargetCamera` (see the "Multiple cameras" section of the [crate docs](crates/bevy_instanced_text/src/lib.rs)).

For interactive text selection and clipboard copy (via Bevy's `bevy::clipboard::Clipboard`), add `InstancedTextWidgetsPlugin::<T>::default()`, enable the `system_clipboard` feature for OS clipboard access, and tag interactive views with `SelectableText` (or `SelectionHighlight` to automatically render selection backgrounds). Highlights follow Bevy's `TextCursorStyle` when present: `selection_color` while focused, `unfocused_selection_color` otherwise, and `selection_radius` for rounded corners. Highlights cover each row's full line height, so selected lines join without gaps, and a view's selection collapses when it loses focus. Like Bevy, a selected line break extends the highlight past the line end so empty lines stay visible; use `SelectionHighlight::WITHOUT_NEWLINE_MARKER` to turn that off. `TextCursorStyle::selected_text_color` recolors selected glyphs. Bevy's `TextBackgroundColor`, `Underline`, `UnderlineColor`, `Strikethrough`, `StrikethroughColor` and bevy_ui's `TextShadow` on a view act as defaults for all its text: a span's own background wins, a span can opt out with `TextStyle::without_decoration`, and the view's decoration colors apply only to the decorations it adds. Underline and strikethrough take their position and thickness from the font, as in Bevy. Color glyphs (emoji) draw untinted, and `selected_text_color` applies to glyphs that lie entirely inside the selection. Plain `InstancedText<T>` nodes support wheel scrolling without stealing keyboard focus on click.

`InstancedTextWidgetsPlugin` does not add Bevy's `InputFocusPlugin`, `InputDispatchPlugin` or picking plugins (`DefaultPlugins` provides them; with a custom set, add them and enable Bevy's `ui_picking` feature). Modifier keys and the copy/cut/paste/select-all shortcuts are configurable through the `TextInteractionBindings` resource. Editing and IME interoperate with Bevy's own text input: tag a view with `TextEditable`, use `InstancedTextWidgetsPlugin::<T>::editable()` for content types implementing `EditableContent` (implemented for `String`), and drive it with `bevy::text::TextEdit` commands via `TextEditQueue::queue_edit` (focused keyboard input and `Ime` events are mapped for you; auto-repeat comes from the OS). Bevy's `TextCursorStyle` and `TextReadWriteMode` are honored when present. The `wayland` feature only forwards `bevy_clipboard/wayland`, and serde derives on the settings types are behind the `serialize` feature.

## When to reach for this

Use it when text is the workload, not the decoration: code editors, terminals, log viewers, chat transcripts, large data tables, anything that scrolls thousands of glyphs. For a handful of HUD labels, Bevy UI's built-in `Text` is simpler and perfectly fast — this crate earns its keep once glyph counts climb.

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
            Node { width: Val::Vw(100.0), height: Val::Vh(100.0), ..default() },
        ));
    })
    .run();
```

`TextFont`, `TextColor`, and `TextLayout` are auto-inserted with defaults when
you spawn the component, so a bare `InstancedText` renders in the default font —
just like spawning a bare `Text`.

Run the standalone demo: `cargo run -p examples --example text_view`.

## Status

`0.2.0` — API is evolving alongside Bevy releases.

## Bevy compatibility

| `bevy_instanced_text` | Bevy |
|---|---|
| 0.2 | 0.20 |

0.2 is the first release on crates.io. The earlier Bevy 0.18 version lives on the `v0.1-bevy0.18` git branch.

## License

Dual-licensed under MIT or Apache-2.0 at your option.
