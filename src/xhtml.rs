//! XHTML to [`Block`]s: a small scanner for the subset EPUB actually uses.
//!
//! The scanner does not build a DOM. It walks tags, keeps a stack of open
//! elements, and emits a block when a block-level element closes. Inline markup
//! inside a block is flattened into its text, which is what a translator needs.
//!
//! The module is `std`-only on purpose: it is verified on the Rust Playground.

use crate::model::{Block, BlockKind};

/// Elements whose whole content is dropped.
const SKIPPED_ELEMENTS: [&str; 6] = ["script", "style", "nav", "head", "svg", "template"];

/// Elements that break the text flow but carry no text of their own.
const VOID_ELEMENTS: [&str; 10] = [
    "img", "hr", "meta", "link", "input", "area", "base", "col", "source", "wbr",
];

/// Elements that group blocks without adding text.
const CONTAINER_ELEMENTS: [&str; 9] = [
    "html", "body", "div", "section", "article", "aside", "main", "header", "footer",
];

/// Extracts the text blocks of an XHTML document, in reading order.
///
/// Headings `h1`-`h4`, paragraphs, list items, `pre` and `blockquote` become
/// blocks. Containers such as `div` or `section` are transparent: their text is
/// kept only when they hold no block of their own. `script`, `style`, `nav`,
/// `head`, `svg`, and comments are dropped, because navigation and metadata are
/// not part of the book text.
///
/// # Examples
///
/// ```
/// use booktrans::model::BlockKind;
/// use booktrans::xhtml::extract_blocks;
///
/// let html = "<html><body><h1>Title</h1><p>First. Second.</p></body></html>";
/// let blocks = extract_blocks(html);
///
/// assert_eq!(blocks.len(), 2);
/// assert_eq!(blocks[0].kind, BlockKind::Heading(1));
/// assert_eq!(blocks[1].text, "First. Second.");
/// ```
#[must_use]
pub fn extract_blocks(xhtml: &str) -> Vec<Block> {
    Scanner::default().run(xhtml)
}

/// What an open element contributes.
#[derive(Debug, Clone)]
enum FrameKind {
    /// Emits a block when it closes without block children.
    Block(BlockShape),
    /// Transparent group; emits a paragraph only if it has no block children.
    Container,
    /// Flattens into the enclosing block.
    Inline,
    /// Drops its text and everything inside.
    Skip,
}

/// Block shape described by an open element.
#[derive(Debug, Clone, Copy)]
enum BlockShape {
    Heading(u8),
    Paragraph,
    ListItem,
    Blockquote,
    Pre,
}

/// One open element.
#[derive(Debug)]
struct Frame {
    name: String,
    kind: FrameKind,
    text: String,
    has_block_child: bool,
    first_child_block: usize,
    language: Option<String>,
}

impl Frame {
    fn new(name: &str, kind: FrameKind, first_child_block: usize) -> Self {
        Self {
            name: name.to_owned(),
            kind,
            text: String::new(),
            has_block_child: false,
            first_child_block,
            language: None,
        }
    }
}

/// Scanner state.
#[derive(Debug, Default)]
struct Scanner {
    stack: Vec<Frame>,
    blocks: Vec<Block>,
}

impl Scanner {
    fn run(mut self, source: &str) -> Vec<Block> {
        let mut cursor = 0_usize;
        while cursor < source.len() {
            let Some(relative) = source[cursor..].find('<') else {
                self.push_text(&source[cursor..]);
                break;
            };
            let open = cursor + relative;
            if open > cursor {
                self.push_text(&source[cursor..open]);
            }
            if source[open..].starts_with("<!--") {
                match source[open..].find("-->") {
                    Some(end) => cursor = open + end + 3,
                    None => break,
                }
                continue;
            }
            let Some(relative_end) = source[open..].find('>') else {
                break;
            };
            let close = open + relative_end;
            let raw = &source[open + 1..close];
            cursor = close + 1;

            if raw.starts_with('!') || raw.starts_with('?') {
                continue;
            }
            let closing = raw.starts_with('/');
            let body = raw.trim_start_matches('/').trim();
            let body = body.strip_suffix('/').unwrap_or(body).trim();
            let (name, attributes) = split_tag(body);
            if name.is_empty() {
                continue;
            }
            let name = name.to_ascii_lowercase();
            if closing {
                self.close_tag(&name);
            } else {
                self.open_tag(&name, attributes);
            }
        }

        while let Some(frame) = self.stack.pop() {
            self.finish_frame(&frame);
        }
        self.blocks
    }

