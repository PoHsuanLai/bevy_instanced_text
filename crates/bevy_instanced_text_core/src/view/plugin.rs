//! Text view plugins — register measurement and layout production for
//! [`InstancedText<T>`](super::text::InstancedText) entities.

use core::marker::PhantomData;

use bevy::prelude::*;
use bevy::ui::UiSystems;

use super::display_layout::DisplayLayout;
use super::font::{MonoCellWidth, MonoFontFaces};
use super::layout_produce::{TextLayoutSystems, produce_layouts};
use super::measurement::{LayoutTuning, measure_text_buffer};
use super::overlay::{RowRect, RowSpanX, RowVertical, TextOverlays, TextUnderlays};
#[cfg(test)]
use super::text::InstancedText;
use super::text::{ContentMetrics, TextContent};
use super::text_style::{HiddenLines, LineStyles, TextWrap};
pub use bevy::text::TextColor;

/// Registers `measure_text_buffer::<T>` and `produce_layouts::<T>` for a
/// specific [`TextContent`] type.
pub struct TextContentPlugin<T: TextContent>(PhantomData<T>);

impl<T: TextContent> Default for TextContentPlugin<T> {
    fn default() -> Self {
        Self(PhantomData)
    }
}

impl<T: TextContent> Plugin for TextContentPlugin<T> {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            (
                measure_text_buffer::<T>.in_set(UiSystems::Content),
                produce_layouts::<T>
                    .in_set(TextLayoutSystems)
                    .after(UiSystems::Layout)
                    .after(bevy::text::load_font_assets_into_font_collection),
            ),
        );
    }
}

/// Lays out [`InstancedText<String>`](super::InstancedText) views and registers
/// the layout types. Add a [`TextContentPlugin`] for other content types.
#[derive(Default)]
pub struct InstancedTextPlugin;

impl Plugin for InstancedTextPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<LayoutTuning>()
            .register_type::<MonoFontFaces>()
            .register_type::<MonoCellWidth>()
            .register_type::<RowRect>()
            .register_type::<RowSpanX>()
            .register_type::<RowVertical>()
            .register_type::<TextWrap>()
            .register_type::<TextUnderlays>()
            .register_type::<super::overlay::SelectionUnderlays>()
            .register_type::<TextOverlays>()
            .register_type::<ContentMetrics>()
            .register_type::<HiddenLines>()
            .register_type::<LineStyles>()
            .register_type::<DisplayLayout>();

        app.init_resource::<bevy::text::RemSize>();

        if !app.is_plugin_added::<TextContentPlugin<String>>() {
            app.add_plugins(TextContentPlugin::<String>::default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::DisplayLayout;

    #[test]
    fn instanced_text_requires_core_components_without_plugin() {
        let mut world = World::new();
        let entity = world.spawn(InstancedText::<String>::new("hello")).id();
        assert!(world.get::<Node>(entity).is_some());
        assert!(world.get::<TextFont>(entity).is_some());
        // DisplayLayout is populated by produce_layouts, not pre-inserted uninitialized.
        assert!(world.get::<DisplayLayout>(entity).is_none());
        assert!(world.get::<MonoCellWidth>(entity).is_some());
        assert!(world.get::<InheritedVisibility>(entity).is_some());
        let hidden = world
            .spawn((InstancedText::<String>::new("hidden"), Visibility::Hidden))
            .id();
        assert!(!world.get::<InheritedVisibility>(hidden).unwrap().get());
    }
}
