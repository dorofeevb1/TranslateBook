//! EPUB to EPUB translation: the archive is rebuilt with the same files, so
//! illustrations, CSS, fonts, and code listings survive untouched; only the text
//! of translatable blocks changes.
//!
//! Parsing and rewriting live in [`crate::epubxhtml`] and are `std`-only; this
//! module is the ZIP and network glue.

use std::io::{Cursor, Read, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use futures::stream::{self, StreamExt};
use tracing::{info, warn};

use crate::assembler::distribute;
use crate::config::Config;
use crate::epubpkg;
use crate::epubxhtml;
use crate::error::Error;
use crate::pipeline::translate_validated;
use crate::prompt::PromptTemplate;
use crate::resume;
use crate::state::Progress;
use crate::translator::{TranslationRequest, Translator};

/// Machine-readable report written next to the rebuilt archive.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
struct EpubReport {
    input: String,
    output: String,
    model: String,
    source_language: String,
    target_language: String,
    documents: usize,
    chunks: usize,
    chunks_translated: usize,
    chunks_reused: usize,
    blocks_total: usize,
    blocks_translated: usize,
    blocks_kept: usize,
    labels_translated: usize,
    images: usize,
    chunk_chars: usize,
    concurrency: usize,
    glossary_entries: usize,
    elapsed_ms: u64,
}

impl EpubReport {
    fn to_json(&self) -> Result<String, Error> {
        serde_json::to_string_pretty(self).map_err(|source| Error::ReportSerialization { source })
    }
}

/// Outcome of an EPUB rebuild.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpubSummary {
    /// Number of spine documents rewritten.
    pub documents: usize,
    /// Number of text blocks that received a translation.
    pub blocks_translated: usize,
    /// Number of text blocks left in the source language.
    pub blocks_kept: usize,
    /// Number of table-of-contents labels (NCX and nav) translated.
    pub labels_translated: usize,
    /// Number of requests sent to the backend.
    pub chunks: usize,
    /// Requests answered in this run.
    pub chunks_translated: usize,
    /// Requests reused from the progress file.
    pub chunks_reused: usize,
    /// Number of image files copied into the output.
    pub images: usize,
    /// Path of the rebuilt archive.
    pub output: PathBuf,
    /// Wall-clock duration.
    pub elapsed: Duration,
}

/// One spine document and the blocks found in it.
struct Document {
    name: String,
    markup: String,
    blocks: epubxhtml::Document,
}

/// The NCX table of contents or the navigation document, plus label spans.
struct LabelDocument {
    name: String,
    markup: String,
    spans: Vec<(usize, usize)>,
    texts: Vec<String>,
}