    fn open_tag(&mut self, name: &str, attributes: &str) {
        if self.in_skip() {
            self.push_frame(name, FrameKind::Skip);
            return;
        }
        if SKIPPED_ELEMENTS.contains(&name) {
            self.push_frame(name, FrameKind::Skip);
            return;
        }
        if VOID_ELEMENTS.contains(&name) {
            return;
        }
        if name == "br" {
            self.push_break();
            return;
        }
        if name == "code" {
            // A `<pre><code class="language-rust">` pair declares the language
            // on the inner element, so hoist it to the code block.
            if let Some(frame) = self.stack.last_mut() {
                if frame.language.is_none()
                    && matches!(frame.kind, FrameKind::Block(BlockShape::Pre))
                {
                    frame.language = code_language(attributes);
                }
            }
            self.push_frame(name, FrameKind::Inline);
            return;
        }
        if CONTAINER_ELEMENTS.contains(&name) {
            self.push_frame(name, FrameKind::Container);
            return;
        }
        let shape = match name {
            "h1" => Some(BlockShape::Heading(1)),
            "h2" => Some(BlockShape::Heading(2)),
            "h3" => Some(BlockShape::Heading(3)),
            "h4" => Some(BlockShape::Heading(4)),
            "p" => Some(BlockShape::Paragraph),
            "li" => Some(BlockShape::ListItem),
            "blockquote" => Some(BlockShape::Blockquote),
            "pre" => Some(BlockShape::Pre),
            _ => None,
        };
        match shape {
            Some(shape) => {
                self.push_frame(name, FrameKind::Block(shape));
                if matches!(shape, BlockShape::Pre) {
                    if let Some(frame) = self.stack.last_mut() {
                        frame.language = code_language(attributes);
                    }
                }
            }
            None => self.push_frame(name, FrameKind::Inline),
        }
    }

    fn push_frame(&mut self, name: &str, kind: FrameKind) {
        let groups_blocks = matches!(kind, FrameKind::Block(_) | FrameKind::Container);
        if groups_blocks {
            if let Some(parent) = self.stack.last_mut() {
                parent.has_block_child = true;
            }
        }
        let first_child_block = self.blocks.len();
        self.stack.push(Frame::new(name, kind, first_child_block));
    }

    fn push_break(&mut self) {
        let inside_pre = self
            .stack
            .iter()
            .rev()
            .any(|frame| matches!(frame.kind, FrameKind::Block(BlockShape::Pre)));
        if let Some(frame) = self.stack.last_mut() {
            frame.text.push(if inside_pre { '\n' } else { ' ' });
        }
    }

    fn push_text(&mut self, text: &str) {
        let Some(frame) = self.stack.last_mut() else {
            return;
        };
        if matches!(frame.kind, FrameKind::Skip) {
            return;
        }
        frame.text.push_str(text);
    }

    fn close_tag(&mut self, name: &str) {
        let Some(position) = self.stack.iter().rposition(|frame| frame.name == name) else {
            return;
        };
        while self.stack.len() > position + 1 {
            if let Some(frame) = self.stack.pop() {
                self.finish_frame(&frame);
            }
        }
        if let Some(frame) = self.stack.pop() {
            self.finish_frame(&frame);
        }
    }

    fn finish_frame(&mut self, frame: &Frame) {
        match frame.kind {
            FrameKind::Skip => {}
            FrameKind::Inline => {
                if let Some(parent) = self.stack.last_mut() {
                    if !matches!(parent.kind, FrameKind::Skip) {
                        parent.text.push_str(&frame.text);
                    }
                }
            }
            FrameKind::Container | FrameKind::Block(_) => {
                if frame.has_block_child {
                    self.retag_children(frame);
                    return;
                }
                if let Some(block) = make_block(frame) {
                    self.blocks.push(block);
                }
            }
        }
    }

