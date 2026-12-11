//! Markdown loader: wraps the `std`-only block parser.

use std::path::{Path, PathBuf};

use crate::markdown::parse_markdown;
use crate::model::{Book, Section};
use crate::text::normalize_newlines;

use super::{DocumentSource, IngestError, IngestOptions};

/// Loads a `.md` document.
#[derive(Debug, Clone)]
pub struct MarkdownSource {
    path: PathBuf,
}

impl MarkdownSource {
    /// Creates a loader for `path`.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::ingest::{DocumentSource, MarkdownSource};
    ///
    /// assert_eq!(MarkdownSource::new("book.md").format_name(), "md");
    /// ```
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Returns the document path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl DocumentSource for MarkdownSource {
    fn format_name(&self) -> &'static str {
        "md"
    }

    fn load(&self, _options: IngestOptions) -> Result<Book, IngestError> {
        let raw = std::fs::read_to_string(&self.path).map_err(|source| IngestError::Read {
            path: self.path.display().to_string(),
            source,
        })?;
        let normalized = normalize_newlines(&raw);
        let blocks = parse_markdown(&normalized);
        if blocks.is_empty() {
            return Err(IngestError::Empty);
        }
        let title = blocks
            .iter()
            .find(|block| block.kind.is_heading())
            .map(|block| block.text.clone());
        let mut book = Book::default();
        book.sections.push(Section { title, blocks });
        Ok(book)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::model::BlockKind;

    fn temp_file(name: &str, text: &str) -> PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!("booktrans-md-{}-{name}.md", std::process::id()));
        if let Err(error) = std::fs::write(&path, text) {
            panic!("failed to write {}: {error}", path.display());
        }
        path
    }

    #[test]
    fn headings_lists_and_code_survive_the_load() {
        // Arrange
        let path = temp_file(
            "structure",
            "# One\n\nText.\n\n- item\n\n```rust\nfn main() {}\n```\n",
        );
        let loader = MarkdownSource::new(&path);

        // Act
        let book = loader.load(IngestOptions::default());
        let _ = std::fs::remove_file(&path);

        // Assert
        let book = match book {
            Ok(book) => book,
            Err(error) => panic!("markdown must load: {error}"),
        };
        assert_eq!(book.block_count(), 4);
        assert_eq!(book.sections[0].title.as_deref(), Some("One"));
        assert_eq!(
            book.blocks().next().map(|block| &block.kind),
            Some(&BlockKind::Heading(1))
        );
        assert!(
            book.blocks()
                .last()
                .is_some_and(|block| block.kind.is_code())
        );
    }

    #[test]
    fn empty_markdown_is_rejected() {
        // Arrange
        let path = temp_file("empty", "\n\n");
        let loader = MarkdownSource::new(&path);

        // Act
        let result = loader.load(IngestOptions::default());
        let _ = std::fs::remove_file(&path);

        // Assert
        assert!(matches!(result, Err(IngestError::Empty)));
    }
}
