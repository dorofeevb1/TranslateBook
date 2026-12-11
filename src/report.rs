//! JSON report written next to the translated document.

use serde::{Deserialize, Serialize};

use crate::error::Error;

/// One chunk that produced no translation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkFailure {
    /// Chunk index.
    pub chunk: usize,
    /// Reason reported by the backend.
    pub message: String,
}

/// Machine-readable summary of one run.
///
/// The report is written even when the run fails, so a failed batch can be
/// inspected without reading the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct Report {
    /// Source document path.
    pub input: String,
    /// Translated document path.
    pub output: String,
    /// Source format: `txt`, `md`, `epub`, or `pdf`.
    pub source_format: String,
    /// Output format: `md` or `txt`.
    pub output_format: String,
    /// Source language tag.
    pub source_language: String,
    /// Target language tag.
    pub target_language: String,
    /// Backend name, `echo` or `openai_compat`.
    pub backend: String,
    /// Model name sent to the API.
    pub model: String,
    /// Number of sections (chapters) in the source document.
    pub sections: usize,
    /// Number of blocks in the source document.
    pub blocks: usize,
    /// Number of code blocks left untranslated.
    pub code_blocks_skipped: usize,
    /// Number of chunks.
    pub chunks_total: usize,
    /// Number of chunks translated by this run.
    pub chunks_translated: usize,
    /// Number of chunks taken from the progress file.
    pub chunks_reused: usize,
    /// Number of chunks that failed.
    pub chunks_failed: usize,
    /// Number of chunks cut at a word boundary because a sentence was too long.
    pub chunks_hard_split: usize,
    /// Characters in the source document.
    pub source_chars: usize,
    /// Characters in the translated document.
    pub translated_chars: usize,
    /// Wall-clock duration in milliseconds.
    pub elapsed_ms: u64,
    /// Failures, one entry per chunk.
    pub errors: Vec<ChunkFailure>,
}

impl Report {
    /// Serializes the report as pretty-printed JSON.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ReportSerialization`] when the value cannot be encoded,
    /// which would indicate a bug in this crate rather than bad input.
    pub fn to_json(&self) -> Result<String, Error> {
        serde_json::to_string_pretty(self).map_err(|source| Error::ReportSerialization { source })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> Report {
        Report {
            input: "book.md".to_owned(),
            output: "book.ru.md".to_owned(),
            source_format: "md".to_owned(),
            output_format: "md".to_owned(),
            source_language: "en".to_owned(),
            target_language: "ru".to_owned(),
            backend: "echo".to_owned(),
            model: "gpt-4o-mini".to_owned(),
            sections: 1,
            blocks: 3,
            code_blocks_skipped: 2,
            chunks_total: 2,
            chunks_translated: 1,
            chunks_reused: 1,
            chunks_failed: 0,
            chunks_hard_split: 0,
            source_chars: 120,
            translated_chars: 130,
            elapsed_ms: 15,
            errors: Vec::new(),
        }
    }

    #[test]
    fn report_serializes_with_snake_case_keys() {
        // Arrange
        let report = report();

        // Act
        let json = report.to_json();

        // Assert
        let json = match json {
            Ok(json) => json,
            Err(error) => panic!("report must serialize: {error}"),
        };
        assert!(json.contains("\"chunks_total\": 2"));
        assert!(json.contains("\"source_chars\": 120"));
        assert!(json.contains("\"chunks_hard_split\": 0"));
    }

    #[test]
    fn failures_are_serialized_as_an_array() {
        // Arrange
        let mut report = report();
        report.errors.push(ChunkFailure {
            chunk: 1,
            message: "timeout".to_owned(),
        });

        // Act
        let json = report.to_json();

        // Assert
        let json = match json {
            Ok(json) => json,
            Err(error) => panic!("report must serialize: {error}"),
        };
        assert!(json.contains("\"chunk\": 1"));
        assert!(json.contains("\"message\": \"timeout\""));
    }
}
