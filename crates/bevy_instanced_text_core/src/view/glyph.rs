//! Snapshot types — what to render, owned by `bevy_instanced_text_core::view`.
//!
//! These types are the renderer's data contract: a consumer (editor, chat panel,
//! log viewer) hands us styled lines + display layout; we render them. The renderer
//! does not know where the styling came from (syntax, markdown, plain text).

use bevy::platform::sync::Arc;
use bevy::prelude::*;
use bevy::text::{FontStyle, FontWeight};
use core::fmt;
use core::ops::Range;
use std::borrow::Cow;

/// Zero-based index of a logical line in the source [`super::text::TextContent`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Reflect)]
#[reflect(Default, Debug, PartialEq)]
pub struct BufferLine(pub u32);

impl BufferLine {
    /// Line zero.
    pub const ZERO: Self = Self(0);

    /// Wrap a raw line index.
    pub const fn new(index: u32) -> Self {
        Self(index)
    }

    /// The index as a `usize`.
    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }
}

impl From<u32> for BufferLine {
    fn from(value: u32) -> Self {
        Self(value)
    }
}

impl From<BufferLine> for u32 {
    fn from(value: BufferLine) -> Self {
        value.0
    }
}

impl TryFrom<usize> for BufferLine {
    type Error = core::num::TryFromIntError;

    fn try_from(value: usize) -> Result<Self, Self::Error> {
        u32::try_from(value).map(Self)
    }
}

impl fmt::Display for BufferLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Zero-based index of a laid-out visual row in [`super::display_layout::DisplayLayout`]
/// (post-fold and post-wrap).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Reflect)]
#[reflect(Default, Debug, PartialEq)]
pub struct DisplayRow(pub u32);

impl DisplayRow {
    /// Row zero.
    pub const ZERO: Self = Self(0);

    /// Wrap a raw row index.
    pub const fn new(index: u32) -> Self {
        Self(index)
    }

    /// The index as a `usize`.
    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }
}

impl From<u32> for DisplayRow {
    fn from(value: u32) -> Self {
        Self(value)
    }
}

impl From<DisplayRow> for u32 {
    fn from(value: DisplayRow) -> Self {
        value.0
    }
}

impl fmt::Display for DisplayRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// UTF-8 byte offset within a source buffer line (excluding virtual inline spans).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Reflect)]
#[reflect(Default, Debug, PartialEq)]
#[repr(transparent)]
pub struct SourceByte(pub usize);

impl SourceByte {
    /// Byte offset zero.
    pub const ZERO: Self = Self(0);
}

