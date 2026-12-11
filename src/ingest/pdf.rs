//! PDF loader: text extraction plus the `std`-only cleanup in
//! [`crate::pdftext`].
//!
//! What the cleanup cannot recover — tables, multi-column layouts, code
//! listings, formulas, and headings — is listed in the README: a PDF has no
//! structure, and this loader does not pretend otherwise.

use std::path::{Path, PathBuf};

use crate::model::{Block, BlockKind, Book, Section};
use crate::pdftext;

use super::{DocumentSource, IngestError, IngestOptions};

/// Loads a `.pdf` document.
#[derive(Debug, Clone)]
pub struct PdfSource {
    path: PathBuf,
}

impl PdfSource {
    /// Creates a loader for `path`.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::ingest::{DocumentSource, PdfSource};
    ///
    /// assert_eq!(PdfSource::new("book.pdf").format_name(), "pdf");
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

impl DocumentSource for PdfSource {
    fn format_name(&self) -> &'static str {
        "pdf"
    }

    fn load(&self, _options: IngestOptions) -> Result<Book, IngestError> {
        let raw = pdf_extract::extract_text(&self.path).map_err(|source| IngestError::Pdf {
            path: self.path.display().to_string(),
            source,
        })?;
        let paragraphs = pdftext::paragraphs(&raw);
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
    use super::*;

    #[test]
    fn missing_pdf_is_reported_as_an_extraction_error() {
        // Arrange
        let loader = PdfSource::new("missing-book.pdf");

        // Act
        let error = loader.load(IngestOptions::default()).err();

        // Assert
        assert!(matches!(error, Some(IngestError::Pdf { .. })));
    }
}
