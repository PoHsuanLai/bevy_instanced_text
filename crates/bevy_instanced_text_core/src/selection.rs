//! Selection and cursor collection types.

use crate::view::{TextContent, trim_line_end};
use bevy::prelude::*;

use crate::text_edit::{AnchorSet, CharAnchor, CharOffset, EditDelta, EditVersion};

/// Default semantic-boundary characters: word breakers + brackets + quotes.
pub const DEFAULT_SEMANTIC_ESCAPE_CHARS: &str = ",│`|:\"' ()[]{}<>\t";

/// Unique identifier for a [`Selection`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Reflect)]
#[reflect(Debug, PartialEq)]
#[repr(transparent)]
pub struct SelectionId(pub u64);

/// What kind of region a selection covers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Reflect)]
#[reflect(Default, Debug, PartialEq)]
pub enum SelectionMode {
    #[default]
    Simple,
    Block,
    Line,
    Semantic,
}

/// Cursor + optional selection anchor, both edit-resilient.
#[derive(Clone, Debug, Reflect)]
#[reflect(Debug)]
pub struct Selection {
    pub head: CharAnchor,
    pub anchor: CharAnchor,
    pub mode: SelectionMode,
    /// Assigned by the owning [`SelectionCollection`]; `SelectionId(0)` while the
    /// selection is not in a collection.
    id: SelectionId,
}

impl Selection {
    /// Create a collapsed cursor selection at `offset`.
    pub fn cursor(offset: impl Into<CharOffset>) -> Self {
        let offset = offset.into();
        Self {
            head: CharAnchor::at(offset),
            anchor: CharAnchor::at(offset),
            mode: SelectionMode::Simple,
            id: SelectionId(0),
        }
    }

    /// Create a selection spanning `[head, anchor]` with `SelectionMode::Simple`.
    pub fn new(head: impl Into<CharOffset>, anchor: impl Into<CharOffset>) -> Self {
        Self::with_mode(head, anchor, SelectionMode::Simple)
    }

    /// Create a selection with an explicit [`SelectionMode`].
    pub fn with_mode(
        head: impl Into<CharOffset>,
        anchor: impl Into<CharOffset>,
        mode: SelectionMode,
    ) -> Self {
        Self {
            head: CharAnchor::at(head),
            anchor: CharAnchor::at_right(anchor),
            mode,
            id: SelectionId(0),
        }
    }

    /// Create a selection from explicit [`CharAnchor`] values.
    pub fn from_anchors(head: CharAnchor, anchor: CharAnchor) -> Self {
        Self {
            head,
            anchor,
            mode: SelectionMode::Simple,
            id: SelectionId(0),
        }
    }

    pub const fn id(&self) -> SelectionId {
        self.id
    }

    pub const fn head_offset(&self) -> CharOffset {
        self.head.offset
    }

    pub const fn anchor_offset(&self) -> CharOffset {
        self.anchor.offset
    }

    pub fn start(&self) -> CharOffset {
        self.head.offset.min(self.anchor.offset)
    }

    pub fn end(&self) -> CharOffset {
        self.head.offset.max(self.anchor.offset)
    }

    pub fn range(&self) -> (CharOffset, CharOffset) {
        (self.start(), self.end())
    }

    pub fn is_cursor(&self) -> bool {
        self.head.offset == self.anchor.offset
    }

    pub fn has_selection(&self) -> bool {
        self.head.offset != self.anchor.offset
    }

    pub fn is_reversed(&self) -> bool {
        self.anchor.offset > self.head.offset
    }

    pub fn contains(&self, offset: impl Into<CharOffset>) -> bool {
        let offset = offset.into();
        let (start, end) = self.range();
        offset >= start && offset < end
    }

    pub fn overlaps(&self, other: &Selection) -> bool {
        let (s1, e1) = self.range();
        let (s2, e2) = other.range();
        s1 < e2 && s2 < e1
    }

    pub fn is_adjacent(&self, other: &Selection) -> bool {
        let (_, e1) = self.range();
        let (s2, _) = other.range();
        e1 == s2
    }

