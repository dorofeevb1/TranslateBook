//! Crash-safe progress file that makes `--resume` work.
//!
//! The file is written after every finished chunk, so a killed run loses at
//! most the requests that were in flight. It is replaced atomically: a
//! temporary file is written first and renamed over the old one, so a crash
//! never leaves a half-written JSON document behind.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::Error;

/// Version of the on-disk format.
pub const FORMAT_VERSION: u32 = 1;

/// Progress of one run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Progress {
    /// On-disk format version.
    pub version: u32,
    /// Fingerprint of the source document: its path and character count.
    pub document: String,
    /// Number of chunks in the document.
    pub total_chunks: usize,
    /// Finished translations keyed by chunk index.
    #[serde(default)]
    pub translations: BTreeMap<usize, String>,
}

impl Progress {
    /// Starts an empty progress record.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::state::Progress;
    ///
    /// let progress = Progress::new("book.md#42", 3);
    /// assert_eq!(progress.total_chunks, 3);
    /// assert!(progress.completed().is_empty());
    /// ```
    #[must_use]
    pub fn new(document: impl Into<String>, total_chunks: usize) -> Self {
        Self {
            version: FORMAT_VERSION,
            document: document.into(),
            total_chunks,
            translations: BTreeMap::new(),
        }
    }

    /// Returns the indices that already have a translation, ascending.
    ///
    /// Indices outside the document are kept: [`crate::resume::plan`] filters
    /// them, and dropping data from a corrupt file would hide the problem.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::state::Progress;
    ///
    /// let mut progress = Progress::new("book.md#42", 2);
    /// progress.record(1, "перевод".to_owned());
    /// assert_eq!(progress.completed().into_iter().collect::<Vec<_>>(), [1]);
    /// ```
    #[must_use]
    pub fn completed(&self) -> BTreeSet<usize> {
        self.translations.keys().copied().collect()
    }

    /// Stores the translation of one chunk.
    ///
    /// Recording the same index twice overwrites it, which is what a retried
    /// chunk needs.
    pub fn record(&mut self, chunk: usize, translation: String) {
        self.translations.insert(chunk, translation);
    }

    /// Returns `true` when every chunk has a translation.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::state::Progress;
    ///
    /// let mut progress = Progress::new("book.md#42", 1);
    /// assert!(!progress.is_complete());
    /// progress.record(0, "перевод".to_owned());
    /// assert!(progress.is_complete());
    /// ```
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.translations.len() == self.total_chunks
    }

    /// Loads the progress file, or returns `None` when it does not exist.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ProgressIo`] when the file exists but cannot be read,
    /// [`Error::ProgressParse`] when it is not valid JSON, and
    /// [`Error::ProgressVersion`] or [`Error::ProgressMismatch`] when it belongs
    /// to another format version or another document.
    pub async fn load(
        path: &Path,
        document: &str,
        total_chunks: usize,
    ) -> Result<Option<Self>, Error> {
        let bytes = match tokio::fs::read(path).await {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(Error::ProgressIo {
                    path: path.display().to_string(),
                    source,
                });
            }
        };
        let progress: Self =
            serde_json::from_slice(&bytes).map_err(|source| Error::ProgressParse {
                path: path.display().to_string(),
                source,
            })?;
        if progress.version != FORMAT_VERSION {
            return Err(Error::ProgressVersion {
                found: progress.version,
                expected: FORMAT_VERSION,
            });
        }
        if progress.document != document || progress.total_chunks != total_chunks {
            return Err(Error::ProgressMismatch {
                path: path.display().to_string(),
            });
        }
        Ok(Some(progress))
    }

    /// Writes the progress file atomically.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ProgressSerialization`] when the record cannot be
    /// encoded, and [`Error::ProgressIo`] when the temporary file cannot be
    /// written or renamed over the old one.
    pub async fn save(&self, path: &Path) -> Result<(), Error> {
        let json =
            serde_json::to_vec_pretty(self).map_err(|source| Error::ProgressSerialization {
                path: path.display().to_string(),
                source,
            })?;
        let temporary = temporary_path(path);
        tokio::fs::write(&temporary, &json)
            .await
            .map_err(|source| Error::ProgressIo {
                path: temporary.display().to_string(),
                source,
            })?;
        if let Err(source) = tokio::fs::rename(&temporary, path).await {
            // The temporary file is useless once the rename failed. Removing it
            // is best effort: a failure here must not hide the rename error.
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(Error::ProgressIo {
                path: path.display().to_string(),
                source,
            });
        }
        Ok(())
    }
}

/// Returns `path` with a `.tmp` suffix, in the same directory.
fn temporary_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".tmp");
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "booktrans-state-{}-{name}.json",
            std::process::id()
        ));
        path
    }

    #[tokio::test]
    async fn missing_file_loads_as_none() {
        // Arrange
        let path = temp_path("missing");
        let _ = std::fs::remove_file(&path);

        // Act
        let loaded = Progress::load(&path, "book.md#10", 1).await;

        // Assert
        assert_eq!(loaded.ok().flatten(), None);
    }

    #[tokio::test]
    async fn saved_progress_round_trips() {
        // Arrange
        let path = temp_path("round-trip");
        let mut progress = Progress::new("book.md#10", 2);
        progress.record(0, "первый".to_owned());
        progress.record(1, "второй".to_owned());

        // Act
        let saved = progress.save(&path).await;
        let loaded = Progress::load(&path, "book.md#10", 2).await;
        let _ = std::fs::remove_file(&path);

        // Assert
        assert!(saved.is_ok());
        assert_eq!(loaded.ok().flatten(), Some(progress));
    }

    #[tokio::test]
    async fn progress_for_another_document_is_rejected() {
        // Arrange
        let path = temp_path("mismatch");
        let progress = Progress::new("book.md#10", 2);
        let saved = progress.save(&path).await;

        // Act
        let loaded = Progress::load(&path, "other.md#10", 2).await;
        let _ = std::fs::remove_file(&path);

        // Assert
        assert!(saved.is_ok());
        assert_eq!(
            loaded.err().map(|error| error.to_string()),
            Some(format!(
                "progress file {} belongs to another document",
                path.display()
            ))
        );
    }

    #[test]
    fn complete_flag_needs_every_chunk() {
        // Arrange
        let mut progress = Progress::new("book.md#10", 2);

        // Act + Assert
        assert!(!progress.is_complete());
        progress.record(0, "один".to_owned());
        assert!(!progress.is_complete());
        progress.record(1, "два".to_owned());
        assert!(progress.is_complete());
    }

    #[tokio::test]
    async fn temporary_file_does_not_survive_a_successful_save() {
        // Arrange
        let path = temp_path("no-temp");
        let progress = Progress::new("book.md#10", 1);

        // Act
        let saved = progress.save(&path).await;
        let leftover = temporary_path(&path).exists();
        let _ = std::fs::remove_file(&path);

        // Assert
        assert!(saved.is_ok());
        assert!(!leftover);
    }
}
