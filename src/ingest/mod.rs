//! Loading a document into the shared [`Book`] model.
//!
//! Every format implements [`DocumentSource`], so the pipeline never knows
//! whether the text came from a `.txt`, a Markdown file, an EPUB archive, or a
//! PDF. The parsing that can be `std`-only lives in [`crate::xhtml`],
//! [`crate::epubpkg`], [`crate::pdftext`], and [`crate::markdown`]; this module
//! only holds the glue that touches ZIP and PDF libraries.

mod epub;
mod markdown;
mod txt;

#[cfg(feature = "pdf")]
mod pdf;

pub use epub::EpubSource;
pub use markdown::MarkdownSource;
#[cfg(feature = "pdf")]
pub use pdf::PdfSource;
pub use txt::TxtSource;

use std::path::Path;

use crate::model::Book;

/// Options that affect extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IngestOptions {
    /// Drop cover, title page, copyright, table of contents, and colophon.
    pub skip_frontmatter: bool,
}

/// A document format that can be turned into a [`Book`].
pub trait DocumentSource {
    /// Format name stored in the report.
    fn format_name(&self) -> &'static str;

    /// Loads the whole document.
    ///
    /// # Errors
    ///
    /// Returns [`IngestError::Read`] when the file cannot be read,
    /// [`IngestError::OpenArchive`] or [`IngestError::MissingEntry`] for a
    /// broken EPUB, [`IngestError::Pdf`] when text extraction fails, and
    /// [`IngestError::Empty`] when the document has no text at all.
    fn load(&self, options: IngestOptions) -> Result<Book, IngestError>;
}

/// Source format recognised by [`load_book`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Format {
    /// Plain text.
    Txt,
    /// Markdown.
    Markdown,
    /// EPUB archive.
    Epub,
    /// PDF document.
    Pdf,
}

impl Format {
    /// Returns the name used in the report.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::ingest::Format;
    ///
    /// assert_eq!(Format::Epub.as_str(), "epub");
    /// ```
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Txt => "txt",
            Self::Markdown => "md",
            Self::Epub => "epub",
            Self::Pdf => "pdf",
        }
    }

    /// Maps a file extension, without the dot, to a format.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::ingest::Format;
    ///
    /// assert_eq!(Format::from_extension("MD"), Some(Format::Markdown));
    /// assert_eq!(Format::from_extension("docx"), None);
    /// ```
    #[must_use]
    pub fn from_extension(extension: &str) -> Option<Self> {
        match extension.to_ascii_lowercase().as_str() {
            "txt" => Some(Self::Txt),
            "md" | "markdown" => Some(Self::Markdown),
            "epub" => Some(Self::Epub),
            "pdf" => Some(Self::Pdf),
            _ => None,
        }
    }
}

/// Detects the format of `path` by its extension.
///
/// # Examples
///
/// ```
/// use std::path::Path;
///
/// use booktrans::ingest::{format_for, Format};
///
/// assert_eq!(format_for(Path::new("book.epub")), Some(Format::Epub));
/// assert_eq!(format_for(Path::new("book.doc")), None);
/// ```
#[must_use]
pub fn format_for(path: &Path) -> Option<Format> {
    path.extension()
        .and_then(|extension| extension.to_str())
        .and_then(Format::from_extension)
}

/// Loads any supported document by extension.
///
/// # Errors
///
/// Returns [`IngestError::UnsupportedFormat`] for an unknown extension and every
/// error the chosen [`DocumentSource`] reports.
///
/// # Examples
///
/// ```
/// use std::path::Path;
///
/// use booktrans::ingest::{load_book, IngestOptions};
///
/// let error = load_book(Path::new("book.docx"), IngestOptions::default()).err();
/// assert!(error.is_some());
/// ```
pub fn load_book(path: &Path, options: IngestOptions) -> Result<Book, IngestError> {
    match format_for(path) {
        Some(Format::Txt) => TxtSource::new(path).load(options),
        Some(Format::Markdown) => MarkdownSource::new(path).load(options),
        Some(Format::Epub) => EpubSource::new(path).load(options),
        Some(Format::Pdf) => load_pdf(path, options),
        None => Err(IngestError::UnsupportedFormat {
            extension: extension_of(path),
        }),
    }
}

/// Loads a PDF, or reports that PDF support is compiled out.
///
/// # Errors
///
/// Returns [`IngestError::UnsupportedFormat`] when the crate is built without
/// the `pdf` feature, and [`IngestError::Pdf`] when extraction fails.
#[cfg(feature = "pdf")]
pub fn load_pdf(path: &Path, options: IngestOptions) -> Result<Book, IngestError> {
    PdfSource::new(path).load(options)
}

