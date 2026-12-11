//! Orchestration of one translation run: load, chunk, translate, render,
//! report.
//!
//! Concurrency is bounded by [`Config::concurrency`] through
//! `buffer_unordered`, so at most that many requests are in flight. Progress is
//! written after every finished chunk, which is what makes an interrupted run
//! resumable. Parsing runs on a blocking thread, because ZIP and PDF libraries
//! are synchronous.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use futures::stream::{self, StreamExt};
use tracing::{info, warn};

use crate::assembler::distribute;
use crate::chunk::{Chunk, chunk_paragraphs};
use crate::config::Config;
use crate::error::Error;
use crate::ingest::{self, IngestOptions};
use crate::model::{self, Block, Book};
use crate::prompt::PromptTemplate;
use crate::report::{ChunkFailure, Report};
use crate::resume;
use crate::state::Progress;
use crate::translator::{TranslationRequest, Translator};

/// Outcome of a successful run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSummary {
    /// Number of sections (chapters) in the source document.
    pub sections: usize,
    /// Number of blocks in the source document.
    pub blocks: usize,
    /// Number of code blocks left untranslated.
    pub code_blocks_skipped: usize,
    /// Number of chunks in the document.
    pub chunks_total: usize,
    /// Number of chunks translated by this run.
    pub chunks_translated: usize,
    /// Number of chunks taken from the progress file.
    pub chunks_reused: usize,
    /// Number of chunks that failed.
    pub chunks_failed: usize,
    /// Characters in the source document.
    pub source_chars: usize,
    /// Characters in the translated document.
    pub translated_chars: usize,
    /// Path of the translated document.
    pub output_path: PathBuf,
    /// Path of the JSON report.
    pub report_path: PathBuf,
    /// Wall-clock duration of the run.
    pub elapsed: Duration,
}

/// Counters passed from [`run`] to [`build_report`].
struct RunStats {
    translated_now: usize,
    reused: usize,
    translated_chars: usize,
    source_chars: usize,
    elapsed: Duration,
    failures: Vec<ChunkFailure>,
}

