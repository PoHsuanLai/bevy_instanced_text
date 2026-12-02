//! Per-entity cursor and selection state components.

use bevy::prelude::*;

use crate::color::{TextCursorColor, TextSelectionColor};
use crate::cursor::{CursorBlink, CursorSettings};
use crate::selection::{Selection, SelectionCollection};
use crate::text_edit::CharOffset;
use crate::view::TextContent;

/// Opt-in marker making an [`InstancedText<T>`](crate::InstancedText) selectable.
///
/// Requires a [`SelectionState`]. The `bevy_instanced_text_widgets` crate
/// layers pointer selection, keyboard focus and `Cmd/Ctrl+C` copy on top.
#[derive(Component, Default, Clone, Copy, Debug, Reflect)]
#[reflect(Component, Default, Debug)]
#[require(SelectionState)]
pub struct SelectableText;

/// Paints [`SelectionState`] ranges into [`SelectionUnderlays`](crate::SelectionUnderlays)
/// (the painting system lives in `bevy_instanced_text_render`). Requires
/// [`SelectableText`].
///
/// Colors and corner radius come from Bevy's
/// [`TextCursorStyle`](bevy::text::TextCursorStyle) when present
/// (`selection_color` while focused, `unfocused_selection_color` otherwise,
/// `selection_radius`), else from [`TextSelectionColor`] with square corners.
///
/// ```
/// use bevy::prelude::*;
/// use bevy_instanced_text_core::{InstancedText, SelectableText, SelectionHighlight};
///
/// let mut world = World::new();
/// let view = world.spawn((
///     InstancedText::<String>::new("select me"),
///     SelectionHighlight { newline_marker: false },
/// ));
/// // The required components come along.
/// assert!(view.contains::<SelectableText>());
/// ```
#[derive(Component, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
#[require(SelectableText, TextSelectionColor, crate::SelectionUnderlays)]
pub struct SelectionHighlight {
    /// Extend the highlight past the end of a line when the selection includes
    /// its line break, so selected empty lines stay visible. Matches Bevy's
    /// (parley's) selection geometry. Defaults to `true`.
    pub newline_marker: bool,
}

impl Default for SelectionHighlight {
    fn default() -> Self {
        Self {
            newline_marker: true,
        }
    }
}

impl SelectionHighlight {
    /// Highlight without the line-break marker: selected empty lines show
    /// nothing, and highlights end at the last glyph of each line.
    pub const WITHOUT_NEWLINE_MARKER: Self = Self {
        newline_marker: false,
    };
}

/// Primary cursor position component.
///
/// Require [`CursorSettings`], [`TextCursorColor`], and [`CursorBlink`] automatically
/// so consumers can react to `Changed<CursorState>` without tracking dirty caches
/// inside the position component.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
#[require(CursorSettings, TextCursorColor, CursorBlink)]
pub struct CursorState {
    /// Caret offset in the buffer.
    pub position: CharOffset,
}

/// Multi-cursor selection state component wrapping [`SelectionCollection`].
#[derive(Component, Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(Component, Default, Debug)]
pub struct SelectionState {
    /// The selections, edit-resilient.
    pub selections: SelectionCollection,
}

impl SelectionState {
    /// Push `cursor.position` into the primary selection, collapsing secondary selections.
    pub fn apply_primary_cursor(&mut self, cursor: &CursorState) {
        self.selections.set_cursor(cursor.position);
    }

    /// Push `cursor.position` while preserving an existing selection anchor (or using `default_anchor`).
    pub fn apply_primary_with_anchor(
        &mut self,
        cursor: &CursorState,
        default_anchor: impl Into<CharOffset>,
    ) {
        let anchor = if self.selections.primary().has_selection() {
            self.selections.primary().anchor_offset()
        } else {
            default_anchor.into()
        };
        self.selections.set_selection(cursor.position, anchor);
    }

    /// Sync `cursor.position` from the primary selection's head.
    pub fn refresh_primary_cursor(&self, cursor: &mut CursorState) {
        cursor.position = self.selections.primary().head_offset();
    }

    /// Add a new cursor clamped to `content.char_count()`.
    pub fn add_selection_cursor_at<T: TextContent>(
        &mut self,
        content: &T,
        position: impl Into<CharOffset>,
    ) {
        let clamped = position.into().0.min(content.char_count());
        self.selections.add_cursor(CharOffset(clamped));
    }

    /// Add a new selection range clamped to `content.char_count()`.
    pub fn add_selection_with_range<T: TextContent>(
        &mut self,
        content: &T,
        head: impl Into<CharOffset>,
        anchor: impl Into<CharOffset>,
    ) {
        let max = content.char_count();
        let head = CharOffset(head.into().0.min(max));
        let anchor = CharOffset(anchor.into().0.min(max));
        self.selections.add_selection_range(head, anchor);
    }

    /// Remove all selections except the primary, then refresh `cursor.position`.
    pub fn clear_secondary_selections(&mut self, cursor: &mut CursorState) {
        self.selections.clear_secondary();
        self.refresh_primary_cursor(cursor);
    }

    /// Whether more than one selection is active.
    pub fn has_multiple_selections(&self) -> bool {
        self.selections.is_multiple()
    }

    /// Number of active selections.
    pub fn selection_count(&self) -> usize {
        self.selections.len()
    }

    /// Apply queued buffer edits to the selections.
    pub fn apply_selection_edits(&mut self) {
        self.selections.apply_pending_edits();
    }

    /// The primary selection.
    pub fn primary_selection(&self) -> &Selection {
        self.selections.primary()
    }

    /// The range of every selection.
    pub fn selection_ranges(&self) -> Vec<(CharOffset, CharOffset)> {
        self.selections.ranges()
    }

    /// The primary selection's range, or `None` when it is only a caret.
    pub fn primary_range(&self) -> Option<(CharOffset, CharOffset)> {
        let primary = self.selections.primary();
        if primary.has_selection() {
            Some(primary.range())
        } else {
            None
        }
    }
}
