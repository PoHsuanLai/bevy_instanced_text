//! Frame-time scenarios for profiling text views.
//!
//! Run one scenario per process (release, windowed):
//!
//! ```text
//! cargo run --release -p examples --example perf_scenarios -- scroll
//! PERF_SCENARIO=typing cargo run --release -p examples --example perf_scenarios
//! ```
//!
//! Scenarios: `idle`, `scroll`, `scroll_wrap`, `scroll_dense` and `typing_dense`
//! (6 px font: ~200 rows of ~100 glyphs), `append`, `typing`,
//! `labels_static`, `labels_changing`, `bevy_labels_static`,
//! `bevy_labels_changing`, `select_all_idle`, `select_all_scroll`,
//! `select_head_move`. Prints mean / p50 / p95 frame time in milliseconds
//! after a warmup. The window is 2560x1440 physical (1280x720 logical at 2x), no
//! vsync. When running the binary directly, set `BEVY_ASSET_ROOT` to the
//! `examples` directory so the fonts are found.

use std::time::Instant;

use bevy::app::AppExit;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::text::{TextCursorStyle, TextEdit};
use bevy::window::{PresentMode, WindowResolution};
use bevy_instanced_text::prelude::*;

const WARMUP_FRAMES: usize = 40;
const MEASURED_FRAMES: usize = 300;
const DOC_LINES: usize = 100_000;
const LABELS: usize = 500;
const FONT_SIZE: f32 = 16.0;
const LINE_HEIGHT: f32 = FONT_SIZE * 1.5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Scenario {
    Idle,
    Scroll,
    ScrollWrap,
    ScrollDense,
    TypingDense,
    Append,
    Typing,
    LabelsStatic,
    LabelsChanging,
    BevyLabelsStatic,
    BevyLabelsChanging,
    SelectAllIdle,
    SelectAllScroll,
    SelectHeadMove,
}

impl Scenario {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "idle" => Self::Idle,
            "scroll" => Self::Scroll,
            "scroll_wrap" => Self::ScrollWrap,
            "scroll_dense" => Self::ScrollDense,
            "typing_dense" => Self::TypingDense,
            "append" => Self::Append,
            "typing" => Self::Typing,
            "labels_static" => Self::LabelsStatic,
            "labels_changing" => Self::LabelsChanging,
            "bevy_labels_static" => Self::BevyLabelsStatic,
            "bevy_labels_changing" => Self::BevyLabelsChanging,
            "select_all_idle" => Self::SelectAllIdle,
            "select_all_scroll" => Self::SelectAllScroll,
            "select_head_move" => Self::SelectHeadMove,
            _ => return None,
        })
    }

    fn is_label_scene(self) -> bool {
        matches!(
            self,
            Self::LabelsStatic
                | Self::LabelsChanging
                | Self::BevyLabelsStatic
                | Self::BevyLabelsChanging
        )
    }
}

#[derive(Resource)]
struct Bench {
    scenario: Scenario,
    frame: usize,
    last: Option<Instant>,
    samples_ms: Vec<f64>,
    cpu_at_start: f64,
    doc_chars: usize,
}

#[derive(Component)]
struct Doc;

#[derive(Component)]
struct Label(usize);

type DocRow = (
    &'static mut InstancedText<String>,
    &'static mut ScrollPosition,
    Option<&'static mut TextEditQueue>,
    Option<&'static mut SelectionState>,
    Option<&'static mut CursorState>,
);

fn doc_line(i: usize) -> String {
    let mut line = format!("line {i:06} ");
    let filler = "the quick brown fox jumps over the lazy dog ";
    while line.len() < 99 {
        line.push_str(filler);
    }
    line.truncate(99);
    line
}

fn main() {
    let name = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("PERF_SCENARIO").ok())
        .unwrap_or_else(|| "idle".into());
    let Some(scenario) = Scenario::parse(&name) else {
        eprintln!("unknown scenario `{name}`");
        std::process::exit(2);
    };

    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: format!("perf: {name}"),
                    resolution: WindowResolution::new(2560, 1440).with_scale_factor_override(2.0),
                    present_mode: PresentMode::AutoNoVsync,
                    ..default()
                }),
                ..default()
            })
            .set(bevy::asset::AssetPlugin {
                file_path: "assets".into(),
                ..default()
            }),
    )
    .add_plugins(InstancedTextPlugins)
    .add_plugins(InstancedTextWidgetsPlugin::<String>::editable())
    .insert_resource(Bench {
        scenario,
        frame: 0,
        last: None,
        samples_ms: Vec::new(),
        cpu_at_start: 0.0,
        doc_chars: 0,
    })
    .add_systems(Startup, setup)
    .add_systems(First, record_frame)
    .add_systems(Update, drive);
    app.run();
}