/// Translates the configured document.
///
/// The function loads the source into a [`Book`], flattens it into translation
/// units (blocks, code excluded unless asked), chunks the units, sends the
/// missing chunks to `translator`, and renders the book with the translated
/// text. Both the translation and the JSON report are written to disk.
///
/// # Errors
///
/// Returns [`Error::Ingest`] when the document cannot be read or parsed,
/// [`Error::TaskJoin`] when the blocking extraction task dies,
/// [`Error::EmptyDocument`] when there is nothing to translate,
/// [`Error::ProgressIo`], [`Error::ProgressParse`], [`Error::ProgressVersion`],
/// or [`Error::ProgressMismatch`] for a broken progress file,
/// [`Error::RequestTooLarge`] when a chunk exceeds the budget,
/// [`Error::Incomplete`] when some chunks have no translation (the report is
/// still written), [`Error::Assemble`] when the translations do not cover the
/// blocks, and [`Error::Render`] or [`Error::WriteOutput`] when the document
/// cannot be written.
#[expect(
    clippy::too_many_lines,
    reason = "one linear pipeline: load, chunk, translate, render, report"
)]
pub async fn run(config: &Config, translator: &dyn Translator) -> Result<RunSummary, Error> {
    let started = Instant::now();
    let source_format = ingest::format_for(&config.input)
        .map_or("<unknown>", ingest::Format::as_str)
        .to_owned();

    let options = IngestOptions {
        skip_frontmatter: config.skip_frontmatter,
    };
    let input_path = config.input.clone();
    let book = tokio::task::spawn_blocking(move || ingest::load_book(&input_path, options))
        .await
        .map_err(|source| Error::TaskJoin { source })??;

    let blocks: Vec<&Block> = book.blocks().collect();
    let units: Vec<usize> = blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| !block.is_empty() && (config.translate_code || !block.kind.is_code()))
        .map(|(index, _)| index)
        .collect();
    if units.is_empty() {
        return Err(Error::EmptyDocument);
    }
    let code_blocks_skipped = if config.translate_code {
        0
    } else {
        blocks.iter().filter(|block| block.kind.is_code()).count()
    };

    let unit_texts: Vec<&str> = units
        .iter()
        .map(|&index| blocks[index].text.as_str())
        .collect();
    let chunks = chunk_paragraphs(&unit_texts, config.chunk_budget);
    ensure_requests_fit(&chunks, config.chunk_budget.max_chars())?;

    let source_chars = book.char_count();
    let document = document_id(&config.input, source_chars);
    let mut progress = load_progress(config, &document, chunks.len()).await?;
    let plan = resume::plan(chunks.len(), &progress.completed());
    let reused = plan.completed;

    let failures = if plan.pending.is_empty() {
        Vec::new()
    } else {
        translate_chunks(config, translator, &chunks, &plan.pending, &mut progress).await
    };

    let translated_chunks = (0..chunks.len())
        .filter(|index| progress.translations.contains_key(index))
        .count();
    let report_path = report_path_for(&config.output);
    let missing = chunks.len().saturating_sub(translated_chunks);

    if missing > 0 {
        let report = build_report(
            config,
            translator,
            &book,
            &chunks,
            &source_format,
            code_blocks_skipped,
            RunStats {
                translated_now: translated_chunks.saturating_sub(reused),
                reused,
                translated_chars: 0,
                source_chars,
                elapsed: started.elapsed(),
                failures,
            },
        );
        write_text(&report_path, &report.to_json()?).await?;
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

    let mut texts: Vec<String> = blocks.iter().map(|block| block.text.clone()).collect();
    for (value, &block_index) in unit_translations.into_iter().zip(units.iter()) {
        texts[block_index] = value;
    }
    let body = model::render(&book, &texts, config.output_format)?;
    let translated_chars = body.chars().count();
    write_text(&config.output, &body).await?;

    let report = build_report(
        config,
        translator,
        &book,
        &chunks,
        &source_format,
        code_blocks_skipped,
        RunStats {
            translated_now: translated_chunks.saturating_sub(reused),
            reused,
            translated_chars,
            source_chars,
            elapsed: started.elapsed(),
            failures,
        },
    );
    write_text(&report_path, &report.to_json()?).await?;

    Ok(RunSummary {
        sections: book.sections.len(),
        blocks: blocks.len(),
        code_blocks_skipped,
        chunks_total: chunks.len(),
        chunks_translated: translated_chunks.saturating_sub(reused),
        chunks_reused: reused,
        chunks_failed: report.chunks_failed,
        source_chars,
        translated_chars,
        output_path: config.output.clone(),
        report_path,
        elapsed: started.elapsed(),
    })
}

/// Sends the pending chunks to the translator and stores every result.
///
/// A failed chunk is recorded and left out of the progress file, so the next
/// `--resume` run retries exactly the failures.
async fn translate_chunks(
    config: &Config,
    translator: &dyn Translator,
    chunks: &[Chunk],
    pending: &[usize],
    progress: &mut Progress,
) -> Vec<ChunkFailure> {
    let template = PromptTemplate::new(
        &config.source_language,
        &config.target_language,
        config.glossary.clone(),
    );
    let system_prompt = template.system_prompt();
    let concurrency = config.concurrency.get();
    let pause = config.request_pause;
    let state_path = config.state_path.clone();
    let total = chunks.len();
    let mut failures = Vec::new();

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
                    warn!(
                        chunk = index,
                        %error,
                        "failed to save progress, a crash would repeat this chunk"
                    );
                }
                info!(
                    chunk = index,
                    done = progress.translations.len(),
                    total,
                    "chunk translated"
                );
            }
            Err(message) => {
                warn!(chunk = index, %message, "chunk failed");
                failures.push(ChunkFailure {
                    chunk: index,
                    message,
                });
            }
        }
    }

    failures
}

/// Number of paragraphs a chunk covers.
fn expected_paragraphs(chunk: &Chunk) -> usize {
    chunk.last_paragraph - chunk.first_paragraph + 1
}

