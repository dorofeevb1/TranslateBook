//! Book model: sections of blocks, and rendering back to Markdown or plain text.
//!
//! The model is the common target of every source format: a book is a list of
//! sections, a section is a list of blocks, and a block knows how it should be
//! printed. Translation replaces block text, never the structure.
//!
//! The module is `std`-only on purpose: it is verified on the Rust Playground.

use std::error::Error;
use std::fmt;
use std::str::FromStr;

/// Kind and formatting of a [`Block`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockKind {
    /// Heading with a level from 1 to 6.
    Heading(u8),
    /// Body paragraph.
    Paragraph,
    /// List item with the marker it was written with.
    ListItem {
        /// Marker printed before the text, for example `-` or `1.`.
        marker: String,
    },
    /// Quoted paragraph.
    Blockquote,
    /// Code or console output; not translated unless asked.
    Code,
}

impl BlockKind {
    /// Returns `true` for [`BlockKind::Code`].
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::model::BlockKind;
    ///
    /// assert!(BlockKind::Code.is_code());
    /// assert!(!BlockKind::Paragraph.is_code());
    /// ```
    #[must_use]
    pub fn is_code(&self) -> bool {
        matches!(self, Self::Code)
    }

    /// Returns `true` for every heading level.
    #[must_use]
    pub fn is_heading(&self) -> bool {
        matches!(self, Self::Heading(_))
    }
}

/// One block of document content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// How the block is printed.
    pub kind: BlockKind,
    /// Text of the block without markup.
    pub text: String,
    /// Language of a code block, when the source declares one.
    pub language: Option<String>,
}

impl Block {
    /// Builds a block without a language.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::model::{Block, BlockKind};
    ///
    /// let block = Block::new(BlockKind::Paragraph, "Hello.");
    /// assert_eq!(block.text, "Hello.");
    /// assert_eq!(block.language, None);
    /// ```
    #[must_use]
    pub fn new(kind: BlockKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
            language: None,
        }
    }

    /// Builds a code block with an optional language.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::model::Block;
    ///
    /// let block = Block::code("cargo --version", Some("console"));
    /// assert!(block.kind.is_code());
    /// assert_eq!(block.language.as_deref(), Some("console"));
    /// ```
    #[must_use]
    pub fn code(text: impl Into<String>, language: Option<impl Into<String>>) -> Self {
        Self {
            kind: BlockKind::Code,
            text: text.into(),
            language: language.map(Into::into),
        }
    }

    /// Returns `true` when the text carries meaning that should be translated.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
    }
}

/// A chapter or another top-level part of a book.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Section {
    /// First heading of the section, when it has one.
    pub title: Option<String>,
    /// Blocks in reading order.
    pub blocks: Vec<Block>,
}

/// A whole book in reading order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Book {
    /// Book title from the metadata, when the format carries one.
    pub title: Option<String>,
    /// Language tag from the metadata, when the format carries one.
    pub language: Option<String>,
    /// Sections in reading order.
    pub sections: Vec<Section>,
}

impl Book {
    /// Builds an empty book with metadata.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::model::Book;
    ///
    /// let book = Book::new(Some("Programming Rust"), Some("en"));
    /// assert_eq!(book.block_count(), 0);
    /// ```
    #[must_use]
    pub fn new(title: Option<impl Into<String>>, language: Option<impl Into<String>>) -> Self {
        Self {
            title: title.map(Into::into),
            language: language.map(Into::into),
            sections: Vec::new(),
        }
    }

    /// Iterates over every block of every section, in reading order.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::model::{Block, BlockKind, Book, Section};
    ///
    /// let mut book = Book::default();
    /// book.sections.push(Section {
    ///     title: None,
    ///     blocks: vec![Block::new(BlockKind::Paragraph, "One.")],
    /// });
    /// assert_eq!(book.blocks().count(), 1);
    /// ```
    pub fn blocks(&self) -> impl Iterator<Item = &Block> {
        self.sections
            .iter()
            .flat_map(|section| section.blocks.iter())
    }

    /// Returns the number of blocks in the book.
    #[must_use]
    pub fn block_count(&self) -> usize {
        self.blocks().count()
    }

    /// Returns the number of characters over every block.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::model::{Block, BlockKind, Book, Section};
    ///
    /// let mut book = Book::default();
    /// book.sections.push(Section {
    ///     title: None,
    ///     blocks: vec![Block::new(BlockKind::Paragraph, "abc")],
    /// });
    /// assert_eq!(book.char_count(), 3);
    /// ```
    #[must_use]
    pub fn char_count(&self) -> usize {
        self.blocks().map(|block| block.text.chars().count()).sum()
    }
}

/// Output format of the translated document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum OutputFormat {
    /// Markdown: headings, list markers, fenced code.
    #[default]
    Markdown,
    /// Plain text: text and list markers, no markup.
    Text,
}

impl OutputFormat {
    /// Returns the name used on the command line and in the report.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Text => "txt",
        }
    }
}

