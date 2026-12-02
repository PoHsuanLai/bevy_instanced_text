//! Cached line-start index over contiguous UTF-8 text.
//!
//! [`InstancedText`](super::text::InstancedText) keeps one of these for large
//! contiguous contents (such as `String`) so that line lookups and char/line
//! conversions cost O(log lines) instead of a scan of the whole buffer.

use core::ops::Range;

use super::display_layout::tab_expanded_columns;
use super::glyph::trim_line_end;

/// Display width of one line, cached alongside the line index.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineWidth {
    /// Width in monospace cells with tabs expanded, excluding the line break.
    pub cells: u32,
    /// Length in `char`s of the longest run between spaces and tabs.
    pub longest_word: u32,
}

impl LineWidth {
    /// Measure `line`, which may carry its trailing line break.
    pub fn of(line: &str) -> Self {
        let line = trim_line_end(line);
        if line.is_ascii() {
            let cells = if line.as_bytes().contains(&b'\t') {
                tab_expanded_columns(line)
            } else {
                line.len()
            };
            let longest_word = line.split([' ', '\t']).map(str::len).max().unwrap_or(0);
            return Self {
                cells: cells as u32,
                longest_word: longest_word as u32,
            };
        }
        Self {
            cells: tab_expanded_columns(line) as u32,
            longest_word: line
                .split([' ', '\t'])
                .map(|word| word.chars().count())
                .max()
                .unwrap_or(0) as u32,
        }
    }
}

/// Byte and `char` offset of every line start. Line `i` spans
/// `byte_starts[i]..byte_starts[i + 1]` and includes its trailing `\n`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LineIndex {
    byte_starts: Vec<usize>,
    char_starts: Vec<usize>,
    byte_len: usize,
    char_len: usize,
}

impl LineIndex {
    pub(crate) fn build(body: &str) -> Self {
        let bytes = body.as_bytes();
        let mut byte_starts = Vec::with_capacity(bytes.len() / 48 + 1);
        let mut char_starts = Vec::with_capacity(bytes.len() / 48 + 1);
        byte_starts.push(0);
        char_starts.push(0);
        let mut chars = 0usize;
        let mut prev = 0usize;
        for newline in memchr::memchr_iter(b'\n', bytes) {
            chars += body[prev..=newline].chars().count();
            prev = newline + 1;
            byte_starts.push(prev);
            char_starts.push(chars);
        }
        chars += body[prev..].chars().count();
        Self {
            byte_starts,
            char_starts,
            byte_len: bytes.len(),
            char_len: chars,
        }
    }

    pub(crate) fn byte_len(&self) -> usize {
        self.byte_len
    }

    pub(crate) fn line_count(&self) -> usize {
        self.byte_starts.len()
    }

    pub(crate) fn char_count(&self) -> usize {
        self.char_len
    }

    /// Byte range of line `i` including its `\n`; empty past the last line.
    pub(crate) fn line_bytes(&self, i: usize) -> Range<usize> {
        match self.byte_starts.get(i) {
            Some(&start) => {
                start
                    ..self
                        .byte_starts
                        .get(i + 1)
                        .copied()
                        .unwrap_or(self.byte_len)
            }
            None => self.byte_len..self.byte_len,
        }
    }

    fn line_chars(&self, i: usize) -> Range<usize> {
        let start = self.char_starts[i];
        start
            ..self
                .char_starts
                .get(i + 1)
                .copied()
                .unwrap_or(self.char_len)
    }

    /// Line holding `char_index`; a position just before a `\n` belongs to the
    /// line that `\n` ends. Clamped to the last line.
    pub(crate) fn char_to_line(&self, char_index: usize) -> usize {
        self.char_starts
            .partition_point(|&start| start <= char_index)
            .saturating_sub(1)
    }

    /// First `char` of `line_index`; one past the end of the text for any line
    /// at or beyond the line count.
    pub(crate) fn line_to_char(&self, line_index: usize) -> usize {
        self.char_starts
            .get(line_index)
            .copied()
            .unwrap_or(self.char_len + 1)
    }

    /// Length of line `i` in `char`s without its trailing `\r`/`\n`.
    pub(crate) fn line_len_chars(&self, body: &str, i: usize) -> usize {
        if i >= self.line_count() {
            return 0;
        }
        let bytes = self.line_bytes(i);
        let mut len = self.line_chars(i).len();
        let mut end = bytes.end;
        if end > bytes.start && body.as_bytes()[end - 1] == b'\n' {
            len -= 1;
            end -= 1;
        }
        if end > bytes.start && body.as_bytes()[end - 1] == b'\r' {
            len -= 1;
        }
        len
    }

    /// Byte offset of `char_index`, clamped to the end of `body`.
    pub(crate) fn char_to_byte(&self, body: &str, char_index: usize) -> usize {
        if char_index >= self.char_len {
            return body.len();
        }
        let line = self.char_to_line(char_index);
        let bytes = self.line_bytes(line);
        let chars = self.line_chars(line);
        let offset = char_index - chars.start;
        if bytes.len() == chars.len() {
            return bytes.start + offset;
        }
        body[bytes.clone()]
            .char_indices()
            .nth(offset)
            .map_or(bytes.end, |(b, _)| bytes.start + b)
    }

    /// Patch the index after `bytes` of the text, holding the `chars` range of
    /// `char`s, was replaced by `inserted`.
    /// Returns the lines that were replaced as `(first, old_count, new_count)`.
    pub(crate) fn replace(
        &mut self,
        bytes: Range<usize>,
        chars: Range<usize>,
        inserted: &str,
    ) -> (usize, usize, usize) {
        let first = self
            .byte_starts
            .partition_point(|&start| start <= bytes.start)
            - 1;
        let removed_end = self
            .byte_starts
            .partition_point(|&start| start <= bytes.end);
        let mut new_bytes = Vec::new();
        let mut new_chars = Vec::new();
        let mut prev = 0usize;
        let mut count = chars.start;
        for newline in memchr::memchr_iter(b'\n', inserted.as_bytes()) {
            count += inserted[prev..=newline].chars().count();
            prev = newline + 1;
            new_bytes.push(bytes.start + prev);
            new_chars.push(count);
        }
        let inserted_chars = count - chars.start + inserted[prev..].chars().count();

        let added = new_bytes.len();
        self.byte_starts.splice(first + 1..removed_end, new_bytes);
        self.char_starts.splice(first + 1..removed_end, new_chars);

        let byte_delta = inserted.len().wrapping_sub(bytes.len());
        let char_delta = inserted_chars.wrapping_sub(chars.len());
        for start in &mut self.byte_starts[first + 1 + added..] {
            *start = start.wrapping_add(byte_delta);
        }
        for start in &mut self.char_starts[first + 1 + added..] {
            *start = start.wrapping_add(char_delta);
        }
        self.byte_len = self.byte_len.wrapping_add(byte_delta);
        self.char_len = self.char_len.wrapping_add(char_delta);
        (first, removed_end - first, added + 1)
    }

    /// Width of every line of `body`, which this index was built from.
    pub(crate) fn widths(&self, body: &str) -> Vec<LineWidth> {
        (0..self.line_count())
            .map(|i| LineWidth::of(&body[self.line_bytes(i)]))
            .collect()
    }
}
