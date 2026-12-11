//! Local web UI for the translator: discovery of book files, a sequential job
//! queue, and progress read from the state files the pipelines already write.
//!
//! The module is `std`-only except for JSON serialization, so the queue logic
//! and the progress parser are covered by unit tests; the HTTP server lives in
//! `src/bin/booktrans_ui.rs`.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::Serialize;

/// Extensions the translator accepts.
const BOOK_EXTENSIONS: [&str; 4] = ["epub", "pdf", "md", "txt"];

/// One book file found on disk.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct BookFile {
    /// Absolute path.
    pub path: String,
    /// File name shown in the list.
    pub name: String,
    /// Lowercase extension.
    pub kind: String,
    /// Size in bytes.
    pub size: u64,
    /// Modification time in seconds since the Unix epoch, when available.
    pub modified: u64,
}

/// What a queued job is doing right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JobState {
    /// Waiting for its turn.
    Pending,
    /// Being translated.
    Running,
    /// Finished successfully.
    Done,
    /// Stopped with an error.
    Failed,
}

/// One queued book.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// Position in the queue, starting at zero.
    pub id: usize,
    /// Source document.
    pub input: PathBuf,
    /// Where the translation goes.
    pub output: PathBuf,
    /// Current state.
    pub state: JobState,
    /// Human-readable detail: error text or the output path.
    pub message: String,
}

impl Job {
    /// Creates a pending job for `input`, writing next to `output_dir`.
    #[must_use]
    pub fn new(id: usize, input: impl Into<PathBuf>, output_dir: &Path) -> Self {
        let input = input.into();
        Self {
            id,
            output: output_path(&input, output_dir),
            input,
            state: JobState::Pending,
            message: String::new(),
        }
    }
}

/// Picks the output path for a source document.
///
/// An EPUB stays an EPUB; everything else becomes Markdown, because a PDF has no
/// structure to rebuild.
#[must_use]
pub fn output_path(input: &Path, output_dir: &Path) -> PathBuf {
    let stem = input.file_stem().map_or_else(
        || "book".to_owned(),
        |stem| stem.to_string_lossy().into_owned(),
    );
    let extension = if is_epub(input) { "ru.epub" } else { "ru.md" };
    output_dir.join(format!("{stem}.{extension}"))
}

/// Returns `true` when the path ends with `.epub`, ignoring case.
#[must_use]
pub fn is_epub(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("epub"))
}

/// Returns the lowercase extension of a supported book, if any.
#[must_use]
pub fn book_kind(path: &Path) -> Option<String> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    BOOK_EXTENSIONS
        .contains(&extension.as_str())
        .then_some(extension)
}

/// Lists book files under `root`, up to `depth` directories deep.
///
/// The walk skips hidden entries, `node_modules`, and archives inside archives so
/// a Telegram cache folder does not turn into thousands of rows.
///
/// # Errors
///
/// Returns the I/O error when `root` itself cannot be read.
pub fn list_books(root: &Path, depth: usize) -> std::io::Result<Vec<BookFile>> {
    let mut found = Vec::new();
    walk(root, depth, &mut found)?;
    found.sort_by(|left, right| left.name.to_lowercase().cmp(&right.name.to_lowercase()));
    Ok(found)
}

/// Recursive part of [`list_books`].
fn walk(dir: &Path, depth: usize, found: &mut Vec<BookFile>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_dir() {
            if depth > 0 && name != "node_modules" {
                // A nested folder is best effort: an unreadable one must not hide
                // the books that are readable.
                let _ = walk(&path, depth - 1, found);
            }
            continue;
        }
        let Some(kind) = book_kind(&path) else {
            continue;
        };
        found.push(BookFile {
            path: path.display().to_string(),
            name,
            kind,
            size: metadata.len(),
            modified: metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_secs()),
        });
    }
    Ok(())
}

/// Progress of one job, read from the state file the pipeline writes.
///
/// The pipeline records a translation after every finished chunk, so counting
/// the entries gives a live percentage without instrumenting the pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Progress {
    /// Chunks translated so far.
    pub done: usize,
    /// Chunks in the document.
    pub total: usize,
}

/// Reads progress for `output`, returning `None` before the first chunk is done.
#[must_use]
pub fn progress_for(output: &Path) -> Option<Progress> {
    let mut name = output.as_os_str().to_os_string();
    name.push(".state.json");
    let text = std::fs::read_to_string(PathBuf::from(name)).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let total = value.get("total_chunks")?.as_u64()?;
    let done = value.get("translations")?.as_object()?.len();
    Some(Progress {
        done,
        total: usize::try_from(total).unwrap_or(usize::MAX),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epub_output_keeps_its_format() {
        // Arrange
        let input = Path::new("C:/books/programming.rust.epub");
        let dir = Path::new("C:/out");

        // Act
        let output = output_path(input, dir);

        // Assert
        assert_eq!(output, dir.join("programming.rust.ru.epub"));
    }

    #[test]
    fn pdf_output_becomes_markdown() {
        // Arrange
        let input = Path::new("C:/books/distributed systems.PDF");
        let dir = Path::new("C:/out");

        // Act
        let output = output_path(input, dir);

        // Assert
        assert_eq!(output, dir.join("distributed systems.ru.md"));
    }

    #[test]
    fn book_kind_ignores_case_and_rejects_other_files() {
        // Arrange
        let epub = Path::new("Book.EPUB");
        let image = Path::new("cover.png");

        // Act + Assert
        assert_eq!(book_kind(epub).as_deref(), Some("epub"));
        assert_eq!(book_kind(image), None);
    }

    #[test]
    fn list_books_finds_supported_files_and_skips_hidden_ones() {
        // Arrange
        let root = std::env::temp_dir().join("booktrans-ui-list");
        let nested = root.join("nested");
        std::fs::create_dir_all(&nested).expect("temp dir");
        std::fs::write(root.join("a.epub"), b"x").expect("write");
        std::fs::write(nested.join("b.md"), b"x").expect("write");
        std::fs::write(root.join(".hidden.epub"), b"x").expect("write");
        std::fs::write(root.join("cover.png"), b"x").expect("write");

        // Act
        let books = list_books(&root, 2).expect("listing works");

        // Assert
        let names: Vec<&str> = books.iter().map(|book| book.name.as_str()).collect();
        assert_eq!(names, ["a.epub", "b.md"]);
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn progress_is_absent_without_a_state_file() {
        // Arrange
        let output = std::env::temp_dir().join("booktrans-ui-missing.ru.md");

        // Act + Assert
        assert_eq!(progress_for(&output), None);
    }

    #[test]
    fn progress_counts_state_entries() {
        // Arrange
        let output = std::env::temp_dir().join("booktrans-ui-progress.ru.md");
        let mut name = output.as_os_str().to_os_string();
        name.push(".state.json");
        let state = PathBuf::from(name);
        std::fs::write(
            &state,
            r#"{"version":1,"document":"x","total_chunks":10,"translations":{"0":"a","1":"b"}}"#,
        )
        .expect("write state");

        // Act
        let progress = progress_for(&output);

        // Assert
        assert_eq!(progress, Some(Progress { done: 2, total: 10 }));
        std::fs::remove_file(&state).expect("cleanup");
    }

    #[test]
    fn jobs_are_pending_and_point_at_the_output_directory() {
        // Arrange
        let dir = Path::new("C:/out");

        // Act
        let job = Job::new(3, "C:/books/a.pdf", dir);

        // Assert
        assert_eq!(job.id, 3);
        assert_eq!(job.state, JobState::Pending);
        assert_eq!(job.output, dir.join("a.ru.md"));
    }
}