/// Translates an EPUB and writes a complete archive with translated text.
///
/// # Errors
///
/// Returns [`Error::ReadInput`] when the source cannot be read,
/// [`Error::ArchiveRead`] when it is not a ZIP, [`Error::Package`] when the
/// package structure is broken, [`Error::Incomplete`] when some chunks stay
/// untranslated (the archive is then not written, so a half-translated book is
/// never produced), and [`Error::WriteOutput`] or [`Error::ArchiveWrite`] when
/// the result cannot be written.
#[expect(
    clippy::too_many_lines,
    reason = "one linear rebuild: read archive, translate, rewrite, write archive"
)]
pub async fn run(config: &Config, translator: &dyn Translator) -> Result<EpubSummary, Error> {
    let started = Instant::now();
    let path = config.input.display().to_string();
    let bytes = std::fs::read(&config.input).map_err(|source| Error::ReadInput {
        path: path.clone(),
        source,
    })?;
    let mut archive =
        zip::ZipArchive::new(Cursor::new(&bytes)).map_err(|source| Error::ArchiveRead {
            path: path.clone(),
            source,
        })?;

    let names: Vec<String> = archive.file_names().map(str::to_owned).collect();
    let mut entries: Vec<(String, Vec<u8>)> = Vec::with_capacity(names.len());
    for name in &names {
        let mut buffer = Vec::new();
        let mut entry = archive.by_name(name).map_err(|source| Error::ArchiveRead {
            path: path.clone(),
            source,
        })?;
        entry
            .read_to_end(&mut buffer)
            .map_err(|source| Error::ReadInput {
                path: name.clone(),
                source,
            })?;
        entries.push((name.clone(), buffer));
    }
    drop(archive);

    let container = entry_text(&entries, "META-INF/container.xml")?;
    let opf_path = epubpkg::container_rootfile(&container).map_err(|source| Error::Package {
        detail: source.to_string(),
    })?;
    let opf = entry_text(&entries, &opf_path)?;
    let package = epubpkg::parse_package(&opf);
    let base_dir = epubpkg::directory_of(&opf_path);

    let mut documents: Vec<Document> = Vec::new();
    for item in epubpkg::spine_items(&package) {
        if !epubpkg::is_xhtml(item) {
            continue;
        }
        if config.skip_frontmatter && epubpkg::is_frontmatter(item) {
            continue;
        }
        let name = epubpkg::resolve_href(&base_dir, &item.href);
        let markup = entry_text(&entries, &name)?;
        let blocks = epubxhtml::collect(&markup);
        if blocks.is_empty() {
            continue;
        }
        documents.push(Document {
            name,
            markup,
            blocks,
        });
    }

    if documents.is_empty() {
        return Err(Error::EmptyDocument);
    }

    // The NCX and the navigation document are not in the spine, but readers show
    // them, so their labels are translated as well.
    let spine_names: Vec<&str> = documents
        .iter()
        .map(|document| document.name.as_str())
        .collect();
    let mut label_documents: Vec<LabelDocument> = Vec::new();
    for (name, bytes) in &entries {
        let is_ncx = has_extension(name, &["ncx"]);
        let is_nav_html =
            has_extension(name, &["html", "xhtml"]) && !spine_names.contains(&name.as_str());
        if !is_ncx && !is_nav_html {
            continue;
        }
        let markup = String::from_utf8_lossy(bytes).into_owned();
        let spans = if is_ncx {
            epubxhtml::collection_texts(&markup)
        } else {
            epubxhtml::collect_anchors(&markup)
        };
        let texts: Vec<String> = spans
            .iter()
            .map(|(start, end)| markup[*start..*end].to_owned())
            .collect();
        if texts.is_empty() {
            continue;
        }
        label_documents.push(LabelDocument {
            name: name.clone(),
            markup,
            spans,
            texts,
        });
    }

    // One translation unit per text block, in reading order.
    let mut units: Vec<String> = Vec::new();
    for document in &documents {
        for block in &document.blocks.blocks {
            units.push(block.text.clone());
        }
    }
    for label in &label_documents {
        units.extend(label.texts.iter().cloned());
    }
    let unit_texts: Vec<&str> = units.iter().map(String::as_str).collect();
    let chunks = crate::chunk::chunk_paragraphs(&unit_texts, config.chunk_budget);

    let document_id = format!("{}#epub", config.input.display());
    let mut progress = if config.resume {
        Progress::load(&config.state_path, &document_id, chunks.len())
            .await?
            .unwrap_or_else(|| Progress::new(document_id.clone(), chunks.len()))
    } else {
        Progress::new(document_id, chunks.len())
    };
    let plan = resume::plan(chunks.len(), &progress.completed());
    translate_missing(config, translator, &chunks, &plan.pending, &mut progress).await;

    let missing = chunks.len().saturating_sub(progress.translations.len());
    if missing > 0 {
        return Err(Error::Incomplete {
            missing,
            total: chunks.len(),
        });
    }

    let translations: Vec<String> = (0..chunks.len())
        .map(|index| {
            progress
                .translations
                .get(&index)
                .cloned()
                .unwrap_or_default()
        })
        .collect();
    let unit_translations = distribute(units.len(), &chunks, &translations)?;

    let mut unit_translations = unit_translations;
    retranslate_lost_placeholders(config, translator, &documents, &mut unit_translations).await;

    let mut position = 0_usize;
    let mut rewritten: Vec<(String, String)> = Vec::with_capacity(documents.len());
    for document in &documents {
        let count = document.blocks.len();
        let slice = &unit_translations[position..position + count];
        position += count;
        rewritten.push((
            document.name.clone(),
            epubxhtml::apply(&document.markup, &document.blocks, slice),
        ));
    }
    for label in &label_documents {
        let count = label.spans.len();
        let slice = &unit_translations[position..position + count];
        position += count;
        rewritten.push((
            label.name.clone(),
            epubxhtml::apply_texts(&label.markup, &label.spans, slice),
        ));
    }
    let blocks_kept = count_kept_blocks(&documents, &unit_translations);
    let blocks_total: usize = documents.iter().map(|document| document.blocks.len()).sum();
    let labels_translated: usize = label_documents.iter().map(|label| label.spans.len()).sum();
    let chunks_reused = plan.completed;
    let chunks_translated = chunks.len().saturating_sub(chunks_reused);

    let translated_opf = set_language(&opf, &config.target_language);
    write_archive(config, &entries, &rewritten, &translated_opf)?;

    let images = entries.iter().filter(|(name, _)| is_image(name)).count();

    let report = EpubReport {
        input: path.clone(),
        output: config.output.display().to_string(),
        model: config.model.clone(),
        source_language: config.source_language.clone(),
        target_language: config.target_language.clone(),
        documents: documents.len(),
        chunks: chunks.len(),
        chunks_translated,
        chunks_reused,
        blocks_total,
        blocks_translated: blocks_total.saturating_sub(blocks_kept),
        blocks_kept,
        labels_translated,
        images,
        chunk_chars: config.chunk_budget.max_chars(),
        concurrency: config.concurrency.get(),
        glossary_entries: config.glossary.len(),
        elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    };
    let mut report_path = config.output.clone().into_os_string();
    report_path.push(".report.json");
    std::fs::write(&report_path, report.to_json()?.as_bytes()).map_err(|source| {
        Error::WriteOutput {
            path: report_path.to_string_lossy().into_owned(),
            source,
        }
    })?;

    Ok(EpubSummary {
        documents: documents.len(),
        blocks_translated: blocks_total.saturating_sub(blocks_kept),
        blocks_kept,
        labels_translated,
        chunks: chunks.len(),
        chunks_translated,
        chunks_reused,
        images,
        output: config.output.clone(),
        elapsed: started.elapsed(),
    })
}