fn setup(mut commands: Commands, mut bench: ResMut<Bench>, asset_server: Res<AssetServer>) {
    commands.spawn(Camera2d);
    let font_size = if matches!(
        bench.scenario,
        Scenario::ScrollDense | Scenario::TypingDense
    ) {
        6.0
    } else {
        FONT_SIZE
    };
    let font = TextFont::from_font_size(font_size)
        .with_font(asset_server.load("fonts/FiraMono-Regular.ttf"));
    let root = commands
        .spawn(Node {
            width: Val::Vw(100.0),
            height: Val::Vh(100.0),
            flex_direction: FlexDirection::Column,
            ..default()
        })
        .id();

    if bench.scenario.is_label_scene() {
        spawn_labels(&mut commands, root, bench.scenario, &font);
        return;
    }

    let mut text = String::new();
    let mut styles = HashMap::new();
    let palette = [
        Color::srgb(0.9, 0.9, 0.9),
        Color::srgb(0.4, 0.8, 1.0),
        Color::srgb(0.9, 0.75, 0.4),
    ];
    for i in 0..DOC_LINES {
        if i > 0 {
            text.push('\n');
        }
        let line = doc_line(i);
        styles.insert(
            BufferLine::new(i as u32),
            vec![FormattedSpan::new(
                line.clone(),
                TextStyle::fg(palette[i % palette.len()]),
            )],
        );
        text.push_str(&line);
    }
    bench.doc_chars = text.chars().count();

    let mut doc = commands.spawn((
        Doc,
        InstancedText::<String>::new(text),
        TextLayout::no_wrap(),
        LineStyles::new(styles),
        font,
        Node {
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            min_height: Val::Px(0.0),
            overflow: Overflow::scroll_y(),
            ..default()
        },
        ChildOf(root),
    ));
    match bench.scenario {
        Scenario::ScrollWrap => {
            doc.insert((
                TextLayout::default(),
                TextWrap {
                    width: Some(640.0),
                    indent_px: 0.0,
                },
            ));
        }
        Scenario::Typing | Scenario::TypingDense => {
            doc.insert(TextEditable::default());
        }
        Scenario::SelectAllIdle | Scenario::SelectAllScroll | Scenario::SelectHeadMove => {
            let mut style = TextCursorStyle::default();
            if bench.scenario == Scenario::SelectAllScroll {
                style.selected_text_color = Some(Color::WHITE);
            }
            doc.insert((SelectionHighlight::default(), style));
        }
        _ => {}
    }
}

fn spawn_labels(commands: &mut Commands, root: Entity, scenario: Scenario, font: &TextFont) {
    let container = commands
        .spawn((
            Node {
                flex_direction: FlexDirection::Row,
                flex_wrap: FlexWrap::Wrap,
                width: Val::Percent(100.0),
                ..default()
            },
            ChildOf(root),
        ))
        .id();
    for i in 0..LABELS {
        let text = format!("label {i:04} value 0000");
        let node = Node {
            width: Val::Px(200.0),
            height: Val::Px(LINE_HEIGHT),
            ..default()
        };
        match scenario {
            Scenario::LabelsStatic | Scenario::LabelsChanging => {
                commands.spawn((
                    Label(i),
                    InstancedText::<String>::new(text),
                    font.clone(),
                    node,
                    ChildOf(container),
                ));
            }
            _ => {
                commands.spawn((
                    Label(i),
                    Text::new(text),
                    font.clone(),
                    node,
                    ChildOf(container),
                ));
            }
        }
    }
}

