//! Anchor-based position tracking and validated edit operations.
//!
//! [`EditDelta`] describes a position change (insert / delete / replace) used to
//! shift anchors and selections. It is unrelated to Bevy's [`bevy::text::TextEdit`]
//! command enum; see [`crate::edit`] for the bridge between the two.

use core::fmt;
use core::hash::{Hash, Hasher};
use core::ops::{Add, Sub};

use bevy::prelude::*;
use thiserror::Error;

/// Zero-based Unicode scalar (`char`) offset within a [`TextContent`](crate::view::TextContent).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Reflect)]
#[reflect(Default, Debug, PartialEq)]
#[repr(transparent)]
pub struct CharOffset(pub usize);

impl CharOffset {
    pub const ZERO: Self = Self(0);

    pub const fn new(offset: usize) -> Self {
        Self(offset)
    }

    pub const fn as_usize(self) -> usize {
        self.0
    }
}

impl From<usize> for CharOffset {
    fn from(value: usize) -> Self {
        Self(value)
    }
}

impl From<CharOffset> for usize {
    fn from(value: CharOffset) -> Self {
        value.0
    }
}

impl Add<usize> for CharOffset {
    type Output = Self;
    fn add(self, rhs: usize) -> Self {
        Self(self.0.saturating_add(rhs))
    }
}

impl Sub<usize> for CharOffset {
    type Output = Self;
    fn sub(self, rhs: usize) -> Self {
        Self(self.0.saturating_sub(rhs))
    }
}

impl fmt::Display for CharOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Unique identifier for an [`CharAnchor`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Reflect)]
#[reflect(Debug, PartialEq)]
#[repr(transparent)]
pub struct AnchorId(pub u64);

/// Monotonic buffer edit revision for lazy anchor adjustment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Reflect)]
#[reflect(Default, Debug, PartialEq)]
#[repr(transparent)]
pub struct EditVersion(pub u64);

impl EditVersion {
    pub const ZERO: Self = Self(0);
}

/// Determines how an anchor behaves when text is inserted exactly at its position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default, Reflect)]
#[reflect(Default, Debug, PartialEq)]
pub enum AnchorBias {
    #[default]
    Left,
    Right,
}

impl PartialOrd for AnchorBias {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for AnchorBias {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        match (self, other) {
            (AnchorBias::Left, AnchorBias::Right) => core::cmp::Ordering::Less,
            (AnchorBias::Right, AnchorBias::Left) => core::cmp::Ordering::Greater,
            _ => core::cmp::Ordering::Equal,
        }
    }
}

/// Edit-resilient position: adjusts automatically when text is inserted or
/// deleted around it. Value equality compares `(offset, bias)`.
#[derive(Clone, Copy, Debug, Eq, Reflect)]
#[reflect(Debug)]
pub struct CharAnchor {
    /// Assigned by the owning [`AnchorSet`] on [`AnchorSet::insert`];
    /// `AnchorId(0)` for anchors not (yet) stored in a set.
    pub id: AnchorId,
    pub offset: CharOffset,
    pub bias: AnchorBias,
    /// Buffer version when last updated; stale if edits occurred since.
    pub version: EditVersion,
}

impl PartialEq for CharAnchor {
    fn eq(&self, other: &Self) -> bool {
        self.offset == other.offset && self.bias == other.bias
    }
}

impl Hash for CharAnchor {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.offset.hash(state);
        self.bias.hash(state);
    }
}

impl CharAnchor {
    /// Create an anchor that is not yet owned by an [`AnchorSet`] (`id == AnchorId(0)`).
    pub fn new(offset: impl Into<CharOffset>, bias: AnchorBias) -> Self {
        Self {
            id: AnchorId(0),
            offset: offset.into(),
            bias,
            version: EditVersion::ZERO,
        }
    }

    pub fn at(offset: impl Into<CharOffset>) -> Self {
        Self::new(offset, AnchorBias::Left)
    }