    /// Gives child blocks the kind of the quoted or listed parent.
    fn retag_children(&mut self, frame: &Frame) {
        let start = frame.first_child_block.min(self.blocks.len());
        let children = &mut self.blocks[start..];
        match frame.kind {
            FrameKind::Block(BlockShape::Blockquote) => {
                for block in children {
                    block.kind = BlockKind::Blockquote;
                }
            }
            FrameKind::Block(BlockShape::ListItem) => {
                for block in children {
                    if matches!(block.kind, BlockKind::Paragraph) {
                        block.kind = BlockKind::ListItem {
                            marker: String::from("-"),
                        };
                    }
                }
            }
            _ => {}
        }
    }

    fn in_skip(&self) -> bool {
        self.stack
            .last()
            .is_some_and(|frame| matches!(frame.kind, FrameKind::Skip))
    }
}

fn make_block(frame: &Frame) -> Option<Block> {
    let decoded = decode_entities(&frame.text);
    let (kind, text) = match &frame.kind {
        FrameKind::Block(BlockShape::Heading(level)) => {
            (BlockKind::Heading(*level), collapse_whitespace(&decoded))
        }
        FrameKind::Block(BlockShape::ListItem) => (
            BlockKind::ListItem {
                marker: String::from("-"),
            },
            collapse_whitespace(&decoded),
        ),
        FrameKind::Block(BlockShape::Blockquote) => {
            (BlockKind::Blockquote, collapse_whitespace(&decoded))
        }
        FrameKind::Block(BlockShape::Pre) => (BlockKind::Code, trim_preformatted(&decoded)),
        _ => (BlockKind::Paragraph, collapse_whitespace(&decoded)),
    };
    if text.is_empty() {
        return None;
    }
    Some(Block {
        kind,
        text,
        language: frame.language.clone(),
    })
}

/// Splits a tag body into the element name and the raw attribute string.
fn split_tag(body: &str) -> (&str, &str) {
    let end = body.find(char::is_whitespace).unwrap_or(body.len());
    let name = &body[..end];
    let attributes = body[end..].trim();
    (name, attributes)
}

/// Returns the value of `name` in an attribute string, case-insensitively.
///
/// Shared with [`crate::epubpkg`], which parses OPF attributes the same way.
pub(crate) fn attribute<'a>(attributes: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = attributes;
    loop {
        let trimmed = rest.trim_start();
        if trimmed.is_empty() {
            return None;
        }
        let key_end = trimmed
            .find(|ch: char| ch == '=' || ch.is_whitespace())
            .unwrap_or(trimmed.len());
        let key = &trimmed[..key_end];
        let after_key = trimmed[key_end..].trim_start();
        let Some(after_equals) = after_key.strip_prefix('=') else {
            rest = after_key;
            continue;
        };
        let value_part = after_equals.trim_start();
        let quote = value_part.chars().next()?;
        if quote == '"' || quote == '\'' {
            let inner = &value_part[1..];
            let end = inner.find(quote)?;
            if key.eq_ignore_ascii_case(name) {
                return Some(&inner[..end]);
            }
            rest = &inner[end + 1..];
        } else {
            let end = value_part
                .find(char::is_whitespace)
                .unwrap_or(value_part.len());
            if key.eq_ignore_ascii_case(name) {
                return Some(&value_part[..end]);
            }
            rest = &value_part[end..];
        }
    }
}

