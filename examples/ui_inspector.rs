//! Property inspector — instanced text inside a real Bevy UI layout.
//!
//! A three-panel UI: a click-only sidebar listing scene objects (non-selectable,
//! so row clicks never steal `InputFocus`), a copy-selectable main properties
//! panel showing key/value rows, and a copy-selectable log panel at the bottom.
//!
//! Run with:
//!   cargo run -p examples --example ui_inspector

use bevy::prelude::*;
use bevy_instanced_text::prelude::*;

fn main() {
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Property Inspector — instanced text dogfood".into(),
                resolution: (1024_u32, 768_u32).into(),
                ..default()
            }),
            ..default()
        }))
        .add_plugins(InstancedTextPlugins)
        .add_plugins(InstancedTextWidgetsPlugin::<String>::default())
        .init_resource::<SelectedObject>()
        .init_resource::<InspectorLog>()
        .add_systems(Startup, setup_camera)
        .add_systems(Startup, setup_ui.after(setup_camera))
        .add_systems(
            Update,
            (
                rebuild_panels_on_selection.run_if(resource_changed::<SelectedObject>),
                tick_log_panel,
            ),
        )
        .run();
}

#[derive(Clone)]
struct SceneObject {
    name: &'static str,
    props: &'static [(&'static str, &'static str)],
}

const OBJECTS: &[SceneObject] = &[
    SceneObject {
        name: "Camera",
        props: &[
            ("position", "Vec3(0.0, 5.0, -10.0)"),
            ("rotation", "Quat(0.0, 0.0, 0.0, 1.0)"),
            ("fov", "60°"),
            ("near", "0.1"),
            ("far", "1000.0"),
            ("projection", "Perspective"),
        ],
    },
    SceneObject {
        name: "DirectionalLight",
        props: &[
            ("direction", "Vec3(-0.5, -1.0, -0.3)"),
            ("color", "Color::WHITE"),
            ("illuminance", "10000.0 lux"),
            ("shadows", "true"),
            ("cascade_count", "4"),
        ],
    },
    SceneObject {
        name: "Terrain",
        props: &[
            ("mesh", "terrain_512x512.obj"),
            ("material", "grass_pbr"),
            ("position", "Vec3(0.0, 0.0, 0.0)"),
            ("scale", "Vec3(1.0, 1.0, 1.0)"),
            ("collider", "Heightmap"),
            ("lod_levels", "3"),
        ],
    },
    SceneObject {
        name: "PlayerSpawn",
        props: &[
            ("position", "Vec3(12.5, 0.0, -3.0)"),
            ("rotation", "Quat(0.0, 0.785, 0.0, 0.924)"),
            ("team", "1"),
            ("active", "true"),
        ],
    },
    SceneObject {
        name: "AmbientOcclusion",
        props: &[
            ("technique", "SSAO"),
            ("radius", "0.5"),
            ("samples", "8"),
            ("intensity", "0.8"),
            ("bias", "0.025"),
        ],
    },
];

#[derive(Resource, Default)]
struct SelectedObject(usize);

#[derive(Resource)]
struct InspectorLog {
    lines: Vec<String>,
    timer: Timer,
}

impl Default for InspectorLog {
    fn default() -> Self {
        Self {
            lines: Vec::new(),
            timer: Timer::from_seconds(1.0, TimerMode::Repeating),
        }
    }
}

#[derive(Component)]
struct SidebarPanel;

#[derive(Component)]
struct PropertiesPanel;

#[derive(Component)]
struct LogPanel;

fn setup_camera(mut commands: Commands) {
    commands.spawn(Camera2d);
}

