//! Rebuilding the translated document from per-chunk translations.
//!
//! The module is `std`-only on purpose: it is verified on the Rust Playground
//! together with the chunker.

use std::error::Error;
use std::fmt;

use crate::chunk::Chunk;

/// Spreads the translated chunks over the translation units of the document.
///
/// `chunks` and `translations` are paired by position, so `translations[i]` is
/// the translation of `chunks[i]`; the chunk index stored inside [`Chunk`] is
/// used only for error messages. Chunks must be passed in document order, and
/// `unit_count` is the number of blocks the chunks were cut from.
///
/// A chunk that covers several units must keep the blank lines between them,
/// because those blank lines are how the units are recovered. A chunk that
/// continues the previous one (`continues_previous`) is appended to the same
/// unit with a single space.
///
/// # Errors
///
/// Returns [`AssembleError::LengthMismatch`] when the slices differ in length,
/// [`AssembleError::EmptyTranslation`] when a translation is blank,
/// [`AssembleError::ParagraphOutOfRange`] when a chunk points past the
/// document, [`AssembleError::ParagraphCountMismatch`] when a multi-unit chunk
/// lost its blank lines, [`AssembleError::DuplicateParagraph`] when two chunks
/// claim one unit without a continuation, and [`AssembleError::MissingParagraph`]
/// when a unit has no translation.
///
/// # Examples
///
/// ```
/// use booktrans::assembler::distribute;
/// use booktrans::chunk::{Budget, chunk_paragraphs};
///
/// let chunks = chunk_paragraphs(&["One.", "Two."], Budget::new(100)?);
/// let units = distribute(2, &chunks, &["Один.\n\nДва.".to_owned()])?;
/// assert_eq!(units, ["Один.", "Два."]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn distribute(
    unit_count: usize,
    chunks: &[Chunk],
    translations: &[String],
) -> Result<Vec<String>, AssembleError> {
    if chunks.len() != translations.len() {
        return Err(AssembleError::LengthMismatch {
            chunks: chunks.len(),
            translations: translations.len(),
        });
    }

    let mut units: Vec<Option<String>> = vec![None; unit_count];

    for (chunk, translation) in chunks.iter().zip(translations) {
        let text = translation.trim();
        if text.is_empty() {
            return Err(AssembleError::EmptyTranslation { chunk: chunk.index });
        }
        if chunk.first_paragraph > chunk.last_paragraph || chunk.last_paragraph >= unit_count {
            return Err(AssembleError::ParagraphOutOfRange {
                chunk: chunk.index,
                paragraph: chunk.first_paragraph,
                total: unit_count,
            });
        }

        let expected = chunk.last_paragraph - chunk.first_paragraph + 1;
        let parts: Vec<&str> = if expected == 1 {
            vec![text]
        } else {
            text.split("\n\n")
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .collect()
        };
        if parts.len() != expected {
            return Err(AssembleError::ParagraphCountMismatch {
                chunk: chunk.index,
                expected,
                found: parts.len(),
            });
        }

        for (offset, part) in parts.iter().enumerate() {
            let unit = chunk.first_paragraph + offset;
            match &mut units[unit] {
                slot @ None => *slot = Some((*part).to_owned()),
                Some(existing) => {
                    if offset != 0 || !chunk.continues_previous {
                        return Err(AssembleError::DuplicateParagraph {
                            chunk: chunk.index,
                            paragraph: unit,
                        });
                    }
                    existing.push(' ');
                    existing.push_str(part);
                }
            }
        }
    }

    let mut distributed = Vec::with_capacity(unit_count);
    for (index, unit) in units.into_iter().enumerate() {
        let Some(unit) = unit else {
            return Err(AssembleError::MissingParagraph { paragraph: index });
        };
        distributed.push(unit);
    }
    Ok(distributed)
}

