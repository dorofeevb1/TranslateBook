//! Tests that use only the public API, the way a library caller would.

use booktrans::assembler::assemble;
use booktrans::chunk::{Budget, chunk_paragraphs, split_sentences};
use booktrans::epubpkg::{
    container_rootfile, directory_of, parse_package, resolve_href, spine_items,
};
use booktrans::glossary::Glossary;
use booktrans::markdown::parse_markdown;
use booktrans::model::{Book, OutputFormat, Section, render};
use booktrans::pdftext::paragraphs_from_pages;
use booktrans::prompt::build_system_prompt;
use booktrans::text::{normalize_newlines, split_paragraphs};
use booktrans::xhtml::extract_blocks;

#[test]
fn chunking_and_assembly_round_trip_a_markdown_document() -> Result<(), Box<dyn std::error::Error>>
{
    // Arrange
    let source =
        "# Title\n\nFirst paragraph. Second sentence.\n\n- item one\n- item two\n\nLast paragraph.";
    let paragraphs = split_paragraphs(source);
    let budget = Budget::new(45)?;

    // Act
    let chunks = chunk_paragraphs(&paragraphs, budget);
    let identity: Vec<String> = chunks.iter().map(|chunk| chunk.text.clone()).collect();
    let rebuilt = assemble(paragraphs.len(), &chunks, &identity)?;

    // Assert
    assert!(chunks.len() > 1);
    assert_eq!(rebuilt, source);
    Ok(())
}

#[test]
fn windows_source_round_trips_through_normalization() -> Result<(), Box<dyn std::error::Error>> {
    // Arrange
    let source = "First paragraph.\r\n\r\nSecond paragraph.\r\n";
    let normalized = normalize_newlines(source);
    let paragraphs = split_paragraphs(&normalized);
    let budget = Budget::new(1000)?;

    // Act
    let chunks = chunk_paragraphs(&paragraphs, budget);
    let identity: Vec<String> = chunks.iter().map(|chunk| chunk.text.clone()).collect();
    let rebuilt = assemble(paragraphs.len(), &chunks, &identity)?;

    // Assert
    assert_eq!(rebuilt, "First paragraph.\n\nSecond paragraph.");
    Ok(())
}

#[test]
fn every_chunk_stays_within_the_budget_for_prose() {
    // Arrange
    let paragraph = "The quick brown fox jumps over the lazy dog. \
                     Pack my box with five dozen liquor jugs. \
                     How vexingly quick daft zebras jump!";
    let budget = match Budget::new(50) {
        Ok(budget) => budget,
        Err(error) => panic!("50 is a valid budget: {error}"),
    };

    // Act
    let chunks = chunk_paragraphs(&[paragraph], budget);

    // Assert
    for chunk in &chunks {
        assert!(
            chunk.char_count() <= 50,
            "chunk {} is {} characters",
            chunk.index,
            chunk.char_count()
        );
        assert!(!chunk.hard_split);
    }
}

#[test]
fn sentence_split_is_stable_for_quoted_dialogue() {
    // Arrange
    let text = "\"Where are you going?\" she asked. \"Home,\" he said.";

    // Act
    let sentences = split_sentences(text);

    // Assert
    assert_eq!(
        sentences,
        [
            "\"Where are you going?\"",
            "she asked.",
            "\"Home,\" he said."
        ]
    );
}

#[test]
fn system_prompt_carries_the_glossary() -> Result<(), Box<dyn std::error::Error>> {
    // Arrange
    let glossary = Glossary::parse("# names\nHogwarts = Хогвартс\nwand = палочка\n")?;

    // Act
    let prompt = build_system_prompt("en", "ru", &glossary);

    // Assert
    assert!(prompt.contains("from en into ru"));
    assert!(prompt.contains("- Hogwarts = Хогвартс"));
    assert!(prompt.contains("no comments"));
    Ok(())
}

#[test]
fn markdown_parses_and_renders_to_the_same_structure() -> Result<(), Box<dyn std::error::Error>> {
    // Arrange
    let source = "# Title\n\nFirst paragraph. Second sentence.\n\n- one\n- two\n\n```rust\nfn main() {}\n```\n";
    let blocks = parse_markdown(source);
    let mut book = Book::default();
    book.sections.push(Section {
        title: None,
        blocks,
    });
    let texts: Vec<String> = book.blocks().map(|block| block.text.clone()).collect();

    // Act
    let rendered = render(&book, &texts, OutputFormat::Markdown)?;

    // Assert
    assert_eq!(rendered, source);
    Ok(())
}

#[test]
fn xhtml_becomes_markdown_with_lists_and_code() -> Result<(), Box<dyn std::error::Error>> {
    // Arrange
    let html = "<html><body><h2>Part</h2><p>Text.</p><ul><li>Item.</li></ul>\
                <pre data-code-language=\"console\">$ ls</pre></body></html>";
    let blocks = extract_blocks(html);
    let mut book = Book::default();
    book.sections.push(Section {
        title: None,
        blocks,
    });
    let texts: Vec<String> = book.blocks().map(|block| block.text.clone()).collect();

    // Act
    let rendered = render(&book, &texts, OutputFormat::Markdown)?;

    // Assert
    assert_eq!(
        rendered,
        "## Part\n\nText.\n\n- Item.\n\n```console\n$ ls\n```\n"
    );
    Ok(())
}

#[test]
fn pdf_text_cleanup_joins_pages_and_drops_furniture() {
    // Arrange
    let pages = [
        "CHAPTER 1. INTRODUCTION\n35\nthe first paragraph starts here and\ncontinues on the same page.\ndownloaded by reader@example.com\nDS 4.03",
        "CHAPTER 1. INTRODUCTION\n36\nthe second page continues the text\nafter the page break.\ndownloaded by reader@example.com\nDS 4.03",
    ];

    // Act
    let paragraphs = paragraphs_from_pages(&pages);

    // Assert
    let joined = paragraphs.join("\n");
    assert!(joined.contains("the first paragraph starts here and continues on the same page."));
    assert!(!joined.contains("downloaded by"));
    assert!(!joined.contains("DS 4.03"));
}

#[test]
fn epub_package_spine_defines_the_reading_order() {
    // Arrange
    let container = r#"<container><rootfiles><rootfile full-path="OEBPS/content.opf"/></rootfiles></container>"#;
    let opf = r#"<package><metadata><dc:title>Book</dc:title></metadata><manifest>
        <item id="c2" href="ch02.xhtml" media-type="application/xhtml+xml"/>
        <item id="c1" href="ch01.xhtml" media-type="application/xhtml+xml"/>
        </manifest><spine><itemref idref="c1"/><itemref idref="c2"/></spine></package>"#;

    // Act
    let opf_path = container_rootfile(container);
    let package = parse_package(opf);
    let hrefs: Vec<String> = spine_items(&package)
        .iter()
        .map(|item| resolve_href(&directory_of("OEBPS/content.opf"), &item.href))
        .collect();

    // Assert
    assert_eq!(opf_path.ok().as_deref(), Some("OEBPS/content.opf"));
    assert_eq!(hrefs, ["OEBPS/ch01.xhtml", "OEBPS/ch02.xhtml"]);
}
