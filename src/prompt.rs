//! Prompt assembly: the system prompt with the glossary, and the per-chunk
//! user message.
//!
//! The module is `std`-only on purpose: it is verified on the Rust Playground
//! together with the chunker.

use crate::glossary::Glossary;

/// Instruction block shared by every request.
///
/// Kept as one constant so tests can compare against it and so the wording has
/// exactly one home. `{source}` and `{target}` are not format placeholders: the
/// text is assembled by [`build_system_prompt`], which appends the languages
/// and the glossary.
const RULES: &str = "Rules:\n\
1. Keep the paragraph structure: the same number of paragraphs and the same blank-line boundaries as in the source.\n\
2. Translate every sentence; do not skip, merge, or reorder sentences.\n\
3. Output the translation only: no comments, notes, prefaces, explanations, or the source text.\n\
4. Keep numbers, footnote markers, and proper names consistent with the original.\n\
5. Tokens like [[T0]] stand for inline code, images, and line breaks: copy them unchanged, in the same order.";

/// Builds the system prompt for one run.
///
/// `source` and `target` are language names or tags taken from the command
/// line (`en`, `Russian`); they are inserted verbatim. When `glossary` has
/// entries, they are appended as a `term = translation` list that the model is
/// told to follow exactly.
///
/// # Examples
///
/// ```
/// use booktrans::glossary::Glossary;
/// use booktrans::prompt::build_system_prompt;
///
/// let glossary = Glossary::parse("wand = палочка")?;
/// let prompt = build_system_prompt("en", "ru", &glossary);
///
/// assert!(prompt.contains("from en into ru"));
/// assert!(prompt.contains("- wand = палочка"));
/// assert!(prompt.contains("no comments"));
/// # Ok::<(), booktrans::glossary::GlossaryError>(())
/// ```
#[must_use]
pub fn build_system_prompt(source: &str, target: &str, glossary: &Glossary) -> String {
    let mut prompt = String::with_capacity(640 + glossary.len() * 32);
    prompt.push_str("You are a professional literary translator. Translate the text from ");
    prompt.push_str(source);
    prompt.push_str(" into ");
    prompt.push_str(target);
    prompt.push_str(". Preserve the author's style and the meaning, sentence by sentence.\n\n");
    prompt.push_str(RULES);
    prompt.push('\n');
    if !glossary.is_empty() {
        prompt.push_str("\nGlossary - use exactly these translations:\n");
        prompt.push_str(&glossary.render());
    }
    prompt
}

/// Pre-built prompts for a whole run.
///
/// The system prompt does not depend on the chunk, so building it once keeps
/// every request identical and makes prompt drift between chunks impossible.
///
/// # Examples
///
/// ```
/// use booktrans::glossary::Glossary;
/// use booktrans::prompt::PromptTemplate;
///
/// let template = PromptTemplate::new("en", "ru", Glossary::default());
/// assert!(template.system_prompt().contains("into ru"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptTemplate {
    source_language: String,
    target_language: String,
    glossary: Glossary,
}

impl PromptTemplate {
    /// Builds a template for one language pair and glossary.
    #[must_use]
    pub fn new(
        source_language: impl Into<String>,
        target_language: impl Into<String>,
        glossary: Glossary,
    ) -> Self {
        Self {
            source_language: source_language.into(),
            target_language: target_language.into(),
            glossary,
        }
    }

    /// Returns the system prompt for this template.
    #[must_use]
    pub fn system_prompt(&self) -> String {
        build_system_prompt(&self.source_language, &self.target_language, &self.glossary)
    }

    /// Returns the source language tag.
    #[must_use]
    pub fn source_language(&self) -> &str {
        &self.source_language
    }

    /// Returns the target language tag.
    #[must_use]
    pub fn target_language(&self) -> &str {
        &self.target_language
    }

    /// Returns the glossary used by the template.
    #[must_use]
    pub fn glossary(&self) -> &Glossary {
        &self.glossary
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glossary(text: &str) -> Glossary {
        match Glossary::parse(text) {
            Ok(glossary) => glossary,
            Err(error) => panic!("test glossary must parse: {error}"),
        }
    }

    #[test]
    fn prompt_names_both_languages() {
        // Arrange
        let glossary = Glossary::default();

        // Act
        let prompt = build_system_prompt("en", "ru", &glossary);

        // Assert
        assert!(prompt.contains("Translate the text from en into ru"));
    }

    #[test]
    fn prompt_forbids_comments_and_requires_paragraphs() {
        // Arrange
        let glossary = Glossary::default();

        // Act
        let prompt = build_system_prompt("en", "ru", &glossary);

        // Assert
        assert!(prompt.contains("no comments"));
        assert!(prompt.contains("Keep the paragraph structure"));
        assert!(prompt.contains("do not skip, merge, or reorder"));
    }

    #[test]
    fn glossary_entries_are_appended_verbatim() {
        // Arrange
        let glossary = glossary("Hogwarts = Хогвартс\nwand = палочка");

        // Act
        let prompt = build_system_prompt("en", "ru", &glossary);

        // Assert
        assert!(prompt.contains("Glossary - use exactly these translations:"));
        assert!(prompt.contains("- Hogwarts = Хогвартс\n- wand = палочка\n"));
    }

    #[test]
    fn empty_glossary_adds_no_heading() {
        // Arrange
        let glossary = Glossary::default();

        // Act
        let prompt = build_system_prompt("en", "ru", &glossary);

        // Assert
        assert!(!prompt.contains("Glossary"));
    }

    #[test]
    fn template_returns_the_same_prompt_for_every_call() {
        // Arrange
        let template = PromptTemplate::new("en", "ru", Glossary::default());

        // Act
        let first = template.system_prompt();
        let second = template.system_prompt();

        // Assert
        assert_eq!(first, second);
        assert_eq!(template.source_language(), "en");
        assert_eq!(template.target_language(), "ru");
        assert!(template.glossary().is_empty());
    }
}
