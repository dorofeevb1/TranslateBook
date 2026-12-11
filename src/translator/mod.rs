//! Translation backends.
//!
//! The pipeline talks to [`Translator`] only, so a new provider is one
//! implementation away. Two are shipped: [`EchoTranslator`] for offline runs and
//! tests, and [`OpenAiCompatTranslator`] for every API that speaks the
//! `/chat/completions` protocol.

mod echo;
mod openai;

pub use echo::{EchoTranslator, echo_translate};
pub use openai::{OpenAiCompatTranslator, OpenAiConfig};

use std::future::Future;
use std::pin::Pin;

use crate::error::Error;

/// Future returned by [`Translator::translate`].
///
/// The future is boxed because the pipeline picks the backend at run time and
/// therefore needs a dyn-compatible trait; native `async fn` in a trait is not
/// dyn-compatible.
pub type TranslationFuture<'a> = Pin<Box<dyn Future<Output = Result<String, Error>> + Send + 'a>>;

/// One translation request.
#[derive(Debug, Clone, Copy)]
pub struct TranslationRequest<'a> {
    /// Chunk index, used in errors and logs.
    pub chunk_index: usize,
    /// System prompt shared by every request of the run.
    pub system_prompt: &'a str,
    /// Text of the chunk.
    pub source_text: &'a str,
}

/// A translation backend.
///
/// Implementations must be safe to share between tasks: the pipeline calls
/// [`Translator::translate`] concurrently from several futures.
pub trait Translator: Send + Sync {
    /// Name shown in logs and stored in the report.
    fn name(&self) -> &'static str;

    /// Translates one chunk.
    ///
    /// The returned text must keep the blank lines between paragraphs of the
    /// chunk: they are how [`crate::assembler::assemble`] recovers the
    /// structure. Both borrows share one lifetime because the returned future
    /// borrows the translator and the request together.
    fn translate<'a>(&'a self, request: &'a TranslationRequest<'a>) -> TranslationFuture<'a>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_is_copy_and_borrows_its_text() {
        // Arrange
        let system = String::from("system");
        let source = String::from("text");
        let request = TranslationRequest {
            chunk_index: 3,
            system_prompt: &system,
            source_text: &source,
        };

        // Act
        let copy = request;

        // Assert
        assert_eq!(copy.chunk_index, 3);
        assert_eq!(copy.source_text, "text");
    }
}
