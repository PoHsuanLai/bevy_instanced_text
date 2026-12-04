//! Generic text state component ([`InstancedText<T>`]) and buffer abstraction ([`TextContent`]).

use bevy::platform::sync::OnceLock;
use core::ops::{Deref, DerefMut, Range};
use std::borrow::Cow;

use bevy::prelude::*;
use bevy::text::{LineHeight as BevyLineHeight, TextColor, TextFont, TextLayout};

use super::font::MonoCellWidth;
use super::line_index::LineIndex;
pub use super::line_index::LineWidth;
use super::overlay::{TextOverlays, TextUnderlays};
use crate::edit::EditableContent;

/// Read-only buffer contract between [`InstancedText<T>`] and the layout /
/// interaction crates. Implement for ropes, gap buffers, or terminal grids.
pub trait TextContent: Send + Sync + 'static {
    /// Number of lines.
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

    /// Display width of every line, when the content keeps them cached.
    ///
    /// Lets layout size a view without rescanning the whole document after
    /// each edit. `None` (the default) makes callers measure line by line.
    fn line_widths(&self) -> Option<&[LineWidth]> {
        None
    }
}

/// Byte slice for line `i` (with trailing `\n`) within contiguous UTF-8 text.
fn line_slice(body: &str, i: usize) -> &str {
    let bytes = body.as_bytes();
    let mut start = 0usize;
    for _ in 0..i {
        match memchr::memchr(b'\n', &bytes[start..]) {
            Some(p) => start += p + 1,
            None => return "",
        }
    }
    if start > bytes.len() {
        return "";
    }
    let end = match memchr::memchr(b'\n', &bytes[start..]) {
        Some(p) => start + p + 1,
        None => bytes.len(),
    };
    &body[start..end]
}

fn line_count_of(body: &str) -> usize {
    if body.is_empty() {
        return 1;
    }
    memchr::memchr_iter(b'\n', body.as_bytes()).count() + 1
}

/// `String` content is addressed by scanning for newlines, so looking up a
/// line costs O(line index). [`InstancedText<String>`] caches a line index for
/// large contents, so views avoid these scans; use a rope-backed
/// [`TextContent`] when the host needs more than that.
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
/// `TextLayout`, `LineHeight`, `FontHinting::Enabled`, `MonoCellWidth`,
/// `ContentMetrics`, `TextUnderlays`, `TextOverlays`), with the same defaults
/// as Bevy's `Text`. [`DisplayLayout`](super::display_layout::DisplayLayout)
/// is inserted on the first [`produce_layouts`](super::layout_produce::produce_layouts) pass.
#[derive(Component)]
#[require(
    Node,
    TextFont,
    TextColor,
    TextLayout,
    BevyLineHeight,
    bevy::text::FontHinting = bevy::text::FontHinting::Enabled,
    MonoCellWidth,
    ContentMetrics,
    TextUnderlays,
    TextOverlays,
)]
pub struct InstancedText<T: TextContent> {
    content: T,
    /// Built lazily for large contiguous contents; dropped on any mutable access.
    index: OnceLock<Option<LineIndex>>,
    widths: OnceLock<Vec<LineWidth>>,
}

/// Contents shorter than this are scanned directly instead of indexed.
const INDEX_MIN_BYTES: usize = 4096;

impl<T: TextContent> InstancedText<T> {
    /// Construct from anything that converts into `T`.
    pub fn new(content: impl Into<T>) -> Self {
        Self {
            content: content.into(),
            index: OnceLock::new(),
            widths: OnceLock::new(),
        }
    }

    fn invalidate(&mut self) {
        self.index = OnceLock::new();
        self.widths = OnceLock::new();
    }

    /// The content and its line index, when it is contiguous and large enough
    /// to be worth indexing.
    fn indexed(&self) -> Option<(&str, &LineIndex)> {
        let body = self.content.as_contiguous_str()?;
        let index = self
            .index
            .get_or_init(|| (body.len() >= INDEX_MIN_BYTES).then(|| LineIndex::build(body)))
            .as_ref()?;
        debug_assert_eq!(index.byte_len(), body.len());
        Some((body, index))
    }

