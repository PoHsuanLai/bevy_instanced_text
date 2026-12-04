//! Plain-data Components that plug into `produce_layouts`.
//!
//! The engine's layout system queries each `InstancedText<T>` entity for these
//! components. They're optional: an entity without [`HiddenLines`] shows every
//! line; one without [`LineStyles`] renders with `DisplayLayout::default_fg`.

use bevy::platform::collections::{HashMap, HashSet};
use bevy::platform::sync::Arc;
use bevy::prelude::*;
use thiserror::Error;

use super::glyph::{BufferLine, TextStyle};

/// Errors returned by [`styled_line`] and [`styled_lines`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum StyledLinesError {
    #[error(
        "styled span on line {line} contains '\\n'; split multi-line spans across entries in `styled_lines`"
    )]
    /// A span on the line contains a newline.
    NewlineInSpan {
        /// The offending buffer line.
        line: usize,
    },
    /// The line count does not fit in a `BufferLine`.
    #[error("line count {count} exceeds BufferLine capacity (u32::MAX)")]
    TooManyLines {
        /// The number of lines supplied.
        count: usize,
    },
}

/// Optional immutable component on an `InstancedText<T>` entity selecting which
/// buffer lines the engine hides (e.g. folded regions). Absent => every line is visible.
///
/// Replace the whole component when changing hidden lines.
#[derive(Component, Default, Clone, Debug, PartialEq, Eq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
#[component(immutable)]
pub struct HiddenLines(pub Arc<HashSet<BufferLine>>);

impl HiddenLines {
    /// Hide exactly `lines`.
    pub fn new(lines: HashSet<BufferLine>) -> Self {
        Self(Arc::new(lines))
    }

    /// Hide the given lines.
    pub fn from_lines<I, L>(lines: I) -> Self
    where
        I: IntoIterator<Item = L>,
        L: Into<BufferLine>,
    {
        Self::new(lines.into_iter().map(Into::into).collect())
    }

    /// Whether `buffer_line` is shown.
    pub fn is_visible(&self, buffer_line: impl Into<BufferLine>) -> bool {
        !self.0.contains(&buffer_line.into())
    }
}

/// Optional immutable component on an `InstancedText<T>` entity carrying styled runs
/// per buffer line. Absent => every line renders with `default_fg`.
///
/// Producers (e.g. syntax highlighters) compute styled runs for the visible
/// buffer-line window via [`super::layout_produce::visible_buffer_range`] and
/// replace the component with a fresh `LineStyles::new(...)`.
///
/// **Single-writer rule**: at most one system per entity should write
/// `LineStyles` per frame.
#[derive(Component, Default, Clone, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
#[component(immutable)]
pub struct LineStyles {
    /// Maps `buffer_line → styled runs`. Sparse: only the visible window is
    /// populated. Lines absent from the map render plain.
    pub by_line: Arc<HashMap<BufferLine, Vec<FormattedSpan>>>,
}

impl LineStyles {
    /// Create styles from a per-line span map.
    pub fn new(by_line: HashMap<BufferLine, Vec<FormattedSpan>>) -> Self {
        Self {
            by_line: Arc::new(by_line),
        }
    }

    /// Returns the spans for `buffer_line`, or `None` if it isn't styled.
    pub fn get(&self, buffer_line: impl Into<BufferLine>) -> Option<&[FormattedSpan]> {
        self.by_line.get(&buffer_line.into()).map(Vec::as_slice)
    }
}

/// Soft-wrap overrides.
///
/// Like Bevy's `Text`, a view wraps to its node's content width unless its
/// [`TextLayout`](bevy::text::TextLayout) uses `LineBreak::NoWrap`. `width`
/// overrides that width; continuation rows are inset by `indent_px`.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(Component, Default, Debug, PartialEq)]
pub struct TextWrap {
    /// Row width in logical pixels. `None` = the node's content width.
    pub width: Option<f32>,
    /// Continuation-row left inset in pixels.
    pub indent_px: f32,
}

/// One styled span: text payload plus its [`TextStyle`]. The element type of
/// [`LineStyles`].
///
/// Producers concatenate `text` payloads to form the line that gets shaped;
/// the engine computes exact `StyledRun::byte_range` intervals as it builds the row.
///
/// `is_virtual` marks the span as inline decoration text — it participates
/// in shaping (subsequent glyphs are pushed right) but is invisible to
/// source-byte-addressed APIs (cursor, selection, `DisplayLayout::x_at_byte`,
/// `DisplayLayout::byte_at_x`).
#[derive(Clone, Debug, PartialEq, Reflect)]
#[reflect(Debug, PartialEq)]
pub struct FormattedSpan {
    /// Span text.
    pub text: String,
    /// Span style.
    pub style: TextStyle,
    /// Whether the span is virtual: rendered but not part of the buffer.
    pub is_virtual: bool,
}

impl FormattedSpan {
    /// Construct a visible (non-virtual) styled span.
    pub fn new(text: impl Into<String>, style: TextStyle) -> Self {
        Self {
            text: text.into(),
            style,
            is_virtual: false,
        }
    }

