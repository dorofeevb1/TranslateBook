//! Backend for every API that speaks the `OpenAI` `/chat/completions` protocol:
//! `OpenAI`, `OpenRouter`, `DeepSeek`, `vLLM`, `Ollama` and the rest.
//!
//! Retries live here: a chunk is retried with exponential backoff while the
//! error is retryable and the retry budget is not spent.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use super::{TranslationFuture, TranslationRequest, Translator};
use crate::error::Error;

/// Default per-request timeout.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

/// Default first backoff delay.
const DEFAULT_RETRY_BASE_DELAY: Duration = Duration::from_millis(500);

/// Default ceiling for the backoff delay.
const DEFAULT_RETRY_MAX_DELAY: Duration = Duration::from_secs(30);

/// Characters of a failed response body kept in the error.
const ERROR_BODY_CHARS: usize = 300;

/// Upper bound on the backoff exponent; `2^6` is the last doubling that matters.
const MAX_BACKOFF_SHIFT: u32 = 6;

/// Connection settings for an OpenAI-compatible endpoint.
#[derive(Clone)]
#[non_exhaustive]
pub struct OpenAiConfig {
    /// Base URL, for example `https://api.openai.com/v1`. `/chat/completions`
    /// is appended to it.
    pub base_url: String,
    /// Model name sent in the request body.
    pub model: String,
    /// Bearer token; never logged.
    pub api_key: String,
    /// Per-request timeout.
    pub timeout: Duration,
    /// Sampling temperature; `0.0` keeps the output close to deterministic.
    pub temperature: f32,
    /// Extra attempts after the first failure.
    pub max_retries: u32,
    /// First backoff delay; each retry doubles it.
    pub retry_base_delay: Duration,
    /// Ceiling for a single backoff delay.
    pub retry_max_delay: Duration,
    /// Optional reasoning effort forwarded as `reasoning_effort`.
    ///
    /// Reasoning models spend most of their time and tokens on hidden thoughts;
    /// "none" turns that off, which is what plain translation wants.
    pub reasoning_effort: Option<String>,
}

impl OpenAiConfig {
    /// Builds a configuration with a two-minute timeout and 500 ms backoff.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::translator::OpenAiConfig;
    ///
    /// let config = OpenAiConfig::new("https://api.openai.com/v1", "gpt-4o-mini", "sk-test");
    /// assert_eq!(config.max_retries, 0);
    /// assert_eq!(config.retry_base_delay.as_millis(), 500);
    /// ```
    #[must_use]
    pub fn new(
        base_url: impl Into<String>,
        model: impl Into<String>,
        api_key: impl Into<String>,
    ) -> Self {
        Self {
            base_url: base_url.into(),
            model: model.into(),
            api_key: api_key.into(),
            timeout: DEFAULT_TIMEOUT,
            temperature: 0.0,
            max_retries: 0,
            retry_base_delay: DEFAULT_RETRY_BASE_DELAY,
            retry_max_delay: DEFAULT_RETRY_MAX_DELAY,
            reasoning_effort: None,
        }
    }

    /// Sets the sampling temperature.
    #[must_use]
    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = temperature;
        self
    }

    /// Sets `reasoning_effort`; `None` leaves the provider default.
    #[must_use]
    pub fn with_reasoning_effort(mut self, effort: Option<String>) -> Self {
        self.reasoning_effort = effort;
        self
    }

    /// Sets how many times a retryable failure is retried.
    #[must_use]
    pub fn with_max_retries(mut self, retries: u32) -> Self {
        self.max_retries = retries;
        self
    }

    /// Sets the per-request timeout.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

impl std::fmt::Debug for OpenAiConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiConfig")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_key", &"<redacted>")
            .field("timeout", &self.timeout)
            .field("temperature", &self.temperature)
            .field("max_retries", &self.max_retries)
            .field("retry_base_delay", &self.retry_base_delay)
            .field("retry_max_delay", &self.retry_max_delay)
            .field("reasoning_effort", &self.reasoning_effort)
            .finish_non_exhaustive()
    }
}

/// Translator that posts one chat-completions request per chunk.
#[derive(Clone)]
pub struct OpenAiCompatTranslator {
    client: reqwest::Client,
    endpoint: String,
    model: String,
    api_key: String,
    temperature: f32,
    max_retries: u32,
    retry_base_delay: Duration,
    retry_max_delay: Duration,
    reasoning_effort: Option<String>,
}

