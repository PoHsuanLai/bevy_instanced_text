//! Views inside an app with Bevy's own UI input plugins.

use bevy::input_focus::FocusCause;
use bevy::input_focus::InputFocus;
use bevy::picking::backend::HitData;
use bevy::picking::events::{Pointer, PointerPress};
use bevy::picking::pointer::{Location, PointerButton, PointerId};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy_instanced_text_core::*;
use bevy_instanced_text_widgets::InstancedTextWidgetsPlugin;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        bevy::image::ImagePlugin::default(),
        bevy::window::WindowPlugin::default(),
        bevy::camera::CameraPlugin,
        bevy::input::InputPlugin,
        bevy::text::TextPlugin,
        bevy::ui::UiPlugin,
        bevy::input_focus::InputFocusPlugin,
        bevy::input_focus::InputDispatchPlugin,
        bevy::picking::DefaultPickingPlugins,
        // In `DefaultPlugins`: `PointerFocusPlugin`, `TextInputPlugin`, ...
        bevy::ui_widgets::UiWidgetsPlugins,
        GlyphAtlasPlugin,
        InstancedTextPlugin,
        InstancedTextWidgetsPlugin::<String>::editable(),
    ));
    app.init_asset::<TextureAtlasLayout>()
        .init_asset::<bevy::mesh::Mesh>()
        .init_asset::<bevy::mesh::skinning::SkinnedMeshInverseBindposes>();
    app.world_mut().spawn(Camera2d);
    app
}

fn press(app: &mut App, entity: Entity) {
    app.world_mut().trigger(PointerPress {
        entity,
        pointer: Pointer::new(
            PointerId::Mouse,
            Location {
                target: bevy::camera::NormalizedRenderTarget::None {
                    width: 1,
                    height: 1,
                },
                position: Vec2::ZERO,
            },
        ),
        button: PointerButton::Primary,
        hit: HitData::new(Entity::PLACEHOLDER, 0.0, Some(Vec3::ZERO), None),
        count: 1,
    });
    app.world_mut().flush();
}

#[test]
fn clicking_a_view_keeps_focus_with_bevys_pointer_focus() {
    // `PointerFocusPlugin` turns every press into a bubbling `AcquireFocus`
    // that only an entity with `TabIndex` accepts; anything else falls through
    // to the window, which clears focus.
    let mut app = app();
    assert!(
        app.world_mut()
            .query_filtered::<(), With<PrimaryWindow>>()
            .single(app.world())
            .is_ok()
    );
    for marker in [false, true] {
        let mut view = app.world_mut().spawn((
            InstancedText::<String>::new("hello"),
            Node {
                width: Val::Px(200.0),
                height: Val::Px(40.0),
                ..default()
            },
        ));
        if marker {
            view.insert(TextEditable::default());
        } else {
            view.insert(SelectableText);
        }
        let view = view.id();
        app.update();

        press(&mut app, view);
        app.update();
        assert_eq!(
            app.world().resource::<InputFocus>().get(),
            Some(view),
            "a pressed view should stay focused (editable: {marker})"
        );
    }
}

#[test]
fn ime_stays_enabled_next_to_bevys_text_input_plugin() {
    // Bevy's `TextInputPlugin` writes `ime_enabled = false` every frame while
    // no `EditableText` is focused; the view's toggle must win.
    let mut app = app();
    let view = app
        .world_mut()
        .spawn((
            InstancedText::<String>::new("hello"),
            TextEditable::default(),
        ))
        .id();
    app.update();
    app.world_mut()
        .resource_mut::<InputFocus>()
        .set(view, FocusCause::Navigated);
    for _ in 0..3 {
        app.update();
        let window = app
            .world_mut()
            .query_filtered::<&Window, With<PrimaryWindow>>()
            .single(app.world())
            .unwrap();
        assert!(
            window.ime_enabled,
            "IME should stay on while the view is focused"
        );
    }
}
