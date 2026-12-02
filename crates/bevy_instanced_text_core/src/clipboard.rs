//! Clipboard extraction and typed clipboard-copy errors.

use crate::view::{TextContent, trim_line_end};
use bevy::clipboard::{Clipboard, ClipboardError};
use thiserror::Error;

use crate::selection::SelectionMode;
use crate::text_state::SelectionState;

/// Typed failure returned by [`copy_selection`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum CopySelectionError {
    /// There is no non-empty selection to copy.
    #[error("no non-empty selection to copy")]
    EmptySelection,
    /// Writing to the system clipboard failed.
    #[error("clipboard write failed: {0}")]
    Clipboard(#[from] ClipboardError),
}

/// Extract the primary selection's text in its [`SelectionMode`]-honored shape.
pub fn selection_text<T: TextContent>(sel: &SelectionState, content: &T) -> Option<String> {
    let (start, end) = sel.primary_range()?;
    let mode = sel.selections.primary().mode;
    let len = content.char_count();
    let start = start.0.min(len);
    let end = end.0.min(len);
    if start >= end {
        return None;
    }
    let text = match mode {
        SelectionMode::Block => block_slice(content, start, end),
        _ => content.slice_chars(start..end),
    };
    if text.is_empty() { None } else { Some(text) }
}

/// Copy the primary selection's text into `clipboard`.
pub fn copy_selection<T: TextContent>(
    sel: &SelectionState,
    content: &T,
    clipboard: &mut Clipboard,
) -> Result<(), CopySelectionError> {
    let text = selection_text(sel, content).ok_or(CopySelectionError::EmptySelection)?;
    clipboard.set_text(text)?;
    Ok(())
}

fn block_slice<T: TextContent>(content: &T, start: usize, end: usize) -> String {
    if start >= end {
        return String::new();
    }
    let start_line = content.char_to_line(start);
    let end_line = content.char_to_line(end);
    let start_col = start - content.line_to_char(start_line);
    let end_col = end - content.line_to_char(end_line);
    let (col_lo, col_hi) = if start_col <= end_col {
        (start_col, end_col)
    } else {
        (end_col, start_col)
    };
    if col_lo == col_hi {
        return String::new();
    }
    let mut out = String::new();
    for line_idx in start_line..=end_line {
        let line = content.line(line_idx);
        let line_str = trim_line_end(&line);
        let line_len = line_str.chars().count();
        let lo = col_lo.min(line_len);
        let hi = col_hi.min(line_len);
        if lo < hi {
            out.extend(line_str.chars().skip(lo).take(hi - lo));
        }
        if line_idx != end_line {
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::block_slice;

    #[test]
    fn block_copy_drops_crlf_terminators() {
        let text = "ab\r\ncd\r\nefgh".to_string();
        assert_eq!(block_slice(&text, 1, 12), "b\nd\nfgh");
    }
}
