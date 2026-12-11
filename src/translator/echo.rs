//! Offline translator used by `--dry-run` and by the tests.

use super::{TranslationFuture, TranslationRequest, Translator};

/// Marker put in front of every translated line.
pub const ECHO_MARKER: &str = "[ru]";

/// Translator that marks the text instead of translating it.
///
/// The output is deterministic and keeps the paragraph structure, so the whole
/// pipeline — chunking, resume, assembly, report — can be exercised without a
/// network connection and without an API key.
#[derive(Debug, Clone, Copy, Default)]
pub struct EchoTranslator;

impl Translator for EchoTranslator {
    fn name(&self) -> &'static str {
        "echo"
    }

    fn translate<'a>(&'a self, request: &'a TranslationRequest<'a>) -> TranslationFuture<'a> {
        let translated = echo_translate(request.source_text);
        Box::pin(async move { Ok(translated) })
    }
}

/// Prefixes every non-empty line with [`ECHO_MARKER`], keeping blank lines.
///
/// Empty lines stay empty because they separate paragraphs, and the assembler
/// depends on them.
///
/// # Examples
///
/// ```
/// use booktrans::translator::echo_translate;
///
/// assert_eq!(echo_translate("One.\n\nTwo."), "[ru] One.\n\n[ru] Two.");
/// assert_eq!(echo_translate(""), "");
/// ```
#[must_use]
pub fn echo_translate(text: &str) -> String {
    let mut translated = String::with_capacity(text.len() + text.len() / 8);
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            translated.push('\n');
        }
        if line.is_empty() {
            continue;
        }
        translated.push_str(ECHO_MARKER);
        translated.push(' ');
        translated.push_str(line);
    }
    translated
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_non_empty_line_is_marked() {
        // Arrange
        let text = "First line.\nSecond line.";

        // Act
        let translated = echo_translate(text);

        // Assert
        assert_eq!(translated, "[ru] First line.\n[ru] Second line.");
    }

    #[test]
    fn blank_lines_are_preserved_between_paragraphs() {
        // Arrange
        let text = "One.\n\nTwo.\n\n\nThree.";

        // Act
        let translated = echo_translate(text);

        // Assert
        assert_eq!(translated, "[ru] One.\n\n[ru] Two.\n\n\n[ru] Three.");
    }

    #[test]
    fn empty_text_stays_empty() {
        // Arrange
        let text = "";

        // Act
        let translated = echo_translate(text);

        // Assert
        assert_eq!(translated.len(), 0);
    }

    #[tokio::test]
    async fn translator_returns_the_marked_chunk() {
        // Arrange
        let translator = EchoTranslator;
        let request = TranslationRequest {
            chunk_index: 0,
            system_prompt: "system",
            source_text: "Hello.",
        };

        // Act
        let translated = translator.translate(&request).await;

        // Assert
        assert_eq!(translated.ok(), Some("[ru] Hello.".to_owned()));
        assert_eq!(translator.name(), "echo");
    }
}