/// Loads a PDF, or reports that PDF support is compiled out.
///
/// # Errors
///
/// Always returns [`IngestError::PdfDisabled`] in this build.
#[cfg(not(feature = "pdf"))]
pub fn load_pdf(_path: &Path, _options: IngestOptions) -> Result<Book, IngestError> {
    Err(IngestError::PdfDisabled)
}

/// Returns the file extension as a lowercase string, or a placeholder.
fn extension_of(path: &Path) -> String {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map_or_else(|| String::from("<none>"), str::to_ascii_lowercase)
}

/// Failure of a [`DocumentSource`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum IngestError {
    /// The extension is not one of `txt`, `md`, `epub`, `pdf`.
    #[error("unsupported document format `{extension}`, expected txt, md, epub, or pdf")]
    UnsupportedFormat {
        /// Extension that was rejected.
        extension: String,
    },
    /// The file could not be read.
    #[error("failed to read {path}")]
    Read {
        /// Path that could not be read.
        path: String,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The EPUB archive could not be opened.
    #[error("failed to open the epub archive {path}")]
    OpenArchive {
        /// Archive path.
        path: String,
        /// ZIP error.
        #[source]
        source: zip::result::ZipError,
    },
    /// The archive has no entry with that name.
    #[error("the epub archive has no {entry}")]
    MissingEntry {
        /// Entry that is missing.
        entry: String,
    },
    /// An archive entry could not be read as text.
    #[error("failed to read {entry} from the epub archive")]
    ArchiveRead {
        /// Entry that failed.
        entry: String,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The EPUB package is malformed.
    #[error("invalid epub package")]
    Package(#[from] crate::epubpkg::PackageError),
    /// PDF text extraction failed.
    #[cfg(feature = "pdf")]
    #[error("failed to extract text from {path}")]
    Pdf {
        /// Document path.
        path: String,
        /// Extraction error.
        #[source]
        source: pdf_extract::OutputError,
    },
    /// The build has no PDF support.
    #[cfg(not(feature = "pdf"))]
    #[error("pdf support is disabled in this build, rebuild with the `pdf` feature")]
    PdfDisabled,
    /// The document has no text.
    #[error("the document contains no text")]
    Empty,
}

/// Reads one entry of the archive as UTF-8 text.
fn read_entry<R: std::io::Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
) -> Result<String, IngestError> {
    use std::io::Read as _;

    let mut entry = archive.by_name(name).map_err(|source| match source {
        zip::result::ZipError::FileNotFound => IngestError::MissingEntry {
            entry: name.to_owned(),
        },
        other => IngestError::OpenArchive {
            path: name.to_owned(),
            source: other,
        },
    })?;
    let mut text = String::new();
    entry
        .read_to_string(&mut text)
        .map_err(|source| IngestError::ArchiveRead {
            entry: name.to_owned(),
            source,
        })?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn known_extensions_map_to_formats() {
        // Arrange
        let extensions = ["txt", "md", "markdown", "epub", "pdf", "EPUB"];

        // Act
        let formats: Vec<Option<Format>> = extensions
            .iter()
            .map(|extension| Format::from_extension(extension))
            .collect();

        // Assert
        assert_eq!(
            formats,
            [
                Some(Format::Txt),
                Some(Format::Markdown),
                Some(Format::Markdown),
                Some(Format::Epub),
                Some(Format::Pdf),
                Some(Format::Epub)
            ]
        );
    }

    #[test]
    fn unknown_extension_is_rejected() {
        // Arrange
        let path = Path::new("book.docx");

        // Act
        let error = load_book(path, IngestOptions::default()).err();

        // Assert
        assert_eq!(
            error.map(|error| error.to_string()),
            Some("unsupported document format `docx`, expected txt, md, epub, or pdf".to_owned())
        );
    }

    #[test]
    fn path_without_extension_reports_a_placeholder() {
        // Arrange
        let path = Path::new("book");

        // Act
        let error = load_book(path, IngestOptions::default()).err();

        // Assert
        assert_eq!(
            error.map(|error| error.to_string()),
            Some("unsupported document format `<none>`, expected txt, md, epub, or pdf".to_owned())
        );
    }

    #[test]
    fn format_names_are_stable() {
        // Arrange
        let formats = [Format::Txt, Format::Markdown, Format::Epub, Format::Pdf];

        // Act
        let names: Vec<&str> = formats.iter().map(|format| format.as_str()).collect();

        // Assert
        assert_eq!(names, ["txt", "md", "epub", "pdf"]);
    }

    #[test]
    fn missing_txt_file_is_reported_as_read_error() {
        // Arrange
        let path = PathBuf::from("definitely-missing-book.txt");

        // Act
        let error = load_book(&path, IngestOptions::default()).err();

        // Assert
        assert!(matches!(error, Some(IngestError::Read { .. })));
    }
}