    /// Construct a virtual inline decoration span (inlay hint, ghost text, etc.).
    pub fn virtual_inline(text: impl Into<String>, style: TextStyle) -> Self {
        Self {
            text: text.into(),
            style,
            is_virtual: true,
        }
    }
}

/// Build the `(text, LineStyles)` pair for a **single** styled line from
/// `(text, style)` segments.
///
/// ```rust
/// # use bevy::prelude::*;
/// # use bevy::text::FontWeight;
/// # use bevy_instanced_text_core::prelude::*;
/// # fn sys(mut commands: Commands) -> Result<(), StyledLinesError> {
/// let (text, styles) = styled_line([
///     ("normal ", TextStyle::fg(Color::WHITE)),
///     ("bold blue", TextStyle::fg(Color::srgb(0.4, 0.6, 1.0)).with_weight(FontWeight::BOLD)),
/// ])?;
/// commands.spawn((InstancedText::<String>::new(text), styles));
/// # Ok(())
/// # }
/// ```
pub fn styled_line<S>(
    segments: impl IntoIterator<Item = (S, TextStyle)>,
) -> Result<(String, LineStyles), StyledLinesError>
where
    S: Into<String>,
{
    styled_lines([segments])
}

/// Build the `(text, LineStyles)` pair for **multiple** styled lines. Each
/// inner iterator is one line's `(text, style)` segments; lines are joined
/// with `\n` to form the returned buffer string, and each line's spans are keyed
/// to its [`BufferLine`].
///
/// ```rust
/// # use bevy::prelude::*;
/// # use bevy_instanced_text_core::prelude::*;
/// # fn sys(mut commands: Commands) -> Result<(), StyledLinesError> {
/// let (kw, name, dim) = (Color::srgb(0.8,0.5,0.9), Color::WHITE, Color::srgb(0.5,0.5,0.5));
/// let (text, styles) = styled_lines([
///     vec![("fn ", TextStyle::fg(kw)), ("main", TextStyle::fg(name))],
///     vec![("  body", TextStyle::fg(dim))],
/// ])?;
/// commands.spawn((InstancedText::<String>::new(text), styles));
/// # Ok(())
/// # }
/// ```
pub fn styled_lines<S, Line, Lines>(lines: Lines) -> Result<(String, LineStyles), StyledLinesError>
where
    S: Into<String>,
    Line: IntoIterator<Item = (S, TextStyle)>,
    Lines: IntoIterator<Item = Line>,
{
    let mut buffer = String::new();
    let mut by_line: HashMap<BufferLine, Vec<FormattedSpan>> = HashMap::new();

    for (line_index, segments) in lines.into_iter().enumerate() {
        let buffer_line =
            BufferLine::try_from(line_index).map_err(|_| StyledLinesError::TooManyLines {
                count: line_index + 1,
            })?;
        if line_index > 0 {
            buffer.push('\n');
        }
        let mut runs = Vec::new();
        for (seg_text, style) in segments {
            let seg: String = seg_text.into();
            if seg.contains('\n') {
                return Err(StyledLinesError::NewlineInSpan { line: line_index });
            }
            buffer.push_str(&seg);
            runs.push(FormattedSpan::new(seg, style));
        }
        if !runs.is_empty() {
            by_line.insert(buffer_line, runs);
        }
    }

    Ok((buffer, LineStyles::new(by_line)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styled_line_derives_text_from_segments() {
        let blue = Color::srgb(0.4, 0.6, 1.0);
        let (text, styles) = styled_line([
            ("normal ", TextStyle::fg(Color::WHITE)),
            ("blue", TextStyle::fg(blue)),
        ])
        .expect("valid styled line");
        assert_eq!(text, "normal blue");
        let runs = styles.get(0u32).expect("line 0 styled");
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].text, "normal ");
        assert_eq!(runs[1].text, "blue");
        assert!(!runs[0].is_virtual);
    }

    #[test]
    fn styled_lines_joins_with_newline_and_keys_per_line() {
        let blue = Color::srgb(0.4, 0.6, 1.0);
        let (text, styles) = styled_lines([
            vec![
                ("fn ", TextStyle::fg(Color::WHITE)),
                ("main", TextStyle::fg(blue)),
            ],
            vec![("  body", TextStyle::fg(Color::srgb(0.5, 0.5, 0.5)))],
        ])
        .expect("valid styled lines");
        assert_eq!(text, "fn main\n  body");
        assert_eq!(styles.get(0u32).map(|r| r.len()), Some(2));
        assert_eq!(styles.get(1u32).map(|r| r.len()), Some(1));
        assert_eq!(styles.get(1u32).unwrap()[0].text, "  body");
    }

    #[test]
    fn empty_line_is_not_keyed() {
        let (text, styles) = styled_lines([
            vec![("a", TextStyle::fg(Color::WHITE))],
            Vec::<(&str, _)>::new(),
        ])
        .expect("valid styled lines");
        assert_eq!(text, "a\n");
        assert!(styles.get(0u32).is_some());
        assert!(styles.get(1u32).is_none());
    }

    #[test]
    fn styled_line_rejects_embedded_newline() {
        let err = styled_line([("hello\nworld", TextStyle::fg(Color::WHITE))]).unwrap_err();
        assert_eq!(err, StyledLinesError::NewlineInSpan { line: 0 });
    }
}