/// Joins the translated chunks back into a document with the original
/// structure.
///
/// The paragraphs are separated by one blank line, which is exactly what
/// [`crate::text::split_paragraphs`] splits on, so a translated document can be
/// read by the same tools as the source.
///
/// # Errors
///
/// Returns every error of [`distribute`].
///
/// # Examples
///
/// ```
/// use booktrans::assembler::assemble;
/// use booktrans::chunk::{Budget, chunk_paragraphs};
///
/// let chunks = chunk_paragraphs(&["One.", "Two."], Budget::new(100)?);
/// let translated = vec!["Один.\n\nДва.".to_owned()];
/// assert_eq!(assemble(2, &chunks, &translated)?, "Один.\n\nДва.");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn assemble(
    paragraph_count: usize,
    chunks: &[Chunk],
    translations: &[String],
) -> Result<String, AssembleError> {
    Ok(distribute(paragraph_count, chunks, translations)?.join("\n\n"))
}

/// Failure of [`assemble`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AssembleError {
    /// The number of chunks and translations differ.
    LengthMismatch {
        /// Number of chunks.
        chunks: usize,
        /// Number of translations.
        translations: usize,
    },
    /// A chunk produced a blank translation.
    EmptyTranslation {
        /// Chunk index.
        chunk: usize,
    },
    /// A chunk points at a paragraph that does not exist.
    ParagraphOutOfRange {
        /// Chunk index.
        chunk: usize,
        /// Paragraph index claimed by the chunk.
        paragraph: usize,
        /// Number of paragraphs in the document.
        total: usize,
    },
    /// A multi-paragraph chunk did not return the expected number of
    /// paragraphs.
    ParagraphCountMismatch {
        /// Chunk index.
        chunk: usize,
        /// Number of paragraphs covered by the chunk.
        expected: usize,
        /// Number of paragraphs found in the translation.
        found: usize,
    },
    /// Two chunks filled the same paragraph without a continuation.
    DuplicateParagraph {
        /// Chunk index.
        chunk: usize,
        /// Paragraph index.
        paragraph: usize,
    },
    /// A paragraph has no translation at all.
    MissingParagraph {
        /// Paragraph index.
        paragraph: usize,
    },
}

impl fmt::Display for AssembleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LengthMismatch {
                chunks,
                translations,
            } => write!(f, "got {translations} translations for {chunks} chunks"),
            Self::EmptyTranslation { chunk } => {
                write!(f, "chunk {chunk} produced an empty translation")
            }
            Self::ParagraphOutOfRange {
                chunk,
                paragraph,
                total,
            } => write!(
                f,
                "chunk {chunk} points at paragraph {paragraph}, the document has {total}"
            ),
            Self::ParagraphCountMismatch {
                chunk,
                expected,
                found,
            } => write!(
                f,
                "chunk {chunk} covers {expected} paragraphs but returned {found}"
            ),
            Self::DuplicateParagraph { chunk, paragraph } => {
                write!(f, "chunk {chunk} fills paragraph {paragraph} twice")
            }
            Self::MissingParagraph { paragraph } => {
                write!(f, "paragraph {paragraph} has no translation")
            }
        }
    }
}

