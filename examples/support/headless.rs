//! Render an example into an image instead of a window, so screenshots work
//! without a display (CI, SSH, a locked screen).
//!
//! The primary `Window` entity still exists, so systems that query it keep
//! working, but no OS window is opened: `WinitPlugin` is replaced by a
//! `ScheduleRunnerPlugin` loop, and the camera renders to [`HeadlessTarget`].

use core::time::Duration;
use std::path::PathBuf;

use bevy::app::{PluginGroupBuilder, ScheduleRunnerPlugin};
use bevy::camera::{ImageRenderTarget, RenderTarget};
use bevy::prelude::*;
use bevy::render::gpu_readback::{Readback, ReadbackComplete};
use bevy::render::render_resource::{TextureFormat, TextureUsages};
use bevy::window::ExitCondition;
use bevy::winit::WinitPlugin;

/// The image the camera renders to.
#[derive(Resource, Clone)]
pub struct HeadlessTarget {
    pub image: Handle<Image>,
    pub physical_size: UVec2,
    pub scale_factor: f32,
}

/// `DefaultPlugins` with `window` as an unrendered primary window and no OS
/// event loop. Add [`runner`] too.
pub fn default_plugins(window: Window) -> PluginGroupBuilder {
    DefaultPlugins
        .set(WindowPlugin {
            primary_window: Some(window),
            exit_condition: ExitCondition::DontExit,
            close_when_requested: false,
            ..default()
        })
        .disable::<WinitPlugin>()
}

/// Drives the app at 60 updates per second in place of the window event loop.
pub fn runner() -> ScheduleRunnerPlugin {
    ScheduleRunnerPlugin::run_loop(Duration::from_secs_f64(1.0 / 60.0))
}

/// Creates the `physical_size` image the camera renders to, at `scale_factor`
/// physical pixels per logical pixel, like a window on a HiDPI display.
pub fn create_target(app: &mut App, physical_size: UVec2, scale_factor: f32) {
    let mut image = Image::new_target_texture(
        physical_size.x,
        physical_size.y,
        TextureFormat::Rgba8UnormSrgb,
        None,
    );
    image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    let image = app.world_mut().resource_mut::<Assets<Image>>().add(image);
    app.insert_resource(HeadlessTarget {
        image,
        physical_size,
        scale_factor,
    });
}

impl HeadlessTarget {
    /// Components for the camera: the image target, and `IsDefaultUiCamera`
    /// because Bevy's default UI camera is otherwise the one on the primary
    /// window.
    pub fn camera(&self) -> impl Bundle {
        (
            RenderTarget::Image(ImageRenderTarget {
                handle: self.image.clone(),
                scale_factor: self.scale_factor,
            }),
            IsDefaultUiCamera,
        )
    }

    /// Save the rendered image to `path` as a PNG once the GPU has copied it
    /// back. (`Screenshot::image` returned a black image here.)
    pub fn save_png(&self, commands: &mut Commands, path: impl Into<PathBuf>) {
        let path = path.into();
        let size = self.physical_size;
        commands
            .spawn(Readback::texture(self.image.clone()))
            .observe(
                move |readback: On<ReadbackComplete>, mut commands: Commands| {
                    commands.entity(readback.entity).despawn();
                    // Rows are padded to wgpu's copy alignment.
                    let row = size.x as usize * 4;
                    let padded = readback.data.len() / size.y as usize;
                    let pixels: Vec<u8> = readback
                        .data
                        .chunks(padded)
                        .flat_map(|r| &r[..row])
                        .copied()
                        .collect();
                    let image = image::RgbaImage::from_raw(size.x, size.y, pixels)
                        .expect("readback matches the target size");
                    if let Some(dir) = path.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    match image::DynamicImage::ImageRgba8(image).to_rgb8().save(&path) {
                        Ok(()) => info!("saved {}", path.display()),
                        Err(err) => error!("could not save {}: {err}", path.display()),
                    }
                },
            );
    }
}
