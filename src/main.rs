//! Command line entry point: parse arguments, pick a backend, run the
//! pipeline, print the summary.

#![forbid(unsafe_code)]

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::Parser;
use tracing::info;
use tracing_subscriber::EnvFilter;

use booktrans::chunk::Budget;
use booktrans::config::{Config, ConfigBuilder};
use booktrans::error::Error;
use booktrans::glossary::Glossary;
use booktrans::model::OutputFormat;
use booktrans::pipeline;
use booktrans::translator::{EchoTranslator, OpenAiCompatTranslator, OpenAiConfig, Translator};

/// Environment variables checked for the API token, in order.
const API_KEY_VARIABLES: [&str; 2] = ["BOOKTRANS_API_KEY", "OPENAI_API_KEY"];

/// Translate an English book into Russian through any OpenAI-compatible API.
#[derive(Debug, Parser)]
#[command(name = "booktrans", version, about)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each bool is one independent clap flag, not a state machine"
)]
struct Cli {
    /// Source document (.txt or .md)
    #[arg(short, long, value_name = "PATH")]
    input: PathBuf,

    /// Translated document
    #[arg(short, long, value_name = "PATH")]
    output: PathBuf,

    /// Source language tag passed to the model
    #[arg(long, default_value = "en")]
    from: String,

    /// Target language tag passed to the model
    #[arg(long, default_value = "ru")]
    to: String,

    /// Model name sent to the API
    #[arg(long, default_value = "gpt-4o-mini")]
    model: String,

    /// Base URL of an OpenAI-compatible API
    #[arg(long, default_value = "https://api.openai.com/v1")]
    base_url: String,

    /// Number of requests in flight
    #[arg(long, default_value_t = 4)]
    concurrency: usize,

    /// Maximum characters per request
    #[arg(long, default_value_t = 6000)]
    chunk_chars: usize,

    /// Glossary file with one `EN = RU` term per line
    #[arg(long, value_name = "PATH")]
    glossary: Option<PathBuf>,

    /// Progress file (default: <output>.state.json)
    #[arg(long, value_name = "PATH")]
    state: Option<PathBuf>,

    /// Retries per chunk on retryable API errors
    #[arg(long, default_value_t = 3)]
    retries: u32,

    /// Pause before every request, in milliseconds
    #[arg(long, default_value_t = 0)]
    request_pause_ms: u64,

    /// Reuse translations stored in the progress file
    #[arg(long)]
    resume: bool,

    /// Translate offline with the echo backend, no key and no network
    #[arg(long)]
    dry_run: bool,

    /// Output format: `md` or `txt`
    #[arg(long, default_value = "md", value_name = "FORMAT")]
    output_format: String,

    /// Translate code blocks; by default they are copied as-is
    #[arg(long)]
    translate_code: bool,

    /// Drop cover, title page, copyright, table of contents, and colophon
    #[arg(long)]
    skip_frontmatter: bool,

    /// Sampling temperature
    #[arg(long, default_value_t = 0.0)]
    temperature: f32,

    /// Reasoning effort forwarded to the API: none, low, medium, high
    #[arg(long, value_name = "LEVEL")]
    reasoning_effort: Option<String>,
}

/// IO-bound workload: the default multi-threaded runtime is a good fit, because
/// every worker mostly waits for HTTP responses.
#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let cli = Cli::parse();
    let config = build_config(&cli)?;
    let translator = build_translator(&cli)?;

    if is_epub(&cli.input) && is_epub(&cli.output) {
        let summary = booktrans::epubtrans::run(&config, translator.as_ref())
            .await
            .context("epub translation failed")?;
        println!("documents: {}", summary.documents);
        println!("blocks translated: {}", summary.blocks_translated);
        println!("blocks kept in source language: {}", summary.blocks_kept);
        println!("toc labels translated: {}", summary.labels_translated);
        println!(
            "chunks: {} ({} new, {} reused)",
            summary.chunks, summary.chunks_translated, summary.chunks_reused
        );
        println!("images preserved: {}", summary.images);
        println!("output: {}", summary.output.display());
        println!("elapsed: {:.1}s", summary.elapsed.as_secs_f64());
        return Ok(());
    }

    let summary = pipeline::run(&config, translator.as_ref())
        .await
        .context("translation failed")?;

    println!("chunks: {}", summary.chunks_total);
    println!("sections: {}", summary.sections);
    println!("blocks: {}", summary.blocks);
    println!("code blocks kept as-is: {}", summary.code_blocks_skipped);
    println!("translated in this run: {}", summary.chunks_translated);
    println!("reused from progress: {}", summary.chunks_reused);
    println!("failed chunks: {}", summary.chunks_failed);
    println!(
        "characters: {} source, {} translated",
        summary.source_chars, summary.translated_chars
    );
    println!("output: {}", summary.output_path.display());
    println!("report: {}", summary.report_path.display());
    println!("elapsed: {:.1}s", summary.elapsed.as_secs_f64());
    Ok(())
}