/// CPU time used by all threads of this process, in seconds (10 ms resolution).
fn process_cpu_seconds() -> f64 {
    let Ok(stat) = std::fs::read_to_string("/proc/self/stat") else {
        return 0.0;
    };
    // Fields after the parenthesised command name; utime and stime are the 12th and 13th.
    let after_name = stat.rsplit_once(')').map_or("", |(_, rest)| rest);
    let mut fields = after_name.split_whitespace().skip(11);
    let mut next = || {
        fields
            .next()
            .and_then(|f| f.parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    let (utime, stime) = (next(), next());
    (utime + stime) / 100.0
}

fn record_frame(mut bench: ResMut<Bench>, mut exit: MessageWriter<AppExit>) {
    let now = Instant::now();
    if let Some(last) = bench.last.replace(now)
        && bench.frame > WARMUP_FRAMES
    {
        bench
            .samples_ms
            .push(now.duration_since(last).as_secs_f64() * 1e3);
    }
    bench.frame += 1;
    if bench.samples_ms.len() >= MEASURED_FRAMES {
        let mut sorted = bench.samples_ms.clone();
        sorted.sort_by(f64::total_cmp);
        let mean = sorted.iter().sum::<f64>() / sorted.len() as f64;
        let pct = |p: f64| sorted[((sorted.len() - 1) as f64 * p).round() as usize];
        let cpu_ms = (process_cpu_seconds() - bench.cpu_at_start) * 1e3 / sorted.len() as f64;
        println!(
            "{:?}: mean {:.2} ms | p50 {:.2} ms | p95 {:.2} ms | cpu {:.2} ms/frame ({} frames)",
            bench.scenario,
            mean,
            pct(0.5),
            pct(0.95),
            cpu_ms,
            sorted.len()
        );
        exit.write(AppExit::Success);
        bench.samples_ms.clear();
    }
}

#[allow(clippy::too_many_arguments)]
fn drive(
    bench: Res<Bench>,
    mut doc: Query<DocRow, With<Doc>>,
    mut instanced_labels: Query<(&Label, &mut InstancedText<String>), Without<Doc>>,
    mut bevy_labels: Query<(&Label, &mut Text), Without<InstancedText<String>>>,
) {
    let frame = bench.frame;
    match bench.scenario {
        Scenario::Scroll
        | Scenario::ScrollWrap
        | Scenario::ScrollDense
        | Scenario::SelectAllScroll => {
            if let Ok((_, mut scroll, _, sel, _)) = doc.single_mut() {
                scroll.y = (frame * 30) as f32;
                if frame == 0
                    && let Some(mut sel) = sel
                {
                    sel.selections.set_selection(bench.doc_chars, 0usize);
                }
            }
        }
        Scenario::Append => {
            if let Ok((mut text, mut scroll, ..)) = doc.single_mut() {
                let mut tail = String::new();
                for k in 0..200 {
                    tail.push('\n');
                    tail.push_str(&doc_line(DOC_LINES + frame * 200 + k));
                }
                text.push_str(&tail);
                scroll.y = 1.0e9;
            }
        }
        Scenario::Typing | Scenario::TypingDense => {
            if let Ok((_, mut scroll, queue, sel, cursor)) = doc.single_mut() {
                scroll.y = 1.0e9;
                if frame == 0 {
                    let at = CharOffset(bench.doc_chars - 50);
                    if let Some(mut sel) = sel {
                        sel.selections.set_cursor(at);
                    }
                    if let Some(mut cursor) = cursor {
                        cursor.position = at;
                    }
                }
                if let Some(mut queue) = queue {
                    queue.queue_edit(TextEdit::Insert("x".into()));
                }
            }
        }
        Scenario::SelectAllIdle | Scenario::SelectHeadMove => {
            if let Ok((_, _, _, Some(mut sel), _)) = doc.single_mut() {
                if bench.scenario == Scenario::SelectHeadMove {
                    let head = (frame * 1000).min(bench.doc_chars);
                    sel.selections.set_selection(head, 0usize);
                } else if frame == 0 {
                    sel.selections.set_selection(bench.doc_chars, 0usize);
                }
            }
        }
        Scenario::LabelsChanging => {
            for (label, mut text) in &mut instanced_labels {
                **text = format!("label {:04} value {frame:04}", label.0);
            }
        }
        Scenario::BevyLabelsChanging => {
            for (label, mut text) in &mut bevy_labels {
                **text = format!("label {:04} value {frame:04}", label.0);
            }
        }
        _ => {}
    }
}