fn setup_ui(mut commands: Commands, asset_server: Res<AssetServer>, mut log: ResMut<InspectorLog>) {
    log.lines.push("[00:00:00] Inspector started".into());
    log.lines.push("[00:00:00] Scene loaded: 5 objects".into());

    let font = asset_server.load("fonts/FiraMono-Regular.ttf");
    let font_size = 13.0;

    commands
        .spawn(Node {
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            flex_direction: FlexDirection::Row,
            ..default()
        })
        .with_children(|root| {
            root.spawn((
                Node {
                    width: Val::Px(200.0),
                    height: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    border: UiRect::right(Val::Px(1.0)),
                    ..default()
                },
                BorderColor::all(Color::srgb(0.25, 0.25, 0.25)),
            ))
            .with_children(|sidebar| {
                sidebar.spawn((
                    Text::new("SCENE OBJECTS"),
                    TextFont::from_font_size(11.0),
                    TextColor(Color::srgb(0.5, 0.5, 0.5)),
                    Node {
                        padding: UiRect::all(Val::Px(8.0)),
                        ..default()
                    },
                ));

                let sidebar_text = build_sidebar_text(0);
                let sidebar_styles = build_sidebar_styles(&sidebar_text, 0);
                let sidebar_underlays = build_sidebar_underlays(0);

                sidebar
                    .spawn((
                        InstancedText::<String>::new(sidebar_text),
                        sidebar_styles,
                        sidebar_underlays,
                        TextFont::from_font_size(font_size).with_font(font.clone()),
                        TextColor(Color::srgb(0.82, 0.82, 0.82)),
                        BackgroundColor(Color::srgb(0.13, 0.13, 0.13)),
                        Node {
                            width: Val::Percent(100.0),
                            flex_grow: 1.0,
                            padding: UiRect::all(Val::Px(6.0)),
                            overflow: Overflow::clip(),
                            ..default()
                        },
                        SidebarPanel,
                    ))
                    .observe(on_sidebar_press);
            });

            root.spawn(Node {
                flex_direction: FlexDirection::Column,
                flex_grow: 1.0,
                height: Val::Percent(100.0),
                ..default()
            })
            .with_children(|right| {
                right.spawn((
                    Text::new("PROPERTIES"),
                    TextFont::from_font_size(11.0),
                    TextColor(Color::srgb(0.5, 0.5, 0.5)),
                    Node {
                        padding: UiRect::all(Val::Px(8.0)),
                        border: UiRect::bottom(Val::Px(1.0)),
                        ..default()
                    },
                    BorderColor::all(Color::srgb(0.25, 0.25, 0.25)),
                ));

                let props_text = build_props_text(&OBJECTS[0]);
                let props_styles = build_props_styles(&OBJECTS[0]);

                right.spawn((
                    InstancedText::<String>::new(props_text),
                    props_styles,
                    SelectionHighlight::default(),
                    selection_style(),
                    TextFont::from_font_size(font_size).with_font(font.clone()),
                    MonoCellWidth::from_font_size(font_size),
                    TextColor(Color::srgb(0.82, 0.82, 0.82)),
                    BackgroundColor(Color::srgb(0.11, 0.11, 0.11)),
                    Node {
                        flex_grow: 1.0,
                        width: Val::Percent(100.0),
                        padding: UiRect::all(Val::Px(10.0)),
                        overflow: Overflow::clip(),
                        ..default()
                    },
                    PropertiesPanel,
                ));

                right.spawn((
                    Text::new("LOG"),
                    TextFont::from_font_size(11.0),
                    TextColor(Color::srgb(0.5, 0.5, 0.5)),
                    Node {
                        padding: UiRect::all(Val::Px(8.0)),
                        border: UiRect::vertical(Val::Px(1.0)),
                        ..default()
                    },
                    BorderColor::all(Color::srgb(0.25, 0.25, 0.25)),
                ));

                right.spawn((
                    InstancedText::<String>::new(
                        "[00:00:00] Inspector started\n[00:00:00] Scene loaded: 5 objects",
                    ),
                    LineStyles::default(),
                    SelectionHighlight::default(),
                    selection_style(),
                    TextFont::from_font_size(font_size).with_font(font.clone()),
                    MonoCellWidth::from_font_size(font_size),
                    TextColor(Color::srgb(0.6, 0.7, 0.6)),
                    BackgroundColor(Color::srgb(0.09, 0.11, 0.09)),
                    Node {
                        height: Val::Px(120.0),
                        width: Val::Percent(100.0),
                        padding: UiRect::all(Val::Px(8.0)),
                        overflow: Overflow::clip(),
                        ..default()
                    },
                    LogPanel,
                ));
            });
        });
}