/// Turns the command line into a validated configuration.
fn build_config(cli: &Cli) -> Result<Config> {
    let chunk_budget = Budget::new(cli.chunk_chars).context("--chunk-chars must be at least 1")?;
    let concurrency =
        NonZeroUsize::new(cli.concurrency).context("--concurrency must be at least 1")?;
    let output_format: OutputFormat = cli
        .output_format
        .parse()
        .context("--output-format must be md or txt")?;
    let glossary = load_glossary(cli.glossary.as_deref())?;

    let mut builder = ConfigBuilder::new()
        .input(cli.input.clone())
        .output(cli.output.clone())
        .source_language(cli.from.clone())
        .target_language(cli.to.clone())
        .model(cli.model.clone())
        .base_url(cli.base_url.clone())
        .concurrency(concurrency)
        .chunk_budget(chunk_budget)
        .max_retries(cli.retries)
        .request_pause(Duration::from_millis(cli.request_pause_ms))
        .resume(cli.resume)
        .glossary(glossary)
        .output_format(output_format)
        .translate_code(cli.translate_code)
        .skip_frontmatter(cli.skip_frontmatter);

    if let Some(state) = &cli.state {
        builder = builder.state_path(state.clone());
    }

    builder.build().context("invalid configuration")
}

/// Reads and parses the glossary file, when one is given.
fn load_glossary(path: Option<&std::path::Path>) -> Result<Glossary> {
    let Some(path) = path else {
        return Ok(Glossary::default());
    };
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read glossary {}", path.display()))?;
    Glossary::parse(&text).with_context(|| format!("failed to parse glossary {}", path.display()))
}

/// Builds the backend selected by `--dry-run` and the environment.
fn build_translator(cli: &Cli) -> Result<Box<dyn Translator>> {
    if cli.dry_run {
        info!("dry run: echo backend, no network calls");
        return Ok(Box::new(EchoTranslator));
    }
    let api_key = api_key_from_env()?;
    let config = OpenAiConfig::new(&cli.base_url, &cli.model, api_key)
        .with_temperature(cli.temperature)
        .with_max_retries(cli.retries)
        .with_reasoning_effort(cli.reasoning_effort.clone());
    let translator = OpenAiCompatTranslator::new(config)?;
    Ok(Box::new(translator))
}

/// Returns `true` when the path points at an EPUB archive.
fn is_epub(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("epub"))
}

/// Returns the first non-empty API key from the environment.
fn api_key_from_env() -> Result<String> {
    for name in API_KEY_VARIABLES {
        match std::env::var(name) {
            Ok(value) if !value.trim().is_empty() => return Ok(value),
            Ok(_) | Err(std::env::VarError::NotPresent) => {}
            Err(error) => {
                return Err(error).with_context(|| format!("failed to read {name}"));
            }
        }
    }
    Err(Error::MissingApiKey {
        names: "BOOKTRANS_API_KEY or OPENAI_API_KEY",
    }
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cli() -> Cli {
        Cli {
            input: PathBuf::from("book.md"),
            output: PathBuf::from("book.ru.md"),
            from: String::from("en"),
            to: String::from("ru"),
            model: String::from("gpt-4o-mini"),
            base_url: String::from("https://api.openai.com/v1"),
            concurrency: 4,
            chunk_chars: 6000,
            glossary: None,
            state: None,
            retries: 3,
            request_pause_ms: 0,
            resume: false,
            dry_run: true,
            temperature: 0.0,
            reasoning_effort: None,
            output_format: String::from("md"),
            translate_code: false,
            skip_frontmatter: false,
        }
    }

    #[test]
    fn zero_concurrency_is_rejected() {
        // Arrange
        let mut cli = cli();
        cli.concurrency = 0;

        // Act
        let error = build_config(&cli).err();

        // Assert
        assert_eq!(
            error.map(|error| format!("{error}")),
            Some("--concurrency must be at least 1".to_owned())
        );
    }

    #[test]
    fn zero_chunk_size_is_rejected() {
        // Arrange
        let mut cli = cli();
        cli.chunk_chars = 0;

        // Act
        let error = build_config(&cli).err();

        // Assert
        assert_eq!(
            error.map(|error| format!("{error}")),
            Some("--chunk-chars must be at least 1".to_owned())
        );
    }

    #[test]
    fn dry_run_chooses_the_echo_backend() {
        // Arrange
        let mut cli = cli();
        cli.dry_run = true;

        // Act
        let translator = build_translator(&cli);

        // Assert
        assert_eq!(
            translator
                .map(|translator| translator.name().to_owned())
                .ok(),
            Some("echo".to_owned())
        );
    }

    #[test]
    fn unknown_output_format_is_rejected() {
        // Arrange
        let mut cli = cli();
        cli.output_format = String::from("docx");

        // Act
        let error = build_config(&cli).err();

        // Assert
        assert_eq!(
            error.map(|error| format!("{error}")),
            Some("--output-format must be md or txt".to_owned())
        );
    }
}
