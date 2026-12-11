//! In-place rewriting of EPUB XHTML: only the text of translatable blocks
//! changes, every tag, image, and code listing stays byte-for-byte intact.
//!
//! The module is `std`-only so it can be verified on the Rust Playground.
//! Inline markup that must survive (`<code>`, `<img>`, `<br/>`) is pulled out
//! into placeholders, the remaining plain text is what the model sees, and the
//! placeholders are put back after translation.

/// Elements whose text is translated.
const BLOCK_ELEMENTS: [&str; 13] = [
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "li",
    "dt",
    "dd",
    "td",
    "th",
    "div",
    "figcaption",
    "caption",
];

/// Elements that end translation: they mark a container, not a text block.
const CONTAINER_MARKERS: [&str; 9] = [
    "<p",
    "<div",
    "<ul",
    "<ol",
    "<li",
    "<pre",
    "<table",
    "<blockquote",
    "<figure",
];

/// Elements whose whole subtree is copied untouched.
const SKIP_ELEMENTS: [&str; 4] = ["pre", "script", "style", "svg"];

/// Inline elements kept as an opening and a closing placeholder pair.
///
/// Without this, every `<a href>` and `<em>` would be flattened into plain text
/// and the rebuilt book would lose its links.
const INLINE_ELEMENTS: [&str; 12] = [
    "a", "em", "strong", "i", "b", "sup", "sub", "span", "abbr", "cite", "q", "small",
];

/// Placeholder shape around an inline fragment, for example `[[T0]]`.
fn placeholder(index: usize) -> String {
    format!("[[T{index}]]")
}

/// One translatable block found in a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// Byte offset where the inner content starts.
    pub inner_start: usize,
    /// Byte offset where the inner content ends.
    pub inner_end: usize,
    /// Plain text with placeholders, exactly what the model receives.
    pub text: String,
    /// Inline fragments in placeholder order, restored verbatim.
    pub placeholders: Vec<String>,
    /// Placeholder indices that must keep their relative order: `(open, close)`.
    pub pairs: Vec<(usize, usize)>,
    /// Zero-width inline tags (empty anchors, index targets) moved to the start
    /// of the block, so an id survives without confusing the model.
    pub prefix: String,
}

/// Blocks of one document, in reading order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Document {
    /// Translatable blocks.
    pub blocks: Vec<Block>,
}