impl OpenAiCompatTranslator {
    /// Builds the HTTP client and the endpoint URL.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidBaseUrl`] when the base URL is blank and
    /// [`Error::Http`] when the HTTP client cannot be built.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::Translator;
    /// use booktrans::translator::{OpenAiCompatTranslator, OpenAiConfig};
    ///
    /// let config = OpenAiConfig::new("https://api.openai.com/v1/", "gpt-4o-mini", "sk-test");
    /// let translator = OpenAiCompatTranslator::new(config)?;
    /// assert_eq!(translator.name(), "openai_compat");
    /// # Ok::<(), booktrans::error::Error>(())
    /// ```
    pub fn new(config: OpenAiConfig) -> Result<Self, Error> {
        let base_url = config.base_url.trim();
        if base_url.is_empty() {
            return Err(Error::InvalidBaseUrl {
                url: config.base_url,
            });
        }
        let endpoint = format!("{}/chat/completions", base_url.trim_end_matches('/'));
        let client = reqwest::Client::builder()
            .timeout(config.timeout)
            .build()
            .map_err(|source| Error::Http {
                url: endpoint.clone(),
                source,
            })?;
        Ok(Self {
            client,
            endpoint,
            model: config.model,
            api_key: config.api_key,
            temperature: config.temperature,
            max_retries: config.max_retries,
            retry_base_delay: config.retry_base_delay,
            retry_max_delay: config.retry_max_delay,
            reasoning_effort: config.reasoning_effort,
        })
    }

    /// Returns the delay before retry number `attempt`, measured from zero.
    fn backoff(&self, attempt: u32) -> Duration {
        let shift = attempt.min(MAX_BACKOFF_SHIFT);
        let multiplier = u32::try_from(1_u64 << shift).unwrap_or(u32::MAX);
        self.retry_base_delay
            .saturating_mul(multiplier)
            .min(self.retry_max_delay)
    }

    async fn translate_with_retry(
        &self,
        request: &TranslationRequest<'_>,
    ) -> Result<String, Error> {
        let mut attempt = 0_u32;
        loop {
            match self.send(request).await {
                Ok(translated) => return Ok(translated),
                Err(error) => {
                    if !error.is_retryable() || attempt >= self.max_retries {
                        return Err(error);
                    }
                    let delay = error
                        .retry_after()
                        .unwrap_or_else(|| self.backoff(attempt))
                        .min(self.retry_max_delay);
                    let delay_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX);
                    warn!(
                        chunk = request.chunk_index,
                        attempt = attempt + 1,
                        delay_ms,
                        %error,
                        "translation request failed, retrying"
                    );
                    tokio::time::sleep(delay).await;
                    attempt += 1;
                }
            }
        }
    }

    async fn send(&self, request: &TranslationRequest<'_>) -> Result<String, Error> {
        let body = ChatRequest {
            model: &self.model,
            messages: [
                ChatMessage {
                    role: "system",
                    content: request.system_prompt,
                },
                ChatMessage {
                    role: "user",
                    content: request.source_text,
                },
            ],
            temperature: self.temperature,
            stream: false,
            reasoning_effort: self.reasoning_effort.as_deref(),
        };
        debug!(
            chunk = request.chunk_index,
            endpoint = %self.endpoint,
            bytes = request.source_text.len(),
            "sending chunk"
        );

        let response = self
            .client
            .post(&self.endpoint)
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .map_err(|source| Error::Http {
                url: self.endpoint.clone(),
                source,
            })?;

        let status = response.status();
        if !status.is_success() {
            let retry_after_secs = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.trim().parse::<u64>().ok());
            let body_text = response.text().await.unwrap_or_default();
            return Err(Error::ApiStatus {
                status: status.as_u16(),
                chunk: request.chunk_index,
                body: truncate(&body_text, ERROR_BODY_CHARS),
                retry_after_secs,
            });
        }

        let decoded: ChatResponse =
            response
                .json()
                .await
                .map_err(|source| Error::ResponseDecode {
                    chunk: request.chunk_index,
                    source,
                })?;
        let choice = decoded
            .choices
            .into_iter()
            .next()
            .ok_or(Error::EmptyChoices {
                chunk: request.chunk_index,
            })?;
        let content = choice.message.content.ok_or(Error::EmptyText {
            chunk: request.chunk_index,
        })?;
        let translated = content.trim();
        if translated.is_empty() {
            return Err(Error::EmptyText {
                chunk: request.chunk_index,
            });
        }
        Ok(translated.to_owned())
    }
}

