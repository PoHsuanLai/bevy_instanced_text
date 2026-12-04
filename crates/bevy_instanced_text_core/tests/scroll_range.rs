//! A view's scroll range as Bevy UI sees it.
//!
//! Bevy's `Scrollbar` scrolls its target over `ComputedNode::content_size`,
//! which UI layout fills from the node's `Measure`. These tests run the real
//! UI layout headlessly and check that range against the view's own layout.

use bevy::prelude::*;
use bevy::ui_widgets::{ControlOrientation, Scrollbar, ScrollbarPlugin, ScrollbarThumb};
use bevy::window::WindowResolution;
use bevy_instanced_text_core::*;

const VIEW: Vec2 = Vec2::new(400.0, 200.0);
const LINES: usize = 100;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        bevy::image::ImagePlugin::default(),
        bevy::window::WindowPlugin {
            primary_window: Some(Window {
                resolution: WindowResolution::new(800, 600),
                ..default()
            }),
            ..default()
        },
        bevy::camera::CameraPlugin,
        bevy::input::InputPlugin,
        bevy::text::TextPlugin,
        bevy::ui::UiPlugin,
        ScrollbarPlugin,
        GlyphAtlasPlugin,
        InstancedTextPlugin,
    ));
    // Assets that `CameraPlugin` / `UiPlugin` systems read but whose plugins
    // need a renderer.
    app.init_asset::<TextureAtlasLayout>()
        .init_asset::<bevy::mesh::Mesh>()
        .init_asset::<bevy::mesh::skinning::SkinnedMeshInverseBindposes>();
    // With picking enabled (feature unification in workspace builds),
    // bevy_ui's viewport picking reads the picking resources.
    app.add_plugins(bevy::picking::DefaultPickingPlugins);
    app.world_mut().spawn(Camera2d);
    app
}

fn font(app: &mut App) -> Handle<Font> {
    let bytes = include_bytes!("../../../examples/assets/fonts/FiraMono-Regular.ttf");
    app.world_mut()
        .resource_mut::<Assets<Font>>()
        .add(Font::from_bytes(bytes.to_vec()))
}

/// `LINES` lines, the longest far wider than the view.
fn long_lines() -> String {
    (0..LINES)
        .map(|i| format!("line {i:03} {}\n", "x".repeat(i)))
        .collect()
}

fn spawn_view(app: &mut App, layout: TextLayout) -> Entity {
    spawn_view_wrapped(app, layout, TextWrap::default())
}

fn spawn_view_wrapped(app: &mut App, layout: TextLayout, wrap: TextWrap) -> Entity {
    let font = font(app);
    app.world_mut()
        .spawn((
            wrap,
            InstancedText::<String>::new(long_lines()),
            Node {
                width: Val::Px(VIEW.x),
                height: Val::Px(VIEW.y),
                overflow: Overflow::scroll(),
                ..default()
            },
            TextFont {
                font: font.into(),
                font_size: FontSize::Px(16.0),
                ..default()
            },
            layout,
        ))
        .id()
}

fn no_wrap() -> TextLayout {
    TextLayout {
        linebreak: LineBreak::NoWrap,
        ..default()
    }
}

fn settle(app: &mut App) {
    for _ in 0..8 {
        app.update();
    }
}

fn content_size(app: &App, view: Entity) -> Vec2 {
    let node = app.world().get::<ComputedNode>(view).unwrap();
    node.content_size() * node.inverse_scale_factor()
}

/// The content size covers every row the view lays out.
fn assert_covers_all_rows(app: &App, view: Entity) -> Vec2 {
    let layout = app.world().get::<DisplayLayout>(view).unwrap();
    let content = content_size(app, view);
    let rows_height = layout.total_display_rows as f32 * layout.line_height;
    assert!(
        (content.y - rows_height).abs() <= 1.0,
        "content height {} should cover all {} rows ({rows_height})",
        content.y,
        layout.total_display_rows
    );
    content
}

#[test]
fn unwrapped_view_reports_its_widest_line_and_every_row() {
    let mut app = app();
    let view = spawn_view(&mut app, no_wrap());
    settle(&mut app);

    let content = assert_covers_all_rows(&app, view);
    assert!(
        content.x > VIEW.x,
        "content width {} should be the widest line, wider than the view",
        content.x
    );
}

#[test]
fn view_wraps_to_its_node_like_bevy_text() {
    // Without `TextWrap::width` the view wraps to its content box, and the
    // measure reports exactly the rows layout draws.
    let mut app = app();
    let view = spawn_view(&mut app, TextLayout::default());
    settle(&mut app);

    let layout = app.world().get::<DisplayLayout>(view).unwrap();
    assert!(
        layout.total_display_rows as usize > LINES + 1,
        "the long lines should wrap to the node"
    );
    let content = assert_covers_all_rows(&app, view);
    assert!(
        content.x <= VIEW.x + 1.0,
        "wrapped content width {} should fit the view",
        content.x
    );
    assert!(content.y > VIEW.y, "content height {}", content.y);
}

#[test]
fn wrap_width_overrides_the_node_width() {
    let rows = |wrap: TextWrap| {
        let mut app = app();
        let view = spawn_view_wrapped(&mut app, TextLayout::default(), wrap);
        settle(&mut app);
        assert_covers_all_rows(&app, view);
        app.world()
            .get::<DisplayLayout>(view)
            .unwrap()
            .total_display_rows
    };
    let at_node = rows(TextWrap::default());
    let at_half = rows(TextWrap {
        width: Some(VIEW.x / 2.0),
        ..default()
    });
    assert!(
        at_half > at_node,
        "half the width should wrap into more rows ({at_half} vs {at_node})"
    );
}

#[test]
fn bevy_scrollbar_gets_a_horizontal_range() {
    let mut app = app();
    let view = spawn_view(&mut app, no_wrap());
    let scrollbar = app
        .world_mut()
        .spawn((
            Node {
                width: Val::Px(VIEW.x),
                height: Val::Px(8.0),
                ..default()
            },
            Scrollbar {
                target: view,
                orientation: ControlOrientation::Horizontal,
                min_thumb_length: 8.0,
            },
        ))
        .with_child(ScrollbarThumb::default())
        .id();
    settle(&mut app);

    let thumb = app.world().get::<Children>(scrollbar).unwrap()[0];
    let thumb_len = app.world().get::<ComputedNode>(thumb).unwrap().size().x;
    assert!(
        thumb_len < VIEW.x - 1.0,
        "thumb {thumb_len} spans the whole track, so the scrollbar has no range"
    );
}
