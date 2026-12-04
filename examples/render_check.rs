//! Render a fixed scene exercising every quad kind (glyphs, background bands,
//! rounded backgrounds, underline, strikethrough, squiggle in the run's own
//! color, shadow, italic skew, selection with rounded corners, color emoji)
//! and save a screenshot, to compare renderer changes before and after.
//!
//! ```text
//! BEVY_ASSET_ROOT=examples cargo run --release -p examples \
//!     --example render_check -- target/shots/after.png
//! ```
//!
//! The emoji line needs a color emoji font Bevy can rasterize: COLRv0 or
//! bitmap (CBDT/sbix), not COLRv1. Set `EMOJI_FONT` to its path; the line is
//! skipped when no font is found. Renders without a display (see `support/headless.rs`).

use bevy::app::AppExit;
use bevy::prelude::*;
use bevy::text::{FontWeight, TextCursorStyle};
use bevy::ui::widget::TextShadow;
use bevy::window::WindowResolution;
use bevy_instanced_text::prelude::*;

#[path = "support/headless.rs"]
mod headless;
use headless::HeadlessTarget;

/// Tried when `EMOJI_FONT` is unset. Fedora's Noto Color Emoji is COLRv1,
/// which Bevy 0.20 doesn't rasterize, so it is not listed.
const EMOJI_FONTS: &[&str] = &[
    "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
    "/usr/share/fonts/noto/NotoColorEmoji.ttf",
    "/System/Library/Fonts/Apple Color Emoji.ttc",
];

#[derive(Resource)]
struct Shot {
    path: String,
    frame: u32,
}

fn main() {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "target/shots/render_check.png".into());
    let mut app = App::new();
    app.add_plugins((
        headless::default_plugins(Window {
            resolution: WindowResolution::new(1600, 900).with_scale_factor_override(2.0),
            ..default()
        })
        .set(bevy::asset::AssetPlugin {
            file_path: "assets".into(),
            ..default()
        }),
        headless::runner(),
    ));
    headless::create_target(&mut app, UVec2::new(1600, 900), 2.0);
    app.add_plugins(InstancedTextPlugins)
        .insert_resource(Shot { path, frame: 0 })
        .add_systems(Startup, setup)
        .add_systems(Update, capture)
        .run();
}

fn setup(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut fonts: ResMut<Assets<Font>>,
    target: Res<HeadlessTarget>,
) {
    commands.spawn((Camera2d, target.camera()));
    let emoji = std::env::var("EMOJI_FONT")
        .ok()
        .into_iter()
        .chain(EMOJI_FONTS.iter().map(|p| p.to_string()))
        .find_map(|path| std::fs::read(path).ok())
        .map(|bytes| fonts.add(Font::from_bytes(bytes)));

    let plain = Color::srgb(0.85, 0.85, 0.85);
    let mut lines: Vec<Vec<(String, TextStyle)>> = vec![
        vec![
            ("plain ".into(), TextStyle::fg(plain)),
            (
                "bold ".into(),
                TextStyle::fg(Color::srgb(1.0, 0.8, 0.3)).with_weight(FontWeight::BOLD),
            ),
            (
                "italic ".into(),
                TextStyle::fg(Color::srgb(0.5, 0.9, 0.6)).with_skew(0.21),
            ),
            (
                "underline ".into(),
                TextStyle::fg(plain).with_decoration(TextDecoration::UNDERLINE),
            ),
            (
                "strike ".into(),
                TextStyle::fg(plain).with_decoration(TextDecoration::STRIKETHROUGH),
            ),
            (
                "squiggle".into(),
                TextStyle::fg(Color::srgb(1.0, 0.4, 0.4)).with_decoration(TextDecoration::SQUIGGLE),
            ),
        ],
        vec![
            (
                " rounded background ".into(),
                TextStyle::fg(Color::BLACK)
                    .with_bg(Color::srgb(0.9, 0.7, 0.2))
                    .with_corner_radius(5.0),
            ),
            (" then ".into(), TextStyle::fg(plain)),
            (
                " translucent ".into(),
                TextStyle::fg(Color::WHITE).with_bg(Color::srgba(0.2, 0.4, 1.0, 0.5)),
            ),
        ],
        vec![(
            "Selection with rounded corners spans several rows below.".into(),
            TextStyle::fg(plain),
        )],
        vec![(
            "second selected row, longer than the first one above it".into(),
            TextStyle::fg(plain),
        )],
        vec![
            ("third row ".into(), TextStyle::fg(plain)),
            (
                "red squiggle".into(),
                TextStyle::fg(plain)
                    .with_decoration(TextDecoration::SQUIGGLE)
                    .with_underline_color(Color::srgb(1.0, 0.2, 0.2)),
            ),
        ],
        vec![(
            "Heading scale".into(),
            TextStyle::fg(Color::srgb(0.6, 0.8, 1.0)).with_scale(1.6),
        )],
    ];
    if let Some(font) = &emoji {
        lines.push(vec![
            ("emoji: ".into(), TextStyle::fg(plain)),
            (
                "😀🚀🎨".into(),
                TextStyle::fg(Color::WHITE).with_font(font.clone()),
            ),
        ]);
    }

    let mut text = String::new();
    let mut styles = bevy::platform::collections::HashMap::new();
    for (i, spans) in lines.into_iter().enumerate() {
        if i > 0 {
            text.push('\n');
        }
        let spans: Vec<FormattedSpan> = spans
            .into_iter()
            .map(|(t, s)| {
                text.push_str(&t);
                FormattedSpan::new(t, s)
            })
            .collect();
        styles.insert(BufferLine::new(i as u32), spans);
    }
    let selection_start = text.find("Selection").unwrap_or(0);
    let selection_end = text.find("third row").map_or(0, |i| i + 5);
    let mut selection = SelectionState::default();
    selection.selections.set_selection(
        text[..selection_end].chars().count(),
        text[..selection_start].chars().count(),
    );

    commands.spawn((
        InstancedText::<String>::new(text),
        TextLayout::no_wrap(),
        LineStyles::new(styles),
        SelectionHighlight::default(),
        selection,
        TextCursorStyle {
            selection_color: Color::srgba(0.26, 0.48, 0.92, 0.5),
            unfocused_selection_color: Color::srgba(0.26, 0.48, 0.92, 0.5),
            selection_radius: 0.35,
            ..default()
        },
        TextShadow {
            offset: Vec2::new(2.0, 2.0),
            color: Color::srgba(0.0, 0.0, 0.0, 0.6),
        },
        TextFont::from_font_size(28.0).with_font(asset_server.load("fonts/FiraMono-Regular.ttf")),
        MonoFontFaces::default().with_bold(asset_server.load("fonts/FiraMono-Medium.ttf")),
        Node {
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            padding: UiRect::all(Val::Px(24.0)),
            ..default()
        },
    ));
}

fn capture(
    mut commands: Commands,
    mut shot: ResMut<Shot>,
    target: Res<HeadlessTarget>,
    mut exit: MessageWriter<AppExit>,
) {
    shot.frame += 1;
    if shot.frame == 400 {
        target.save_png(&mut commands, shot.path.clone());
    }
    if shot.frame == 460 {
        exit.write(AppExit::Success);
    }
}