    /// Apply a replacement of the `char` range `range` (clamped to
    /// [`char_count`](TextContent::char_count)) by `text`, patching the cached
    /// line index instead of discarding it. `apply` must perform exactly that
    /// replacement on the content; it receives the equivalent byte range when
    /// the content is contiguous and indexed.
    pub fn edit_with(
        &mut self,
        range: Range<usize>,
        text: &str,
        apply: impl FnOnce(&mut T, Option<Range<usize>>),
    ) {
        let patch = self.indexed().map(|(body, index)| {
            let start = index.char_to_byte(body, range.start);
            let end = index.char_to_byte(body, range.end);
            (start..end, body.len())
        });
        apply(
            &mut self.content,
            patch.as_ref().map(|(bytes, _)| bytes.clone()),
        );
        let Some((bytes, old_len)) = patch else {
            self.invalidate();
            return;
        };
        let new_len = self.content.as_contiguous_str().map(str::len);
        if new_len != Some(old_len - bytes.len() + text.len()) {
            // `apply` did something other than the requested replacement.
            self.invalidate();
            return;
        }
        let Some(Some(index)) = self.index.get_mut() else {
            return;
        };
        let (first, old_count, new_count) = index.replace(bytes, range, text);
        if let (Some(widths), Some(body)) =
            (self.widths.get_mut(), self.content.as_contiguous_str())
        {
            let fresh = (first..first + new_count)
                .map(|i| LineWidth::of(&body[index.line_bytes(i)]))
                .collect::<Vec<_>>();
            widths.splice(first..first + old_count, fresh);
        }
    }
}

impl<T: EditableContent> InstancedText<T> {
    /// Replace the `char` range `range` (clamped to the content length) with
    /// `text`, keeping the cached line index up to date.
    pub fn replace_chars(&mut self, range: Range<usize>, text: &str) {
        self.edit_with(range.clone(), text, |content, bytes| match bytes {
            Some(bytes) => content.replace_byte_range(bytes, range, text),
            None => content.replace_chars(range, text),
        });
    }
}

impl InstancedText<String> {
    /// Append `text`, keeping the cached line index up to date.
    pub fn push_str(&mut self, text: &str) {
        let end = self.char_count();
        self.replace_chars(end..end, text);
    }
}

impl<T: TextContent> Deref for InstancedText<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.content
    }
}

impl<T: TextContent> DerefMut for InstancedText<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.invalidate();
        &mut self.content
    }
}

impl<T: TextContent + Default> Default for InstancedText<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: TextContent> From<T> for InstancedText<T> {
    fn from(content: T) -> Self {
        Self::new(content)
    }
}

impl<T: TextContent> TextContent for InstancedText<T> {
    fn line_count(&self) -> usize {
        match self.indexed() {
            Some((_, index)) => index.line_count(),
            None => self.content.line_count(),
        }
    }

    fn line(&self, i: usize) -> Cow<'_, str> {
        match self.indexed() {
            Some((body, index)) => Cow::Borrowed(&body[index.line_bytes(i)]),
            None => self.content.line(i),
        }
    }

    fn char_count(&self) -> usize {
        match self.indexed() {
            Some((_, index)) => index.char_count(),
            None => self.content.char_count(),
        }
    }

    fn char_to_line(&self, char_index: usize) -> usize {
        match self.indexed() {
            Some((_, index)) => index.char_to_line(char_index),
            None => self.content.char_to_line(char_index),
        }
    }

    fn line_to_char(&self, line_index: usize) -> usize {
        match self.indexed() {
            Some((_, index)) => index.line_to_char(line_index),
            None => self.content.line_to_char(line_index),
        }
    }

    fn line_len_chars(&self, line_index: usize) -> usize {
        match self.indexed() {
            Some((body, index)) => index.line_len_chars(body, line_index),
            None => self.content.line_len_chars(line_index),
        }
    }

    fn slice_chars(&self, range: Range<usize>) -> String {
        match self.indexed() {
            Some((body, index)) if range.start < range.end => {
                let start = index.char_to_byte(body, range.start);
                let end = index.char_to_byte(body, range.end);
                body[start..end].to_owned()
            }
            Some(_) => String::new(),
            None => self.content.slice_chars(range),
        }
    }

    fn as_contiguous_str(&self) -> Option<&str> {
        self.content.as_contiguous_str()
    }

    fn line_widths(&self) -> Option<&[LineWidth]> {
        let (body, index) = self.indexed()?;
        Some(self.widths.get_or_init(|| index.widths(body)))
    }
}

/// Recomputable layout cache — widest shaped line, used by scroll UI to size horizontal extent.
#[derive(Component, Default, Reflect)]
#[reflect(Component, Default)]
pub struct ContentMetrics {
    /// Width of the widest shaped line, in logical pixels.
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