impl fmt::Display for OutputFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for OutputFormat {
    type Err = OutputFormatError;

    /// Accepts `md`, `markdown`, `txt`, and `text`, case-insensitively.
    ///
    /// # Errors
    ///
    /// Returns [`OutputFormatError::Unknown`] for anything else.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "md" | "markdown" => Ok(Self::Markdown),
            "txt" | "text" => Ok(Self::Text),
            _ => Err(OutputFormatError::Unknown {
                value: value.to_owned(),
            }),
        }
    }
}

/// Failure of [`OutputFormat::from_str`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum OutputFormatError {
    /// The value is not a known format.
    Unknown {
        /// The rejected value.
        value: String,
    },
}

impl fmt::Display for OutputFormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown { value } => {
                write!(f, "unknown output format `{value}`, expected md or txt")
            }
        }
    }
}

impl Error for OutputFormatError {}

/// Failure of [`render`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RenderError {
    /// The number of texts does not match the number of blocks.
    LengthMismatch {
        /// Number of blocks in the book.
        blocks: usize,
        /// Number of texts passed by the caller.
        texts: usize,
    },
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LengthMismatch { blocks, texts } => {
                write!(f, "got {texts} texts for {blocks} blocks")
            }
        }
    }
}

impl Error for RenderError {}

/// Renders the book with one text per block.
///
/// `texts[i]` replaces the text of the `i`-th block in [`Book::blocks`] order;
/// a code block normally keeps its original text, because it is not translated.
/// Blocks with blank text are skipped together with their separator, so an empty
/// translation never leaves a hole in the output.
///
/// # Errors
///
/// Returns [`RenderError::LengthMismatch`] when `texts` does not cover every
/// block. A short slice is a caller bug, not a property of the document, so the
/// function refuses to render a truncated book.
///
/// # Examples
///
/// ```
/// use booktrans::model::{render, Block, BlockKind, Book, OutputFormat, Section};
///
/// let mut book = Book::default();
/// book.sections.push(Section {
///     title: None,
///     blocks: vec![
///         Block::new(BlockKind::Heading(1), "Chapter One"),
///         Block::new(BlockKind::Paragraph, "Text."),
///     ],
/// });
///
/// let texts = ["Глава первая".to_owned(), "Текст.".to_owned()];
/// assert_eq!(render(&book, &texts, OutputFormat::Markdown)?, "# Глава первая\n\nТекст.\n");
/// # Ok::<(), booktrans::model::RenderError>(())
/// ```
pub fn render(book: &Book, texts: &[String], format: OutputFormat) -> Result<String, RenderError> {
    if texts.len() != book.block_count() {
        return Err(RenderError::LengthMismatch {
            blocks: book.block_count(),
            texts: texts.len(),
        });
    }

    let mut rendered = String::new();
    let mut previous: Option<&BlockKind> = None;
    for (block, text) in book.blocks().zip(texts) {
        if text.trim().is_empty() {
            continue;
        }
        if let Some(previous_kind) = previous {
            let tight_list = format == OutputFormat::Markdown
                && matches!(block.kind, BlockKind::ListItem { .. })
                && matches!(previous_kind, BlockKind::ListItem { .. });
            rendered.push_str(if tight_list { "\n" } else { "\n\n" });
        }
        render_block(block, text, format, &mut rendered);
        previous = Some(&block.kind);
    }
    if !rendered.is_empty() {
        rendered.push('\n');
    }
    Ok(rendered)
}

