//! Validated run configuration and the builder that produces it.
//!
//! Validation happens once, in [`ConfigBuilder::build`]: the pipeline then
//! works with values that cannot be zero, blank, or missing.

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::Duration;

use crate::chunk::Budget;
use crate::error::Error;
use crate::glossary::Glossary;
use crate::model::OutputFormat;

/// Default concurrency: four requests in flight.
const DEFAULT_CONCURRENCY: NonZeroUsize = match NonZeroUsize::new(4) {
    Some(concurrency) => concurrency,
    None => NonZeroUsize::MIN,
};

/// Default budget per request in characters.
const DEFAULT_CHUNK_CHARS: usize = 6000;

/// Everything one run needs.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Config {
    /// Source document.
    pub input: PathBuf,
    /// Translated document.
    pub output: PathBuf,
    /// Progress file used by `--resume`.
    pub state_path: PathBuf,
    /// Source language tag passed to the model.
    pub source_language: String,
    /// Target language tag passed to the model.
    pub target_language: String,
    /// Model name sent to the API.
    pub model: String,
    /// Base URL of an OpenAI-compatible API.
    pub base_url: String,
    /// Maximum number of requests in flight.
    pub concurrency: NonZeroUsize,
    /// Maximum characters per request.
    pub chunk_budget: Budget,
    /// Retries per chunk on retryable errors.
    pub max_retries: u32,
    /// Pause between requests, applied per request.
    pub request_pause: Duration,
    /// Reuse translations from the progress file.
    pub resume: bool,
    /// Terms the model must translate exactly.
    pub glossary: Glossary,
    /// Format of the translated document.
    pub output_format: OutputFormat,
    /// Translate code blocks instead of copying them.
    pub translate_code: bool,
    /// Drop cover, title page, copyright, table of contents, and colophon.
    pub skip_frontmatter: bool,
}

/// Builds a [`Config`], filling defaults and rejecting blank values.
///
/// # Examples
///
/// ```
/// use booktrans::config::ConfigBuilder;
///
/// let config = ConfigBuilder::new()
///     .input("book.md")
///     .output("book.ru.md")
///     .build()?;
///
/// assert_eq!(config.source_language, "en");
/// assert_eq!(config.state_path.to_string_lossy(), "book.ru.md.state.json");
/// # Ok::<(), booktrans::error::Error>(())
/// ```
#[derive(Debug, Clone)]
#[must_use = "a builder does nothing unless `build` is called"]
pub struct ConfigBuilder {
    input: Option<PathBuf>,
    output: Option<PathBuf>,
    state_path: Option<PathBuf>,
    source_language: String,
    target_language: String,
    model: String,
    base_url: String,
    concurrency: NonZeroUsize,
    chunk_budget: Budget,
    max_retries: u32,
    request_pause: Duration,
    resume: bool,
    glossary: Glossary,
    output_format: OutputFormat,
    translate_code: bool,
    skip_frontmatter: bool,
}

impl Default for ConfigBuilder {
    fn default() -> Self {
        Self {
            input: None,
            output: None,
            state_path: None,
            source_language: String::from("en"),
            target_language: String::from("ru"),
            model: String::from("gpt-4o-mini"),
            base_url: String::from("https://api.openai.com/v1"),
            concurrency: DEFAULT_CONCURRENCY,
            chunk_budget: Budget::new(DEFAULT_CHUNK_CHARS).unwrap_or_default(),
            max_retries: 3,
            request_pause: Duration::ZERO,
            resume: false,
            glossary: Glossary::default(),
            output_format: OutputFormat::default(),
            translate_code: false,
            skip_frontmatter: false,
        }
    }
}

impl ConfigBuilder {
    /// Starts a builder with the documented defaults.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::config::ConfigBuilder;
    ///
    /// assert!(ConfigBuilder::new().build().is_err());
    /// ```
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the source document.
    pub fn input(mut self, path: impl Into<PathBuf>) -> Self {
        self.input = Some(path.into());
        self
    }

    /// Sets the translated document.
    pub fn output(mut self, path: impl Into<PathBuf>) -> Self {
        self.output = Some(path.into());
        self
    }

