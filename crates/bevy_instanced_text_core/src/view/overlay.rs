//! Paint-time overlays: cursor, selection, line highlights, bracket matches.
//!
//! Each producer writes [`TextUnderlays`] or [`TextOverlays`] with [`RowRect`]
//! items. The renderer resolves display rows and vertical metrics without the
//! producer computing Y pixels directly.

use bevy::prelude::*;
use core::ops::Range;

use super::display_layout::DisplayLayout;
use super::glyph::{BufferLine, DisplayRow};

/// Decoration rects rendered **before** glyphs (selection backgrounds, indent
/// guides, line-highlight bands).
#[derive(Component, Default, Clone, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct TextUnderlays(pub Vec<RowRect>);

/// Selection highlight rects, rendered before glyphs on top of
/// [`TextUnderlays`]. Written by the selection renderer for views with
/// [`SelectionHighlight`](crate::SelectionHighlight), so it never overwrites
/// the host's own underlays.
#[derive(Component, Default, Clone, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct SelectionUnderlays(pub Vec<RowRect>);

/// Decoration rects rendered **after** glyphs (carets, bracket boxes, word
/// highlights).
#[derive(Component, Default, Clone, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct TextOverlays(pub Vec<RowRect>);

/// Horizontal extent of a [`RowRect`] relative to the row's text origin.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Debug, PartialEq)]
pub enum RowSpanX {
    /// Fixed horizontal pixel range `[start, end)`.
    Range {
        /// Start of the range.
        start: f32,
        /// End of the range.
        end: f32,
    },
    /// Extend from `start` to the right edge of the content area.
    ToLineEnd {
        /// Start of the span.
        start: f32,
    },
}

impl RowSpanX {
    /// A fixed range from `start` to `end`.
    pub const fn new(start: f32, end: f32) -> Self {
        Self::Range { start, end }
    }

    /// The whole line, from the text origin to the right edge.
    pub const fn full_line() -> Self {
        Self::ToLineEnd { start: 0.0 }
    }

    /// From `start` to the right edge of the content area.
    pub const fn to_line_end(start: f32) -> Self {
        Self::ToLineEnd { start }
    }
}

impl From<Range<f32>> for RowSpanX {
    fn from(range: Range<f32>) -> Self {
        Self::Range {
            start: range.start,
            end: range.end,
        }
    }
}

/// A rectangle anchored to a display row.
///
/// `display_row` indexes into [`DisplayLayout::lines`]; `horizontal` gives the
/// horizontal extent relative to the row's text origin.
///
/// `vertical` declares *what kind* of decoration this is — `GlyphBand` for
/// selection backgrounds, `Caret` for cursors, `TopBand`/`BottomBand` for borders,
/// `Underline` for underlines/squiggles. Layer ordering relative to text is
/// determined by whether the rect is placed in [`TextUnderlays`] or [`TextOverlays`].
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Debug, PartialEq)]
pub struct RowRect {
    /// Row the rectangle is drawn on.
    pub display_row: DisplayRow,
    /// Horizontal extent.
    pub horizontal: RowSpanX,
    /// Vertical placement.
    pub vertical: RowVertical,
    /// Fill color.
    pub color: Color,
    /// Corner rounding.
    pub corners: CornerRadii,
}

/// Per-corner radii in pixels: `[top_left, top_right, bottom_left, bottom_right]`.
/// `0.0` = sharp corner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect, bytemuck::Pod, bytemuck::Zeroable)]
#[reflect(Default, Debug, PartialEq)]
#[repr(C)]
pub struct CornerRadii {
    /// Top-left radius.
    pub tl: f32,
    /// Top-right radius.
    pub tr: f32,
    /// Bottom-left radius.
    pub bl: f32,
    /// Bottom-right radius.
    pub br: f32,
}

impl CornerRadii {
    /// All corners sharp.
    pub const ZERO: Self = Self {
        tl: 0.0,
        tr: 0.0,
        bl: 0.0,
        br: 0.0,
    };

