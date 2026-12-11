//! Markdown to [`Block`]s: headings, paragraphs, lists, quotes, fenced code.
//!
//! The parser handles the block level only. Inline markup (`**bold**`,
//! `` `code` ``, links) stays in the text: the translator sees it, and the output
//! keeps it, so emphasis and links survive translation.
//!
//! The module is `std`-only on purpose: it is verified on the Rust Playground.

use crate::model::{Block, BlockKind};

/// Parses block-level Markdown into blocks.
///
/// Soft-wrapped lines of one paragraph are joined with a single space, because a
/// line break inside a paragraph is a formatting choice, not a sentence
/// boundary. Consecutive `>` lines become one blockquote. An unterminated code
/// fence still produces a code block, so a truncated file never loses its tail.
///
/// # Examples
///
/// ```
/// use booktrans::markdown::parse_markdown;
/// use booktrans::model::BlockKind;
///
/// let blocks = parse_markdown("# Title\n\nFirst line\nwrapped.\n\n- item");
/// assert_eq!(blocks[0].kind, BlockKind::Heading(1));
/// assert_eq!(blocks[1].text, "First line wrapped.");
/// assert!(matches!(blocks[2].kind, BlockKind::ListItem { .. }));
/// ```
#[must_use]
pub fn parse_markdown(text: &str) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut quote: Vec<String> = Vec::new();
    let mut fence_language: Option<String> = None;
    let mut code: Vec<String> = Vec::new();
    let mut in_code = false;

    for raw_line in text.lines() {
        let line = raw_line.trim_end();
        let trimmed = line.trim_start();

        if in_code {
            if trimmed.starts_with("```") {
                blocks.push(Block::code(code.join("\n"), fence_language.take()));
                code.clear();
                in_code = false;
            } else {
                code.push(line.to_owned());
            }
            continue;
        }

        if trimmed.starts_with("```") {
            flush_paragraph(&mut paragraph, &mut blocks);
            flush_quote(&mut quote, &mut blocks);
            fence_language = trimmed
                .trim_start_matches('`')
                .split_whitespace()
                .next()
                .map(str::to_owned);
            in_code = true;
            continue;
        }

        if trimmed.is_empty() {
            flush_paragraph(&mut paragraph, &mut blocks);
            flush_quote(&mut quote, &mut blocks);
            continue;
        }

        if let Some((level, heading)) = parse_heading(trimmed) {
            flush_paragraph(&mut paragraph, &mut blocks);
            flush_quote(&mut quote, &mut blocks);
            blocks.push(Block::new(BlockKind::Heading(level), heading));
            continue;
        }

        if let Some((marker, item)) = parse_list_item(trimmed) {
            flush_paragraph(&mut paragraph, &mut blocks);
            flush_quote(&mut quote, &mut blocks);
            blocks.push(Block::new(
                BlockKind::ListItem {
                    marker: marker.to_owned(),
                },
                item,
            ));
            continue;
        }

        if let Some(quoted) = trimmed.strip_prefix('>') {
            flush_paragraph(&mut paragraph, &mut blocks);
            quote.push(quoted.trim().to_owned());
            continue;
        }

        flush_quote(&mut quote, &mut blocks);
        paragraph.push(trimmed.to_owned());
    }

    if in_code {
        blocks.push(Block::code(code.join("\n"), fence_language.take()));
    }
    flush_paragraph(&mut paragraph, &mut blocks);
    flush_quote(&mut quote, &mut blocks);
    blocks
}

fn flush_paragraph(paragraph: &mut Vec<String>, blocks: &mut Vec<Block>) {
    if paragraph.is_empty() {
        return;
    }
    let text = paragraph.join(" ");
    paragraph.clear();
    let trimmed = text.trim();
    if !trimmed.is_empty() {
        blocks.push(Block::new(BlockKind::Paragraph, trimmed));
    }
}

fn flush_quote(quote: &mut Vec<String>, blocks: &mut Vec<Block>) {
    if quote.is_empty() {
        return;
    }
    let text = quote.join("\n");
    quote.clear();
    if !text.trim().is_empty() {
        blocks.push(Block::new(BlockKind::Blockquote, text));
    }
}