impl fmt::Display for SourceByte {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// UTF-8 byte offset within a rendered row's concatenated [`LayoutRow::text`]
/// (including any virtual inline spans).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Reflect)]
#[reflect(Default, Debug, PartialEq)]
#[repr(transparent)]
pub struct RowByte(pub usize);

impl RowByte {
    /// Byte offset zero.
    pub const ZERO: Self = Self(0);
}

impl fmt::Display for RowByte {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// One glyph from Bevy's text-pipeline shaping. Rendered by looking up
/// `atlas_entry` in the atlas.
///
/// `byte_index` is the cluster-start byte in the parent `LayoutRow.text` — a single
/// glyph may cover multiple bytes (ligatures, combining marks). Renderer consumers
/// that need a per-glyph color resolve it by binary-searching `LayoutRow.runs` on
/// `byte_index`.
#[derive(Clone, Copy, Debug, Reflect)]
#[reflect(Debug)]
pub struct ShapedGlyph {
    /// Pen-x at glyph start, line-local in pixels (does not include `LayoutRow.x_offset`).
    pub x: f32,
    /// First byte in `LayoutRow.text` covered by this glyph.
    pub byte_index: RowByte,
    /// Rasterized atlas entry — pass to `GlyphAtlas::get_or_rasterize_glyph`.
    pub atlas_entry: crate::atlas::GlyphAtlasEntry,
}

/// Per-line shaping result from Bevy's text pipeline. Held by `LayoutRow.shape`
/// as `Arc<LineShape>` so scroll-only frames can reuse the previous frame's
/// shape cleanly.
#[derive(Clone, Debug, Reflect)]
#[reflect(Debug)]
#[non_exhaustive]
pub struct LineShape {
    /// Shaped glyphs in visual order. Indices align 1:1 with the parley
    /// `PositionedGlyph`s they were derived from.
    pub glyphs: Vec<ShapedGlyph>,
    /// Total advance of the line in pixels — equals last glyph's pen-x + last advance.
    /// Consumed by the display-map producer to drive `ContentMetrics.max_content_width`.
    pub width: f32,
    /// Font size at which shaping was performed. Renderer compares against its own
    /// font_size and falls back to the char_width path on mismatch.
    pub font_size: f32,
    /// The font's underline and strikethrough metrics, from the first shaped
    /// run. `None` for empty or unshaped lines.
    pub decoration: Option<DecorationMetrics>,
    /// Unrounded advance of the line in pixels; `width` rounded up to a
    /// whole physical pixel. Words joined into a line add these.
    pub(crate) advance: f32,
}

/// A font's underline and strikethrough placement in logical pixels, as parley
/// reports it for a run. Offsets are from the baseline to the top of the
/// decoration, positive upward.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct DecorationMetrics {
    /// Offset from the baseline to the top of the underline.
    pub underline_offset: f32,
    /// Underline thickness.
    pub underline_size: f32,
    /// Offset from the baseline to the top of the strikethrough.
    pub strikethrough_offset: f32,
    /// Strikethrough thickness.
    pub strikethrough_size: f32,
}

bitflags::bitflags! {
    /// Text decorations applied across a [`TextStyle`]. Flags can be combined
    /// (e.g. `TextDecoration::UNDERLINE | TextDecoration::STRIKETHROUGH`).
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
    #[reflect(opaque, Default, Debug, PartialEq)]
    pub struct TextDecoration: u8 {
        /// Underline.
        const UNDERLINE      = 0b001;
        /// Strikethrough.
        const STRIKETHROUGH  = 0b010;
        /// Wavy underline (typically for diagnostics), drawn at the underline
        /// position in the underline color.
        const SQUIGGLE       = 0b100;
    }
}

/// Pure styling attributes for a span or run of text (no byte range attached).
///
/// Most fields are `Option`s with `None` meaning "use the layout default."
#[derive(Clone, Debug, PartialEq, Reflect)]
#[reflect(Debug, PartialEq)]
#[non_exhaustive]
pub struct TextStyle {
    /// Foreground (glyph) color.
    pub fg: Color,
    /// Background color behind the glyphs, if any.
    pub bg: Option<Color>,
    /// Relative font scale (e.g. `1.3` for headings). `None` = layout default (`1.0`).
    pub font_scale: Option<f32>,
    /// Horizontal skew override applied to glyphs (`~0.21` ≈ italic).
    /// `Some(0.0)` forces upright glyphs even when `italic = true` without an italic face;
    /// `None` uses the layout/synthesis default when `italic = true`.
    pub skew: Option<f32>,
    /// Corner radius of the background rectangle, in pixels.
    pub corner_radius: f32,
    /// Font weight (`100..=1000`). `None` = layout default. Weights `>= FontWeight::SEMIBOLD`
    /// select the entity's bold face when loaded, or synthesize bold if configured.
    pub font_weight: Option<FontWeight>,
    /// Italic flag. Maps `true` to the entity's italic face when loaded, or
    /// synthesizes skew when `MonoFontFaces.synthesis.italic` is enabled.
    #[deprecated(
        since = "0.1.1",
        note = "use `font_style` (Bevy's `FontStyle`) or `TextStyle::is_italic`"
    )]
    pub italic: bool,
    /// Slant of the run, like Bevy's `TextFont::style`. `None` = upright unless
    /// the deprecated `italic` flag is set. `Italic` and `Oblique` select the
    /// entity's italic face when loaded, or synthesize skew when
    /// `MonoFontFaces.synthesis.italic` is enabled; a synthesized
    /// `Oblique(Some(degrees))` leans by that angle.
    pub font_style: Option<FontStyle>,
    /// Override font for this run. `None` = use the entity's `TextFont`.
    pub font: Option<Handle<Font>>,
    /// Decorations drawn alongside the text.
    pub decoration: TextDecoration,
    /// Color of this run's own underline and squiggle, like Bevy's
    /// `UnderlineColor` on a `TextSpan`. `None` = the run's `fg`.
    pub underline_color: Option<Color>,
    /// Color of this run's own strikethrough, like Bevy's `StrikethroughColor`
    /// on a `TextSpan`. `None` = the run's `fg`.
    pub strikethrough_color: Option<Color>,
    /// View-level decorations (Bevy's `Underline` / `Strikethrough` on the
    /// view) this run opts out of.
    pub without_decoration: TextDecoration,
    /// URL or anchor target if this run is a link.
    #[reflect(ignore)]
    pub link: Option<Arc<str>>,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self::fg(Color::WHITE)
    }
}