/// Translates one chunk and keeps its paragraph structure intact.
///
/// A model that merges or drops paragraphs would make [`distribute`] fail for
/// the whole document, and the broken text would already sit in the progress
/// file. So a chunk is accepted only when its paragraph count matches the
/// source; otherwise every paragraph is translated on its own, which always
/// yields the expected count.
pub(crate) async fn translate_validated(
    translator: &dyn Translator,
    chunk: &Chunk,
    system_prompt: &str,
) -> Result<String, String> {
    let request = TranslationRequest {
        chunk_index: chunk.index,
        system_prompt,
        source_text: chunk.text.as_str(),
    };
    let expected = expected_paragraphs(chunk);
    match translator.translate(&request).await {
        Err(error) => Err(error.to_string()),
        Ok(translation) if translation.trim().is_empty() => {
            Err("translator returned an empty translation".to_owned())
        }
        Ok(translation) if paragraph_count(&translation) == expected => Ok(translation),
        Ok(translation) => {
            warn!(
                chunk = chunk.index,
                expected,
                got = paragraph_count(&translation),
                "paragraph structure changed, translating the chunk paragraph by paragraph"
            );
            translate_paragraphs(translator, chunk, system_prompt).await
        }
    }
}

/// Counts paragraphs the same way the assembler does.
fn paragraph_count(text: &str) -> usize {
    crate::text::split_paragraphs(text).len()
}

/// Translates every paragraph of a chunk separately and joins the results with
/// one blank line, which is the separator [`distribute`] expects.
async fn translate_paragraphs(
    translator: &dyn Translator,
    chunk: &Chunk,
    system_prompt: &str,
) -> Result<String, String> {
    let paragraphs = crate::text::split_paragraphs(&chunk.text);
    let mut joined = String::with_capacity(chunk.text.len());
    for (position, paragraph) in paragraphs.iter().enumerate() {
        let request = TranslationRequest {
            chunk_index: chunk.index,
            system_prompt,
            source_text: paragraph,
        };
        let translated = translator
            .translate(&request)
            .await
            .map_err(|error| error.to_string())?;
        if translated.trim().is_empty() {
            return Err(format!(
                "translator returned an empty translation for paragraph {position} of chunk {}",
                chunk.index
            ));
        }
        if position > 0 {
            joined.push_str("\n\n");
        }
        joined.push_str(translated.trim());
    }
    Ok(joined)
}

/// Rejects chunks that are larger than the request limit.
fn ensure_requests_fit(chunks: &[Chunk], limit: usize) -> Result<(), Error> {
    for chunk in chunks {
        let chars = chunk.char_count();
        if chars > limit {
            return Err(Error::RequestTooLarge {
                chunk: chunk.index,
                chars,
                limit,
            });
        }
    }
    Ok(())
}

/// Loads the progress file when `--resume` is on, and starts empty otherwise.
async fn load_progress(
    config: &Config,
    document: &str,
    total_chunks: usize,
) -> Result<Progress, Error> {
    if !config.resume {
        return Ok(Progress::new(document, total_chunks));
    }
    match Progress::load(&config.state_path, document, total_chunks).await? {
        Some(progress) => Ok(progress),
        None => Ok(Progress::new(document, total_chunks)),
    }
}

/// Builds the machine-readable report.
fn build_report(
    config: &Config,
    translator: &dyn Translator,
    book: &Book,
    chunks: &[Chunk],
    source_format: &str,
    code_blocks_skipped: usize,
    stats: RunStats,
) -> Report {
    Report {
        input: config.input.display().to_string(),
        output: config.output.display().to_string(),
        source_format: source_format.to_owned(),
        output_format: config.output_format.as_str().to_owned(),
        source_language: config.source_language.clone(),
        target_language: config.target_language.clone(),
        backend: translator.name().to_owned(),
        model: config.model.clone(),
        sections: book.sections.len(),
        blocks: book.block_count(),
        code_blocks_skipped,
        chunks_total: chunks.len(),
        chunks_translated: stats.translated_now,
        chunks_reused: stats.reused,
        chunks_failed: stats.failures.len(),
        chunks_hard_split: chunks.iter().filter(|chunk| chunk.hard_split).count(),
        source_chars: stats.source_chars,
        translated_chars: stats.translated_chars,
        elapsed_ms: u64::try_from(stats.elapsed.as_millis()).unwrap_or(u64::MAX),
        errors: stats.failures,
    }
}

/// Writes `text` to `path`, mapping I/O failures onto [`Error::WriteOutput`].
async fn write_text(path: &Path, text: &str) -> Result<(), Error> {
    tokio::fs::write(path, text.as_bytes())
        .await
        .map_err(|source| Error::WriteOutput {
            path: path.display().to_string(),
            source,
        })
}

