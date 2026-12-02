//! Generic text state component ([`InstancedText<T>`]) and buffer abstraction ([`TextContent`]).

use core::ops::{Deref, DerefMut, Range};
use std::borrow::Cow;

use bevy::prelude::*;
use bevy::text::{LineHeight as BevyLineHeight, TextColor, TextFont, TextLayout};

use super::font::{AutoCellWidth, MonoCellWidth};
use super::overlay::{TextOverlays, TextUnderlays};

/// Read-only buffer contract between [`InstancedText<T>`] and the layout /
/// interaction crates. Implement for ropes, gap buffers, or terminal grids.
pub trait TextContent: Send + Sync + 'static {
    fn line_count(&self) -> usize;

    /// Line `i` including trailing `\n` if any. Out-of-bounds returns `""`.
    fn line(&self, i: usize) -> Cow<'_, str>;

    /// Total number of Unicode scalar values (`char`s) in the document.
    ///
    /// Default iterates lines; O(N) on `String`. Override with O(1) on ropes.
    fn char_count(&self) -> usize {
        if let Some(s) = self.as_contiguous_str() {
            return s.chars().count();
        }
        (0..self.line_count())
            .map(|i| self.line(i).chars().count())
            .sum()
    }

    /// Zero-based line containing `char_index` (clamped to `char_count()`).
    ///
    /// Default walks lines; O(N). Override with O(log N) on ropes.
    fn char_to_line(&self, char_index: usize) -> usize {
        if let Some(s) = self.as_contiguous_str() {
            let mut seen = 0usize;
            for (line_idx, seg) in s.split('\n').enumerate() {
                let seg_chars = seg.chars().count();
                if char_index <= seen + seg_chars {
                    return line_idx;
                }
                seen += seg_chars + 1;
            }
            return self.line_count().saturating_sub(1);
        }
        let n = self.line_count();
        let mut seen = 0usize;
        for i in 0..n {
            let len = self.line(i).chars().count();
            if char_index < seen + len || i + 1 == n {
                return i;
            }
            seen += len;
        }
        n.saturating_sub(1)
    }

    /// Starting `char` index of `line_index` (clamped to `line_count()`).
    ///
    /// Default sums preceding lines; O(N). Override with O(log N) on ropes.
    fn line_to_char(&self, line_index: usize) -> usize {
        let clamped = line_index.min(self.line_count());
        if let Some(s) = self.as_contiguous_str() {
            let mut seen = 0usize;
            for (i, seg) in s.split('\n').enumerate() {
                if i == clamped {
                    return seen;
                }
                seen += seg.chars().count() + 1;
            }
            return seen;
        }
        (0..clamped).map(|i| self.line(i).chars().count()).sum()
    }

    /// Length of `line_index` in `char`s, excluding trailing `\r`/`\n`.
    ///
    /// Default counts chars on `self.line(line_index)`; override on ropes for O(log N).
    fn line_len_chars(&self, line_index: usize) -> usize {
        let l = self.line(line_index);
        let stripped = l.strip_suffix('\n').unwrap_or(&l);
        stripped
            .strip_suffix('\r')
            .unwrap_or(stripped)
            .chars()
            .count()
    }

    /// Extract a range of `char`s as a owned `String`.
    ///
    /// Default iterates `line_index`; override on ropes for O(log N + M).
    fn slice_chars(&self, range: Range<usize>) -> String {
        if range.start >= range.end {
            return String::new();
        }
        if let Some(s) = self.as_contiguous_str() {
            return s
                .chars()
                .skip(range.start)
                .take(range.end - range.start)
                .collect();
        }
        let mut out = String::new();
        let start_line = self.char_to_line(range.start);
        let mut cursor = self.line_to_char(start_line);
        for i in start_line..self.line_count() {
            if cursor >= range.end {
                break;
            }
            let line = self.line(i);
            for ch in line.chars() {
                if cursor >= range.end {
                    break;
                }
                if cursor >= range.start {
                    out.push(ch);
                }
                cursor += 1;
            }
        }
        out
    }

    /// Full document text when backed by contiguous UTF-8 memory.
    ///
    /// Allows callers (O(L) line-width scans, contiguous regex) to avoid per-line
    /// `Cow` allocations. Non-contiguous ropes return `None`.
    fn as_contiguous_str(&self) -> Option<&str> {
        None
    }
}

