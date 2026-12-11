//! End-to-end pipeline tests. They run offline with deterministic translators,
//! so no API key and no network are needed.

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use booktrans::chunk::Budget;
use booktrans::config::{Config, ConfigBuilder};
use booktrans::error::Error;
use booktrans::pipeline;
use booktrans::translator::{TranslationFuture, TranslationRequest, Translator};

/// Deterministic translator that upper-cases the source and counts its calls.
struct CountingTranslator {
    calls: AtomicUsize,
}

impl CountingTranslator {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }
}

impl Translator for CountingTranslator {
    fn name(&self) -> &'static str {
        "counting"
    }

    fn translate<'a>(&'a self, request: &'a TranslationRequest<'a>) -> TranslationFuture<'a> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let translated = request.source_text.to_uppercase();
        Box::pin(async move { Ok(translated) })
    }
}

/// Translator that answers with blank text for every chunk.
struct BlankingTranslator;

impl Translator for BlankingTranslator {
    fn name(&self) -> &'static str {
        "blanking"
    }

    fn translate<'a>(&'a self, _request: &'a TranslationRequest<'a>) -> TranslationFuture<'a> {
        Box::pin(async move { Ok("   ".to_owned()) })
    }
}

/// Temporary directory removed when the test ends.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("booktrans-{name}-{}", std::process::id()));
        if let Err(error) = std::fs::create_dir_all(&path) {
            panic!("failed to create {}: {error}", path.display());
        }
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.path) {
            eprintln!("failed to remove {}: {error}", self.path.display());
        }
    }
}

fn config_with_budget(input: &Path, output: &Path, chars: usize) -> Config {
    let budget = match Budget::new(chars) {
        Ok(budget) => budget,
        Err(error) => panic!("test budget must be valid: {error}"),
    };
    match ConfigBuilder::new()
        .input(input)
        .output(output)
        .chunk_budget(budget)
        .concurrency(NonZeroUsize::MIN)
        .max_retries(0)
        .request_pause(Duration::ZERO)
        .build()
    {
        Ok(config) => config,
        Err(error) => panic!("test configuration must build: {error}"),
    }
}

fn config_for(input: &Path, output: &Path) -> Config {
    config_with_budget(input, output, 60)
}

fn write_file(path: &Path, text: &str) {
    if let Err(error) = std::fs::write(path, text) {
        panic!("failed to write {}: {error}", path.display());
    }
}

fn read_file(path: &Path) -> String {
    match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => panic!("failed to read {}: {error}", path.display()),
    }
}

fn read_json(path: &Path) -> serde_json::Value {
    let text = read_file(path);
    match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(error) => panic!("failed to parse {}: {error}", path.display()),
    }
}

fn report_path(output: &Path) -> PathBuf {
    let mut name = output.as_os_str().to_os_string();
    name.push(".report.json");
    PathBuf::from(name)
}

#[tokio::test]
async fn run_keeps_the_paragraph_structure_and_writes_a_report() {
    // Arrange
    let directory = TempDir::new("structure");
    let input = directory.path().join("book.md");
    let output = directory.path().join("book.ru.md");
    let source = "# Chapter One\n\nFirst paragraph. Second sentence.\n\nSecond paragraph here.\n";
    write_file(&input, source);
    let config = config_for(&input, &output);
    let translator = CountingTranslator::new();

    // Act
    let summary = match pipeline::run(&config, &translator).await {
        Ok(summary) => summary,
        Err(error) => panic!("run must succeed: {error}"),
    };

    // Assert
    assert_eq!(summary.sections, 1);
    assert_eq!(summary.blocks, 3);
    assert!(
        summary.chunks_total >= 2,
        "budget must force several chunks"
    );
    assert_eq!(summary.chunks_reused, 0);
    assert_eq!(summary.chunks_failed, 0);

    let translated = read_file(&output);
    let paragraphs = booktrans::text::split_paragraphs(&translated);
    assert_eq!(
        paragraphs,
        [
            "# CHAPTER ONE",
            "FIRST PARAGRAPH. SECOND SENTENCE.",
            "SECOND PARAGRAPH HERE."
        ]
    );

    let report = read_json(&report_path(&output));
    assert_eq!(report["source_format"].as_str(), Some("md"));
    assert_eq!(report["output_format"].as_str(), Some("md"));
    assert_eq!(report["sections"].as_u64(), Some(1));
    assert_eq!(report["blocks"].as_u64(), Some(3));
    assert_eq!(report["chunks_failed"].as_u64(), Some(0));
    assert_eq!(
        report["chunks_total"].as_u64(),
        u64::try_from(summary.chunks_total).ok()
    );
    assert_eq!(report["errors"].as_array().map(Vec::len), Some(0));
    assert!(config.state_path.exists(), "progress file must be written");
}

