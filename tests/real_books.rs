//! Tests against the two real books that live on the author's machine.
//!
//! The books are not part of the repository, so every test here is `#[ignore]`d
//! and reads the files by absolute path. The expected numbers come from a Python
//! cross-check (`PyMuPDF` and `pypdf` for the PDF, the unpacked XHTML for the
//! EPUB) and are given as ranges, not exact values: extraction libraries differ
//! in how many characters they emit, and the point of the test is to catch an
//! order-of-magnitude regression, not to freeze one library's output.

use std::path::{Path, PathBuf};

use booktrans::ingest::{IngestOptions, load_book};

/// `Programming Rust`, EPUB 3.0, O'Reilly. Path comes from the environment so
/// the repository stays free of machine-specific locations.
fn epub_path() -> String {
    std::env::var("BOOKTRANS_TEST_EPUB").expect("set BOOKTRANS_TEST_EPUB to programming.rust.epub")
}

/// `Distributed Systems`, 4th edition, version 4.03.
fn pdf_path() -> String {
    std::env::var("BOOKTRANS_TEST_PDF").expect("set BOOKTRANS_TEST_PDF to distributed.systems.pdf")
}

#[test]
#[ignore = "requires the local copy of programming.rust.epub"]
fn epub_matches_the_documented_reference() {
    // Arrange
    let path = PathBuf::from(epub_path());

    // Act
    let book = match load_book(&path, IngestOptions::default()) {
        Ok(book) => book,
        Err(error) => panic!("epub must load: {error}"),
    };

    // Assert
    // Reference: 62 ZIP entries, 10 spine documents, 1291 blocks, 255945 block
    // characters, 302 pre blocks, five chapters.
    assert_eq!(book.title.as_deref(), Some("Programming Rust"));
    assert_eq!(book.language.as_deref(), Some("en"));
    assert_eq!(book.sections.len(), 9, "cover has no text blocks");

    let blocks = book.block_count();
    assert!(
        (1200..=1400).contains(&blocks),
        "blocks outside the reference range: {blocks}"
    );
    let chars = book.char_count();
    assert!(
        (200_000..=300_000).contains(&chars),
        "characters outside the reference range: {chars}"
    );

    let chapters: Vec<&str> = book
        .sections
        .iter()
        .filter_map(|section| section.title.as_deref())
        .filter(|title| title.starts_with("Chapter "))
        .collect();
    assert_eq!(chapters.len(), 5, "chapters: {chapters:?}");
    assert!(chapters[0].contains("A Tour of Rust"));

    let code_blocks = book.blocks().filter(|block| block.kind.is_code()).count();
    assert!(
        (250..=360).contains(&code_blocks),
        "code blocks outside the reference range: {code_blocks}"
    );
}

#[test]
#[ignore = "requires the local copy of programming.rust.epub"]
fn epub_frontmatter_can_be_skipped() {
    // Arrange
    let path = PathBuf::from(epub_path());
    let options = IngestOptions {
        skip_frontmatter: true,
    };

    // Act
    let book = match load_book(&path, options) {
        Ok(book) => book,
        Err(error) => panic!("epub must load: {error}"),
    };

    // Assert
    assert_eq!(
        book.sections.len(),
        6,
        "preface and five chapters must remain"
    );
    let chapters = book
        .sections
        .iter()
        .filter(|section| {
            section
                .title
                .as_deref()
                .is_some_and(|title| title.starts_with("Chapter "))
        })
        .count();
    assert_eq!(chapters, 5);
    assert_eq!(
        book.sections[0].title.as_deref(),
        Some("Brief Table of Contents ( Not Yet Final )")
    );
}

#[cfg(feature = "pdf")]
#[test]
#[ignore = "requires the local copy of distributed.systems.pdf"]
fn pdf_extraction_yields_pages_and_over_a_million_characters() {
    // Arrange
    let path = PathBuf::from(pdf_path());

    // Act
    let raw = match pdf_extract::extract_text(path) {
        Ok(raw) => raw,
        Err(error) => panic!("pdf must extract: {error}"),
    };

    // Assert
    // Reference: 685 pages, 1697173 characters. Page separators depend on the
    // extractor, so only the presence of pages and the volume are checked.
    let pages = raw.split('\u{c}').count();
    assert!(pages > 0, "pages: {pages}");
    let chars = raw.chars().count();
    assert!(chars > 1_000_000, "characters: {chars}");
}

#[cfg(feature = "pdf")]
#[test]
#[ignore = "requires the local copy of distributed.systems.pdf"]
fn pdf_matches_the_documented_reference() {
    // Arrange
    let path = PathBuf::from(pdf_path());

    // Act
    let book = match load_book(&path, IngestOptions::default()) {
        Ok(book) => book,
        Err(error) => panic!("pdf must load: {error}"),
    };

    // Assert
    // Reference: 685 pages, 1697173 characters from PyMuPDF, 30476 lines,
    // 921 hyphenated line endings, 1291 page-number lines.
    let chars = book.char_count();
    assert!(
        (1_000_000..=2_500_000).contains(&chars),
        "characters outside the reference range: {chars}"
    );
    let blocks = book.block_count();
    assert!(blocks > 500, "too few paragraphs recovered: {blocks}");

    let text: String = book
        .blocks()
        .map(|block| block.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let lowered = text.to_lowercase();
    assert!(
        lowered.contains("distributed"),
        "the title must survive extraction"
    );

    let leaked_footers = book
        .blocks()
        .filter(|block| block.text.contains("mmuhinanton"))
        .count();
    assert!(
        leaked_footers < blocks / 100,
        "page footers leaked into {leaked_footers} blocks"
    );
}