impl TextStyle {
    /// Foreground-only style. Every other attribute stays at its layout default;
    /// chain `.with_*` / `.italic()` to layer on more attributes.
    #[allow(
        deprecated,
        reason = "keeps the deprecated `italic` flag in step until 0.2"
    )]
    pub fn fg(fg: Color) -> Self {
        Self {
            fg,
            bg: None,
            font_scale: None,
            skew: None,
            corner_radius: 0.0,
            font_weight: None,
            italic: false,
            font_style: None,
            font: None,
            decoration: TextDecoration::empty(),
            underline_color: None,
            strikethrough_color: None,
            without_decoration: TextDecoration::empty(),
            link: None,
        }
    }

    /// Set the background color.
    pub fn with_bg(mut self, bg: Color) -> Self {
        self.bg = Some(bg);
        self
    }

    /// Set the relative font scale.
    pub fn with_scale(mut self, font_scale: f32) -> Self {
        self.font_scale = Some(font_scale);
        self
    }

    /// Set the horizontal skew applied to glyphs.
    pub fn with_skew(mut self, skew: f32) -> Self {
        self.skew = Some(skew);
        self
    }

    /// Set the background corner radius, in pixels.
    pub fn with_corner_radius(mut self, corner_radius: f32) -> Self {
        self.corner_radius = corner_radius;
        self
    }

    /// Set the font weight.
    pub fn with_weight(mut self, font_weight: FontWeight) -> Self {
        self.font_weight = Some(font_weight);
        self
    }

    /// Mark the run italic.
    pub fn italic(self) -> Self {
        self.with_font_style(FontStyle::Italic)
    }

    /// Set the run's slant, like Bevy's `TextFont::style`.
    #[allow(
        deprecated,
        reason = "keeps the deprecated `italic` flag in step until 0.2"
    )]
    pub fn with_font_style(mut self, font_style: FontStyle) -> Self {
        self.italic = !matches!(font_style, FontStyle::Normal);
        self.font_style = Some(font_style);
        self
    }

    /// Whether the run is drawn slanted: `font_style` is `Italic` or
    /// `Oblique`, or, without a `font_style`, the deprecated `italic` flag.
    #[allow(
        deprecated,
        reason = "keeps the deprecated `italic` flag in step until 0.2"
    )]
    pub fn is_italic(&self) -> bool {
        self.font_style
            .map_or(self.italic, |style| !matches!(style, FontStyle::Normal))
    }

    /// The skew a synthesized `Oblique(Some(degrees))` run leans by, if any.
    pub fn oblique_skew(&self) -> Option<f32> {
        match self.font_style {
            Some(FontStyle::Oblique(Some(degrees))) => Some(degrees.to_radians().tan()),
            _ => None,
        }
    }

    /// Use `font` for this run instead of the view's font.
    pub fn with_font(mut self, font: Handle<Font>) -> Self {
        self.font = Some(font);
        self
    }

    /// Set the decorations (underline, strikethrough, squiggle) drawn on this run.
    pub fn with_decoration(mut self, decoration: TextDecoration) -> Self {
        self.decoration = decoration;
        self
    }

    /// Set the color of this run's own underline and squiggle.
    pub fn with_underline_color(mut self, color: Color) -> Self {
        self.underline_color = Some(color);
        self
    }

    /// Set the color of this run's own strikethrough.
    pub fn with_strikethrough_color(mut self, color: Color) -> Self {
        self.strikethrough_color = Some(color);
        self
    }

    /// Opt this run out of the view-level decorations in `decoration`.
    pub fn without_decoration(mut self, decoration: TextDecoration) -> Self {
        self.without_decoration = decoration;
        self
    }

    /// Attach a link target to this run.
    pub fn with_link(mut self, link: impl Into<Arc<str>>) -> Self {
        self.link = Some(link.into());
        self
    }
}

