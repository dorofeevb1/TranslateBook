//! PDF text cleanup: page furniture, hyphenation, and wrapped lines.
//!
//! A PDF has no paragraphs, only positioned glyphs. Text extraction returns
//! lines, often with running headers, page numbers, and a footer on every page,
//! and a paragraph is broken in the middle by the page edge. The cleanup here
//! is heuristic and deliberately simple; what it cannot recover is listed in
//! the README.
//!
//! The module is `std`-only on purpose: it is verified on the Rust Playground.

use std::collections::{BTreeMap, BTreeSet};
use std::mem;

/// How many pages a line must touch before it counts as page furniture.
const MIN_REPEATED_LINES: usize = 2;

/// Longest line that can still be treated as furniture.
const MAX_FURNITURE_CHARS: usize = 80;

/// Words after which a dot does not end a sentence.
const ABBREVIATIONS: [&str; 12] = [
    "etc", "al", "e.g", "i.e", "fig", "figs", "no", "cf", "vs", "eq", "sec", "ch",
];

/// Splits extracted text into pages.
///
/// Extractors separate pages with a form feed. When the extractor does not, the
/// whole text is one page and furniture detection degrades to the page-number
/// rule; this is documented rather than guessed around.
///
/// # Examples
///
/// ```
/// use booktrans::pdftext::split_pages;
///
/// assert_eq!(split_pages("one\u{c}two"), ["one", "two"]);
/// assert_eq!(split_pages("single"), ["single"]);
/// ```
#[must_use]
pub fn split_pages(raw: &str) -> Vec<&str> {
    if raw.contains('\u{c}') {
        raw.split('\u{c}').collect()
    } else {
        vec![raw]
    }
}

/// Returns the paragraphs of extracted PDF text.
///
/// # Examples
///
/// ```
/// use booktrans::pdftext::paragraphs;
///
/// let paragraphs = paragraphs("One sentence\ncontinues here.");
/// assert_eq!(paragraphs, ["One sentence continues here."]);
/// ```
#[must_use]
pub fn paragraphs(raw: &str) -> Vec<String> {
    paragraphs_from_pages(&split_pages(raw))
}

/// Returns the paragraphs of text already split into pages.
///
/// Running headers, footers, and page numbers are dropped at page edges, a word
/// cut by a hyphen at the line end is rejoined, and wrapped lines are glued
/// back into paragraphs.
///
/// # Examples
///
/// ```
/// use booktrans::pdftext::paragraphs_from_pages;
///
/// let pages = ["The system is distrib-\nuted across many nodes."];
/// assert_eq!(paragraphs_from_pages(&pages), ["The system is distributed across many nodes."]);
/// ```
#[must_use]
pub fn paragraphs_from_pages(pages: &[&str]) -> Vec<String> {
    let furniture = repeated_edge_lines(pages, MIN_REPEATED_LINES, MAX_FURNITURE_CHARS);
    let mut lines: Vec<&str> = Vec::new();
    for page in pages {
        collect_content_lines(page, &furniture, &mut lines);
    }
    assemble_paragraphs(&lines)
}

/// Counts lines that appear at the top or bottom of several pages.
fn repeated_edge_lines(pages: &[&str], min_count: usize, max_chars: usize) -> BTreeSet<String> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for page in pages {
        let non_empty: Vec<&str> = page
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for line in non_empty
            .iter()
            .take(2)
            .chain(non_empty.iter().rev().take(2))
        {
            if seen.insert(line) {
                *counts.entry((*line).to_owned()).or_insert(0) += 1;
            }
        }
    }
    counts
        .into_iter()
        .filter(|(line, count)| *count >= min_count && line.chars().count() <= max_chars)
        .map(|(line, _)| line)
        .collect()
}

/// Copies the page lines, dropping edge furniture and page numbers.
fn collect_content_lines<'a>(
    page: &'a str,
    furniture: &BTreeSet<String>,
    output: &mut Vec<&'a str>,
) {
    let lines: Vec<&'a str> = page.lines().collect();
    let positions: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(index, _)| index)
        .collect();
    let first: BTreeSet<usize> = positions.iter().take(2).copied().collect();
    let last: BTreeSet<usize> = positions.iter().rev().take(2).copied().collect();

    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            output.push("");
            continue;
        }
        if (first.contains(&index) || last.contains(&index))
            && (is_page_number(trimmed) || furniture.contains(trimmed))
        {
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            // An indented line conventionally opens a new paragraph.
            output.push("");
        }
        output.push(trimmed);
    }
}