/// Returns the level and text of an ATX heading.
fn parse_heading(line: &str) -> Option<(u8, &str)> {
    let level = line.chars().take_while(|ch| *ch == '#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = line[level..].strip_prefix(' ')?;
    let text = rest.trim();
    if text.is_empty() {
        return None;
    }
    Some((u8::try_from(level).ok()?, text))
}

/// Returns the marker and text of a list item.
fn parse_list_item(line: &str) -> Option<(&str, &str)> {
    for marker in ["- ", "* ", "+ "] {
        if let Some(rest) = line.strip_prefix(marker) {
            let text = rest.trim();
            if !text.is_empty() {
                return Some((marker.trim(), text));
            }
        }
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let rest = line[digits..].strip_prefix(". ")?;
    let text = rest.trim();
    if text.is_empty() {
        return None;
    }
    Some((&line[..=digits], text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_keep_their_level() {
        // Arrange
        let text = "# One\n\n## Two\n\n### Three";

        // Act
        let blocks = parse_markdown(text);

        // Assert
        assert_eq!(
            blocks
                .iter()
                .map(|block| block.kind.clone())
                .collect::<Vec<_>>(),
            [
                BlockKind::Heading(1),
                BlockKind::Heading(2),
                BlockKind::Heading(3)
            ]
        );
        assert_eq!(blocks[1].text, "Two");
    }

    #[test]
    fn soft_wrapped_lines_join_with_one_space() {
        // Arrange
        let text = "The lighthouse had been dark\nfor eleven years.";

        // Act
        let blocks = parse_markdown(text);

        // Assert
        assert_eq!(blocks.len(), 1);
        assert_eq!(
            blocks[0].text,
            "The lighthouse had been dark for eleven years."
        );
    }

    #[test]
    fn blank_lines_separate_paragraphs() {
        // Arrange
        let text = "One.\n\nTwo.";

        // Act
        let blocks = parse_markdown(text);

        // Assert
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[1].text, "Two.");
    }

    #[test]
    fn bullet_and_numbered_items_keep_their_marker() {
        // Arrange
        let text = "- first\n- second\n\n1. one\n2. two";

        // Act
        let blocks = parse_markdown(text);

        // Assert
        assert_eq!(blocks.len(), 4);
        assert_eq!(
            blocks[0].kind,
            BlockKind::ListItem {
                marker: String::from("-")
            }
        );
        assert_eq!(
            blocks[2].kind,
            BlockKind::ListItem {
                marker: String::from("1.")
            }
        );
        assert_eq!(blocks[3].text, "two");
    }

    #[test]
    fn fenced_code_keeps_lines_and_language() {
        // Arrange
        let text = "```rust\nfn main() {}\n```";

        // Act
        let blocks = parse_markdown(text);

        // Assert
        assert_eq!(blocks.len(), 1);
        assert!(blocks[0].kind.is_code());
        assert_eq!(blocks[0].language.as_deref(), Some("rust"));
        assert_eq!(blocks[0].text, "fn main() {}");
    }

    #[test]
    fn unterminated_fence_still_emits_the_code() {
        // Arrange
        let text = "```console\ncargo test\nno closing fence";

        // Act
        let blocks = parse_markdown(text);

        // Assert
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].text, "cargo test\nno closing fence");
    }

    #[test]
    fn consecutive_quote_lines_become_one_block() {
        // Arrange
        let text = "> First line.\n> Second line.";

        // Act
        let blocks = parse_markdown(text);

        // Assert
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].kind, BlockKind::Blockquote);
        assert_eq!(blocks[0].text, "First line.\nSecond line.");
    }

    #[test]
    fn inline_markup_stays_in_the_text() {
        // Arrange
        let text = "Rust is **fast** and `safe`.";

        // Act
        let blocks = parse_markdown(text);

        // Assert
        assert_eq!(blocks[0].text, "Rust is **fast** and `safe`.");
    }

    #[test]
    fn text_that_is_only_whitespace_produces_nothing() {
        // Arrange
        let text = "\n\n   \n";

        // Act
        let blocks = parse_markdown(text);

        // Assert
        assert_eq!(blocks.len(), 0);
    }

    #[test]
    fn seven_hashes_are_not_a_heading() {
        // Arrange
        let text = "####### seven";

        // Act
        let blocks = parse_markdown(text);

        // Assert
        assert_eq!(blocks[0].kind, BlockKind::Paragraph);
    }
}