fn render_block(block: &Block, text: &str, format: OutputFormat, out: &mut String) {
    match (&block.kind, format) {
        (BlockKind::Heading(level), _) => {
            if format == OutputFormat::Markdown {
                let level = (*level).clamp(1, 6);
                for _ in 0..level {
                    out.push('#');
                }
                out.push(' ');
            }
            out.push_str(text.trim());
        }
        (BlockKind::ListItem { marker }, _) => {
            let marker = if marker.is_empty() {
                "-"
            } else {
                marker.as_str()
            };
            out.push_str(marker);
            out.push(' ');
            out.push_str(text.trim());
        }
        (BlockKind::Blockquote, OutputFormat::Markdown) => {
            for (index, line) in text.trim().lines().enumerate() {
                if index > 0 {
                    out.push('\n');
                }
                out.push_str("> ");
                out.push_str(line);
            }
        }
        (BlockKind::Code, OutputFormat::Markdown) => {
            out.push_str("```");
            if let Some(language) = &block.language {
                out.push_str(language);
            }
            out.push('\n');
            out.push_str(text.trim_end());
            out.push_str("\n```");
        }
        _ => out.push_str(text.trim_end()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book_with(blocks: Vec<Block>) -> Book {
        let mut book = Book::default();
        book.sections.push(Section {
            title: None,
            blocks,
        });
        book
    }

    #[test]
    fn headings_get_hashes_and_paragraphs_stay_plain() {
        // Arrange
        let book = book_with(vec![
            Block::new(BlockKind::Heading(2), "Title"),
            Block::new(BlockKind::Paragraph, "Body."),
        ]);
        let texts = ["Заголовок".to_owned(), "Текст.".to_owned()];

        // Act
        let rendered = render(&book, &texts, OutputFormat::Markdown);

        // Assert
        assert_eq!(rendered.ok(), Some("## Заголовок\n\nТекст.\n".to_owned()));
    }

    #[test]
    fn consecutive_list_items_stay_tight() {
        // Arrange
        let item = || BlockKind::ListItem {
            marker: String::from("-"),
        };
        let book = book_with(vec![
            Block::new(item(), "One"),
            Block::new(item(), "Two"),
            Block::new(BlockKind::Paragraph, "After."),
        ]);
        let texts = ["Один".to_owned(), "Два".to_owned(), "После.".to_owned()];

        // Act
        let rendered = render(&book, &texts, OutputFormat::Markdown);

        // Assert
        assert_eq!(rendered.ok(), Some("- Один\n- Два\n\nПосле.\n".to_owned()));
    }

    #[test]
    fn code_blocks_are_fenced_with_their_language() {
        // Arrange
        let book = book_with(vec![Block::code("cargo --version", Some("console"))]);
        let texts = ["cargo --version".to_owned()];

        // Act
        let rendered = render(&book, &texts, OutputFormat::Markdown);

        // Assert
        assert_eq!(
            rendered.ok(),
            Some("```console\ncargo --version\n```\n".to_owned())
        );
    }

    #[test]
    fn text_format_drops_the_markup() {
        // Arrange
        let book = book_with(vec![
            Block::new(BlockKind::Heading(1), "Title"),
            Block::new(
                BlockKind::ListItem {
                    marker: String::from("1."),
                },
                "Item",
            ),
            Block::new(BlockKind::Blockquote, "Quote"),
            Block::code("code", None::<String>),
        ]);
        let texts = [
            "Заголовок".to_owned(),
            "Пункт".to_owned(),
            "Цитата".to_owned(),
            "code".to_owned(),
        ];

        // Act
        let rendered = render(&book, &texts, OutputFormat::Text);

        // Assert
        assert_eq!(
            rendered.ok(),
            Some("Заголовок\n\n1. Пункт\n\nЦитата\n\ncode\n".to_owned())
        );
    }

    #[test]
    fn empty_text_skips_the_block_and_its_separator() {
        // Arrange
        let book = book_with(vec![
            Block::new(BlockKind::Paragraph, "One."),
            Block::new(BlockKind::Paragraph, "Two."),
            Block::new(BlockKind::Paragraph, "Three."),
        ]);
        let texts = ["Один.".to_owned(), String::new(), "Три.".to_owned()];

        // Act
        let rendered = render(&book, &texts, OutputFormat::Markdown);

        // Assert
        assert_eq!(rendered.ok(), Some("Один.\n\nТри.\n".to_owned()));
    }

    #[test]
    fn wrong_number_of_texts_is_rejected() {
        // Arrange
        let book = book_with(vec![Block::new(BlockKind::Paragraph, "One.")]);

        // Act
        let error = render(&book, &[], OutputFormat::Markdown);

        // Assert
        assert_eq!(
            error.map_err(|error| error.to_string()),
            Err("got 0 texts for 1 blocks".to_owned())
        );
    }

    #[test]
    fn output_format_parses_aliases_case_insensitively() {
        // Arrange
        let values = ["md", "Markdown", "TXT", " text "];

        // Act
        let parsed: Vec<OutputFormat> = values
            .iter()
            .filter_map(|value| value.parse().ok())
            .collect();

        // Assert
        assert_eq!(
            parsed,
            [
                OutputFormat::Markdown,
                OutputFormat::Markdown,
                OutputFormat::Text,
                OutputFormat::Text
            ]
        );
        assert!("pdf".parse::<OutputFormat>().is_err());
    }

    #[test]
    fn book_counts_blocks_and_characters_over_sections() {
        // Arrange
        let mut book = Book::new(Some("Book"), Some("en"));
        book.sections.push(Section {
            title: Some(String::from("One")),
            blocks: vec![Block::new(BlockKind::Paragraph, "abc")],
        });
        book.sections.push(Section {
            title: None,
            blocks: vec![Block::new(BlockKind::Paragraph, "de")],
        });

        // Act + Assert
        assert_eq!(book.block_count(), 2);
        assert_eq!(book.char_count(), 5);
        assert_eq!(book.blocks().count(), 2);
    }

    #[test]
    fn blockquote_is_prefixed_line_by_line() {
        // Arrange
        let book = book_with(vec![Block::new(BlockKind::Blockquote, "One\nTwo")]);
        let texts = ["Один\nДва".to_owned()];

        // Act
        let rendered = render(&book, &texts, OutputFormat::Markdown);

        // Assert
        assert_eq!(rendered.ok(), Some("> Один\n> Два\n".to_owned()));
    }
}