impl Document {
    /// Number of blocks found.
    #[must_use]
    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    /// Returns `true` when the document has no translatable text.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}

/// Returns the index just past the closing `>` of the tag that starts at `from`.
fn tag_end(bytes: &[u8], from: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    let mut index = from;
    while index < bytes.len() {
        let byte = bytes[index];
        match quote {
            Some(active) if byte == active => quote = None,
            Some(_) => {}
            None => match byte {
                b'"' | b'\'' => quote = Some(byte),
                b'>' => return Some(index + 1),
                _ => {}
            },
        }
        index += 1;
    }
    None
}

/// Splits `<name ...>` into the lowercase name and the raw attributes.
fn split_tag(body: &str) -> (&str, &str) {
    let trimmed = body.trim_start_matches(['<', '/']);
    let name_end = trimmed
        .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
        .unwrap_or(trimmed.len());
    let name = &trimmed[..name_end];
    let rest = &trimmed[name_end..];
    (name, rest)
}

/// Lowercased tag name of the tag starting at `at`, if any.
fn tag_name(source: &str, at: usize) -> Option<(String, bool, bool, usize)> {
    let bytes = source.as_bytes();
    if bytes.get(at) != Some(&b'<') {
        return None;
    }
    let end = tag_end(bytes, at)?;
    let closing = bytes.get(at + 1) == Some(&b'/');
    let body = &source[at..end];
    let (name, _) = split_tag(body);
    let self_closing = body.trim_end_matches('>').trim_end().ends_with('/');
    Some((name.to_ascii_lowercase(), closing, self_closing, end))
}

/// Finds the offset of the closing tag matching the one opened at `open_end`.
fn matching_close(source: &str, name: &str, open_end: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut depth = 1_usize;
    let mut index = open_end;
    while index < bytes.len() {
        let offset = source[index..].find('<')?;
        let at = index + offset;
        let Some((candidate, closing, self_closing, end)) = tag_name(source, at) else {
            index = at + 1;
            continue;
        };
        if candidate.is_empty() {
            // A bare `<` in the text, not a tag: keep scanning as text.
            index = at + 1;
            continue;
        }
        if candidate == name && !self_closing {
            if closing {
                depth -= 1;
                if depth == 0 {
                    return Some(at);
                }
            } else {
                depth += 1;
            }
        }
        index = end;
    }
    None
}

/// Extracts inline fragments that must survive translation.
///
/// Returns the plain text with placeholders, the fragments themselves, and the
/// placeholder pairs whose order matters (an opening tag must stay before its
/// closing tag, otherwise the rebuilt XHTML would be malformed).
fn split_inline(inner: &str) -> (String, Vec<String>, Vec<(usize, usize)>, String) {
    let mut plain = String::with_capacity(inner.len());
    let mut placeholders: Vec<String> = Vec::new();
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    let mut prefix = String::new();
    let mut open_stack: Vec<(String, usize)> = Vec::new();
    let mut index = 0_usize;

    while index < inner.len() {
        if inner.as_bytes()[index] == b'<' {
            let Some((name, closing, self_closing, end)) = tag_name(inner, index) else {
                // A `<` with no `>` left: the rest is text, not markup.
                plain.push_str(&inner[index..]);
                break;
            };

            if name == "code" && !closing && !self_closing {
                let stop = matching_close(inner, "code", end).unwrap_or(end);
                let close_end = tag_end(inner.as_bytes(), stop).unwrap_or(stop);
                placeholders.push(inner[index..close_end].to_owned());
                plain.push_str(&placeholder(placeholders.len() - 1));
                index = close_end;
                continue;
            }
            if matches!(name.as_str(), "img" | "br") {
                placeholders.push(inner[index..end].to_owned());
                plain.push_str(&placeholder(placeholders.len() - 1));
                index = end;
                continue;
            }
            if INLINE_ELEMENTS.contains(&name.as_str()) && !self_closing && !closing {
                if let Some(close) = matching_close(inner, &name, end) {
                    if inner[end..close].trim().is_empty() {
                        // An empty anchor carries only an id: keep the markup,
                        // but out of the text the model has to preserve.
                        let close_end = tag_end(inner.as_bytes(), close).unwrap_or(close);
                        prefix.push_str(&inner[index..close_end]);
                        index = close_end;
                        continue;
                    }
                }
            }
            if INLINE_ELEMENTS.contains(&name.as_str()) && !self_closing {
                placeholders.push(inner[index..end].to_owned());
                let position = placeholders.len() - 1;
                plain.push_str(&placeholder(position));
                if closing {
                    if let Some(open) = open_stack
                        .iter()
                        .rposition(|(open_name, _)| open_name == &name)
                        .map(|found| open_stack.remove(found))
                    {
                        pairs.push((open.1, position));
                    }
                } else {
                    open_stack.push((name, position));
                }
                index = end;
                continue;
            }

            index = end;
            continue;
        }
        let next = inner[index..]
            .find('<')
            .map_or(inner.len(), |offset| index + offset);
        plain.push_str(&inner[index..next]);
        index = next;
    }

    (
        crate::xhtml::collapse_whitespace(&crate::xhtml::decode_entities(&plain)),
        placeholders,
        pairs,
        prefix,
    )
}

/// Collects every translatable block of one XHTML document.
#[must_use]
pub fn collect(xhtml: &str) -> Document {
    let mut blocks = Vec::new();
    let bytes = xhtml.as_bytes();
    let mut index = 0_usize;

    while index < bytes.len() {
        let Some(offset) = xhtml[index..].find('<') else {
            break;
        };
        let at = index + offset;
        let Some((name, closing, self_closing, open_end)) = tag_name(xhtml, at) else {
            index = at + 1;
            continue;
        };

        if SKIP_ELEMENTS.contains(&name.as_str()) && !closing && !self_closing {
            index = matching_close(xhtml, &name, open_end)
                .and_then(|close| tag_end(bytes, close))
                .unwrap_or(open_end);
            continue;
        }

        let translatable = BLOCK_ELEMENTS.contains(&name.as_str()) && !closing && !self_closing;
        if !translatable {
            index = open_end;
            continue;
        }

        let Some(close) = matching_close(xhtml, &name, open_end) else {
            index = open_end;
            continue;
        };
        let inner = &xhtml[open_end..close];
        let lower = inner.to_ascii_lowercase();
        let is_container = CONTAINER_MARKERS
            .iter()
            .any(|marker| lower.contains(marker));
        if !is_container {
            let (text, placeholders, pairs, prefix) = split_inline(inner);
            if !text.trim().is_empty() {
                blocks.push(Block {
                    inner_start: open_end,
                    inner_end: close,
                    text,
                    placeholders,
                    pairs,
                    prefix,
                });
            }
        }
        index = if is_container {
            // Containers like `<li><p>…</p></li>` hold the real text inside;
            // step back so the nested block is visited too.
            open_end
        } else {
            tag_end(bytes, close).unwrap_or(close + 1)
        };
    }

    Document { blocks }
}

/// Escapes text for XHTML, so translated prose cannot inject markup.
fn escape_xml(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// Returns `true` when every placeholder appears exactly once and every
/// open/close pair keeps its order.
///
/// The order of unrelated placeholders is free: Russian word order legitimately
/// moves an inline code span around, and [`apply`] restores fragments by token
/// name.
#[must_use]
pub fn placeholders_intact(
    translated: &str,
    placeholders: usize,
    pairs: &[(usize, usize)],
) -> bool {
    if !(0..placeholders).all(|index| translated.match_indices(&placeholder(index)).count() == 1) {
        return false;
    }
    // A pair whose halves are swapped is not enough to check: markers must also be
    // properly nested, otherwise `[[T0]][[T2]][[T1]][[T3]]` would rebuild as
    // `<em></strong><strong></em>` and the XHTML would be malformed.
    let mut order: Vec<(usize, usize)> = (0..placeholders)
        .filter_map(|index| translated.find(&placeholder(index)).map(|at| (at, index)))
        .collect();
    order.sort_unstable();
    let mut close_to_open: Vec<Option<usize>> = vec![None; placeholders];
    for (open, close) in pairs {
        close_to_open[*close] = Some(*open);
    }
    let mut stack: Vec<usize> = Vec::new();
    for (_, index) in order {
        if let Some(open) = close_to_open[index] {
            if stack.pop() != Some(open) {
                return false;
            }
        } else if pairs.iter().any(|(open, _)| *open == index) {
            stack.push(index);
        }
    }
    stack.is_empty()
}

/// Rebuilds the document with translated block text.
///
/// `translations` must have one entry per block. A translation whose
/// placeholders were lost keeps the original markup, so a broken answer can
/// never delete an image or a code sample.
#[must_use]
pub fn apply(xhtml: &str, document: &Document, translations: &[String]) -> String {
    let mut output = String::with_capacity(xhtml.len() + xhtml.len() / 4);
    let mut cursor = 0_usize;

    for (position, block) in document.blocks.iter().enumerate() {
        let Some(translation) = translations.get(position) else {
            continue;
        };
        output.push_str(&xhtml[cursor..block.inner_start]);
        if placeholders_intact(translation, block.placeholders.len(), &block.pairs) {
            output.push_str(&block.prefix);
            let mut text = escape_xml(translation.trim());
            for (index, fragment) in block.placeholders.iter().enumerate() {
                text = text.replace(&placeholder(index), fragment);
            }
            output.push_str(&text);
        } else {
            output.push_str(&xhtml[block.inner_start..block.inner_end]);
        }
        cursor = block.inner_end;
    }

    output.push_str(&xhtml[cursor..]);
    output
}

/// Collects the inner spans of anchors whose content is plain text.
///
/// An EPUB 3 navigation document lists its entries as `<a href>…</a>`; anchors
/// that wrap other markup are skipped, so no tag can be flattened away.
#[must_use]
pub fn collect_anchors(xhtml: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut cursor = 0_usize;
    while let Some(offset) = xhtml[cursor..].find("<a ") {
        let start_tag = cursor + offset;
        let Some(open_offset) = xhtml[start_tag..].find('>') else {
            break;
        };
        let start = start_tag + open_offset + 1;
        let Some(close_offset) = xhtml[start..].find("</a>") else {
            break;
        };
        let close = start + close_offset;
        let inner = &xhtml[start..close];
        if !inner.contains('<') && !inner.trim().is_empty() {
            spans.push((start, close));
        }
        cursor = close + "</a>".len();
    }
    spans
}

/// Collects the inner spans of every `<text>` element, which is where an EPUB
/// NCX keeps its table-of-contents labels.
#[must_use]
pub fn collection_texts(xml: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut cursor = 0_usize;
    while let Some(offset) = xml[cursor..].find("<text>") {
        let start = cursor + offset + "<text>".len();
        let Some(close_offset) = xml[start..].find("</text>") else {
            break;
        };
        let close = start + close_offset;
        spans.push((start, close));
        cursor = close + "</text>".len();
    }
    spans
}

/// Rebuilds an NCX with translated labels, leaving every other attribute alone.
#[must_use]
pub fn apply_texts(xml: &str, spans: &[(usize, usize)], translations: &[String]) -> String {
    let mut output = String::with_capacity(xml.len() + xml.len() / 8);
    let mut cursor = 0_usize;
    for (position, (start, end)) in spans.iter().enumerate() {
        let Some(translation) = translations.get(position) else {
            continue;
        };
        output.push_str(&xml[cursor..*start]);
        output.push_str(&escape_xml(translation.trim()));
        cursor = *end;
    }
    output.push_str(&xml[cursor..]);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ncx_labels_are_replaced_and_attributes_kept() {
        // Arrange
        let xml = r#"<navMap><navPoint playOrder="1"><navLabel><text>Chapter 1</text></navLabel></navPoint></navMap>"#;

        // Act
        let spans = collection_texts(xml);
        let rebuilt = apply_texts(xml, &spans, &[String::from("Глава 1")]);

        // Assert
        assert_eq!(spans.len(), 1);
        assert!(rebuilt.contains(r#"<navPoint playOrder="1">"#));
        assert!(rebuilt.contains("<text>Глава 1</text>"));
    }

    #[test]
    fn ncx_text_is_escaped_before_insertion() {
        // Arrange
        let xml = "<text>Old</text>";

        // Act
        let spans = collection_texts(xml);
        let rebuilt = apply_texts(xml, &spans, &[String::from("A & B")]);

        // Assert
        assert_eq!(rebuilt, "<text>A &amp; B</text>");
    }

    #[test]
    fn empty_anchor_and_link_pairs_work_together() {
        // Arrange
        let html = "<p><a id=\"anchor\"></a>See <a href=\"#x\">this</a> and <em>that</em>.</p>";
        let document = collect(html);

        // Act
        let translated = apply(
            html,
            &document,
            &[String::from("См. [[T0]]это[[T1]] и [[T2]]то[[T3]].")],
        );

        // Assert
        assert_eq!(document.blocks[0].prefix, "<a id=\"anchor\"></a>");
        assert_eq!(
            translated,
            "<p><a id=\"anchor\"></a>См. <a href=\"#x\">это</a> и <em>то</em>.</p>"
        );
    }

    #[test]
    fn empty_anchor_moves_to_the_block_prefix() {
        // Arrange
        let html = "<p>semi<a id=\"nx\"></a>colon<span></span> rules.</p>";

        // Act
        let document = collect(html);

        // Assert
        assert_eq!(document.blocks[0].text, "semicolon rules.");
        assert_eq!(document.blocks[0].prefix, "<a id=\"nx\"></a><span></span>");
    }

    #[test]
    fn links_and_emphasis_are_kept_as_tag_pairs() {
        // Arrange
        let html = "<p>See <a href=\"#ch2\">Chapter <em>two</em></a>.</p>";
        let document = collect(html);

        // Act
        let translated = apply(
            html,
            &document,
            &[String::from("См. [[T0]]главу [[T1]]два[[T2]][[T3]].")],
        );

        // Assert
        assert_eq!(
            document.blocks[0].text,
            "See [[T0]]Chapter [[T1]]two[[T2]][[T3]]."
        );
        assert_eq!(
            translated,
            "<p>См. <a href=\"#ch2\">главу <em>два</em></a>.</p>"
        );
    }

    #[test]
    fn interleaved_tag_pairs_are_rejected() {
        // Arrange
        let html = "<p><em><strong>x</strong></em></p>";
        let document = collect(html);
        let interleaved = String::from("[[T0]][[T2]][[T1]][[T3]]");

        // Act
        let rebuilt = apply(html, &document, &[interleaved]);

        // Assert
        assert_eq!(rebuilt, html);
    }

    #[test]
    fn closing_tag_moved_before_its_opening_tag_is_rejected() {
        // Arrange
        let html = "<p><a href=\"#c\">Link</a>.</p>";
        let document = collect(html);

        // Act
        let translated = apply(html, &document, &[String::from("[[T1]]Ссылка[[T0]].")]);

        // Assert
        assert_eq!(translated, html);
    }

    #[test]
    fn plain_paragraph_becomes_one_block() {
        // Arrange
        let html = "<html><body><p>Hello world.</p></body></html>";

        // Act
        let document = collect(html);

        // Assert
        assert_eq!(document.len(), 1);
        assert_eq!(document.blocks[0].text, "Hello world.");
    }

    #[test]
    fn inline_code_and_images_become_placeholders() {
        // Arrange
        let html = "<p>Use <code>Vec&lt;T&gt;</code> and see <img src=\"a.png\"/>.</p>";

        // Act
        let document = collect(html);

        // Assert
        assert_eq!(document.len(), 1);
        assert_eq!(document.blocks[0].text, "Use [[T0]] and see [[T1]].");
        assert_eq!(
            document.blocks[0].placeholders[0],
            "<code>Vec&lt;T&gt;</code>"
        );
        assert_eq!(document.blocks[0].placeholders[1], "<img src=\"a.png\"/>");
    }

    #[test]
    fn code_listing_is_never_translated() {
        // Arrange
        let html = "<pre><code>fn main() { println!(\"hi\"); }</code></pre>";

        // Act
        let document = collect(html);

        // Assert
        assert!(document.is_empty());
    }

    #[test]
    fn container_with_inner_paragraphs_is_skipped() {
        // Arrange
        let html = "<blockquote><p>Quoted text.</p></blockquote>";

        // Act
        let document = collect(html);

        // Assert
        assert_eq!(document.len(), 1);
        assert_eq!(document.blocks[0].text, "Quoted text.");
    }

    #[test]
    fn apply_keeps_markup_and_restores_placeholders() {
        // Arrange
        let html = "<body><p>Use <code>Vec</code> now.</p></body>";
        let document = collect(html);

        // Act
        let translated = apply(html, &document, &[String::from("Используй [[T0]] сейчас.")]);

        // Assert
        assert_eq!(
            translated,
            "<body><p>Используй <code>Vec</code> сейчас.</p></body>"
        );
    }

    #[test]
    fn placeholders_may_be_reordered_but_not_lost() {
        // Arrange
        let html = "<p>Read <code>a</code> then <code>b</code>.</p>";
        let document = collect(html);

        // Act
        let translated = apply(
            html,
            &document,
            &[String::from("Сначала [[T1]], потом [[T0]].")],
        );

        // Assert
        assert_eq!(
            translated,
            "<p>Сначала <code>b</code>, потом <code>a</code>.</p>"
        );
    }

    #[test]
    fn lost_placeholder_keeps_the_original_markup() {
        // Arrange
        let html = "<p>Kind of <code>x</code>.</p>";
        let document = collect(html);

        // Act
        let translated = apply(html, &document, &[String::from("Вид x.")]);

        // Assert
        assert_eq!(translated, html);
    }

    #[test]
    fn translation_text_cannot_inject_markup() {
        // Arrange
        let html = "<p>Plain.</p>";
        let document = collect(html);

        // Act
        let translated = apply(
            html,
            &document,
            &[String::from("<script>alert(1)</script>")],
        );

        // Assert
        assert_eq!(translated, "<p>&lt;script&gt;alert(1)&lt;/script&gt;</p>");
    }

    #[test]
    fn bare_angle_bracket_is_text_not_a_tag() {
        // Arrange
        let html = "<p>Compare 5 < 10 here.</p>";

        // Act
        let document = collect(html);

        // Assert
        assert_eq!(document.len(), 1);
        assert!(document.blocks[0].text.contains('5'));
    }

    #[test]
    fn table_cells_are_translated() {
        // Arrange
        let html = "<table><tr><td>Type</td><td><code>u8</code></td></tr></table>";

        // Act
        let document = collect(html);

        // Assert
        assert_eq!(document.len(), 2);
        assert_eq!(document.blocks[0].text, "Type");
        assert_eq!(document.blocks[1].text, "[[T0]]");
    }

    #[test]
    fn paragraph_inside_a_list_item_is_found() {
        // Arrange
        let html = "<ul><li><p>Wrapped text.</p></li></ul>";

        // Act
        let document = collect(html);

        // Assert
        assert_eq!(document.len(), 1);
        assert_eq!(document.blocks[0].text, "Wrapped text.");
    }

    #[test]
    fn list_items_are_separate_blocks() {
        // Arrange
        let html = "<ul><li>First.</li><li>Second.</li></ul>";

        // Act
        let document = collect(html);

        // Assert
        assert_eq!(document.len(), 2);
        assert_eq!(document.blocks[1].text, "Second.");
    }

    #[test]
    fn translate_code_keeps_byte_offsets_consistent() {
        // Arrange
        let html = "<h2>Title</h2><pre>$ ls</pre><p>Text.</p>";
        let document = collect(html);

        // Act
        let translated = apply(
            html,
            &document,
            &[String::from("Заголовок"), String::from("Текст.")],
        );

        // Assert
        assert_eq!(translated, "<h2>Заголовок</h2><pre>$ ls</pre><p>Текст.</p>");
    }
}