fn build_sidebar_text(selected: usize) -> String {
    OBJECTS
        .iter()
        .enumerate()
        .map(|(i, o)| {
            if i == selected {
                format!("▶ {}", o.name)
            } else {
                format!("  {}", o.name)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn build_sidebar_styles(text: &str, selected: usize) -> LineStyles {
    let accent = Color::srgb(0.4, 0.75, 1.0);
    let normal = Color::srgb(0.75, 0.75, 0.75);
    LineStyles::new(
        text.lines()
            .enumerate()
            .map(|(i, line)| {
                let color = if i == selected { accent } else { normal };
                (
                    BufferLine::new(i as u32),
                    vec![FormattedSpan::new(line, TextStyle::fg(color))],
                )
            })
            .collect(),
    )
}

fn build_sidebar_underlays(selected: usize) -> TextUnderlays {
    TextUnderlays(vec![RowRect {
        display_row: DisplayRow::new(selected as u32),
        horizontal: RowSpanX::full_line(),
        color: Color::srgba(0.3, 0.5, 0.8, 0.18),
        corners: CornerRadii::uniform(3.0),
        vertical: RowVertical::FullRow,
    }])
}

fn build_props_text(obj: &SceneObject) -> String {
    let mut s = format!("{}  —  {} properties\n\n", obj.name, obj.props.len());
    for (k, v) in obj.props {
        s.push_str(&format!("  {:<20} {}\n", k, v));
    }
    s
}

fn build_props_styles(obj: &SceneObject) -> LineStyles {
    let heading = Color::srgb(1.0, 1.0, 1.0);
    let key_color = Color::srgb(0.55, 0.75, 0.95);
    let val_color = Color::srgb(0.88, 0.82, 0.65);

    let heading_text = format!("{}  —  {} properties", obj.name, obj.props.len());
    let mut map = bevy::platform::collections::HashMap::from_iter([(
        BufferLine::ZERO,
        vec![FormattedSpan::new(heading_text, TextStyle::fg(heading))],
    )]);

    for (i, (k, v)) in obj.props.iter().enumerate() {
        let key_part = format!("  {:<20} ", k);
        map.insert(
            BufferLine::new((i + 2) as u32),
            vec![
                FormattedSpan::new(key_part, TextStyle::fg(key_color)),
                FormattedSpan::new(*v, TextStyle::fg(val_color)),
            ],
        );
    }

    LineStyles::new(map)
}

fn on_sidebar_press(
    trigger: On<PointerPress>,
    row_metrics: RowMetricsParam,
    mut selected: ResMut<SelectedObject>,
) {
    if trigger.event().button != PointerButton::Primary {
        return;
    }
    let entity = trigger.event().entity;
    let Some(metrics) = row_metrics.get(entity) else {
        return;
    };
    if let Some(row) = trigger
        .event()
        .hit
        .position
        .and_then(|p| metrics.pick_row_from_normalized(p.truncate()))
        && row.as_usize() < OBJECTS.len()
    {
        selected.0 = row.as_usize();
    }
}

#[expect(
    clippy::type_complexity,
    reason = "Disjoint With/Without filters across two panels"
)]
fn rebuild_panels_on_selection(
    mut commands: Commands,
    selected: Res<SelectedObject>,
    mut sidebar_q: Query<
        (Entity, &mut InstancedText<String>, &mut TextUnderlays),
        (With<SidebarPanel>, Without<PropertiesPanel>),
    >,
    mut props_q: Query<
        (
            Entity,
            &mut InstancedText<String>,
            Option<&mut SelectionState>,
        ),
        (With<PropertiesPanel>, Without<SidebarPanel>),
    >,
) {
    let Some(obj) = OBJECTS.get(selected.0) else {
        return;
    };

    if let Ok((entity, mut buf, mut underlays)) = sidebar_q.single_mut() {
        let text = build_sidebar_text(selected.0);
        let new_styles = build_sidebar_styles(&text, selected.0);
        buf.0 = text;
        *underlays = build_sidebar_underlays(selected.0);
        commands.entity(entity).insert(new_styles);
    }

    if let Ok((entity, mut buf, sel)) = props_q.single_mut() {
        let text = build_props_text(obj);
        let new_styles = build_props_styles(obj);
        buf.0 = text;
        commands.entity(entity).insert(new_styles);
        if let Some(mut sel) = sel {
            sel.selections.set_cursor(CharOffset::ZERO);
        }
    }
}

fn tick_log_panel(
    selected: Res<SelectedObject>,
    mut log: ResMut<InspectorLog>,
    time: Res<Time>,
    mut log_q: Query<
        (
            &mut InstancedText<String>,
            &mut ScrollPosition,
            &DisplayLayout,
            &ComputedNode,
        ),
        With<LogPanel>,
    >,
) {
    log.timer.tick(time.delta());
    if !log.timer.just_finished() {
        return;
    }

    let selected_name = OBJECTS.get(selected.0).map_or("<none>", |o| o.name);
    let secs = time.elapsed_secs() as u32;
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    let msg = format!(
        "[{:02}:{:02}:{:02}] Tick {} — selected: {}",
        h, m, s, secs, selected_name
    );
    log.lines.push(msg);

    if let Ok((mut buf, mut scroll, layout, computed)) = log_q.single_mut() {
        buf.0 = log.lines.join("\n");
        let inv = computed.inverse_scale_factor();
        let inset = computed.content_inset();
        let content_h = (computed.size().y - inset.min_inset.y - inset.max_inset.y).max(0.0) * inv;
        let total_content_h = log.lines.len() as f32 * layout.line_height;
        scroll.y = (total_content_h - content_h).max(0.0);
    }
}

/// Bevy's `TextCursorStyle` drives the selection look: `selection_color` while
/// the pane has focus, `unfocused_selection_color` for a selection shown
/// without focus. Losing focus collapses the selection. Corners round by
/// `selection_radius`.
fn selection_style() -> bevy::text::TextCursorStyle {
    bevy::text::TextCursorStyle {
        selection_color: Color::srgba(0.26, 0.48, 0.92, 0.45),
        unfocused_selection_color: Color::srgba(0.55, 0.55, 0.6, 0.25),
        selection_radius: 0.3,
        ..default()
    }
}
