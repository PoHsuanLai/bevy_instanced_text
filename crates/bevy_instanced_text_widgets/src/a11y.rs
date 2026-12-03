//! AccessKit nodes for selectable and editable views.
//!
//! Like Bevy's `TextInput`, each view gets a `bevy::a11y::AccessibilityNode`
//! (kept in sync by Bevy's own `bevy_ui` accessibility systems for bounds and
//! focus). Role: `TextInput` / `MultilineTextInput` for [`TextEditable`] views,
//! `Label` for read-only selectable ones. The read-only flag is set for
//! `TextReadWriteMode::ReadOnly` / `Static` and for views without
//! [`TextEditable`]. Bevy's text input does not publish a text selection, so
//! neither does this.
//!
//! These views can hold editor-sized documents, so the node's value is:
//!
//! * the full text while the content has at most
//!   [`AccessibleTextSettings::full_text_limit`] characters
//!   ([`FULL_TEXT_LIMIT`] by default);
//! * otherwise only the rows currently laid out in
//!   [`DisplayLayout`], joined by `\n`.
//!
//! The node is touched only when its value or read-only flag actually changes.

use std::borrow::Cow;

use accesskit::Role;
use bevy::a11y::{AccessibilityNode, AccessibilitySystems};
use bevy::prelude::*;
use bevy::text::TextReadWriteMode;
use bevy_instanced_text_core::{
    DisplayLayout, InstancedText, SelectableText, TextContent, TextEditable, TextLayoutSystems,
};

/// Default [`AccessibleTextSettings::full_text_limit`]: about 16 KiB of text.
pub const FULL_TEXT_LIMIT: usize = 16 * 1024;

/// Tuning for the accessibility value of views.
#[derive(Resource, Clone, Copy, Debug, Reflect)]
#[reflect(Resource, Default, Debug)]
pub struct AccessibleTextSettings {
    /// Contents up to this many characters are exposed in full; longer ones are
    /// reduced to the visible rows.
    pub full_text_limit: usize,
}

impl Default for AccessibleTextSettings {
    fn default() -> Self {
        Self {
            full_text_limit: FULL_TEXT_LIMIT,
        }
    }
}

/// Whether `content` has at most `limit` characters, without counting all of them.
fn within_limit<T: TextContent>(content: &T, limit: usize) -> bool {
    match content.as_contiguous_str() {
        // Bytes bound characters from above (and, divided by four, from below).
        Some(s) if s.len() <= limit => true,
        Some(s) if s.len() / 4 > limit => false,
        Some(s) => s.chars().nth(limit).is_none(),
        None => content.char_count() <= limit,
    }
}

/// The full text of a view that is within the limit.
fn full_text<T: TextContent>(content: &T) -> Cow<'_, str> {
    match content.as_contiguous_str() {
        Some(s) => Cow::Borrowed(s),
        None => Cow::Owned(content.slice_chars(0..content.char_count())),
    }
}