impl Error for AssembleError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::{Budget, chunk_paragraphs};

    fn budget(chars: usize) -> Budget {
        match Budget::new(chars) {
            Ok(budget) => budget,
            Err(error) => panic!("test budget must be valid: {error}"),
        }
    }

    fn assembled(
        paragraph_count: usize,
        chunks: &[Chunk],
        translations: &[&str],
    ) -> Result<String, AssembleError> {
        let owned: Vec<String> = translations
            .iter()
            .map(|translation| (*translation).to_owned())
            .collect();
        assemble(paragraph_count, chunks, &owned)
    }

    #[test]
    fn one_chunk_restores_one_paragraph() {
        // Arrange
        let chunks = chunk_paragraphs(&["One sentence."], budget(100));

        // Act
        let result = assembled(1, &chunks, &["Одно предложение."]);

        // Assert
        assert_eq!(result, Ok("Одно предложение.".to_owned()));
    }

    #[test]
    fn paragraphs_are_joined_with_a_blank_line() {
        // Arrange
        let chunks = chunk_paragraphs(&["One.", "Two.", "Three."], budget(100));

        // Act
        let result = assembled(3, &chunks, &["Один.\n\nДва.\n\nТри."]);

        // Assert
        assert_eq!(result, Ok("Один.\n\nДва.\n\nТри.".to_owned()));
    }

    #[test]
    fn continuation_chunk_is_appended_to_the_same_paragraph() {
        // Arrange
        let source = "Alpha beta gamma. Delta epsilon zeta. Eta.";
        let chunks = chunk_paragraphs(&[source], budget(20));
        assert_eq!(chunks.len(), 3);
        assert!(chunks[1].continues_previous);
        assert!(chunks[2].continues_previous);

        // Act
        let result = assembled(
            1,
            &chunks,
            &["Альфа бета гамма.", "Дельта эпсилон дзета.", "Эта."],
        );

        // Assert
        assert_eq!(
            result,
            Ok("Альфа бета гамма. Дельта эпсилон дзета. Эта.".to_owned())
        );
    }

    #[test]
    fn blank_lines_inside_a_chunk_split_its_translation() {
        // Arrange
        let chunks = chunk_paragraphs(&["One.", "Two."], budget(100));
        assert_eq!(chunks.len(), 1);

        // Act
        let result = assembled(2, &chunks, &["Один.\n\nДва."]);

        // Assert
        assert_eq!(result, Ok("Один.\n\nДва.".to_owned()));
    }

    #[test]
    fn missing_paragraph_is_reported_with_its_index() {
        // Arrange
        let chunks = chunk_paragraphs(&["One.", "Two."], budget(100));

        // Act
        let result = assembled(3, &chunks, &["Один.\n\nДва."]);

        // Assert
        assert_eq!(
            result.map_err(|error| error.to_string()),
            Err("paragraph 2 has no translation".to_owned())
        );
    }

    #[test]
    fn losing_a_blank_line_inside_a_chunk_is_reported() {
        // Arrange
        let chunks = chunk_paragraphs(&["One.", "Two."], budget(100));

        // Act
        let result = assembled(2, &chunks, &["Один. Два."]);

        // Assert
        assert_eq!(
            result.map_err(|error| error.to_string()),
            Err("chunk 0 covers 2 paragraphs but returned 1".to_owned())
        );
    }

    #[test]
    fn blank_translation_is_rejected() {
        // Arrange
        let chunks = chunk_paragraphs(&["One."], budget(100));

        // Act
        let result = assembled(1, &chunks, &["   "]);

        // Assert
        assert_eq!(
            result.map_err(|error| error.to_string()),
            Err("chunk 0 produced an empty translation".to_owned())
        );
    }

    #[test]
    fn translation_count_must_match_chunk_count() {
        // Arrange
        let chunks = chunk_paragraphs(&["One."], budget(100));

        // Act
        let result = assembled(1, &chunks, &["Один.", "лишний"]);

        // Assert
        assert_eq!(
            result.map_err(|error| error.to_string()),
            Err("got 2 translations for 1 chunks".to_owned())
        );
    }

    #[test]
    fn chunk_pointing_past_the_document_is_rejected() {
        // Arrange
        let chunks = chunk_paragraphs(&["One. Two."], budget(100));

        // Act
        let result = assembled(0, &chunks, &["Один. Два."]);

        // Assert
        assert_eq!(
            result.map_err(|error| error.to_string()),
            Err("chunk 0 points at paragraph 0, the document has 0".to_owned())
        );
    }

    #[test]
    fn distribute_gives_one_text_per_unit() {
        // Arrange
        let chunks = chunk_paragraphs(&["One.", "Two.", "Three."], budget(100));

        // Act
        let units = distribute(3, &chunks, &["Один.\n\nДва.\n\nТри.".to_owned()]);

        // Assert
        assert_eq!(
            units,
            Ok(vec![
                "Один.".to_owned(),
                "Два.".to_owned(),
                "Три.".to_owned()
            ])
        );
        assert_eq!(units.map(|units| units.len()), Ok(3));
    }
}