    pub fn at_right(offset: impl Into<CharOffset>) -> Self {
        Self::new(offset, AnchorBias::Right)
    }
}

impl Default for CharAnchor {
    fn default() -> Self {
        Self::at(CharOffset::ZERO)
    }
}

impl PartialOrd for CharAnchor {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CharAnchor {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.offset
            .cmp(&other.offset)
            .then_with(|| self.bias.cmp(&other.bias))
    }
}

/// Validation failure returned by [`EditDelta::try_delete`] / [`EditDelta::try_replace`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum InvalidTextEditError {
    #[error("edit start {start} exceeds old_end {old_end}")]
    InvertedRange {
        start: CharOffset,
        old_end: CharOffset,
    },
}

/// Semantic kind of an [`EditDelta`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TextEditKind {
    Insert,
    Delete,
    Replace,
    NoOp,
}

/// A validated text edit operation (`start <= old_end` and `start <= new_end`)
/// for adjusting [`CharAnchor`] and [`Selection`](crate::selection::Selection) offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Reflect)]
#[reflect(Debug, PartialEq)]
pub struct EditDelta {
    start: CharOffset,
    old_end: CharOffset,
    new_end: CharOffset,
}

impl EditDelta {
    /// Pure insertion of `length` chars at `position`.
    pub fn insert(position: impl Into<CharOffset>, length: usize) -> Self {
        let pos = position.into();
        Self {
            start: pos,
            old_end: pos,
            new_end: CharOffset(pos.0.saturating_add(length)),
        }
    }

    /// Validated deletion of `[start, end)`.
    pub fn try_delete(
        start: impl Into<CharOffset>,
        end: impl Into<CharOffset>,
    ) -> Result<Self, InvalidTextEditError> {
        let start = start.into();
        let end = end.into();
        if start > end {
            return Err(InvalidTextEditError::InvertedRange {
                start,
                old_end: end,
            });
        }
        Ok(Self {
            start,
            old_end: end,
            new_end: start,
        })
    }

    /// Deletion of `[start, end)` (panics in debug if `start > end`, clamps to `start`).
    pub fn delete(start: impl Into<CharOffset>, end: impl Into<CharOffset>) -> Self {
        let start = start.into();
        let end = end.into();
        Self {
            start,
            old_end: end.max(start),
            new_end: start,
        }
    }

    /// Validated replacement of `[start, old_end)` with `new_length` chars.
    pub fn try_replace(
        start: impl Into<CharOffset>,
        old_end: impl Into<CharOffset>,
        new_length: usize,
    ) -> Result<Self, InvalidTextEditError> {
        let start = start.into();
        let old_end = old_end.into();
        if start > old_end {
            return Err(InvalidTextEditError::InvertedRange { start, old_end });
        }
        Ok(Self {
            start,
            old_end,
            new_end: CharOffset(start.0.saturating_add(new_length)),
        })
    }

    /// Replacement of `[start, old_end)` with `new_length` chars.
    pub fn replace(
        start: impl Into<CharOffset>,
        old_end: impl Into<CharOffset>,
        new_length: usize,
    ) -> Self {
        let start = start.into();
        let old_end = old_end.into().max(start);
        Self {
            start,
            old_end,
            new_end: CharOffset(start.0.saturating_add(new_length)),
        }
    }

    pub const fn start(&self) -> CharOffset {
        self.start
    }

    pub const fn old_end(&self) -> CharOffset {
        self.old_end
    }

    pub const fn new_end(&self) -> CharOffset {
        self.new_end
    }

    pub fn delta(&self) -> isize {
        self.new_end.0 as isize - self.old_end.0 as isize
    }

    pub fn kind(&self) -> TextEditKind {
        match (self.old_end > self.start, self.new_end > self.start) {
            (false, true) => TextEditKind::Insert,
            (true, false) => TextEditKind::Delete,
            (true, true) => TextEditKind::Replace,
            (false, false) => TextEditKind::NoOp,
        }
    }