/// Byte slice for line `i` (with trailing `\n`) within contiguous UTF-8 text.
fn line_slice(body: &str, i: usize) -> &str {
    let bytes = body.as_bytes();
    let mut start = 0usize;
    for _ in 0..i {
        match memchr(b'\n', &bytes[start..]) {
            Some(p) => start += p + 1,
            None => return "",
        }
    }
    if start > bytes.len() {
        return "";
    }
    let end = match memchr(b'\n', &bytes[start..]) {
        Some(p) => start + p + 1,
        None => bytes.len(),
    };
    &body[start..end]
}

#[inline]
fn memchr(needle: u8, haystack: &[u8]) -> Option<usize> {
    haystack.iter().position(|&b| b == needle)
}

fn line_count_of(body: &str) -> usize {
    if body.is_empty() {
        return 1;
    }
    body.as_bytes().iter().filter(|&&b| b == b'\n').count() + 1
}

/// `String` content is addressed by scanning for newlines, so looking up a
/// line costs O(line index) and a pass over every line is O(n²) in the worst
/// case. Use a rope-backed [`TextContent`] for large documents.
impl TextContent for String {
    fn line_count(&self) -> usize {
        line_count_of(self)
    }

    fn as_contiguous_str(&self) -> Option<&str> {
        Some(self)
    }

    fn line(&self, i: usize) -> Cow<'_, str> {
        Cow::Borrowed(line_slice(self, i))
    }

    fn line_len_chars(&self, i: usize) -> usize {
        let l = line_slice(self, i);
        let stripped = l.strip_suffix('\n').unwrap_or(l);
        stripped
            .strip_suffix('\r')
            .unwrap_or(stripped)
            .chars()
            .count()
    }
}

/// The engine's text-view component — the instanced-text analog of Bevy UI's
/// [`bevy::ui::widget::Text`]. Wraps any [`TextContent`] type: use `String`
/// for labels, plug in a rope for editors, or a grid for terminals.
///
/// Spawning this component automatically inserts the required Bevy UI and
/// renderer components (`Node`, `TextFont`, `TextColor`,
/// `TextLayout`, `LineHeight`, `MonoCellWidth`, `ContentMetrics`,
/// `TextUnderlays`, `TextOverlays`). [`DisplayLayout`](super::display_layout::DisplayLayout)
/// is inserted on the first [`produce_layouts`](super::layout_produce::produce_layouts) pass.
#[derive(Component)]
#[require(
    Node,
    TextFont,
    TextColor,
    TextLayout,
    BevyLineHeight = BevyLineHeight::RelativeToFont(1.5),
    MonoCellWidth,
    AutoCellWidth,
    ContentMetrics,
    TextUnderlays,
    TextOverlays,
)]
pub struct InstancedText<T: TextContent>(pub T);

impl<T: TextContent> InstancedText<T> {
    /// Construct from anything that converts into `T`.
    pub fn new(content: impl Into<T>) -> Self {
        Self(content.into())
    }
}

impl<T: TextContent> Deref for InstancedText<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: TextContent> DerefMut for InstancedText<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T: TextContent + Default> Default for InstancedText<T> {
    fn default() -> Self {
        Self(T::default())
    }
}

impl<T: TextContent> From<T> for InstancedText<T> {
    fn from(content: T) -> Self {
        Self(content)
    }
}

/// Recomputable layout cache — widest shaped line, used by scroll UI to size horizontal extent.
#[derive(Component, Default, Reflect)]
#[reflect(Component, Default)]
pub struct ContentMetrics {
    pub max_content_width: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_contiguous_text_content_matches_utf8() {
        let s = String::from("▶ alpha\n→ beta\n");
        assert_eq!(s.line_count(), 3);
        assert_eq!(s.char_count(), 15);
        assert_eq!(s.line_to_char(0), 0);
        assert_eq!(s.line_to_char(1), 8);
        assert_eq!(s.line_to_char(2), 15);
        assert_eq!(s.char_to_line(0), 0);
        assert_eq!(s.char_to_line(7), 0);
        assert_eq!(s.char_to_line(8), 1);
        assert_eq!(s.char_to_line(14), 1);
        assert_eq!(s.line_len_chars(0), 7);
        assert_eq!(s.line_len_chars(1), 6);
        assert_eq!(s.line_len_chars(2), 0);
        assert_eq!(s.slice_chars(2..10), "alpha\n→ ");
    }
}
