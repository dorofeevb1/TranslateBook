//! Plain-text loader: blank lines separate paragraphs.

use std::path::{Path, PathBuf};

use crate::model::{Block, BlockKind, Book, Section};
use crate::text::{normalize_newlines, split_paragraphs};

use super::{DocumentSource, IngestError, IngestOptions};

/// Loads a `.txt` document.
#[derive(Debug, Clone)]
pub struct TxtSource {
    path: PathBuf,
}

impl TxtSource {
    /// Creates a loader for `path`.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::ingest::{DocumentSource, TxtSource};
    ///
    /// assert_eq!(TxtSource::new("book.txt").format_name(), "txt");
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

impl DocumentSource for TxtSource {
    fn format_name(&self) -> &'static str {
        "txt"
    }

    fn load(&self, _options: IngestOptions) -> Result<Book, IngestError> {
        let raw = std::fs::read_to_string(&self.path).map_err(|source| IngestError::Read {
            path: self.path.display().to_string(),
            source,
        })?;
        let normalized = normalize_newlines(&raw);
        let paragraphs = split_paragraphs(&normalized);
        if paragraphs.is_empty() {
            return Err(IngestError::Empty);
        }
        let blocks: Vec<Block> = paragraphs
            .into_iter()
            .map(|paragraph| Block::new(BlockKind::Paragraph, paragraph))
            .collect();
        let mut book = Book::default();
        book.sections.push(Section {
            title: None,
            blocks,
        });
        Ok(book)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn temp_file(name: &str, text: &str) -> PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!("booktrans-txt-{}-{name}.txt", std::process::id()));
        if let Err(error) = std::fs::write(&path, text) {
            panic!("failed to write {}: {error}", path.display());
        }
        path
    }

    #[test]
    fn paragraphs_follow_blank_lines() {
        // Arrange
        let path = temp_file("basic", "First.\r\n\r\nSecond.\r\n");
        let loader = TxtSource::new(&path);

        // Act
        let book = loader.load(IngestOptions::default());
        let _ = std::fs::remove_file(&path);

        // Assert
        let book = match book {
            Ok(book) => book,
            Err(error) => panic!("txt must load: {error}"),
        };
        assert_eq!(book.block_count(), 2);
        assert_eq!(
            book.blocks()
                .map(|block| block.text.as_str())
                .collect::<Vec<_>>(),
            ["First.", "Second."]
        );
    }

    #[test]
    fn empty_file_is_rejected() {
        // Arrange
        let path = temp_file("empty", "   \n\n");
        let loader = TxtSource::new(&path);

        // Act
        let result = loader.load(IngestOptions::default());
        let _ = std::fs::remove_file(&path);

        // Assert
        assert!(matches!(result, Err(IngestError::Empty)));
    }

    #[test]
    fn missing_file_reports_the_path() {
        // Arrange
        let loader = TxtSource::new("missing-book.txt");

        // Act
        let error = loader.load(IngestOptions::default()).err();

        // Assert
        let message = error.map(|error| error.to_string()).unwrap_or_default();
        assert!(message.starts_with("failed to read missing-book.txt"));
    }
}