    pub fn can_merge(&self, other: &Selection) -> bool {
        self.overlaps(other) || self.is_adjacent(other) || other.is_adjacent(self)
    }

    pub fn merge(&self, other: &Selection) -> Selection {
        let new_start = self.start().min(other.start());
        let new_end = self.end().max(other.end());

        if self.is_cursor() && !other.is_cursor() {
            let mode = other.mode;
            if other.is_reversed() {
                Selection::with_mode(new_start, new_end, mode)
            } else {
                Selection::with_mode(new_end, new_start, mode)
            }
        } else if self.is_reversed() {
            Selection::with_mode(new_start, new_end, self.mode)
        } else {
            Selection::with_mode(new_end, new_start, self.mode)
        }
    }

    /// Expand this selection to whole words on both ends, using the Unicode
    /// word boundaries of UAX #29 (so punctuation and each ideograph are
    /// separate words, and a word of any length is selected whole). Sets
    /// [`SelectionMode::Semantic`].
    ///
    /// A caret at the end of a word, before the whitespace or punctuation
    /// that follows it, selects that word. Words never span lines.
    pub fn expand_word<T: TextContent>(&mut self, content: &T) {
        let len = content.char_count();
        if len == 0 {
            return;
        }
        let (start, end) = self.range();
        let new_start = CharOffset(word_bounds_at(content, start.0.min(len)).0);
        let probe = if end > start { end.0 - 1 } else { end.0 };
        let new_end = CharOffset(
            word_bounds_at(content, probe.min(len))
                .1
                .max(end.0.min(len)),
        );

        if self.is_reversed() {
            self.head.offset = new_start;
            self.anchor.offset = new_end;
        } else {
            self.head.offset = new_end;
            self.anchor.offset = new_start;
        }
        self.mode = SelectionMode::Semantic;
    }

    /// Expand this selection to whole-word boundaries on both ends, where a
    /// word is a run of characters that are neither whitespace nor in
    /// `escape_chars` (for example [`DEFAULT_SEMANTIC_ESCAPE_CHARS`]). This is
    /// the terminal-style notion of a word, so `foo.bar` and paths stay whole;
    /// see [`expand_word`](Self::expand_word) for Unicode word boundaries.
    pub fn expand_semantic<T: TextContent>(&mut self, content: &T, escape_chars: &str) {
        let len = content.char_count();
        if len == 0 {
            return;
        }
        let (start, end) = self.range();
        let new_start = CharOffset(walk_back_to_boundary(content, start.0, escape_chars));
        let new_end = CharOffset(walk_forward_to_boundary(content, end.0, escape_chars).min(len));

        if self.is_reversed() {
            self.head.offset = new_start;
            self.anchor.offset = new_end;
        } else {
            self.head.offset = new_end;
            self.anchor.offset = new_start;
        }
        self.mode = SelectionMode::Semantic;
    }

    /// Expand this selection to whole lines (including trailing newline).
    pub fn expand_to_lines<T: TextContent>(&mut self, content: &T) {
        let len = content.char_count();
        if len == 0 {
            return;
        }
        let (start, end) = self.range();
        let line_start = CharOffset(content.line_to_char(content.char_to_line(start.0)));
        let end_probe = if end > start { end.0 - 1 } else { end.0 }.min(len);
        let end_line = content.char_to_line(end_probe);
        let next_line_start = CharOffset(
            content
                .line_to_char((end_line + 1).min(content.line_count()))
                .min(len),
        );

        if self.is_reversed() {
            self.head.offset = line_start;
            self.anchor.offset = next_line_start;
        } else {
            self.head.offset = next_line_start;
            self.anchor.offset = line_start;
        }
        self.mode = SelectionMode::Line;
    }

    pub fn adjust(&mut self, edit: &EditDelta) {
        self.head.offset = AnchorSet::adjust_offset(self.head.offset, self.head.bias, edit);
        self.anchor.offset = AnchorSet::adjust_offset(self.anchor.offset, self.anchor.bias, edit);
    }

    pub fn move_head(&mut self, offset: impl Into<CharOffset>, extend: bool) {
        let offset = offset.into();
        self.head.offset = offset;
        if !extend {
            self.anchor.offset = offset;
        }
    }

