//! `TextContent` trait, generic `InstancedText<T>`, and content metrics.
//!
//! Scroll state is `bevy::ui::ScrollPosition` — read it directly from the
//! same entity. The engine performs no animation; hosts that want smooth
//! scroll write `ScrollPosition` themselves.

use std::borrow::Cow;
use std::ops::{Deref, DerefMut, Range};

use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy::text::{
    LineHeight as BevyLineHeight, TextBackgroundColor, TextColor, TextFont, TextLayout,
};
use bevy::ui::Node;

use super::font::{MonoCellWidth, MonoFontFaces};
use super::overlay::{TextOverlays, TextUnderlays};
use super::pipeline::DisplayLayout;

/// Minimum interface the layout engine and picking observers need from a
/// text buffer.
///
/// Implement this on any type to use it as the backing store for an
/// [`InstancedText`]. The engine calls the three required methods during
/// layout; the five default-implemented methods support hit-testing,
/// contiguous fast paths, and selection. A rope-backed type should override the
/// defaults for O(log n) indexing.
pub trait TextContent: Send + Sync + 'static {
    /// Total number of lines, including a trailing empty line when the
    /// content ends with `\n` (matching ropey's `len_lines()` convention).
    fn line_count(&self) -> usize;
    /// Text of line `i` (0-based), including its trailing `\n` if present.
    fn line(&self, i: usize) -> Cow<'_, str>;
    /// Character count of line `i`, excluding the trailing `\n`.
    fn line_len_chars(&self, i: usize) -> usize;

    /// The whole buffer as one `&str`, when it is stored contiguously.
    ///
    /// Lets whole-buffer passes walk the text once rather than calling
    /// [`line`](Self::line) per index, which is O(i) for contiguous types and
    /// quadratic over a full scan. Chunked types (ropes, grids) return `None`.
    fn as_contiguous_str(&self) -> Option<&str> {
        None
    }

    /// Total character count across all lines (including trailing `\n` chars).
    fn char_count(&self) -> usize {
        if let Some(body) = self.as_contiguous_str() {
            return body.chars().count();
        }
        (0..self.line_count())
            .map(|i| self.line(i).chars().count())
            .sum()
    }

    /// Char offset where line `line` begins. `line == line_count()` returns
    /// the total char count (one-past-the-end convention).
    fn line_to_char(&self, line: usize) -> usize {
        if let Some(body) = self.as_contiguous_str() {
            if line == 0 {
                return 0;
            }
            let bytes = body.as_bytes();
            let mut start = 0usize;
            for _ in 0..line {
                match memchr(b'\n', &bytes[start..]) {
                    Some(p) => start += p + 1,
                    None => return body.chars().count(),
                }
            }
            return body[..start].chars().count();
        }
        let n = self.line_count();
        let upper = line.min(n);
        (0..upper).map(|i| self.line(i).chars().count()).sum()
    }

    /// Line that contains char offset `ch`. Returns the last line index
    /// when `ch >= char_count()`.
    fn char_to_line(&self, ch: usize) -> usize {
        if let Some(body) = self.as_contiguous_str() {
            if body.is_empty() || ch == 0 {
                return 0;
            }
            let mut line_idx = 0usize;
            for (ci, c) in body.chars().enumerate() {
                if ci >= ch {
                    return line_idx;
                }
                if c == '\n' {
                    line_idx += 1;
                }
            }
            return line_idx;
        }
        let mut acc = 0usize;
        let n = self.line_count();
        for i in 0..n {
            let len = self.line(i).chars().count();
            if ch < acc + len {
                return i;
            }
            acc += len;
        }
        n.saturating_sub(1)
    }

    /// Char range as a string. Uses O(N) single-pass slicing when backed by a
    /// contiguous `&str`, or walks lines otherwise. Rope implementations should
    /// override.
    fn slice_chars(&self, range: Range<usize>) -> Cow<'_, str> {
        if let Some(body) = self.as_contiguous_str() {
            let start = range.start;
            let end = range.end;
            if start >= end {
                return Cow::Borrowed("");
            }
            let mut byte_start = body.len();
            let mut byte_end = body.len();
            for (ci, (bi, _)) in body.char_indices().enumerate() {
                if ci == start {
                    byte_start = bi;
                }
                if ci == end {
                    byte_end = bi;
                    break;
                }
            }
            return if byte_start >= byte_end {
                Cow::Borrowed("")
            } else {
                Cow::Borrowed(&body[byte_start..byte_end])
            };
        }
        let total = self.char_count();
        let start = range.start.min(total);
        let end = range.end.min(total).max(start);
        if start == end {
            return Cow::Owned(String::new());
        }
        let mut out = String::with_capacity(end - start);
        let mut acc = 0usize;
        for i in 0..self.line_count() {
            let line = self.line(i);
            let len = line.chars().count();
            let line_end = acc + len;
            if line_end <= start {
                acc = line_end;
                continue;
            }
            if acc >= end {
                break;
            }
            let local_start = start.saturating_sub(acc);
            let local_end = (end - acc).min(len);
            out.extend(line.chars().skip(local_start).take(local_end - local_start));
            acc = line_end;
        }
        Cow::Owned(out)
    }
}

/// Compute `line(i)` for a `&str` body following the ropey convention:
/// the slice **includes its trailing `\n`** when one is present. The final
/// virtual empty line after a trailing newline is reported as `""`.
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

/// Byte-wise `\n` search. Faster than `str::find('\n')` (`CharSearcher`) on hot paths.
fn memchr(needle: u8, haystack: &[u8]) -> Option<usize> {
    haystack.iter().position(|&b| b == needle)
}

/// Count lines in a `&str` using the ropey convention: a trailing `\n` adds
/// a virtual empty line, and an empty string has one line.
fn line_count_of(body: &str) -> usize {
    if body.is_empty() {
        return 1;
    }
    body.as_bytes().iter().filter(|&&b| b == b'\n').count() + 1
}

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
        stripped.chars().count()
    }
}

/// The engine's text-view component — the instanced-text analog of Bevy UI's
/// [`bevy::ui::widget::Text`]. Wraps any [`TextContent`] type: use `String`
/// for labels, plug in a rope for editors, or a grid for terminals.
///
/// Spawning this component automatically inserts the required Bevy UI and
/// renderer components (`Node`, `Pickable`, `TextFont`, `TextColor`,
/// `TextLayout`, `TextBackgroundColor`, `LineHeight`, `MonoFontFaces`,
/// `MonoCellWidth`, `ContentMetrics`, `DisplayLayout`, `TextUnderlays`,
/// `TextOverlays`).
#[derive(Component)]
#[require(
    Node,
    Pickable,
    TextFont,
    TextColor,
    TextLayout,
    TextBackgroundColor,
    BevyLineHeight = BevyLineHeight::RelativeToFont(1.5),
    MonoFontFaces,
    MonoCellWidth,
    ContentMetrics,
    DisplayLayout,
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
        assert_eq!(s.slice_chars(2..10), "alpha\n→ ");
        assert_eq!(s.slice_chars(10..10), "");
    }
}
