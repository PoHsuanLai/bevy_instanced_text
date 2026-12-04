//! Editable text demo: soft wrap, caret that follows edits, display-row
//! `Up`/`Down`/`Home`/`End`, IME composition drawn inline, and drag autoscroll.
//!
//! Click into the view and type. The caret is painted by this example from
//! [`caret_position`] with [`caret_overlay`]; the library keeps it in view.
//!
//! Setting `TEXT_EDIT_SCRIPT=<dir>` replays a fixed sequence of edits and IME
//! events without a window, saves screenshots into `<dir>` and exits.

use std::path::PathBuf;

use bevy::input_focus::InputFocus;
use bevy::prelude::*;
use bevy::text::{TextEdit, TextFont};
use bevy::window::Ime;
use bevy_instanced_text::prelude::*;

#[path = "support/headless.rs"]
mod headless;
use headless::HeadlessTarget;

const TEXT: &str = "Bevy is a refreshingly simple data-driven game engine built in Rust. \
It is free and open-source forever, and the soft wrap of this paragraph shows that the \
caret moves by display row rather than by buffer line.\n\
\n\
Short line\n\
A second long paragraph keeps the document taller than the view, so that typing at the \
end scrolls the caret into sight: capable, simple, data focused, modular, fast and \
productive, with a stable-ish release cadence of roughly every three months.\n\
e\u{301}clair with a combining accent\n\
The last line.";

#[derive(Component)]
struct Editor;

#[derive(Resource)]
struct Script {
    dir: PathBuf,
    frame: u32,
}

fn main() {
    let script = std::env::var("TEXT_EDIT_SCRIPT").ok();
    let window = Window {
        title: "Editable text".to_string(),
        resolution: (640, 360).into(),
        ..default()
    };
    let assets = bevy::asset::AssetPlugin {
        file_path: "assets".into(),
        ..default()
    };
    let mut app = App::new();
    if script.is_some() {
        // 640x360 at a scale factor of 2, like a HiDPI window.
        let window = Window {
            resolution: bevy::window::WindowResolution::new(1280, 720)
                .with_scale_factor_override(2.0),
            ..window
        };
        app.add_plugins((
            headless::default_plugins(window).set(assets),
            headless::runner(),
        ));
        headless::create_target(&mut app, UVec2::new(1280, 720), 2.0);
    } else {
        app.add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: Some(window),
                    ..default()
                })
                .set(assets),
        );
    }
    app.add_plugins(InstancedTextPlugins)
        .add_plugins(InstancedTextWidgetsPlugin::<String>::editable())
        .add_systems(Startup, setup)
        .add_systems(
            PostUpdate,
            (tick_blink, draw_caret)
                .chain()
                .after(TextLayoutSystems)
                .before(TextViewRenderSystems),
        );
    if let Some(dir) = script {
        app.insert_resource(Script {
            dir: dir.into(),
            frame: 0,
        })
        .add_systems(Update, run_script);
    }
    app.run();
}

fn setup(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut focus: ResMut<InputFocus>,
    headless: Option<Res<HeadlessTarget>>,
) {
    let mut camera = commands.spawn(Camera2d);
    if let Some(target) = headless {
        camera.insert(target.camera());
    }
    let editor = commands
        .spawn((
            Editor,
            InstancedText::<String>::new(TEXT),
            TextEditable::default(),
            SelectionHighlight::default(),
            TextFont::from_font_size(16.0)
                .with_font(asset_server.load("fonts/FiraMono-Regular.ttf")),
            MonoCellWidth::from_font_size(16.0),
            Node {
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                padding: UiRect::all(Val::Px(20.0)),
                overflow: Overflow::clip(),
                ..default()
            },
        ))
        .id();
    focus.set(editor, bevy::input_focus::FocusCause::Navigated);
}

fn tick_blink(time: Res<Time>, mut views: Query<(&mut CursorBlink, &CursorSettings)>) {
    for (mut blink, settings) in &mut views {
        blink.tick(time.delta(), settings);
    }
}

type CaretView = (
    &'static InstancedText<String>,
    &'static SelectionState,
    &'static ImePreedit,
    &'static DisplayLayout,
    &'static CursorBlink,
    &'static CursorSettings,
    &'static mut TextOverlays,
);

/// Paint the caret of every editable view as a [`TextOverlays`] rect.
fn draw_caret(mut views: Query<CaretView>) {
    for (content, selection, preedit, layout, blink, settings, mut overlays) in &mut views {
        let head = selection.selections.primary().head_offset();
        let caret = blink
            .is_visible()
            .then(|| caret_position(content, layout, head, preedit))
            .flatten()
            .map(|(row, x)| caret_overlay(row, x, settings, Color::WHITE));
        overlays.0.clear();
        overlays.0.extend(caret);
    }
}

fn run_script(
    mut script: ResMut<Script>,
    mut commands: Commands,
    mut ime: MessageWriter<Ime>,
    mut views: Query<&mut TextEditQueue, With<Editor>>,
    window: Single<Entity, With<Window>>,
    target: Res<HeadlessTarget>,
    mut exit: MessageWriter<AppExit>,
) {
    script.frame += 1;
    let Ok(mut queue) = views.single_mut() else {
        return;
    };
    let shot = |commands: &mut Commands, name: &str| {
        target.save_png(commands, script.dir.join(format!("{name}.png")));
    };
    match script.frame {
        20 => shot(&mut commands, "01_start"),
        // Caret to the end, then type: the view must scroll down to it.
        25 => {
            queue.queue_edit(TextEdit::TextEnd(false));
            queue.queue_edit(TextEdit::Insert("\nTyped at the end".into()));
            for _ in 0..6 {
                queue.queue_edit(TextEdit::Insert("\nmore".into()));
            }
        }
        45 => shot(&mut commands, "02_follow_end"),
        // Up by display rows: climbs through the soft-wrapped paragraph.
        50 => {
            for _ in 0..9 {
                queue.queue_edit(TextEdit::Up(false));
            }
        }
        65 => shot(&mut commands, "03_up_rows"),
        // Home / End on a wrapped row, with the selection extended.
        70 => queue.queue_edit(TextEdit::LineStart(false)),
        71 => queue.queue_edit(TextEdit::LineEnd(true)),
        85 => shot(&mut commands, "04_row_edges"),
        90 => {
            queue.queue_edit(TextEdit::CollapseSelection);
            ime.write(Ime::Preedit {
                window: *window,
                value: "compose".into(),
                cursor: Some((3, 3)),
            });
        }
        105 => shot(&mut commands, "05_preedit"),
        110 => {
            ime.write(Ime::Commit {
                window: *window,
                value: "composed".into(),
            });
        }
        125 => shot(&mut commands, "06_commit"),
        135 => {
            exit.write(AppExit::Success);
        }
        _ => {}
    }
}