/// Reads the code language from `data-code-language` or a `language-*` class.
fn code_language(attributes: &str) -> Option<String> {
    if let Some(language) = attribute(attributes, "data-code-language") {
        let trimmed = language.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    let class = attribute(attributes, "class")?;
    class
        .split_whitespace()
        .find_map(|token| token.strip_prefix("language-"))
        .map(str::to_owned)
}

/// Decodes the HTML entities that appear in prose and code samples.
///
/// Named entities (`amp`, `lt`, `gt`, `quot`, `apos`, `nbsp`) and numeric
/// entities (`&#8212;`, `&#x2014;`) are decoded. An unknown entity is kept
/// verbatim, because dropping it would silently lose text.
///
/// # Examples
///
/// ```
/// use booktrans::xhtml::decode_entities;
///
/// assert_eq!(decode_entities("Tom &amp; Jerry &#8212; ok"), "Tom & Jerry — ok");
/// assert_eq!(decode_entities("&unknown; stays"), "&unknown; stays");
/// ```
#[must_use]
pub fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut decoded = String::with_capacity(text.len());
    for (index, part) in text.split('&').enumerate() {
        if index > 0 {
            let entity = part.find(';').map(|end| (&part[..end], end));
            if let Some((name, end)) = entity {
                if let Some(ch) = entity_char(name) {
                    decoded.push(ch);
                    decoded.push_str(&part[end + 1..]);
                    continue;
                }
            }
            decoded.push('&');
        }
        decoded.push_str(part);
    }
    decoded
}

/// Decodes one entity name without `&` and `;`.
fn entity_char(name: &str) -> Option<char> {
    match name {
        "amp" => return Some('&'),
        "lt" => return Some('<'),
        "gt" => return Some('>'),
        "quot" => return Some('"'),
        "apos" => return Some('\''),
        "nbsp" => return Some(' '),
        _ => {}
    }
    let number = name.strip_prefix('#')?;
    let code = match number.strip_prefix(['x', 'X']) {
        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
        None => number.parse::<u32>().ok()?,
    };
    char::from_u32(code)
}

/// Collapses runs of whitespace to one space and trims the ends.
///
/// # Examples
///
/// ```
/// use booktrans::xhtml::collapse_whitespace;
///
/// assert_eq!(collapse_whitespace("  a\n\t b  "), "a b");
/// ```
#[must_use]
pub fn collapse_whitespace(text: &str) -> String {
    let mut collapsed = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            pending_space = true;
            continue;
        }
        if pending_space && !collapsed.is_empty() {
            collapsed.push(' ');
        }
        pending_space = false;
        collapsed.push(ch);
    }
    collapsed
}