/// Reads one archive entry as UTF-8 text.
fn entry_text(entries: &[(String, Vec<u8>)], name: &str) -> Result<String, Error> {
    let raw = entries
        .iter()
        .find(|(entry_name, _)| entry_name == name)
        .ok_or_else(|| Error::Package {
            detail: format!("missing {name}"),
        })?;
    std::str::from_utf8(&raw.1)
        .map(str::to_owned)
        .map_err(|source| Error::Package {
            detail: format!("{name} is not UTF-8: {source}"),
        })
}

/// Counts image entries, used for the summary.
fn is_image(name: &str) -> bool {
    has_extension(name, &["png", "jpg", "jpeg", "gif", "svg", "webp"])
}

/// Case-insensitive extension check for archive entries.
fn has_extension(name: &str, extensions: &[&str]) -> bool {
    std::path::Path::new(name)
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|extension| {
            extensions
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

/// Sends the pending chunks to the backend, exactly like the Markdown pipeline.
async fn translate_missing(
    config: &Config,
    translator: &dyn Translator,
    chunks: &[crate::chunk::Chunk],
    pending: &[usize],
    progress: &mut Progress,
) {
    let template = PromptTemplate::new(
        &config.source_language,
        &config.target_language,
        config.glossary.clone(),
    );
    let system_prompt = template.system_prompt();
    let concurrency = config.concurrency.get();
    let pause = config.request_pause;
    let state_path = config.state_path.clone();

    let tasks = pending.iter().map(|&index| {
        let chunk = &chunks[index];
        let system = system_prompt.as_str();
        async move {
            if !pause.is_zero() {
                tokio::time::sleep(pause).await;
            }
            (index, translate_validated(translator, chunk, system).await)
        }
    });

    let mut stream = stream::iter(tasks).buffer_unordered(concurrency);
    while let Some((index, result)) = stream.next().await {
        match result {
            Ok(translation) => {
                progress.record(index, translation);
                if let Err(error) = progress.save(&state_path).await {
                    warn!(chunk = index, %error, "failed to save progress");
                }
                info!(
                    chunk = index,
                    done = progress.translations.len(),
                    "chunk translated"
                );
            }
            Err(message) => {
                warn!(chunk = index, %message, "chunk failed");
            }
        }
    }
}

/// Replaces the OPF language with the target language and keeps every attribute.
#[must_use]
pub fn set_language(opf: &str, language: &str) -> String {
    let with_element = replace_dc_language(opf, language);
    replace_dcterms_language(&with_element, language)
}

/// Rewrites the text of the first `<dc:language>…</dc:language>` element.
fn replace_dc_language(opf: &str, language: &str) -> String {
    if let Some(start) = opf.find("<dc:language") {
        if let Some(open_offset) = opf[start..].find('>') {
            let open_end = start + open_offset + 1;
            if let Some(close_offset) = opf[open_end..].find("</dc:language>") {
                let close = open_end + close_offset;
                let mut output = String::with_capacity(opf.len());
                output.push_str(&opf[..open_end]);
                output.push_str(language);
                output.push_str(&opf[close..]);
                return output;
            }
        }
    }
    // No language element at all: add one right after the title.
    if let Some(offset) = opf.find("</dc:title>") {
        let at = offset + "</dc:title>".len();
        let mut with_language = String::with_capacity(opf.len() + 32);
        with_language.push_str(&opf[..at]);
        with_language.push_str("<dc:language>");
        with_language.push_str(language);
        with_language.push_str("</dc:language>");
        with_language.push_str(&opf[at..]);
        return with_language;
    }
    opf.to_owned()
}

/// Rewrites the text of the `dcterms:language` meta element, which duplicates
/// `dc:language` and would otherwise keep the source language.
fn replace_dcterms_language(opf: &str, language: &str) -> String {
    // The attribute may use single quotes or sit after other attributes, so look
    // for the property name inside the tag rather than for an exact spelling.
    let Some(property) = opf.find("dcterms:language") else {
        return opf.to_owned();
    };
    let Some(property) = opf[..property].rfind('<') else {
        return opf.to_owned();
    };
    let Some(open_offset) = opf[property..].find('>') else {
        return opf.to_owned();
    };
    let open_end = property + open_offset + 1;
    let Some(close_offset) = opf[open_end..].find("</meta>") else {
        return opf.to_owned();
    };
    let close = open_end + close_offset;
    let mut output = String::with_capacity(opf.len());
    output.push_str(&opf[..open_end]);
    output.push_str(language);
    output.push_str(&opf[close..]);
    output
}

/// Counts blocks whose placeholders were lost and therefore kept the source text.
fn count_kept_blocks(documents: &[Document], translations: &[String]) -> usize {
    let mut kept = 0_usize;
    let mut position = 0_usize;
    for document in documents {
        for block in &document.blocks.blocks {
            if !epubxhtml::placeholders_intact(
                &translations[position],
                block.placeholders.len(),
                &block.pairs,
            ) {
                kept += 1;
            }
            position += 1;
        }
    }
    kept
}

/// Writes the archive: `mimetype` first and stored, every other entry deflated.
fn write_archive(
    config: &Config,
    entries: &[(String, Vec<u8>)],
    rewritten: &[(String, String)],
    translated_opf: &str,
) -> Result<(), Error> {
    let path = config.output.display().to_string();
    let file = std::fs::File::create(&config.output).map_err(|source| Error::WriteOutput {
        path: path.clone(),
        source,
    })?;
    let mut writer = zip::ZipWriter::new(file);
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    writer
        .start_file("mimetype", stored)
        .map_err(|source| Error::ArchiveWrite {
            path: path.clone(),
            source,
        })?;
    writer
        .write_all(b"application/epub+zip")
        .map_err(|source| Error::WriteOutput {
            path: path.clone(),
            source,
        })?;

    let opf_name = {
        let container = entries
            .iter()
            .find(|(name, _)| name == "META-INF/container.xml")
            .map(|(_, bytes)| bytes.clone())
            .unwrap_or_default();
        let text = String::from_utf8_lossy(&container).into_owned();
        epubpkg::container_rootfile(&text).unwrap_or_default()
    };

    for (name, bytes) in entries {
        if name == "mimetype" {
            continue;
        }
        let payload: Vec<u8> = if name == &opf_name {
            translated_opf.as_bytes().to_vec()
        } else if let Some((_, markup)) = rewritten.iter().find(|(doc, _)| doc == name) {
            markup.as_bytes().to_vec()
        } else {
            bytes.clone()
        };

        if name.ends_with('/') {
            writer
                .add_directory(name.as_str(), deflated)
                .map_err(|source| Error::ArchiveWrite {
                    path: path.clone(),
                    source,
                })?;
            continue;
        }
        writer
            .start_file(name.as_str(), deflated)
            .map_err(|source| Error::ArchiveWrite {
                path: path.clone(),
                source,
            })?;
        writer
            .write_all(&payload)
            .map_err(|source| Error::WriteOutput {
                path: name.clone(),
                source,
            })?;
    }

    writer
        .finish()
        .map_err(|source| Error::ArchiveWrite { path, source })?;
    Ok(())
}

/// Retries blocks whose translation lost an inline placeholder.
///
/// The placeholder carries an image or a code span, so a lost token would keep
/// the source sentence. One extra request with a stricter reminder usually
/// fixes it; if the model loses it again, [`epubxhtml::apply`] keeps the
/// original markup instead of dropping the fragment.
async fn retranslate_lost_placeholders(
    config: &Config,
    translator: &dyn Translator,
    documents: &[Document],
    translations: &mut [String],
) {
    let mut system_prompt = PromptTemplate::new(
        &config.source_language,
        &config.target_language,
        config.glossary.clone(),
    )
    .system_prompt();
    system_prompt.push_str(
        "\n\nTokens like [[T0]] stand for inline code, images, and line breaks. \
         Copy every token exactly once, unchanged, in the same order.",
    );

    let mut targets: Vec<(usize, String)> = Vec::new();
    let mut position = 0_usize;
    for document in documents {
        for block in &document.blocks.blocks {
            if !epubxhtml::placeholders_intact(
                &translations[position],
                block.placeholders.len(),
                &block.pairs,
            ) {
                targets.push((position, block.text.clone()));
                info!(
                    block = position,
                    tokens = block.placeholders.len(),
                    chars = block.text.len(),
                    "block lost its placeholders"
                );
            }
            position += 1;
        }
    }
    if targets.is_empty() {
        return;
    }
    info!(
        count = targets.len(),
        "retrying blocks with lost placeholders"
    );

    let tasks = targets.into_iter().map(|(index, text)| {
        let prompt = system_prompt.as_str();
        async move {
            let request = TranslationRequest {
                chunk_index: index,
                system_prompt: prompt,
                source_text: text.as_str(),
            };
            (index, translator.translate(&request).await)
        }
    });

    let mut stream = stream::iter(tasks).buffer_unordered(config.concurrency.get());
    while let Some((index, result)) = stream.next().await {
        match result {
            Ok(candidate) => translations[index] = candidate,
            Err(message) => warn!(block = index, %message, "placeholder retry failed"),
        }
    }
}

/// Number of distinct blocks in the rebuilt EPUB; used by tests and logs.
#[must_use]
pub fn block_count(documents: &[(String, epubxhtml::Document)]) -> usize {
    documents
        .iter()
        .map(|(_, document)| document.len())
        .sum::<usize>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_element_is_replaced_in_place() {
        // Arrange
        let opf = r#"<package><metadata><dc:title>Book</dc:title><dc:language id="l">en</dc:language></metadata></package>"#;

        // Act
        let rewritten = set_language(opf, "ru");

        // Assert
        assert!(rewritten.contains(r#"<dc:language id="l">ru</dc:language>"#));
        assert!(!rewritten.contains(">en<"));
    }

    #[test]
    fn dcterms_language_is_replaced_too() {
        // Arrange
        let opf = r#"<package><metadata><dc:language>en</dc:language><meta property="dcterms:language" id="m">en</meta></metadata></package>"#;

        // Act
        let rewritten = set_language(opf, "ru");

        // Assert
        assert!(rewritten.contains("<dc:language>ru</dc:language>"));
        assert!(rewritten.contains(r#"<meta property="dcterms:language" id="m">ru</meta>"#));
    }

    #[test]
    fn opf_without_dcterms_is_left_with_one_language() {
        // Arrange
        let opf = "<package><metadata><dc:language>en</dc:language></metadata></package>";

        // Act
        let rewritten = set_language(opf, "ru");

        // Assert
        assert_eq!(rewritten.matches("ru").count(), 1);
    }

    #[test]
    fn dcterms_is_found_with_single_quotes_and_other_attribute_order() {
        // Arrange
        let opf = r#"<package><metadata><dc:language>en</dc:language><meta id="m2" property='dcterms:language'>en</meta></metadata></package>"#;

        // Act
        let rewritten = set_language(opf, "ru");

        // Assert
        assert!(rewritten.contains("<meta id=\"m2\" property='dcterms:language'>ru</meta>"));
    }

    #[test]
    fn missing_language_element_is_added_after_the_title() {
        // Arrange
        let opf = "<package><metadata><dc:title>Book</dc:title></metadata></package>";

        // Act
        let rewritten = set_language(opf, "ru");

        // Assert
        assert!(rewritten.contains("<dc:title>Book</dc:title><dc:language>ru</dc:language>"));
    }

    #[test]
    fn opf_without_language_and_title_is_left_alone() {
        // Arrange
        let opf = "<package/>";

        // Act
        let rewritten = set_language(opf, "ru");

        // Assert
        assert_eq!(rewritten, opf);
    }

    #[test]
    fn images_are_detected_by_extension() {
        // Assert
        assert!(is_image("OEBPS/assets/cover.PNG"));
        assert!(is_image("a/b.svg"));
        assert!(!is_image("OEBPS/ch01.xhtml"));
    }
}
