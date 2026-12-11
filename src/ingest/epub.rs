//! EPUB loader: unzips the archive and hands the XML to the `std`-only parsers.
//!
//! Only files listed in the spine are read, in spine order. That is the reading
//! order the publisher declared, so a chapter cannot arrive out of sequence and
//! a resource that the book never shows cannot leak into the translation.

use std::path::{Path, PathBuf};

use crate::epubpkg;
use crate::model::{Book, Section};
use crate::xhtml;

use super::{DocumentSource, IngestError, IngestOptions, read_entry};

/// Loads an `.epub` archive through the ZIP crate.
#[derive(Debug, Clone)]
pub struct EpubSource {
    path: PathBuf,
}

impl EpubSource {
    /// Creates a loader for `path`.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::ingest::{DocumentSource, EpubSource};
    ///
    /// assert_eq!(EpubSource::new("book.epub").format_name(), "epub");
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

impl DocumentSource for EpubSource {
    fn format_name(&self) -> &'static str {
        "epub"
    }

    fn load(&self, options: IngestOptions) -> Result<Book, IngestError> {
        let file = std::fs::File::open(&self.path).map_err(|source| IngestError::Read {
            path: self.path.display().to_string(),
            source,
        })?;
        let mut archive =
            zip::ZipArchive::new(file).map_err(|source| IngestError::OpenArchive {
                path: self.path.display().to_string(),
                source,
            })?;

        let container = read_entry(&mut archive, "META-INF/container.xml")?;
        let opf_path = epubpkg::container_rootfile(&container)?;
        let opf = read_entry(&mut archive, &opf_path)?;
        let package = epubpkg::parse_package(&opf);
        let base_dir = epubpkg::directory_of(&opf_path);

        let mut book = Book::new(package.title.clone(), package.language.clone());
        for item in epubpkg::spine_items(&package) {
            if !epubpkg::is_xhtml(item) {
                continue;
            }
            if options.skip_frontmatter && epubpkg::is_frontmatter(item) {
                continue;
            }
            let path = epubpkg::resolve_href(&base_dir, &item.href);
            let document = read_entry(&mut archive, &path)?;
            let blocks = xhtml::extract_blocks(&document);
            if blocks.is_empty() {
                continue;
            }
            let title = blocks
                .iter()
                .find(|block| block.kind.is_heading())
                .map(|block| block.text.clone());
            book.sections.push(Section { title, blocks });
        }

        if book.block_count() == 0 {
            return Err(IngestError::Empty);
        }
        Ok(book)
    }
}