/// Returns `<output>.report.json`, next to the translated document.
fn report_path_for(output: &Path) -> PathBuf {
    let mut name = output.as_os_str().to_os_string();
    name.push(".report.json");
    PathBuf::from(name)
}

/// Fingerprint of the source document, checked before reusing progress.
///
/// The path and the character count are enough to notice that the user pointed
/// `--resume` at another book or edited the current one.
fn document_id(input: &Path, chars: usize) -> String {
    format!("{}#{chars}", input.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translator::TranslationFuture;

    fn chunk(index: usize, text: &str) -> Chunk {
        Chunk {
            index,
            text: text.to_owned(),
            first_paragraph: index,
            last_paragraph: index,
            continues_previous: false,
            hard_split: false,
            sentences: 1,
        }
    }

    #[test]
    fn report_path_keeps_the_output_name() {
        // Arrange
        let output = Path::new("book.ru.md");

        // Act
        let report = report_path_for(output);

        // Assert
        assert_eq!(
            report.to_string_lossy().into_owned(),
            "book.ru.md.report.json"
        );
    }

    #[test]
    fn document_id_contains_path_and_character_count() {
        // Arrange
        let input = Path::new("book.md");

        // Act
        let document = document_id(input, 1234);

        // Assert
        assert_eq!(document, "book.md#1234");
    }

    #[test]
    fn oversized_chunk_is_rejected() {
        // Arrange
        let chunks = [chunk(0, "abcdef")];

        // Act
        let error = ensure_requests_fit(&chunks, 3).err();

        // Assert
        assert_eq!(
            error.map(|error| error.to_string()),
            Some("chunk 0 is 6 characters, above the 3 limit".to_owned())
        );
    }

    #[test]
    fn chunk_within_the_limit_is_accepted() {
        // Arrange
        let chunks = [chunk(0, "abc")];

        // Act
        let result = ensure_requests_fit(&chunks, 3);

        // Assert
        assert!(result.is_ok());
    }

    /// Merges every paragraph of a request into one line, which breaks the
    /// structure the assembler needs.
    struct MergingTranslator;

    impl Translator for MergingTranslator {
        fn name(&self) -> &'static str {
            "merging"
        }

        fn translate<'a>(&'a self, request: &'a TranslationRequest<'a>) -> TranslationFuture<'a> {
            let text = request.source_text.replace("\n\n", " ");
            Box::pin(async move { Ok(format!("RU {text}")) })
        }
    }

    /// Keeps the paragraph structure, so no fallback is needed.
    struct FaithfulTranslator;

    impl Translator for FaithfulTranslator {
        fn name(&self) -> &'static str {
            "faithful"
        }

        fn translate<'a>(&'a self, request: &'a TranslationRequest<'a>) -> TranslationFuture<'a> {
            let text = request.source_text.to_owned();
            Box::pin(async move { Ok(format!("RU {text}")) })
        }
    }

    #[tokio::test]
    async fn merged_translation_falls_back_to_one_request_per_paragraph() {
        // Arrange
        let translator = MergingTranslator;
        let chunk = Chunk {
            index: 4,
            text: String::from("One.\n\nTwo."),
            first_paragraph: 4,
            last_paragraph: 5,
            continues_previous: false,
            hard_split: false,
            sentences: 2,
        };

        // Act
        let translated = match translate_validated(&translator, &chunk, "system").await {
            Ok(translated) => translated,
            Err(error) => panic!("the fallback must succeed: {error}"),
        };

        // Assert
        assert_eq!(translated, "RU One.\n\nRU Two.");
        assert_eq!(paragraph_count(&translated), expected_paragraphs(&chunk));
    }

    #[tokio::test]
    async fn matching_paragraph_count_skips_the_fallback() {
        // Arrange
        let translator = FaithfulTranslator;
        let chunk = Chunk {
            index: 0,
            text: String::from("One.\n\nTwo."),
            first_paragraph: 0,
            last_paragraph: 1,
            continues_previous: false,
            hard_split: false,
            sentences: 2,
        };

        // Act
        let translated = match translate_validated(&translator, &chunk, "system").await {
            Ok(translated) => translated,
            Err(error) => panic!("faithful translation must succeed: {error}"),
        };

        // Assert
        assert_eq!(translated, "RU One.\n\nTwo.");
    }
}