/// Keeps code formatting: trims trailing spaces per line and blank edge lines.
fn trim_preformatted(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let mut start = 0_usize;
    while start < lines.len() && lines[start].is_empty() {
        start += 1;
    }
    let mut end = lines.len();
    while end > start && lines[end - 1].is_empty() {
        end -= 1;
    }
    lines[start..end].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(blocks: &[Block]) -> Vec<BlockKind> {
        blocks.iter().map(|block| block.kind.clone()).collect()
    }

    #[test]
    fn headings_and_paragraphs_keep_their_order() {
        // Arrange
        let html =
            "<html><body><h1>One</h1><p>First. Second.</p><h2>Two</h2><p>Third.</p></body></html>";

        // Act
        let blocks = extract_blocks(html);

        // Assert
        assert_eq!(blocks.len(), 4);
        assert_eq!(
            kinds(&blocks),
            [
                BlockKind::Heading(1),
                BlockKind::Paragraph,
                BlockKind::Heading(2),
                BlockKind::Paragraph
            ]
        );
        assert_eq!(blocks[1].text, "First. Second.");
    }

    #[test]
    fn heading_label_span_is_glued_without_extra_spaces() {
        // Arrange
        let html = r#"<h1><span class="label">Chapter 1. </span>A Tour of Rust</h1>"#;

        // Act
        let blocks = extract_blocks(html);

        // Assert
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].text, "Chapter 1. A Tour of Rust");
    }

    #[test]
    fn list_item_wrapping_a_paragraph_stays_a_list_item() {
        // Arrange
        let html = "<ul><li><p>First item.</p></li><li><p>Second item.</p></li></ul>";

        // Act
        let blocks = extract_blocks(html);

        // Assert
        assert_eq!(blocks.len(), 2);
        assert!(
            blocks
                .iter()
                .all(|block| matches!(block.kind, BlockKind::ListItem { .. }))
        );
        assert_eq!(blocks[0].text, "First item.");
    }

    #[test]
    fn pre_keeps_newlines_and_reads_the_language() {
        // Arrange
        let html = r#"<pre class="console" data-code-language="console">
<code class="gp">$ </code>cargo<code class="w"> </code>--version
<code class="go">cargo 1.85.0</code>
</pre>"#;

        // Act
        let blocks = extract_blocks(html);

        // Assert
        assert_eq!(blocks.len(), 1);
        assert!(blocks[0].kind.is_code());
        assert_eq!(blocks[0].language.as_deref(), Some("console"));
        assert_eq!(blocks[0].text, "$ cargo --version\ncargo 1.85.0");
    }

    #[test]
    fn language_can_come_from_a_class() {
        // Arrange
        let html = r#"<pre><code class="language-rust">fn main() {}</code></pre>"#;

        // Act
        let blocks = extract_blocks(html);

        // Assert
        assert_eq!(blocks[0].language.as_deref(), Some("rust"));
    }

    #[test]
    fn head_nav_comments_and_scripts_are_dropped() {
        // Arrange
        let html = r"<html><head><title>1. A Tour of Rust</title></head><body>
<!-- a comment -->
<nav><p>Table of contents</p></nav>
<script>let x = 1;</script>
<p>Real text.</p>
</body></html>";

        // Act
        let blocks = extract_blocks(html);

        // Assert
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].text, "Real text.");
    }

    #[test]
    fn blockquote_with_paragraphs_marks_them_quoted() {
        // Arrange
        let html = "<blockquote><p>Quoted one.</p><p>Quoted two.</p></blockquote>";

        // Act
        let blocks = extract_blocks(html);

        // Assert
        assert_eq!(blocks.len(), 2);
        assert!(
            blocks
                .iter()
                .all(|block| block.kind == BlockKind::Blockquote)
        );
    }

    #[test]
    fn inline_markup_is_flattened_into_the_paragraph() {
        // Arrange
        let html = "<p>Rust is <em>fast</em> and <strong>safe</strong>.</p>";

        // Act
        let blocks = extract_blocks(html);

        // Assert
        assert_eq!(blocks[0].text, "Rust is fast and safe.");
    }

    #[test]
    fn whitespace_across_lines_collapses_to_single_spaces() {
        // Arrange
        let html = "<p>The lighthouse had been dark\nfor eleven years.</p>";

        // Act
        let blocks = extract_blocks(html);

        // Assert
        assert_eq!(
            blocks[0].text,
            "The lighthouse had been dark for eleven years."
        );
    }

    #[test]
    fn line_break_becomes_a_space_outside_pre() {
        // Arrange
        let html = "<p>One<br/>Two</p>";

        // Act
        let blocks = extract_blocks(html);

        // Assert
        assert_eq!(blocks[0].text, "One Two");
    }

    #[test]
    fn entities_are_decoded_before_collapsing() {
        // Arrange
        let html = "<p>Tom &amp; Jerry&nbsp;&#8212;&nbsp;ok</p>";

        // Act
        let blocks = extract_blocks(html);

        // Assert
        assert_eq!(blocks[0].text, "Tom & Jerry — ok");
    }

    #[test]
    fn container_text_without_blocks_becomes_a_paragraph() {
        // Arrange
        let html = "<div>Loose text in a div.</div>";

        // Act
        let blocks = extract_blocks(html);

        // Assert
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].text, "Loose text in a div.");
    }

    #[test]
    fn container_with_blocks_does_not_duplicate_their_text() {
        // Arrange
        let html = "<div><p>One.</p><p>Two.</p></div>";

        // Act
        let blocks = extract_blocks(html);

        // Assert
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].text, "One.");
    }

    #[test]
    fn empty_blocks_are_not_emitted() {
        // Arrange
        let html = "<p>  </p><p></p><h2></h2><p>Only.</p>";

        // Act
        let blocks = extract_blocks(html);

        // Assert
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].text, "Only.");
    }

    #[test]
    fn attribute_lookup_handles_quotes_and_absent_values() {
        // Arrange
        let attributes = r#"class='console less_space' data-code-language="console""#;

        // Act
        let class = attribute(attributes, "class");
        let language = attribute(attributes, "data-code-language");
        let missing = attribute(attributes, "id");

        // Assert
        assert_eq!(class, Some("console less_space"));
        assert_eq!(language, Some("console"));
        assert_eq!(missing, None);
    }
}