impl std::fmt::Debug for OpenAiCompatTranslator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiCompatTranslator")
            .field("endpoint", &self.endpoint)
            .field("model", &self.model)
            .field("api_key", &"<redacted>")
            .field("temperature", &self.temperature)
            .field("max_retries", &self.max_retries)
            .field("retry_base_delay", &self.retry_base_delay)
            .field("retry_max_delay", &self.retry_max_delay)
            .finish_non_exhaustive()
    }
}

impl Translator for OpenAiCompatTranslator {
    fn name(&self) -> &'static str {
        "openai_compat"
    }

    fn translate<'a>(&'a self, request: &'a TranslationRequest<'a>) -> TranslationFuture<'a> {
        Box::pin(self.translate_with_retry(request))
    }
}

/// Keeps the first `limit` characters of a response body.
fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut truncated: String = text.chars().take(limit).collect();
    truncated.push('…');
    truncated
}

/// Request body of `/chat/completions`.
#[derive(Debug, Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: [ChatMessage<'a>; 2],
    temperature: f32,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'a str>,
}

/// One message in the request body.
#[derive(Debug, Serialize)]
struct ChatMessage<'a> {
    role: &'a str,
    content: &'a str,
}

/// Response body of `/chat/completions`.
#[derive(Debug, Deserialize)]
struct ChatResponse {
    choices: Vec<ChatChoice>,
}

/// One completion in the response.
#[derive(Debug, Deserialize)]
struct ChatChoice {
    message: ChatMessageOut,
}

/// Assistant message in the response.
#[derive(Debug, Deserialize)]
struct ChatMessageOut {
    content: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn translator(config: OpenAiConfig) -> OpenAiCompatTranslator {
        match OpenAiCompatTranslator::new(config) {
            Ok(translator) => translator,
            Err(error) => panic!("translator must build: {error}"),
        }
    }

    #[test]
    fn endpoint_is_built_with_a_single_slash() {
        // Arrange
        let config = OpenAiConfig::new("https://api.openai.com/v1/", "m", "k");

        // Act
        let translator = translator(config);

        // Assert
        assert_eq!(
            translator.endpoint,
            "https://api.openai.com/v1/chat/completions"
        );
    }

    #[test]
    fn blank_base_url_is_rejected() {
        // Arrange
        let config = OpenAiConfig::new("   ", "m", "k");

        // Act
        let error = OpenAiCompatTranslator::new(config).err();

        // Assert
        assert_eq!(
            error.map(|error| error.to_string()),
            Some("invalid base url `   `".to_owned())
        );
    }

    #[test]
    fn backoff_doubles_and_stops_at_the_ceiling() {
        // Arrange
        let config = OpenAiConfig::new("http://localhost:11434/v1", "m", "k").with_max_retries(5);
        let translator = translator(config);

        // Act
        let delays: Vec<u128> = (0..6)
            .map(|attempt| translator.backoff(attempt).as_millis())
            .collect();

        // Assert
        assert_eq!(delays, [500, 1000, 2000, 4000, 8000, 16_000]);
    }

    #[test]
    fn backoff_is_capped_by_the_maximum() {
        // Arrange
        let config = OpenAiConfig::new("http://localhost:11434/v1", "m", "k");
        let translator = translator(config);

        // Act
        let delay = translator.backoff(20);

        // Assert
        assert_eq!(delay, DEFAULT_RETRY_MAX_DELAY);
    }

    #[test]
    fn truncate_keeps_the_limit_and_marks_the_cut() {
        // Arrange
        let text = "abcdefghij";

        // Act
        let short = truncate(text, 10);
        let cut = truncate(text, 4);

        // Assert
        assert_eq!(short, "abcdefghij");
        assert_eq!(cut, "abcd…");
    }

    #[test]
    fn name_is_openai_compat() {
        // Arrange
        let config = OpenAiConfig::new("http://localhost:11434/v1", "m", "k");

        // Act
        let translator = translator(config);

        // Assert
        assert_eq!(translator.name(), "openai_compat");
    }

    #[test]
    fn debug_output_redacts_the_api_key() {
        // Arrange
        let config = OpenAiConfig::new("http://localhost:11434/v1", "m", "sk-secret-key");
        let translator = translator(config);

        // Act
        let debug = format!("{translator:?}");

        // Assert
        assert!(debug.contains("OpenAiCompatTranslator"));
        assert!(!debug.contains("sk-secret-key"));
    }
}