    /// xorshift64 so the tests are deterministic without a rand dependency.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self, bound: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % bound as u64) as usize
        }
    }

    fn random_text(rng: &mut Rng, chars: usize) -> String {
        const ALPHABET: [&str; 9] = ["a", "b", " ", "\n", "\n", "é", "→", "\r\n", "😀"];
        (0..chars)
            .map(|_| ALPHABET[rng.next(ALPHABET.len())])
            .collect()
    }

    /// Every query on the indexed wrapper must agree with the plain `String` scan.
    fn assert_matches_naive(text: &InstancedText<String>) {
        let naive: &String = &text.content;
        assert_eq!(text.line_count(), naive.line_count());
        assert_eq!(text.char_count(), naive.char_count());
        assert_eq!(text.as_contiguous_str(), Some(naive.as_str()));
        let lines = naive.line_count();
        for (i, width) in text.line_widths().into_iter().flatten().enumerate() {
            assert_eq!(*width, LineWidth::of(&naive.line(i)), "width {i}");
        }
        assert_eq!(text.line_widths().map_or(lines, <[_]>::len), lines);
        for i in 0..lines + 2 {
            assert_eq!(text.line(i), naive.line(i), "line {i}");
            assert_eq!(text.line_len_chars(i), naive.line_len_chars(i), "len {i}");
            assert_eq!(text.line_to_char(i), naive.line_to_char(i), "to_char {i}");
        }
        let chars = naive.char_count();
        for c in (0..chars + 3)
            .step_by(7)
            .chain([0, chars, chars.saturating_sub(1)])
        {
            assert_eq!(text.char_to_line(c), naive.char_to_line(c), "to_line {c}");
        }
        let mut rng = Rng(chars as u64 + 1);
        for _ in 0..8 {
            let a = rng.next(chars + 3);
            let b = rng.next(chars + 3);
            assert_eq!(
                text.slice_chars(a..b),
                naive.slice_chars(a..b),
                "slice {a}..{b}"
            );
        }
    }

    /// A patched index and its widths equal ones built from scratch for the
    /// same content.
    fn assert_index_is_fresh(text: &InstancedText<String>) {
        if let Some((body, index)) = text.indexed() {
            assert_eq!(*index, LineIndex::build(body));
        }
        if let Some(widths) = text.line_widths() {
            let fresh = (0..text.content.line_count())
                .map(|i| LineWidth::of(&text.line(i)))
                .collect::<Vec<_>>();
            assert_eq!(widths, fresh.as_slice());
        }
    }

    #[test]
    fn line_index_is_patched_correctly_through_every_mutation_path() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let mut text = InstancedText::<String>::new(random_text(&mut rng, 3000));
        assert_matches_naive(&text);
        for step in 0..300 {
            let chars = text.char_count();
            match rng.next(5) {
                0 | 1 => {
                    let start = rng.next(chars + 1);
                    let end = (start + rng.next(40)).min(chars);
                    let n = rng.next(12);
                    let insert = random_text(&mut rng, n);
                    text.replace_chars(start..end, &insert);
                }
                2 => {
                    let n = rng.next(30);
                    let tail = random_text(&mut rng, n);
                    if step % 2 == 0 {
                        text.push_str(&tail);
                    } else {
                        DerefMut::deref_mut(&mut text).push_str(&tail);
                    }
                }
                3 => {
                    let at = text.len()
                        - text
                            .chars()
                            .rev()
                            .take(rng.next(20))
                            .map(char::len_utf8)
                            .sum::<usize>();
                    text.truncate(at);
                }
                _ => {
                    if step % 50 == 0 {
                        let size = rng.next(5000);
                        *text = random_text(&mut rng, size);
                    }
                }
            }
            assert_index_is_fresh(&text);
        }
    }

    #[test]
    fn small_text_is_not_indexed() {
        let text = InstancedText::<String>::new("a\nb");
        assert!(text.indexed().is_none());
        assert_eq!(text.line_count(), 2);
    }

    #[test]
    fn custom_mutator_that_misbehaves_drops_the_index() {
        let mut text = InstancedText::<String>::new("x\n".repeat(3000));
        assert!(text.line_widths().is_some());
        text.edit_with(0..1, "yy", |s, _| s.push_str("!!!"));
        assert_matches_naive(&text);
    }
}