    /// Sets the progress file explicitly.
    pub fn state_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.state_path = Some(path.into());
        self
    }

    /// Sets the source language tag.
    pub fn source_language(mut self, language: impl Into<String>) -> Self {
        self.source_language = language.into();
        self
    }

    /// Sets the target language tag.
    pub fn target_language(mut self, language: impl Into<String>) -> Self {
        self.target_language = language.into();
        self
    }

    /// Sets the model name.
    pub fn model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }

    /// Sets the API base URL.
    pub fn base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// Sets the concurrency limit.
    pub fn concurrency(mut self, concurrency: NonZeroUsize) -> Self {
        self.concurrency = concurrency;
        self
    }

    /// Sets the per-request character budget.
    pub fn chunk_budget(mut self, budget: Budget) -> Self {
        self.chunk_budget = budget;
        self
    }

    /// Sets how many times a chunk is retried.
    pub fn max_retries(mut self, retries: u32) -> Self {
        self.max_retries = retries;
        self
    }

    /// Sets the pause between requests.
    pub fn request_pause(mut self, pause: Duration) -> Self {
        self.request_pause = pause;
        self
    }

    /// Enables reuse of stored translations.
    pub fn resume(mut self, resume: bool) -> Self {
        self.resume = resume;
        self
    }

    /// Sets the glossary.
    pub fn glossary(mut self, glossary: Glossary) -> Self {
        self.glossary = glossary;
        self
    }

    /// Sets the output format.
    pub fn output_format(mut self, format: OutputFormat) -> Self {
        self.output_format = format;
        self
    }

    /// Translates code blocks instead of copying them.
    pub fn translate_code(mut self, translate_code: bool) -> Self {
        self.translate_code = translate_code;
        self
    }

    /// Drops front matter from the source document.
    pub fn skip_frontmatter(mut self, skip_frontmatter: bool) -> Self {
        self.skip_frontmatter = skip_frontmatter;
        self
    }

    /// Validates the values and produces the configuration.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EmptyField`] for a missing path or a blank language,
    /// model, or URL, and [`Error::SamePath`] when input and output point at the
    /// same file, which would destroy the source document.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::config::ConfigBuilder;
    ///
    /// let error = ConfigBuilder::new()
    ///     .input("book.md")
    ///     .output("book.md")
    ///     .build()
    ///     .err();
    ///
    /// assert!(matches!(error, Some(booktrans::error::Error::SamePath { .. })));
    /// ```
    pub fn build(self) -> Result<Config, Error> {
        let input = self.input.ok_or(Error::EmptyField { field: "input" })?;
        let output = self.output.ok_or(Error::EmptyField { field: "output" })?;
        if input.as_os_str().is_empty() {
            return Err(Error::EmptyField { field: "input" });
        }
        if input == output {
            return Err(Error::SamePath {
                path: input.display().to_string(),
            });
        }
        for (field, value) in [
            ("source language", &self.source_language),
            ("target language", &self.target_language),
            ("model", &self.model),
            ("base url", &self.base_url),
        ] {
            if value.trim().is_empty() {
                return Err(Error::EmptyField { field });
            }
        }

        let state_path = self.state_path.unwrap_or_else(|| {
            let mut name = output.as_os_str().to_os_string();
            name.push(".state.json");
            PathBuf::from(name)
        });

        Ok(Config {
            input,
            output,
            state_path,
            source_language: self.source_language,
            target_language: self.target_language,
            model: self.model,
            base_url: self.base_url,
            concurrency: self.concurrency,
            chunk_budget: self.chunk_budget,
            max_retries: self.max_retries,
            request_pause: self.request_pause,
            resume: self.resume,
            glossary: self.glossary,
            output_format: self.output_format,
            translate_code: self.translate_code,
            skip_frontmatter: self.skip_frontmatter,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn builder() -> ConfigBuilder {
        ConfigBuilder::new().input("book.md").output("book.ru.md")
    }

    #[test]
    fn defaults_fill_the_language_pair_and_url() {
        // Arrange
        let builder = builder();

        // Act
        let config = builder.build();

        // Assert
        let config = match config {
            Ok(config) => config,
            Err(error) => panic!("config must build: {error}"),
        };
        assert_eq!(config.source_language, "en");
        assert_eq!(config.target_language, "ru");
        assert_eq!(config.model, "gpt-4o-mini");
        assert_eq!(config.base_url, "https://api.openai.com/v1");
        assert_eq!(config.concurrency.get(), 4);
        assert_eq!(config.chunk_budget.max_chars(), 6000);
        assert!(!config.resume);
    }

    #[test]
    fn missing_output_is_rejected() {
        // Arrange
        let builder = ConfigBuilder::new().input("book.md");

        // Act
        let error = builder.build().err();

        // Assert
        assert_eq!(
            error.map(|error| error.to_string()),
            Some("output must not be empty".to_owned())
        );
    }

    #[test]
    fn blank_model_is_rejected() {
        // Arrange
        let builder = builder().model("   ");

        // Act
        let error = builder.build().err();

        // Assert
        assert_eq!(
            error.map(|error| error.to_string()),
            Some("model must not be empty".to_owned())
        );
    }

    #[test]
    fn input_equal_to_output_is_rejected() {
        // Arrange
        let builder = ConfigBuilder::new().input("book.md").output("book.md");

        // Act
        let error = builder.build().err();

        // Assert
        assert_eq!(
            error.map(|error| error.to_string()),
            Some("input and output both point at book.md".to_owned())
        );
    }

    #[test]
    fn state_path_defaults_to_the_output_name_with_suffix() {
        // Arrange
        let builder = builder();

        // Act
        let config = builder.build();

        // Assert
        assert_eq!(
            config
                .ok()
                .map(|config| config.state_path.to_string_lossy().into_owned()),
            Some("book.ru.md.state.json".to_owned())
        );
    }

    #[test]
    fn explicit_state_path_wins() {
        // Arrange
        let builder = builder().state_path("book.state.json");

        // Act
        let config = builder.build();

        // Assert
        assert_eq!(
            config
                .ok()
                .map(|config| config.state_path.to_string_lossy().into_owned()),
            Some("book.state.json".to_owned())
        );
    }

    #[test]
    fn output_defaults_to_markdown_and_code_is_copied() {
        // Arrange
        let builder = builder();

        // Act
        let config = builder.build();

        // Assert
        let config = match config {
            Ok(config) => config,
            Err(error) => panic!("config must build: {error}"),
        };
        assert_eq!(config.output_format, OutputFormat::Markdown);
        assert!(!config.translate_code);
        assert!(!config.skip_frontmatter);
    }
}
