//! Document text handling: newline normalization and paragraph splitting.
//!
//! The module is `std`-only on purpose: it is part of the crate core that is
//! verified on the Rust Playground, where external crates are unavailable.

use std::borrow::Cow;

/// Replaces every CRLF pair and every lone CR with a single LF.
///
/// The function borrows the input when it has no carriage returns, so the
/// common LF-only file is not copied.
///
/// # Examples
///
/// ```
/// use std::borrow::Cow;
///
/// use booktrans::text::normalize_newlines;
///
/// assert_eq!(normalize_newlines("a\r\nb\rc").as_ref(), "a\nb\nc");
/// assert!(matches!(normalize_newlines("a\nb"), Cow::Borrowed(_)));
/// ```
#[must_use]
pub fn normalize_newlines(text: &str) -> Cow<'_, str> {
    if !text.contains('\r') {
        return Cow::Borrowed(text);
    }
    Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Splits `text` into paragraphs, where a paragraph is a run of non-blank
/// lines separated from its neighbours by at least one blank line.
///
/// Each returned slice points into `text` and has trailing whitespace trimmed.
/// Blank lines never produce an empty paragraph, so the indexes line up with
/// the paragraphs a reader sees. Callers should pass text already normalized
/// by [`normalize_newlines`]; carriage returns are then absent from the slices.
///
/// # Examples
///
/// ```
/// use booktrans::text::split_paragraphs;
///
/// let paragraphs = split_paragraphs("# Title\n\nFirst line\nwrapped.\n\n\nSecond.");
/// assert_eq!(paragraphs, ["# Title", "First line\nwrapped.", "Second."]);
/// ```
#[must_use]
pub fn split_paragraphs(text: &str) -> Vec<&str> {
    let mut paragraphs = Vec::new();
    let mut block_start: Option<usize> = None;
    let mut block_end = 0_usize;
    let mut offset = 0_usize;

    for line in text.split_inclusive('\n') {
        let content = line.trim_end();
        if content.trim().is_empty() {
            if let Some(start) = block_start.take() {
                paragraphs.push(&text[start..block_end]);
            }
        } else {
            if block_start.is_none() {
                block_start = Some(offset);
            }
            block_end = offset + content.len();
        }
        offset += line.len();
    }

    if let Some(start) = block_start {
        paragraphs.push(&text[start..block_end]);
    }

    paragraphs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_line_endings_become_lf() {
        // Arrange
        let text = "one\r\ntwo\rthree";

        // Act
        let normalized = normalize_newlines(text);

        // Assert
        assert_eq!(normalized.as_ref(), "one\ntwo\nthree");
    }

    #[test]
    fn lf_only_text_is_borrowed_not_copied() {
        // Arrange
        let text = "one\ntwo";

        // Act
        let normalized = normalize_newlines(text);

        // Assert
        assert!(matches!(normalized, Cow::Borrowed(_)));
    }

    #[test]
    fn paragraphs_are_separated_by_blank_lines_only() {
        // Arrange
        let text = "first line\nstill first\n\nsecond\n\n\nthird";

        // Act
        let paragraphs = split_paragraphs(text);

        // Assert
        assert_eq!(paragraphs, ["first line\nstill first", "second", "third"]);
    }

    #[test]
    fn leading_and_trailing_blank_lines_produce_no_empty_paragraphs() {
        // Arrange
        let text = "\n\n  \nbody\n\n   \n";

        // Act
        let paragraphs = split_paragraphs(text);

        // Assert
        assert_eq!(paragraphs, ["body"]);
    }

    #[test]
    fn paragraph_slices_point_into_the_input() {
        // Arrange
        let text = String::from("alpha\n\nbeta");
        let base = text.as_ptr() as usize;

        // Act
        let paragraphs = split_paragraphs(&text);

        // Assert
        assert_eq!(paragraphs.len(), 2);
        for paragraph in &paragraphs {
            let start = paragraph.as_ptr() as usize;
            assert!(start >= base && start < base + text.len());
        }
    }

    #[test]
    fn text_without_trailing_newline_keeps_its_last_paragraph() {
        // Arrange
        let text = "only one";

        // Act
        let paragraphs = split_paragraphs(text);

        // Assert
        assert_eq!(paragraphs, ["only one"]);
    }
}