/// The rows currently laid out, joined by `\n`.
fn visible_rows_text(layout: Option<&DisplayLayout>) -> String {
    layout.map_or_else(String::new, |layout| {
        layout
            .lines
            .iter()
            .map(|row| row.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    })
}

fn role_of(editable: Option<&TextEditable>) -> Role {
    match editable {
        None => Role::Label,
        Some(e) if e.allow_newlines => Role::MultilineTextInput,
        Some(_) => Role::TextInput,
    }
}

type A11yRow<T> = (
    Entity,
    Ref<'static, InstancedText<T>>,
    Option<Ref<'static, DisplayLayout>>,
    Option<&'static TextEditable>,
    Option<&'static TextReadWriteMode>,
    Option<&'static mut AccessibilityNode>,
);

type A11yFilter<T> = (
    With<SelectableText>,
    Or<(
        Changed<InstancedText<T>>,
        Changed<DisplayLayout>,
        Changed<TextEditable>,
        Changed<TextReadWriteMode>,
        Without<AccessibilityNode>,
    )>,
);

/// Create and refresh the [`AccessibilityNode`] of every [`SelectableText`] view
/// whose content, visible rows or mode changed.
///
/// The full-text value is only rebuilt when the content changed; scrolling
/// (a changed [`DisplayLayout`]) only costs the visible-rows value of long views.
pub fn update_accessibility_nodes<T: TextContent>(
    mut views: Query<A11yRow<T>, A11yFilter<T>>,
    settings: Res<AccessibleTextSettings>,
    mut commands: Commands,
) {
    for (entity, content, layout, editable, mode, node) in &mut views {
        let role = role_of(editable);
        let read_only = editable.is_none()
            || !matches!(
                mode.copied().unwrap_or_default(),
                TextReadWriteMode::Editable
            );
        let full = within_limit(&*content, settings.full_text_limit);
        let content_changed = content.is_changed();
        let layout_changed = layout.as_ref().is_some_and(DetectChanges::is_changed);
        match node {
            Some(mut node) => {
                let stale = if full {
                    content_changed
                } else {
                    content_changed || layout_changed
                };
                if stale {
                    if full {
                        let value = full_text(&*content);
                        if node.value() != Some(&*value) {
                            node.set_value(value.into_owned());
                        }
                    } else {
                        let value = visible_rows_text(layout.as_deref());
                        if node.value() != Some(value.as_str()) {
                            node.set_value(value);
                        }
                    }
                }
                if node.role() != role {
                    node.set_role(role);
                }
                if node.is_read_only() != read_only {
                    if read_only {
                        node.set_read_only();
                    } else {
                        node.clear_read_only();
                    }
                }
            }
            None => {
                let mut node = accesskit::Node::new(role);
                if full {
                    node.set_value(full_text(&*content));
                } else {
                    node.set_value(visible_rows_text(layout.as_deref()));
                }
                if read_only {
                    node.set_read_only();
                }
                commands.entity(entity).try_insert(AccessibilityNode(node));
            }
        }
    }
}

/// Adds [`update_accessibility_nodes`] for content type `T`.
pub(crate) fn build<T: TextContent>(app: &mut App) {
    app.init_resource::<AccessibleTextSettings>();
    app.add_systems(
        PostUpdate,
        update_accessibility_nodes::<T>
            .after(TextLayoutSystems)
            .before(AccessibilitySystems::Update),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::platform::sync::Arc;
    use bevy_instanced_text_core::{BufferLine, DisplayRow, LayoutRow, SourceByte};

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        build::<String>(&mut app);
        app
    }

    fn node(app: &App, e: Entity) -> &accesskit::Node {
        &app.world().get::<AccessibilityNode>(e).unwrap().0
    }

    #[test]
    fn editable_and_selectable_views_get_role_value_and_read_only() {
        let mut app = app();
        let multi = app
            .world_mut()
            .spawn((
                InstancedText::<String>::new("a\nb"),
                TextEditable::default(),
            ))
            .id();
        let single = app
            .world_mut()
            .spawn((
                InstancedText::<String>::new("one"),
                TextEditable {
                    allow_newlines: false,
                    max_characters: None,
                },
                TextReadWriteMode::ReadOnly,
            ))
            .id();
        let label = app
            .world_mut()
            .spawn((InstancedText::<String>::new("hi"), SelectableText))
            .id();
        app.update();
        assert_eq!(node(&app, multi).role(), Role::MultilineTextInput);
        assert_eq!(node(&app, multi).value(), Some("a\nb"));
        assert!(!node(&app, multi).is_read_only());
        assert_eq!(node(&app, single).role(), Role::TextInput);
        assert!(node(&app, single).is_read_only());
        assert_eq!(node(&app, label).role(), Role::Label);
        assert!(node(&app, label).is_read_only());
        assert_eq!(node(&app, label).value(), Some("hi"));
    }

    #[test]
    fn node_follows_content_and_mode_changes() {
        let mut app = app();
        let e = app
            .world_mut()
            .spawn((InstancedText::<String>::new("ab"), TextEditable::default()))
            .id();
        app.update();
        app.world_mut()
            .get_mut::<InstancedText<String>>(e)
            .unwrap()
            .push('c');
        app.world_mut()
            .entity_mut(e)
            .insert(TextReadWriteMode::ReadOnly);
        app.update();
        assert_eq!(node(&app, e).value(), Some("abc"));
        assert!(node(&app, e).is_read_only());
    }

    #[test]
    fn unchanged_views_do_not_touch_the_node() {
        let mut app = app();
        let e = app
            .world_mut()
            .spawn((InstancedText::<String>::new("ab"), TextEditable::default()))
            .id();
        app.update();
        // Re-assigning identical content marks the component changed but must not
        // rewrite the node.
        let before = app
            .world()
            .entity(e)
            .get_ref::<AccessibilityNode>()
            .unwrap()
            .last_changed();
        app.world_mut()
            .get_mut::<InstancedText<String>>(e)
            .unwrap()
            .set_changed();
        app.update();
        let after = app
            .world()
            .entity(e)
            .get_ref::<AccessibilityNode>()
            .unwrap()
            .last_changed();
        assert_eq!(before, after);
    }

    #[test]
    fn long_content_publishes_only_the_visible_rows() {
        let mut app = app();
        let mut text = "x".repeat(FULL_TEXT_LIMIT);
        text.push('y');
        let row = |n: u32, t: &str| LayoutRow {
            display_row: DisplayRow(n),
            buffer_row: BufferLine(n),
            buffer_byte_offset: SourceByte::ZERO,
            is_wrap_continuation: false,
            y_top: 0.0,
            x_offset: 0.0,
            text: t.into(),
            runs: Vec::new(),
            line_bg: None,
            line_height: None,
            shape: None,
            virtual_byte_ranges: Vec::new(),
        };
        let layout = DisplayLayout {
            lines: Arc::new(vec![row(5, "row five"), row(6, "row six")]),
            visible_rows: 5..7,
            ..default()
        };
        let e = app
            .world_mut()
            .spawn((InstancedText::<String>::new(text), SelectableText, layout))
            .id();
        app.update();
        assert_eq!(node(&app, e).value(), Some("row five\nrow six"));
        // Scrolling the window updates the value.
        app.world_mut().get_mut::<DisplayLayout>(e).unwrap().lines =
            Arc::new(vec![row(7, "row seven")]);
        app.update();
        assert_eq!(node(&app, e).value(), Some("row seven"));
        // A smaller limit forces the same path for short content.
        app.world_mut()
            .resource_mut::<AccessibleTextSettings>()
            .full_text_limit = 1;
        let short = app
            .world_mut()
            .spawn((InstancedText::<String>::new("abc"), SelectableText))
            .id();
        app.update();
        assert_eq!(node(&app, short).value(), Some(""));
    }

    #[test]
    fn role_follows_text_editable_changes() {
        let mut app = app();
        let e = app
            .world_mut()
            .spawn((InstancedText::<String>::new("ab"), TextEditable::default()))
            .id();
        app.update();
        assert_eq!(node(&app, e).role(), Role::MultilineTextInput);
        app.world_mut()
            .get_mut::<TextEditable>(e)
            .unwrap()
            .allow_newlines = false;
        app.update();
        assert_eq!(node(&app, e).role(), Role::TextInput);
        app.world_mut().entity_mut(e).remove::<TextEditable>();
        app.world_mut().entity_mut(e).insert(SelectableText);
        app.world_mut()
            .get_mut::<InstancedText<String>>(e)
            .unwrap()
            .set_changed();
        app.update();
        assert_eq!(node(&app, e).role(), Role::Label);
        assert!(node(&app, e).is_read_only());
    }

    #[test]
    fn layout_changes_do_not_rebuild_the_full_text_value() {
        let mut app = app();
        let e = app
            .world_mut()
            .spawn((
                InstancedText::<String>::new("ab"),
                TextEditable::default(),
                DisplayLayout::default(),
            ))
            .id();
        app.update();
        // Overwrite the stored value: a rebuild would reset it.
        app.world_mut()
            .get_mut::<AccessibilityNode>(e)
            .unwrap()
            .0
            .set_value("sentinel");
        app.world_mut()
            .get_mut::<DisplayLayout>(e)
            .unwrap()
            .line_height = 30.0;
        app.update();
        assert_eq!(node(&app, e).value(), Some("sentinel"));
        // A content change does rebuild it.
        app.world_mut()
            .get_mut::<InstancedText<String>>(e)
            .unwrap()
            .push('c');
        app.update();
        assert_eq!(node(&app, e).value(), Some("abc"));
    }

    #[test]
    fn limit_check_does_not_need_a_full_count() {
        assert!(within_limit(&"é".repeat(10), 10));
        assert!(!within_limit(&"é".repeat(11), 10));
        assert!(within_limit(&String::new(), 0));
        assert!(!within_limit(&"x".repeat(100), 10));
    }
}