/// A styled run bound to a [`RowByte`] range within a [`LayoutRow::text`].
/// Sorted by `byte_range.start`, non-overlapping.
#[derive(Clone, Debug, PartialEq, Reflect)]
#[reflect(Debug, PartialEq)]
#[non_exhaustive]
pub struct StyledRun {
    /// Byte range within the parent [`LayoutRow::text`].
    pub byte_range: Range<RowByte>,
    /// Styling of the run.
    pub style: TextStyle,
}

impl StyledRun {
    /// Create a run covering `byte_range` with `style`.
    pub fn new(byte_range: Range<RowByte>, style: TextStyle) -> Self {
        Self { byte_range, style }
    }
}

/// One display row's worth of text + styling, ready to render.
///
/// Produced by [`crate::view::layout_produce::produce_layouts`]. Folding, soft-wrap,
/// and tab expansion have already been applied — `text` is what appears on
/// screen for this row and `runs` covers it.
#[derive(Clone, Debug, Reflect)]
#[reflect(Debug)]
pub struct LayoutRow {
    /// Display row index (0-based, post-fold/wrap).
    pub display_row: DisplayRow,
    /// Source buffer line. Multiple display rows may share a buffer line when wrapped.
    pub buffer_row: BufferLine,
    /// Byte offset within the source buffer line where this row's `text` begins.
    /// Always `SourceByte::ZERO` for non-wrapped rows; for soft-wrap continuations
    /// it's the byte index in the source line at which this row picks up.
    pub buffer_byte_offset: SourceByte,
    /// True when this row is a soft-wrap continuation of the previous row.
    pub is_wrap_continuation: bool,
    /// Pre-computed Y position in pixels relative to the layout origin.
    pub y_top: f32,
    /// Per-line X offset (indent, right-align, soft-wrap continuation).
    pub x_offset: f32,
    /// The text to render for this row, post-fold/wrap/tab expansion.
    pub text: String,
    /// Styled runs covering `text`. Sorted by `byte_range.start`, non-overlapping.
    /// Empty = render as plain text using the layout's default foreground.
    pub runs: Vec<StyledRun>,
    /// Optional full-line background.
    pub line_bg: Option<Color>,
    /// Per-row line-height override in pixels. `None` = use the layout's global `line_height`.
    pub line_height: Option<f32>,
    /// Per-glyph advances from Bevy text-pipeline shaping. `None` = use the layout's
    /// `char_width` fallback.
    pub shape: Option<Arc<LineShape>>,
    /// Byte ranges in `text` that came from `FormattedSpan { is_virtual: true }`
    /// — inline decoration text that shapes with the row but is invisible
    /// to source-byte-addressed APIs (cursor, selection, `x_at_byte`, `byte_at_x`).
    /// Sorted, non-overlapping, in `text`-relative [`RowByte`] coordinates.
    pub virtual_byte_ranges: Vec<Range<RowByte>>,
}

/// Strip one trailing line terminator (`"\n"`, `"\r\n"` or a lone `"\r"`)
/// from a line of text.
pub fn trim_line_end(text: &str) -> &str {
    let text = text.strip_suffix('\n').unwrap_or(text);
    text.strip_suffix('\r').unwrap_or(text)
}