/// Glues lines into paragraphs.
fn assemble_paragraphs(lines: &[&str]) -> Vec<String> {
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut previous: Option<String> = None;

    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !current.trim().is_empty() {
                paragraphs.push(mem::take(&mut current));
            }
            current.clear();
            previous = None;
            continue;
        }
        let Some(previous_line) = previous.as_deref() else {
            current.push_str(trimmed);
            previous = Some(trimmed.to_owned());
            continue;
        };

        if ends_sentence(previous_line) && starts_new_paragraph(trimmed) {
            if !current.trim().is_empty() {
                paragraphs.push(mem::take(&mut current));
            }
            current.push_str(trimmed);
        } else if ends_with_hyphen(previous_line) && starts_lowercase(trimmed) {
            // Drop the hyphen left at the end of the buffer: a word was split.
            current.pop();
            current.push_str(trimmed);
        } else {
            current.push(' ');
            current.push_str(trimmed);
        }
        previous = Some(trimmed.to_owned());
    }

    if !current.trim().is_empty() {
        paragraphs.push(current);
    }
    paragraphs
}

/// Returns `true` for a line that is only a page number.
///
/// # Examples
///
/// ```
/// use booktrans::pdftext::is_page_number;
///
/// assert!(is_page_number("42"));
/// assert!(!is_page_number("42 lines"));
/// ```
#[must_use]
pub fn is_page_number(line: &str) -> bool {
    let trimmed = line.trim();
    !trimmed.is_empty() && trimmed.chars().all(|ch| ch.is_ascii_digit())
}

/// Returns `true` when a line ends a sentence.
///
/// A dot after a known abbreviation (`et al.`, `etc.`, `Fig.`) does not count,
/// because the sentence usually continues on the next line.
fn ends_sentence(line: &str) -> bool {
    let trimmed = line.trim_end();
    let mut last = None;
    for ch in trimmed.chars().rev() {
        if is_closer(ch) {
            continue;
        }
        last = Some(ch);
        break;
    }
    let Some(last) = last else {
        return false;
    };
    if !is_terminator(last) {
        return false;
    }
    let word = trimmed
        .trim_end_matches(|ch: char| is_terminator(ch) || is_closer(ch))
        .rsplit(char::is_whitespace)
        .next()
        .unwrap_or_default();
    !ABBREVIATIONS.contains(&word.to_ascii_lowercase().as_str())
}

/// Returns `true` when a line looks like the start of a new paragraph.
fn starts_new_paragraph(line: &str) -> bool {
    let Some(first) = line.chars().next() else {
        return false;
    };
    first.is_uppercase()
        || first.is_ascii_digit()
        || matches!(first, '"' | '\'' | '«' | '“' | '(' | '[')
}

/// Returns `true` when the next line continues the word cut at the hyphen.
fn starts_lowercase(line: &str) -> bool {
    line.chars().next().is_some_and(char::is_lowercase)
}

fn ends_with_hyphen(line: &str) -> bool {
    line.chars()
        .next_back()
        .is_some_and(|ch| ch == '-' || ch == '‐')
}

fn is_terminator(ch: char) -> bool {
    matches!(ch, '.' | '!' | '?' | '…')
}

