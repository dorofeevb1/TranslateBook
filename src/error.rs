//! Crate-wide error type.
//!
//! The library exposes typed errors so a caller can match on the failure; the
//! binary converts them into an application error and adds context once.

use std::time::Duration;

use thiserror::Error;

/// Every failure the crate reports to its caller.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum Error {
    /// The source document could not be read.
    #[error("failed to read {path}")]
    ReadInput {
        /// Path that could not be read.
        path: String,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The translated document or the report could not be written.
    #[error("failed to write {path}")]
    WriteOutput {
        /// Path that could not be written.
        path: String,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The progress file could not be read, written, or renamed.
    #[error("failed to access progress file {path}")]
    ProgressIo {
        /// Progress file path.
        path: String,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The progress file does not contain valid JSON.
    #[error("failed to parse progress file {path}")]
    ProgressParse {
        /// Progress file path.
        path: String,
        /// Underlying JSON error.
        #[source]
        source: serde_json::Error,
    },
    /// The progress file could not be serialized.
    #[error("failed to serialize progress file {path}")]
    ProgressSerialization {
        /// Progress file path.
        path: String,
        /// Underlying JSON error.
        #[source]
        source: serde_json::Error,
    },
    /// The progress file was written by a newer, incompatible version.
    #[error("progress file version {found} is not supported, expected {expected}")]
    ProgressVersion {
        /// Version found in the file.
        found: u32,
        /// Version this build writes and understands.
        expected: u32,
    },
    /// The progress file belongs to a different document.
    #[error("progress file {path} belongs to another document")]
    ProgressMismatch {
        /// Progress file path.
        path: String,
    },
    /// No API key was found in the environment.
    #[error("api key is missing, set {names}")]
    MissingApiKey {
        /// Environment variables that were checked.
        names: &'static str,
    },
    /// The base URL is empty.
    #[error("invalid base url `{url}`")]
    InvalidBaseUrl {
        /// The rejected URL.
        url: String,
    },
    /// The HTTP request failed before a response was read.
    #[error("http request to {url} failed")]
    Http {
        /// Request URL.
        url: String,
        /// Transport error.
        #[source]
        source: reqwest::Error,
    },
    /// The API answered with a non-success status.
    #[error("api returned status {status} for chunk {chunk}")]
    ApiStatus {
        /// HTTP status code.
        status: u16,
        /// Chunk index.
        chunk: usize,
        /// First characters of the response body, for diagnosis.
        body: String,
        /// `Retry-After` value in seconds, when the provider sent one.
        retry_after_secs: Option<u64>,
    },
    /// The response body did not match the chat-completions schema.
    #[error("failed to decode the api response for chunk {chunk}")]
    ResponseDecode {
        /// Chunk index.
        chunk: usize,
        /// Decoding error.
        #[source]
        source: reqwest::Error,
    },
    /// The response contains no choices at all.
    #[error("api response for chunk {chunk} has no choices")]
    EmptyChoices {
        /// Chunk index.
        chunk: usize,
    },
    /// The response contains no text in the first choice.
    #[error("api response for chunk {chunk} has no text")]
    EmptyText {
        /// Chunk index.
        chunk: usize,
    },
    /// A chunk is larger than the configured request limit.
    #[error("chunk {chunk} is {chars} characters, above the {limit} limit")]
    RequestTooLarge {
        /// Chunk index.
        chunk: usize,
        /// Chunk size in characters.
        chars: usize,
        /// Configured limit.
        limit: usize,
    },
    /// The document has no translatable text.
    #[error("the document has no translatable text")]
    EmptyDocument,
    /// The source document could not be turned into a book.
    #[error("failed to load the document")]
    Ingest(#[from] crate::ingest::IngestError),
    /// The blocking extraction task panicked or was cancelled.
    #[error("document extraction task failed")]
    TaskJoin {
        /// Join error from the runtime.
        #[source]
        source: tokio::task::JoinError,
    },
    /// The translated blocks do not rebuild the document.
    #[error("failed to render the document")]
    Render(#[from] crate::model::RenderError),
    /// Some chunks have no translation, so the document cannot be assembled.
    #[error("{missing} of {total} chunks are still untranslated")]
    Incomplete {
        /// Number of chunks without a translation.
        missing: usize,
        /// Total number of chunks.
        total: usize,
    },
    /// The glossary file is malformed.
    #[error("invalid glossary")]
    Glossary(#[from] crate::glossary::GlossaryError),
    /// The translated chunks do not rebuild the document.
    #[error("cannot assemble the translated document")]
    Assemble(#[from] crate::assembler::AssembleError),
    /// A required configuration value is blank.
    #[error("{field} must not be empty")]
    EmptyField {
        /// Name of the offending field.
        field: &'static str,
    },
    /// Input and output point at the same file.
    #[error("input and output both point at {path}")]
    SamePath {
        /// The shared path.
        path: String,
    },
    /// The report could not be serialized to JSON.
    #[error("failed to serialize the report")]
    ReportSerialization {
        /// Underlying JSON error.
        #[source]
        source: serde_json::Error,
    },
    /// The EPUB archive could not be opened.
    #[error("failed to open the epub archive {path}")]
    ArchiveRead {
        /// Archive path.
        path: String,
        /// Underlying ZIP error.
        #[source]
        source: zip::result::ZipError,
    },
    /// The rebuilt EPUB archive could not be written.
    #[error("failed to write the epub archive {path}")]
    ArchiveWrite {
        /// Archive path.
        path: String,
        /// Underlying ZIP error.
        #[source]
        source: zip::result::ZipError,
    },
    /// The EPUB package structure is invalid.
    #[error("invalid epub package: {detail}")]
    Package {
        /// What exactly is wrong.
        detail: String,
    },
}

impl Error {
    /// Returns `true` when the same request may succeed if it is retried.
    ///
    /// Rate limits, server-side failures, timeouts and connection errors are
    /// retryable; a malformed response or a rejected key is not, because a
    /// retry would fail the same way and only cost money.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::error::Error;
    ///
    /// let error = Error::EmptyDocument;
    /// assert!(!error.is_retryable());
    /// assert_eq!(error.to_string(), "the document has no translatable text");
    /// ```
    #[must_use]
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Http { source, .. } => {
                source.is_timeout() || source.is_connect() || source.is_request()
            }
            Self::ApiStatus { status, .. } => *status == 429 || (500..=599).contains(status),
            _ => false,
        }
    }

    /// Returns the delay the provider asked for, when it sent one.
    ///
    /// Only [`Error::ApiStatus`] carries the header; every other error leaves
    /// the delay to the caller's backoff policy.
    #[must_use]
    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::ApiStatus {
                retry_after_secs: Some(seconds),
                ..
            } => Some(Duration::from_secs(*seconds)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limit_and_server_errors_are_retryable() {
        // Arrange
        let rate_limited = Error::ApiStatus {
            status: 429,
            chunk: 0,
            body: String::new(),
            retry_after_secs: None,
        };
        let server_error = Error::ApiStatus {
            status: 503,
            chunk: 0,
            body: String::new(),
            retry_after_secs: None,
        };

        // Act + Assert
        assert!(rate_limited.is_retryable());
        assert!(server_error.is_retryable());
    }

    #[test]
    fn client_errors_are_not_retryable() {
        // Arrange
        let unauthorized = Error::ApiStatus {
            status: 401,
            chunk: 0,
            body: "invalid key".to_owned(),
            retry_after_secs: None,
        };

        // Act + Assert
        assert!(!unauthorized.is_retryable());
        assert_eq!(unauthorized.retry_after(), None);
    }

    #[test]
    fn retry_after_is_exposed_only_when_the_provider_sent_it() {
        // Arrange
        let with_header = Error::ApiStatus {
            status: 429,
            chunk: 7,
            body: String::new(),
            retry_after_secs: Some(5),
        };

        // Act
        let delay = with_header.retry_after();

        // Assert
        assert_eq!(delay, Some(Duration::from_secs(5)));
        assert_eq!(
            with_header.to_string(),
            "api returned status 429 for chunk 7"
        );
    }
}