/// Whether `ch` breaks a line in Unicode terms: CR, LF, VT, FF, NEL, LS or PS.
pub fn is_line_break_char(ch: char) -> bool {
    matches!(
        ch,
        '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

/// The text to hand to the shaper for a row: the line terminator is removed
/// and every other line-break character is replaced by a blank of the same
/// UTF-8 length, so byte offsets into the result equal byte offsets into
/// `text` and the shaper never starts a new line inside a row.
pub fn shaping_text(text: &str) -> Cow<'_, str> {
    let text = trim_line_end(text);
    if !text.chars().any(is_line_break_char) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(
        text.chars()
            .map(|c| match c {
                c if !is_line_break_char(c) => c,
                _ => match c.len_utf8() {
                    1 => ' ',
                    2 => '\u{a0}',
                    _ => '\u{2003}',
                },
            })
            .collect(),
    )
}

impl LayoutRow {
    /// Translate a source-byte offset (a byte the cursor can occupy — one
    /// that exists in the source buffer, not inserted by a virtual span)
    /// into the corresponding [`RowByte`] offset in `text`.
    pub fn concat_byte_for_source_byte(&self, source_byte: SourceByte) -> RowByte {
        let mut concat = source_byte.0;
        for range in &self.virtual_byte_ranges {
            if range.start.0 <= concat {
                concat += range.end.0 - range.start.0;
            } else {
                break;
            }
        }
        RowByte(concat)
    }

    /// Translate a [`RowByte`] offset in `text` into the corresponding [`SourceByte`]
    /// offset in the source buffer line. Concat bytes falling inside a virtual range
    /// snap to the left boundary of that virtual gap.
    pub fn source_byte_for_concat_byte(&self, concat_byte: RowByte) -> SourceByte {
        let mut source = concat_byte.0;
        for range in &self.virtual_byte_ranges {
            if range.end.0 <= concat_byte.0 {
                source -= range.end.0 - range.start.0;
            } else if range.start.0 <= concat_byte.0 {
                source -= concat_byte.0 - range.start.0;
                break;
            } else {
                break;
            }
        }
        SourceByte(source)
    }

    /// `Some(range)` if `concat_byte` falls inside a virtual range on this row.
    pub fn virtual_range_at_concat_byte(&self, concat_byte: RowByte) -> Option<Range<RowByte>> {
        self.virtual_byte_ranges
            .iter()
            .find(|r| r.start <= concat_byte && concat_byte < r.end)
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_with_virtuals(virtual_ranges: Vec<Range<RowByte>>) -> LayoutRow {
        LayoutRow {
            display_row: DisplayRow(0),
            buffer_row: BufferLine(0),
            buffer_byte_offset: SourceByte::ZERO,
            is_wrap_continuation: false,
            y_top: 0.0,
            x_offset: 0.0,
            text: "let x: i32 = 1;".to_string(),
            runs: Vec::new(),
            line_bg: None,
            line_height: None,
            shape: None,
            virtual_byte_ranges: virtual_ranges,
        }
    }

    #[test]
    fn no_virtual_ranges_is_identity_mapping() {
        let row = row_with_virtuals(vec![]);
        for b in 0..=15 {
            assert_eq!(row.concat_byte_for_source_byte(SourceByte(b)), RowByte(b));
            assert_eq!(row.source_byte_for_concat_byte(RowByte(b)), SourceByte(b));
        }
    }

    #[test]
    fn single_virtual_range_roundtrips_and_snaps_interior() {
        let row = row_with_virtuals(vec![RowByte(5)..RowByte(10)]);
        assert_eq!(row.concat_byte_for_source_byte(SourceByte(0)), RowByte(0));
        assert_eq!(row.concat_byte_for_source_byte(SourceByte(4)), RowByte(4));
        assert_eq!(row.concat_byte_for_source_byte(SourceByte(5)), RowByte(10));
        assert_eq!(row.concat_byte_for_source_byte(SourceByte(6)), RowByte(11));

        assert_eq!(row.source_byte_for_concat_byte(RowByte(4)), SourceByte(4));
        assert_eq!(row.source_byte_for_concat_byte(RowByte(5)), SourceByte(5));
        assert_eq!(row.source_byte_for_concat_byte(RowByte(7)), SourceByte(5));
        assert_eq!(row.source_byte_for_concat_byte(RowByte(9)), SourceByte(5));
        assert_eq!(row.source_byte_for_concat_byte(RowByte(10)), SourceByte(5));
        assert_eq!(row.source_byte_for_concat_byte(RowByte(11)), SourceByte(6));
    }

    #[test]
    fn multiple_virtual_ranges_accumulate_shifts() {
        let row = row_with_virtuals(vec![RowByte(2)..RowByte(5), RowByte(8)..RowByte(12)]);
        assert_eq!(row.concat_byte_for_source_byte(SourceByte(1)), RowByte(1));
        assert_eq!(row.concat_byte_for_source_byte(SourceByte(2)), RowByte(5));
        assert_eq!(row.concat_byte_for_source_byte(SourceByte(4)), RowByte(7));
        assert_eq!(row.concat_byte_for_source_byte(SourceByte(5)), RowByte(12));
        assert_eq!(row.concat_byte_for_source_byte(SourceByte(6)), RowByte(13));

        assert_eq!(row.source_byte_for_concat_byte(RowByte(7)), SourceByte(4));
        assert_eq!(row.source_byte_for_concat_byte(RowByte(10)), SourceByte(5));
        assert_eq!(row.source_byte_for_concat_byte(RowByte(12)), SourceByte(5));
        assert_eq!(row.source_byte_for_concat_byte(RowByte(13)), SourceByte(6));
    }

    #[test]
    fn virtual_range_at_concat_byte_detects_interior_only() {
        let row = row_with_virtuals(vec![RowByte(5)..RowByte(10)]);
        assert_eq!(row.virtual_range_at_concat_byte(RowByte(4)), None);
        assert_eq!(
            row.virtual_range_at_concat_byte(RowByte(5)),
            Some(RowByte(5)..RowByte(10))
        );
        assert_eq!(
            row.virtual_range_at_concat_byte(RowByte(9)),
            Some(RowByte(5)..RowByte(10))
        );
        assert_eq!(row.virtual_range_at_concat_byte(RowByte(10)), None);
    }

    #[test]
    fn shaping_text_keeps_byte_offsets_and_removes_breaks() {
        assert_eq!(trim_line_end("ab\r\n"), "ab");
        assert_eq!(trim_line_end("ab\r"), "ab");
        assert_eq!(trim_line_end("ab\n"), "ab");
        assert_eq!(shaping_text("ab\r\n"), "ab");
        for ch in ['\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}'] {
            let input = format!("a{ch}b");
            let out = shaping_text(&input);
            assert_eq!(out.len(), input.len(), "{ch:?}");
            assert!(!out.chars().any(is_line_break_char), "{ch:?}");
            assert!(out.starts_with('a') && out.ends_with('b'));
        }
    }

    #[test]
    fn font_style_drives_italic_like_bevy_text_font() {
        let upright = TextStyle::fg(Color::WHITE);
        assert!(!upright.is_italic());
        assert!(TextStyle::fg(Color::WHITE).italic().is_italic());
        assert!(
            TextStyle::fg(Color::WHITE)
                .with_font_style(FontStyle::Oblique(None))
                .is_italic()
        );
        // An explicit `Normal` overrides the deprecated flag.
        let mut normal = TextStyle::fg(Color::WHITE).with_font_style(FontStyle::Normal);
        #[allow(deprecated, reason = "exercises the deprecated flag")]
        {
            normal.italic = true;
        }
        assert!(!normal.is_italic());
    }

    #[test]
    fn oblique_angle_becomes_skew() {
        let skew = TextStyle::fg(Color::WHITE)
            .with_font_style(FontStyle::Oblique(Some(45.0)))
            .oblique_skew()
            .unwrap();
        assert!((skew - 1.0).abs() < 1e-5);
        assert_eq!(TextStyle::fg(Color::WHITE).italic().oblique_skew(), None);
    }
}