    pub fn collapse_to_head(&mut self) {
        self.anchor.offset = self.head.offset;
    }

    pub fn collapse_to_start(&mut self) {
        let start = self.start();
        self.head.offset = start;
        self.anchor.offset = start;
    }

    pub fn collapse_to_end(&mut self) {
        let end = self.end();
        self.head.offset = end;
        self.anchor.offset = end;
    }

    pub fn len(&self) -> usize {
        self.end().0 - self.start().0
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Char range `(start, end)` of the UAX #29 word touching `offset` on its line.
fn word_bounds_at<T: TextContent>(content: &T, offset: usize) -> (usize, usize) {
    use unicode_segmentation::UnicodeSegmentation;
    let line_idx = content.char_to_line(offset);
    let line_start = content.line_to_char(line_idx);
    let line = content.line(line_idx);
    let text = trim_line_end(&line);
    let col = offset.saturating_sub(line_start);
    let mut segments: Vec<(usize, usize, bool)> = Vec::new();
    let mut cursor = 0usize;
    for (_, seg) in text.split_word_bound_indices() {
        let n = seg.chars().count();
        segments.push((cursor, cursor + n, seg.chars().any(char::is_alphanumeric)));
        cursor += n;
    }
    let Some(mut i) = segments.iter().position(|&(_, e, _)| col < e) else {
        return segments.last().map_or((offset, offset), |&(s, e, _)| {
            (line_start + s, line_start + e)
        });
    };
    if !segments[i].2 && i > 0 && segments[i].0 == col && segments[i - 1].2 {
        i -= 1;
    }
    (line_start + segments[i].0, line_start + segments[i].1)
}

fn is_boundary(ch: char, escape_chars: &str) -> bool {
    ch.is_whitespace() || escape_chars.contains(ch)
}

fn walk_back_to_boundary<T: TextContent>(content: &T, offset: usize, escape_chars: &str) -> usize {
    let offset = offset.min(content.char_count());
    if offset == 0 {
        return 0;
    }
    let line_idx = content.char_to_line(offset);
    let line_start = content.line_to_char(line_idx);
    let col = offset.saturating_sub(line_start);
    if col == 0 {
        return offset;
    }
    let line = content.line(line_idx);
    let byte_end = line
        .char_indices()
        .nth(col)
        .map(|(bi, _)| bi)
        .unwrap_or(line.len());
    let mut new_offset = offset;
    for ch in line[..byte_end].chars().rev() {
        if is_boundary(ch, escape_chars) {
            break;
        }
        new_offset -= 1;
    }
    new_offset
}

fn walk_forward_to_boundary<T: TextContent>(
    content: &T,
    offset: usize,
    escape_chars: &str,
) -> usize {
    let len = content.char_count();
    if offset >= len {
        return len;
    }
    let line_idx = content.char_to_line(offset);
    let line_start = content.line_to_char(line_idx);
    let col = offset.saturating_sub(line_start);
    let line = content.line(line_idx);
    let byte_start = line
        .char_indices()
        .nth(col)
        .map(|(bi, _)| bi)
        .unwrap_or(line.len());
    let mut new_offset = offset;
    for ch in line[byte_start..].chars() {
        if is_boundary(ch, escape_chars) {
            break;
        }
        new_offset += 1;
    }
    new_offset.min(len)
}

impl PartialEq for Selection {
    fn eq(&self, other: &Self) -> bool {
        self.head == other.head && self.anchor == other.anchor && self.mode == other.mode
    }
}

impl Eq for Selection {}

impl PartialOrd for Selection {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Selection {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.start()
            .cmp(&other.start())
            .then_with(|| self.end().cmp(&other.end()))
    }
}

/// Non-empty, sorted collection of non-overlapping selections.
#[derive(Clone, Debug, PartialEq, Reflect)]
#[reflect(Default, Debug, PartialEq)]
pub struct SelectionCollection {
    selections: Vec<Selection>,
    pending_edits: Vec<EditDelta>,
    version: EditVersion,
    /// Last selection id handed out (ids are unique within this collection).
    last_id: u64,
}

impl Default for SelectionCollection {
    fn default() -> Self {
        Self::new()
    }
}

impl SelectionCollection {
    pub fn new() -> Self {
        Self::with_cursor(CharOffset::ZERO)
    }

    pub fn with_cursor(offset: impl Into<CharOffset>) -> Self {
        Self::from_selection(Selection::cursor(offset))
    }

    pub fn with_selection(head: impl Into<CharOffset>, anchor: impl Into<CharOffset>) -> Self {
        Self::from_selection(Selection::new(head, anchor))
    }

    fn from_selection(selection: Selection) -> Self {
        let mut col = Self {
            selections: Vec::new(),
            pending_edits: Vec::new(),
            version: EditVersion::ZERO,
            last_id: 0,
        };
        let selection = col.adopt(selection);
        col.selections.push(selection);
        col
    }

    /// Stamp `selection` with the next id from this collection.
    fn adopt(&mut self, mut selection: Selection) -> Selection {
        self.last_id += 1;
        selection.id = SelectionId(self.last_id);
        selection
    }

    /// Replace the primary selection with `selection`, keeping the primary's id.
    pub fn replace_primary(&mut self, mut selection: Selection) {
        selection.id = self.selections[0].id;
        self.selections[0] = selection;
        self.version.0 += 1;
    }

    fn ensure_non_empty(&mut self) {
        if self.selections.is_empty() {
            let selection = self.adopt(Selection::cursor(CharOffset::ZERO));
            self.selections.push(selection);
        }
    }

    /// Primary selection (collection always maintains at least one entry).
    pub fn primary(&self) -> &Selection {
        &self.selections[0]
    }

    pub fn primary_mut(&mut self) -> &mut Selection {
        self.ensure_non_empty();
        &mut self.selections[0]
    }

    pub fn cursor_pos(&self) -> CharOffset {
        self.primary().head_offset()
    }

    pub fn len(&self) -> usize {
        self.selections.len()
    }

    pub fn is_empty(&self) -> bool {
        self.selections.is_empty()
    }

    pub fn is_single_cursor(&self) -> bool {
        self.selections.len() == 1 && self.selections[0].is_cursor()
    }

    pub fn has_selection(&self) -> bool {
        self.selections.iter().any(|s| s.has_selection())
    }

    pub fn is_multiple(&self) -> bool {
        self.selections.len() > 1
    }

    pub fn iter(&self) -> impl Iterator<Item = &Selection> {
        self.selections.iter()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Selection> {
        self.selections.iter_mut()
    }

    pub fn get(&self, index: usize) -> Option<&Selection> {
        self.selections.get(index)
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut Selection> {
        self.selections.get_mut(index)
    }

    pub fn add_cursor(&mut self, offset: impl Into<CharOffset>) -> usize {
        self.add_selection(Selection::cursor(offset))
    }

    pub fn add_selection_range(
        &mut self,
        head: impl Into<CharOffset>,
        anchor: impl Into<CharOffset>,
    ) -> usize {
        self.add_selection(Selection::new(head, anchor))
    }

    pub fn add_selection(&mut self, selection: Selection) -> usize {
        let added_range = selection.range();
        let selection = self.adopt(selection);
        self.selections.push(selection);
        self.sort_and_merge();
        self.version.0 += 1;

        self.selections
            .iter()
            .position(|s| {
                let (rs, re) = s.range();
                rs <= added_range.0 && added_range.1 <= re
            })
            .unwrap_or(self.selections.len().saturating_sub(1))
    }

    pub fn clear_secondary(&mut self) {
        if self.selections.len() > 1 {
            self.selections.truncate(1);
            self.version.0 += 1;
        }
    }

    pub fn set_cursor(&mut self, offset: impl Into<CharOffset>) {
        self.selections.clear();
        let selection = self.adopt(Selection::cursor(offset));
        self.selections.push(selection);
        self.version.0 += 1;
    }

    pub fn set_selection(&mut self, head: impl Into<CharOffset>, anchor: impl Into<CharOffset>) {
        self.selections.clear();
        let selection = self.adopt(Selection::new(head, anchor));
        self.selections.push(selection);
        self.version.0 += 1;
    }

    pub fn move_primary(&mut self, offset: impl Into<CharOffset>, extend: bool) {
        self.primary_mut().move_head(offset, extend);
        self.version.0 += 1;
    }

    pub fn move_all<F>(&mut self, mut f: F, extend: bool)
    where
        F: FnMut(CharOffset) -> CharOffset,
    {
        for selection in &mut self.selections {
            let new_pos = f(selection.head_offset());
            selection.move_head(new_pos, extend);
        }
        self.sort_and_merge();
        self.version.0 += 1;
    }

    pub fn collapse_all_to_head(&mut self) {
        for selection in &mut self.selections {
            selection.collapse_to_head();
        }
        self.sort_and_merge();
        self.version.0 += 1;
    }

    pub fn collapse_all_to_start(&mut self) {
        for selection in &mut self.selections {
            selection.collapse_to_start();
        }
        self.sort_and_merge();
        self.version.0 += 1;
    }

    pub fn collapse_all_to_end(&mut self) {
        for selection in &mut self.selections {
            selection.collapse_to_end();
        }
        self.sort_and_merge();
        self.version.0 += 1;
    }

    pub fn record_edit(&mut self, edit: EditDelta) {
        self.pending_edits.push(edit);
        self.version.0 += 1;
    }

    pub fn apply_pending_edits(&mut self) {
        if self.pending_edits.is_empty() {
            return;
        }

        for selection in &mut self.selections {
            for edit in &self.pending_edits {
                selection.adjust(edit);
            }
        }

        self.pending_edits.clear();
        self.sort_and_merge();
    }

    fn sort_and_merge(&mut self) {
        if self.selections.len() <= 1 {
            self.ensure_non_empty();
            return;
        }

        self.selections.sort();

        let mut merged: Vec<Selection> = Vec::with_capacity(self.selections.len());
        for selection in self.selections.drain(..) {
            if let Some(last) = merged.last_mut() {
                if last.can_merge(&selection) {
                    let id = last.id;
                    *last = last.merge(&selection);
                    last.id = id;
                } else {
                    merged.push(selection);
                }
            } else {
                merged.push(selection);
            }
        }

        self.selections = merged;
        self.ensure_non_empty();
    }

    pub fn ranges(&self) -> Vec<(CharOffset, CharOffset)> {
        self.selections.iter().map(|s| s.range()).collect()
    }

    pub fn version(&self) -> EditVersion {
        self.version
    }

    pub fn any_contains(&self, offset: impl Into<CharOffset>) -> bool {
        let offset = offset.into();
        self.selections.iter().any(|s| s.contains(offset))
    }

    pub fn selection_at(&self, offset: impl Into<CharOffset>) -> Option<&Selection> {
        let offset = offset.into();
        self.selections.iter().find(|s| s.contains(offset))
    }

    pub fn to_head_anchor_pairs(&self) -> Vec<(CharOffset, Option<CharOffset>)> {
        self.selections
            .iter()
            .map(|s| {
                if s.is_cursor() {
                    (s.head_offset(), None)
                } else {
                    (s.head_offset(), Some(s.anchor_offset()))
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_stays_collapsed_after_insert_at_cursor() {
        let mut sel = Selection::cursor(5usize);
        sel.adjust(&EditDelta::insert(5usize, 3));
        assert!(sel.is_cursor());
        assert!(!sel.has_selection());
    }

    #[test]
    fn semantic_expansion_grabs_word() {
        let content = String::from("hello world foo");
        let mut sel = Selection::cursor(7usize);
        sel.expand_semantic(&content, DEFAULT_SEMANTIC_ESCAPE_CHARS);
        assert_eq!(sel.range(), (CharOffset(6), CharOffset(11)));
        assert_eq!(sel.mode, SelectionMode::Semantic);
    }

    fn word_at(text: &str, offset: usize) -> (usize, usize) {
        let content = String::from(text);
        let mut sel = Selection::cursor(offset);
        sel.expand_word(&content);
        assert_eq!(sel.mode, SelectionMode::Semantic);
        let (s, e) = sel.range();
        (s.0, e.0)
    }

    #[test]
    fn expand_word_selects_words_of_any_length() {
        let long = "a".repeat(600);
        assert_eq!(word_at(&long, 300), (0, 600));
        assert_eq!(word_at(&format!("x {long} y"), 100), (2, 602));
    }

    #[test]
    fn expand_word_leaves_punctuation_out_of_the_word() {
        assert_eq!(word_at("the end. next", 5), (4, 7));
        assert_eq!(word_at("the end. next", 7), (4, 7));
        assert_eq!(word_at("foo.bar baz", 1), (0, 7));
        assert_eq!(word_at("hello world", 5), (0, 5));
        assert_eq!(word_at("hello world", 6), (6, 11));
    }

    #[test]
    fn expand_word_splits_ideographs_and_stays_on_the_line() {
        assert_eq!(word_at("今日は天気", 0), (0, 1));
        assert_eq!(word_at("ab\ncd", 2), (0, 2));
        assert_eq!(word_at("ab\ncd", 3), (3, 5));
    }

    #[test]
    fn line_expansion_includes_newline() {
        let content = String::from("first\nsecond\nthird\n");
        let mut sel = Selection::cursor(8usize);
        sel.expand_to_lines(&content);
        assert_eq!(sel.range(), (CharOffset(6), CharOffset(13)));
        assert_eq!(sel.mode, SelectionMode::Line);
    }

    #[test]
    fn semantic_does_not_cross_brackets() {
        let content = String::from("foo.bar(baz)");
        let mut sel = Selection::cursor(9usize);
        sel.expand_semantic(&content, DEFAULT_SEMANTIC_ESCAPE_CHARS);
        assert_eq!(sel.range(), (CharOffset(8), CharOffset(11)));
    }

    #[test]
    fn semantic_keeps_dotted_identifier() {
        let content = String::from("foo.bar baz");
        let mut sel = Selection::cursor(2usize);
        sel.expand_semantic(&content, DEFAULT_SEMANTIC_ESCAPE_CHARS);
        assert_eq!(sel.range(), (CharOffset(0), CharOffset(7)));
    }

    #[test]
    fn semantic_single_line_walk_handles_multibyte_utf8() {
        let content = String::from("▶ alpha→beta\nnext line");
        let mut sel = Selection::cursor(3usize);
        sel.expand_semantic(&content, DEFAULT_SEMANTIC_ESCAPE_CHARS);
        assert_eq!(sel.range(), (CharOffset(2), CharOffset(12)));
    }

    #[test]
    fn line_expansion_does_not_spill_at_next_line_col_zero() {
        let content = String::from("first\nsecond\nthird\n");
        let mut sel = Selection::new(6usize, 0usize);
        sel.expand_to_lines(&content);
        assert_eq!(sel.range(), (CharOffset(0), CharOffset(6)));
    }

    #[test]
    fn add_selection_returns_actual_sorted_index_and_move_all_merges() {
        let mut col = SelectionCollection::with_cursor(20usize);
        let idx = col.add_cursor(2usize);
        assert_eq!(idx, 0);
        assert_eq!(col.len(), 2);

        col.move_all(|_| CharOffset(10), true);
        assert_eq!(col.len(), 1);
    }

    #[test]
    fn selection_ids_are_per_collection_not_global() {
        let mut a = SelectionCollection::with_cursor(0usize);
        let b = SelectionCollection::with_cursor(0usize);
        assert_eq!(a.primary().id(), b.primary().id());
        a.add_cursor(10usize);
        let ids: Vec<SelectionId> = a.iter().map(Selection::id).collect();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
        let primary_id = a.primary().id();
        a.replace_primary(Selection::cursor(3usize));
        assert_eq!(a.primary().id(), primary_id);
    }

    #[test]
    fn merge_cursor_with_reversed_selection_preserves_direction() {
        let cursor = Selection::cursor(5usize);
        let rev = Selection::with_mode(5usize, 10usize, SelectionMode::Semantic);
        let merged = cursor.merge(&rev);
        assert!(merged.is_reversed());
        assert_eq!(merged.range(), (CharOffset(5), CharOffset(10)));
        assert_eq!(merged.mode, SelectionMode::Semantic);
    }
}