    /// All four corners share the same radius.
    pub const fn uniform(r: f32) -> Self {
        Self {
            tl: r,
            tr: r,
            bl: r,
            br: r,
        }
    }

    /// Round only the top corners (used on the first row of a multi-row block).
    pub const fn top(r: f32) -> Self {
        Self {
            tl: r,
            tr: r,
            bl: 0.0,
            br: 0.0,
        }
    }

    /// Round only the bottom corners (used on the last row of a multi-row block).
    pub const fn bottom(r: f32) -> Self {
        Self {
            tl: 0.0,
            tr: 0.0,
            bl: r,
            br: r,
        }
    }

    /// The largest of the four radii.
    pub fn max(&self) -> f32 {
        self.tl.max(self.tr).max(self.bl).max(self.br)
    }
}

/// Semantic vertical placement within a row. Resolved to pixels by the renderer.
#[derive(Clone, Copy, Debug, Reflect, PartialEq)]
#[reflect(Debug, PartialEq)]
pub enum RowVertical {
    /// Span the row's typographic text band (cap-to-descender). Leaves small gaps
    /// between adjacent rows.
    GlyphBand,
    /// Span the row's full leaded height (`y_top .. y_top + line_height`) so adjacent
    /// rows form a continuous panel without line-spacing gaps.
    FullRow,
    /// Vertically centered on the row, at `height_fraction * line_height` tall.
    Caret {
        /// Height as a fraction of the row height.
        height_fraction: f32,
    },
    /// Thin band along the row's top edge.
    TopBand {
        /// Band thickness in pixels.
        thickness: f32,
    },
    /// Thin band along the row's bottom edge.
    BottomBand {
        /// Band thickness in pixels.
        thickness: f32,
    },
    /// Strikethrough at mid-cap height (between baseline and cap-top).
    Strikethrough {
        /// Line thickness in pixels.
        thickness: f32,
    },
    /// Underline just below the typographic baseline.
    Underline {
        /// Line thickness in pixels.
        thickness: f32,
        /// Gap below the baseline in pixels.
        gap: f32,
    },
}

/// Where a display row sits within a multi-row span. Drives per-corner rounding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowPosition {
    /// The only row of the span.
    Only,
    /// The first of several rows.
    First,
    /// A row between the first and last.
    Middle,
    /// The last of several rows.
    Last,
}

impl RowPosition {
    /// Map a position to corner radii for the common "round only the
    /// outer corners of a multi-row panel" pattern.
    pub fn corners(self, r: f32) -> CornerRadii {
        match self {
            RowPosition::Only => CornerRadii::uniform(r),
            RowPosition::First => CornerRadii::top(r),
            RowPosition::Last => CornerRadii::bottom(r),
            RowPosition::Middle => CornerRadii::ZERO,
        }
    }
}

/// Walk every display row in `layout` whose `buffer_row` falls in
/// `[first_buffer_row, last_buffer_row]` (inclusive), invoking `builder`
/// once per display row with that row's [`RowPosition`] within the span.
pub fn for_each_row_in_buffer_span(
    layout: &DisplayLayout,
    first_buffer_row: impl Into<BufferLine>,
    last_buffer_row: impl Into<BufferLine>,
    mut builder: impl FnMut(DisplayRow, RowPosition),
) {
    let first = first_buffer_row.into();
    let last = last_buffer_row.into();
    let len = layout
        .lines
        .iter()
        .filter(|l| l.buffer_row >= first && l.buffer_row <= last)
        .count();
    if len == 0 {
        return;
    }
    let last_idx = len - 1;
    for (i, line) in layout
        .lines
        .iter()
        .filter(|l| l.buffer_row >= first && l.buffer_row <= last)
        .enumerate()
    {
        let pos = if len == 1 {
            RowPosition::Only
        } else if i == 0 {
            RowPosition::First
        } else if i == last_idx {
            RowPosition::Last
        } else {
            RowPosition::Middle
        };
        builder(line.display_row, pos);
    }
}