#[tokio::test]
async fn code_blocks_are_copied_and_not_sent() {
    // Arrange
    let directory = TempDir::new("code");
    let input = directory.path().join("book.md");
    let output = directory.path().join("book.ru.md");
    let source = "# Title\n\nSome text.\n\n```rust\nfn main() {}\n```\n";
    write_file(&input, source);
    let config = config_with_budget(&input, &output, 4000);
    let translator = CountingTranslator::new();

    // Act
    let summary = match pipeline::run(&config, &translator).await {
        Ok(summary) => summary,
        Err(error) => panic!("run must succeed: {error}"),
    };

    // Assert
    assert_eq!(summary.blocks, 3);
    assert_eq!(summary.code_blocks_skipped, 1);
    let translated = read_file(&output);
    assert!(translated.contains("```rust\nfn main() {}\n```"));
    assert!(translated.contains("# TITLE"));
}

#[tokio::test]
async fn translate_code_sends_the_code_block() {
    // Arrange
    let directory = TempDir::new("code-on");
    let input = directory.path().join("book.md");
    let output = directory.path().join("book.ru.md");
    let source = "# Title\n\nSome text.\n\n```rust\nfn main() {}\n```\n";
    write_file(&input, source);
    let mut config = config_with_budget(&input, &output, 4000);
    config.translate_code = true;
    let translator = CountingTranslator::new();

    // Act
    let summary = match pipeline::run(&config, &translator).await {
        Ok(summary) => summary,
        Err(error) => panic!("run must succeed: {error}"),
    };

    // Assert
    assert_eq!(summary.code_blocks_skipped, 0);
    let translated = read_file(&output);
    assert!(translated.contains("FN MAIN() {}"));
}

#[tokio::test]
async fn resume_does_not_repeat_finished_chunks() {
    // Arrange
    let directory = TempDir::new("resume");
    let input = directory.path().join("book.md");
    let output = directory.path().join("book.ru.md");
    let source = "First paragraph with a few words in it. It has two sentences.\n\n\
                  Second paragraph is here. It also has two sentences.\n\n\
                  Third paragraph closes the document.";
    write_file(&input, source);
    let mut config = config_for(&input, &output);
    config.resume = true;
    let translator = CountingTranslator::new();

    // Act
    let first = match pipeline::run(&config, &translator).await {
        Ok(summary) => summary,
        Err(error) => panic!("first run must succeed: {error}"),
    };
    let calls_after_first = translator.calls();
    let first_output = read_file(&output);

    let second = match pipeline::run(&config, &translator).await {
        Ok(summary) => summary,
        Err(error) => panic!("second run must succeed: {error}"),
    };
    let second_output = read_file(&output);

    // Assert
    assert!(
        calls_after_first >= 2,
        "the document must need several chunks"
    );
    assert_eq!(translator.calls(), calls_after_first);
    assert_eq!(second.chunks_translated, 0);
    assert_eq!(second.chunks_reused, first.chunks_total);
    assert_eq!(first_output, second_output);
}

#[tokio::test]
async fn failed_run_writes_the_report_and_no_translation() {
    // Arrange
    let directory = TempDir::new("failure");
    let input = directory.path().join("book.md");
    let output = directory.path().join("book.ru.md");
    write_file(
        &input,
        "One paragraph. With two sentences.\n\nAnd another one.",
    );
    let config = config_for(&input, &output);
    let translator = BlankingTranslator;

    // Act
    let result = pipeline::run(&config, &translator).await;

    // Assert
    assert!(matches!(result, Err(Error::Incomplete { .. })));
    assert!(!output.exists(), "no translation for a failed run");

    let report = read_json(&report_path(&output));
    assert_eq!(
        report["chunks_failed"].as_u64(),
        report["chunks_total"].as_u64()
    );
    let errors = report["errors"]
        .as_array()
        .map(Vec::len)
        .unwrap_or_default();
    assert!(errors > 0);
}