    pub fn is_insertion(&self) -> bool {
        self.kind() == TextEditKind::Insert
    }

    pub fn is_deletion(&self) -> bool {
        self.kind() == TextEditKind::Delete
    }
}

/// Tracks anchors and batch-updates them when text edits occur.
#[derive(Clone, Debug, Default, Reflect)]
#[reflect(Default, Debug)]
pub struct AnchorSet {
    anchors: Vec<CharAnchor>,
    pending_edits: Vec<EditDelta>,
    version: EditVersion,
    /// Last id handed out (ids are unique within this set).
    last_id: u64,
}

impl AnchorSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// Store `anchor`, assigning it a fresh id unique within this set. Returns the id.
    pub fn insert(&mut self, mut anchor: CharAnchor) -> AnchorId {
        anchor.version = self.version;
        self.last_id += 1;
        let id = AnchorId(self.last_id);
        anchor.id = id;

        let pos = self
            .anchors
            .iter()
            .position(|a| a.offset > anchor.offset)
            .unwrap_or(self.anchors.len());
        self.anchors.insert(pos, anchor);

        id
    }

    pub fn anchor_at(&mut self, offset: impl Into<CharOffset>, bias: AnchorBias) -> CharAnchor {
        let mut anchor = CharAnchor::new(offset, bias);
        anchor.id = self.insert(anchor);
        anchor.version = self.version;
        anchor
    }

    pub fn remove(&mut self, id: AnchorId) -> Option<CharAnchor> {
        let pos = self.anchors.iter().position(|a| a.id == id)?;
        Some(self.anchors.remove(pos))
    }

    pub fn get(&self, id: AnchorId) -> Option<&CharAnchor> {
        self.anchors.iter().find(|a| a.id == id)
    }

    pub fn get_mut(&mut self, id: AnchorId) -> Option<&mut CharAnchor> {
        self.anchors.iter_mut().find(|a| a.id == id)
    }

    pub fn resolve(&self, anchor: &CharAnchor) -> CharOffset {
        let mut offset = anchor.offset;
        // Only edits recorded after the anchor's version apply to it, exactly as
        // in `apply_pending_edits`.
        let base_version = self
            .version
            .0
            .saturating_sub(self.pending_edits.len() as u64);

        for (i, edit) in self.pending_edits.iter().enumerate() {
            if anchor.version.0 <= base_version + i as u64 {
                offset = Self::adjust_offset(offset, anchor.bias, edit);
            }
        }

        offset
    }

    pub fn record_edit(&mut self, edit: EditDelta) {
        self.pending_edits.push(edit);
        self.version.0 += 1;
    }

    pub fn apply_pending_edits(&mut self) {
        if self.pending_edits.is_empty() {
            return;
        }

        let base_version = self
            .version
            .0
            .saturating_sub(self.pending_edits.len() as u64);
        for anchor in &mut self.anchors {
            for (i, edit) in self.pending_edits.iter().enumerate() {
                if anchor.version.0 <= base_version + i as u64 {
                    anchor.offset = Self::adjust_offset(anchor.offset, anchor.bias, edit);
                }
            }
            anchor.version = self.version;
        }

        self.pending_edits.clear();
        self.anchors.sort();
    }

    pub fn adjust_offset(
        offset: impl Into<CharOffset>,
        bias: AnchorBias,
        edit: &EditDelta,
    ) -> CharOffset {
        let offset = offset.into();
        if offset < edit.start {
            offset
        } else if offset == edit.start && edit.is_insertion() {
            match bias {
                AnchorBias::Left => offset,
                AnchorBias::Right => edit.new_end,
            }
        } else if offset > edit.old_end || (offset == edit.old_end && edit.old_end > edit.start) {
            if edit.new_end.0 >= edit.old_end.0 {
                CharOffset(offset.0.saturating_add(edit.new_end.0 - edit.old_end.0))
            } else {
                CharOffset(offset.0.saturating_sub(edit.old_end.0 - edit.new_end.0))
            }
        } else {
            edit.start
        }
    }

    pub fn clear(&mut self) {
        self.anchors.clear();
        self.pending_edits.clear();
    }

    pub fn len(&self) -> usize {
        self.anchors.len()
    }

    pub fn is_empty(&self) -> bool {
        self.anchors.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &CharAnchor> {
        self.anchors.iter()
    }

    pub fn anchors_in_range(
        &self,
        start: impl Into<CharOffset>,
        end: impl Into<CharOffset>,
    ) -> impl Iterator<Item = &CharAnchor> {
        let start = start.into();
        let end = end.into();
        self.anchors
            .iter()
            .filter(move |a| a.offset >= start && a.offset <= end)
    }

    pub fn version(&self) -> EditVersion {
        self.version
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjust_offset_handles_replacement_old_end() {
        let edit = EditDelta::replace(1usize, 4usize, 6); // old [1..4) -> new [1..7)
        assert_eq!(
            AnchorSet::adjust_offset(0usize, AnchorBias::Left, &edit),
            CharOffset(0)
        );
        assert_eq!(
            AnchorSet::adjust_offset(2usize, AnchorBias::Left, &edit),
            CharOffset(1)
        );
        assert_eq!(
            AnchorSet::adjust_offset(4usize, AnchorBias::Left, &edit),
            CharOffset(7)
        );
        assert_eq!(
            AnchorSet::adjust_offset(6usize, AnchorBias::Left, &edit),
            CharOffset(9)
        );
    }

    #[test]
    fn anchor_ids_are_per_set_and_unique_within_a_set() {
        let mut a = AnchorSet::new();
        let mut b = AnchorSet::new();
        let a1 = a.anchor_at(1usize, AnchorBias::Left).id;
        let a2 = a.anchor_at(2usize, AnchorBias::Left).id;
        let b1 = b.anchor_at(1usize, AnchorBias::Left).id;
        assert_ne!(a1, a2);
        assert_eq!(a1, b1);
        assert_eq!(CharAnchor::at(0usize).id, AnchorId(0));
    }

    #[test]
    fn resolve_skips_edits_older_than_the_anchor_version() {
        let mut set = AnchorSet::new();
        set.record_edit(EditDelta::insert(0usize, 3));
        // Inserted after the edit was recorded: the edit must not shift it.
        let fresh = set.anchor_at(5usize, AnchorBias::Left);
        assert_eq!(set.resolve(&fresh), CharOffset(5));
        let old = CharAnchor::at(5usize);
        assert_eq!(set.resolve(&old), CharOffset(8));
    }

    #[test]
    fn apply_pending_edits_does_not_double_adjust_newly_inserted_anchors() {
        let mut set = AnchorSet::new();
        let old_id = set.anchor_at(5usize, AnchorBias::Left).id;
        set.record_edit(EditDelta::insert(0usize, 3));
        let new_id = set.anchor_at(8usize, AnchorBias::Left).id;
        set.apply_pending_edits();

        assert_eq!(set.get(old_id).unwrap().offset, CharOffset(8));
        assert_eq!(set.get(new_id).unwrap().offset, CharOffset(8));
    }

    #[test]
    fn try_delete_rejects_inverted_range() {
        assert_eq!(
            EditDelta::try_delete(5usize, 2usize).unwrap_err(),
            InvalidTextEditError::InvertedRange {
                start: CharOffset(5),
                old_end: CharOffset(2),
            }
        );
    }

    #[test]
    fn char_offset_sub_saturates() {
        assert_eq!(CharOffset(3) - 5, CharOffset(0));
        assert_eq!(CharOffset(usize::MAX) + 5, CharOffset(usize::MAX));
    }
}
