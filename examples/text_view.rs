//! Text View Demo — standalone `InstancedTextPlugins` + `SelectionHighlight`.
//!
//! Demonstrates that `InstancedTextPlugins` renders multi-style text in one
//! instanced draw call, and `InstancedTextWidgetsPlugin::<String>` provides
//! `PointerScroll` wheel scrolling plus opt-in drag selection (`SelectionHighlight`)
//! and `Cmd/Ctrl+C` clipboard copy. Bevy's `TextCursorStyle` styles the
//! selection: translucent fill with rounded corners (`selection_radius`).
//!
//! `DefaultPlugins` supplies the input-focus and picking plugins the interaction plugin
//! relies on (it no longer adds them itself).

use bevy::prelude::*;
use bevy::text::{TextCursorStyle, TextFont};
use bevy_instanced_text::prelude::*;

fn main() {
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: "InstancedTextPlugins Demo — No Editor".to_string(),
                    resolution: (800, 600).into(),
                    ..default()
                }),
                ..default()
            })
            .set(bevy::asset::AssetPlugin {
                file_path: "assets".into(),
                ..default()
            }),
    );

    app.add_plugins(InstancedTextPlugins)
        .add_plugins(InstancedTextWidgetsPlugin::<String>::default())
        .add_systems(Startup, (setup_camera, setup_text_view))
        .run();
}

fn setup_camera(mut commands: Commands) {
    commands.spawn(Camera2d);
}

fn setup_text_view(mut commands: Commands, asset_server: Res<AssetServer>) {
    // Bevy introduction content from https://bevy.org/learn/quick-start/introduction/
    let h1 = Color::srgb(1.0, 1.0, 1.0);
    let h2 = Color::srgb(0.9, 0.75, 0.4);
    let body = Color::srgb(0.82, 0.82, 0.82);
    let bullet_key = Color::srgb(0.4, 0.8, 1.0);
    let dim = Color::srgb(0.55, 0.55, 0.55);
    let warn = Color::srgb(1.0, 0.75, 0.3);

    let lines = vec![
        colored_line("Introduction", h1),
        plain_line(""),
        colored_line(
            "If you came here to learn how to make 2D/3D games, visualizations,",
            body,
        ),
        colored_line(
            "user interfaces, or other graphical applications with Bevy,",
            body,
        ),
        colored_line("this is the right place.", body),
        plain_line(""),
        plain_line(""),
        colored_line("What's a BEVY?", h2),
        plain_line(""),
        colored_line("A bevy is a group of birds!", body),
        plain_line(""),
        colored_line(
            "Bevy is also described as \"a refreshingly simple data-driven",
            body,
        ),
        colored_line(
            "game engine built in Rust.\" It is free and open-source under",
            body,
        ),
        colored_line("the MIT or Apache 2.0 licenses.", body),
        plain_line(""),
        plain_line(""),
        colored_line("Design Goals", h2),
        plain_line(""),
        colored_line("Bevy aims to be:", body),
        plain_line(""),
        multi_segment_line(vec![
            ("  Capable     ", bullet_key),
            ("— Complete 2D and 3D feature set", body),
        ]),
        multi_segment_line(vec![
            ("  Simple      ", bullet_key),
            (
                "— Accessible for newcomers, flexible for advanced users",
                body,
            ),
        ]),
        multi_segment_line(vec![
            ("  Data Focused", bullet_key),
            ("— Entity Component System (ECS) architecture", body),
        ]),
        multi_segment_line(vec![
            ("  Modular     ", bullet_key),
            ("— Use only the components you need", body),
        ]),
        multi_segment_line(vec![
            ("  Fast        ", bullet_key),
            (
                "— Quick app logic with parallel processing capability",
                body,
            ),
        ]),
        multi_segment_line(vec![
            ("  Productive  ", bullet_key),
            ("— Fast compilation times", body),
        ]),
        plain_line(""),
        plain_line(""),
        colored_line("Development Philosophy", h2),
        plain_line(""),
        colored_line(
            "The engine is \"built in the open by volunteers\" using Rust.",
            body,
        ),
        colored_line(
            "The developers emphasize that games represent millions of hours",
            body,
        ),
        colored_line(
            "of human development effort, yet many developers rely on",
            body,
        ),
        colored_line(
            "closed-source commercial engines that take revenue cuts.",
            body,
        ),
        plain_line(""),
        plain_line(""),
        colored_line("Stability Warning", h2),
        plain_line(""),
        colored_line(
            "Important features remain under development and documentation",
            warn,
        ),
        colored_line(
            "may be limited. Breaking API changes occur approximately once",
            warn,
        ),
        colored_line("every 3 months.", warn),
        plain_line(""),
        colored_line(
            "Migration guides are provided, though migrations are not always",
            body,
        ),
        colored_line("straightforward.", body),
        plain_line(""),
        colored_line(
            "The page recommends Godot Engine for production projects",
            dim,
        ),
        colored_line(
            "requiring stability, noting it offers similar open-source",
            dim,
        ),
        colored_line("benefits with greater feature completeness.", dim),
    ];

    let mut full_text = String::new();
    let mut by_line = bevy::platform::collections::HashMap::new();
    for (i, (text, row_spans)) in lines.into_iter().enumerate() {
        if i > 0 {
            full_text.push('\n');
        }
        full_text.push_str(&text);
        if !row_spans.is_empty() {
            by_line.insert(BufferLine::new(i as u32), row_spans);
        }
    }
    let line_styles = LineStyles::new(by_line);

    commands.spawn((
        InstancedText::<String>::new(full_text),
        line_styles,
        SelectionHighlight::default(),
        TextCursorStyle {
            selection_color: Color::srgba(0.26, 0.48, 0.92, 0.45),
            unfocused_selection_color: Color::srgba(0.55, 0.55, 0.6, 0.3),
            selection_radius: 0.3,
            ..default()
        },
        TextFont::from_font_size(16.0).with_font(asset_server.load("fonts/FiraMono-Regular.ttf")),
        MonoFontFaces::default().with_bold(asset_server.load("fonts/FiraMono-Medium.ttf")),
        MonoCellWidth::from_font_size(16.0),
        Node {
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            padding: UiRect::all(Val::Px(16.0)),
            overflow: Overflow::clip(),
            ..default()
        },
    ));
}

fn colored_line(text: &str, color: Color) -> (String, Vec<FormattedSpan>) {
    (
        text.to_string(),
        vec![FormattedSpan::new(text, TextStyle::fg(color))],
    )
}

fn plain_line(text: &str) -> (String, Vec<FormattedSpan>) {
    (text.to_string(), vec![])
}

fn multi_segment_line(segments: Vec<(&str, Color)>) -> (String, Vec<FormattedSpan>) {
    let mut text = String::new();
    let mut spans = Vec::with_capacity(segments.len());
    for (t, c) in segments {
        text.push_str(t);
        spans.push(FormattedSpan::new(t, TextStyle::fg(c)));
    }
    (text, spans)
}