fn is_closer(ch: char) -> bool {
    matches!(ch, '"' | '\'' | '»' | '”' | ')' | ']')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_feeds_split_the_pages() {
        // Arrange
        let raw = "first\u{c}second\u{c}third";

        // Act
        let pages = split_pages(raw);

        // Assert
        assert_eq!(pages, ["first", "second", "third"]);
    }

    #[test]
    fn text_without_form_feeds_is_one_page() {
        // Arrange
        let raw = "only page";

        // Act
        let pages = split_pages(raw);

        // Assert
        assert_eq!(pages, ["only page"]);
    }

    #[test]
    fn wrapped_line_is_glued_with_a_space() {
        // Arrange
        let pages = [
            "the organization and performance of the system as a whole. In addition, a\nspecial file system is used.",
        ];

        // Act
        let paragraphs = paragraphs_from_pages(&pages);

        // Assert
        assert_eq!(
            paragraphs,
            [
                "the organization and performance of the system as a whole. In addition, a special file system is used."
            ]
        );
    }

    #[test]
    fn sentence_end_before_a_capital_starts_a_new_paragraph() {
        // Arrange
        let pages =
            ["First paragraph ends here.\nA second paragraph begins.\nin lowercase continuation."];

        // Act
        let paragraphs = paragraphs_from_pages(&pages);

        // Assert
        assert_eq!(
            paragraphs,
            [
                "First paragraph ends here.",
                "A second paragraph begins. in lowercase continuation."
            ]
        );
    }

    #[test]
    fn hyphenated_word_is_rejoined_without_a_hyphen() {
        // Arrange
        let pages = ["the operating sys-\ntems are fine-tuned and fast."];

        // Act
        let paragraphs = paragraphs_from_pages(&pages);

        // Assert
        assert_eq!(
            paragraphs,
            ["the operating systems are fine-tuned and fast."]
        );
    }

    #[test]
    fn abbreviation_does_not_start_a_new_paragraph() {
        // Arrange
        let pages = ["as shown in Gerofi et al.\n[2019], the trend continues."];

        // Act
        let paragraphs = paragraphs_from_pages(&pages);

        // Assert
        assert_eq!(
            paragraphs,
            ["as shown in Gerofi et al. [2019], the trend continues."]
        );
    }

    #[test]
    fn running_header_footer_and_page_numbers_are_dropped() {
        // Arrange
        let pages = [
            "CHAPTER 1. INTRODUCTION\n35\nthe first paragraph starts here and\ncontinues on the same page.\ndownloaded by reader@example.com\nDS 4.03",
            "CHAPTER 1. INTRODUCTION\n36\nthe second page continues the text\nafter the page break.\ndownloaded by reader@example.com\nDS 4.03",
            "CHAPTER 1. INTRODUCTION\n37\nthe third page closes the section.\ndownloaded by reader@example.com\nDS 4.03",
        ];

        // Act
        let paragraphs = paragraphs_from_pages(&pages);
        let joined = paragraphs.join("\n");

        // Assert
        assert!(!joined.contains("CHAPTER 1. INTRODUCTION"));
        assert!(!joined.contains("downloaded by"));
        assert!(!joined.contains("DS 4.03"));
        assert!(!joined.contains("35") && !joined.contains("36") && !joined.contains("37"));
        assert!(joined.contains("the first paragraph starts here"));
        assert!(joined.contains("the third page closes the section."));
    }

    #[test]
    fn a_short_document_keeps_its_single_footer() {
        // Arrange
        let pages = ["Only page.\ndownloaded by reader@example.com"];

        // Act
        let paragraphs = paragraphs_from_pages(&pages);

        // Assert
        assert_eq!(paragraphs, ["Only page. downloaded by reader@example.com"]);
    }

    #[test]
    fn indented_line_starts_a_new_paragraph() {
        // Arrange
        let pages = ["First paragraph closes with a terminator.\n  Second paragraph is indented."];

        // Act
        let paragraphs = paragraphs_from_pages(&pages);

        // Assert
        assert_eq!(
            paragraphs,
            [
                "First paragraph closes with a terminator.",
                "Second paragraph is indented."
            ]
        );
    }

    #[test]
    fn blank_line_forces_a_paragraph_break() {
        // Arrange
        let pages = ["One paragraph.\n\nAnother paragraph."];

        // Act
        let paragraphs = paragraphs_from_pages(&pages);

        // Assert
        assert_eq!(paragraphs, ["One paragraph.", "Another paragraph."]);
    }

    #[test]
    fn empty_input_produces_no_paragraphs() {
        // Arrange
        let pages = ["", "   "];

        // Act
        let paragraphs = paragraphs_from_pages(&pages);

        // Assert
        assert_eq!(paragraphs.len(), 0);
    }

    #[test]
    fn page_numbers_are_recognised_strictly() {
        // Arrange
        let candidates = ["42", " 7 ", "4 2", "page 7", ""];

        // Act
        let flags: Vec<bool> = candidates.iter().map(|line| is_page_number(line)).collect();

        // Assert
        assert_eq!(flags, [true, true, false, false, false]);
    }

    #[test]
    fn repeated_lines_need_at_least_two_pages() {
        // Arrange
        let pages = ["HEADER\n1\ntext one\nFOOTER", "HEADER\n2\ntext two\nFOOTER"];

        // Act
        let furniture = repeated_edge_lines(&pages, MIN_REPEATED_LINES, MAX_FURNITURE_CHARS);

        // Assert
        assert!(furniture.contains("HEADER"));
        assert!(furniture.contains("FOOTER"));
        assert!(!furniture.contains("text one"));
    }
}
