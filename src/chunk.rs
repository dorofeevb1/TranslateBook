//! Sentence-aware chunking under a character budget.
//!
//! The chunker never cuts a sentence that fits into the budget: sentences are
//! the smallest packing unit. A sentence longer than the whole budget is split
//! at word boundaries as a last resort, and the resulting chunk is flagged with
//! [`Chunk::hard_split`] so the report can show it.
//!
//! The module is `std`-only on purpose: it is the part of the crate that is
//! verified on the Rust Playground, where external crates are unavailable.

use std::error::Error;
use std::fmt;
use std::mem;
use std::num::NonZeroUsize;

/// Characters per token used by [`Budget::from_tokens`].
///
/// English prose averages roughly four characters per token for the common BPE
/// vocabularies. The value is a heuristic, not a tokenizer: code, numbers and
/// non-Latin scripts can deviate by a wide margin.
pub const CHARS_PER_TOKEN: usize = 4;

/// Characters that end an English sentence.
const TERMINATORS: [char; 4] = ['.', '!', '?', '…'];

/// Closing punctuation that belongs to the sentence it follows.
const CLOSERS: [char; 6] = ['"', '\'', '»', '”', ')', ']'];

/// Abbreviations that do not end a sentence even when followed by a space.
///
/// The list is intentionally short and lowercase; it covers the cases that show
/// up in prose. A missing entry only costs an extra break opportunity, never
/// lost text.
const ABBREVIATIONS: [&str; 10] = [
    "mr", "mrs", "ms", "dr", "prof", "st", "vs", "etc", "e.g", "i.e",
];

/// Upper bound on the characters in one chunk.
///
/// The value is validated at construction, so a zero budget cannot reach the
/// chunker and a division or a subtraction can never be off by the whole size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Budget(NonZeroUsize);

impl Budget {
    /// Builds a budget from a character count.
    ///
    /// # Errors
    ///
    /// Returns [`BudgetError::Zero`] when `max_chars` is `0`.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::chunk::Budget;
    ///
    /// let budget = Budget::new(1200)?;
    /// assert_eq!(budget.max_chars(), 1200);
    /// # Ok::<(), booktrans::chunk::BudgetError>(())
    /// ```
    pub fn new(max_chars: usize) -> Result<Self, BudgetError> {
        NonZeroUsize::new(max_chars)
            .map(Self)
            .ok_or(BudgetError::Zero)
    }

    /// Builds a budget from an approximate token count.
    ///
    /// The conversion uses [`CHARS_PER_TOKEN`] and saturates instead of
    /// overflowing, so an absurd token count yields the largest possible budget
    /// rather than a panic.
    ///
    /// # Errors
    ///
    /// Returns [`BudgetError::Zero`] when `max_tokens` is `0`.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::chunk::Budget;
    ///
    /// assert_eq!(Budget::from_tokens(250)?.max_chars(), 1000);
    /// # Ok::<(), booktrans::chunk::BudgetError>(())
    /// ```
    pub fn from_tokens(max_tokens: usize) -> Result<Self, BudgetError> {
        if max_tokens == 0 {
            return Err(BudgetError::Zero);
        }
        Self::new(max_tokens.saturating_mul(CHARS_PER_TOKEN))
    }

    /// Returns the character budget.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::chunk::Budget;
    ///
    /// assert_eq!(Budget::new(10)?.max_chars(), 10);
    /// # Ok::<(), booktrans::chunk::BudgetError>(())
    /// ```
    #[must_use]
    pub fn max_chars(self) -> usize {
        self.0.get()
    }
}

impl Default for Budget {
    fn default() -> Self {
        Self(NonZeroUsize::MIN)
    }
}

impl fmt::Display for Budget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Failure of [`Budget::new`] and [`Budget::from_tokens`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum BudgetError {
    /// The requested budget was zero.
    Zero,
}

impl fmt::Display for BudgetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Zero => f.write_str("budget must be at least 1"),
        }
    }
}

impl Error for BudgetError {}

/// One request-sized piece of the document.
///
/// The chunk remembers which paragraphs it covers so the translated chunks can
/// be reassembled into the original structure by
/// [`assemble`](crate::assembler::assemble).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    /// 0-based position of the chunk in the document.
    pub index: usize,
    /// Text sent to the translator; paragraphs are joined with a blank line.
    pub text: String,
    /// Index of the first paragraph the chunk covers.
    pub first_paragraph: usize,
    /// Index of the last paragraph the chunk covers.
    pub last_paragraph: usize,
    /// `true` when the chunk starts in the middle of a paragraph.
    pub continues_previous: bool,
    /// `true` when a sentence longer than the budget was cut at a word boundary.
    pub hard_split: bool,
    /// Number of sentences in the chunk.
    pub sentences: usize,
}

impl Chunk {
    /// Returns the number of characters in [`Chunk::text`].
    ///
    /// The count is over Unicode scalar values, not bytes, so it matches what a
    /// provider bills and what [`Budget`] limits.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::chunk::{Budget, chunk_paragraphs};
    ///
    /// let chunks = chunk_paragraphs(&["Привет."], Budget::new(100)?);
    /// assert_eq!(chunks[0].char_count(), 7);
    /// # Ok::<(), booktrans::chunk::BudgetError>(())
    /// ```
    #[must_use]
    pub fn char_count(&self) -> usize {
        self.text.chars().count()
    }
}

/// Open chunk being filled; turned into a [`Chunk`] on flush.
#[derive(Debug)]
struct OpenChunk {
    index: usize,
    first_paragraph: usize,
    last_paragraph: usize,
    continues_previous: bool,
    hard_split: bool,
    sentences: usize,
    chars: usize,
    text: String,
}

impl OpenChunk {
    fn start(index: usize, paragraph: usize, continues_previous: bool) -> Self {
        Self {
            index,
            first_paragraph: paragraph,
            last_paragraph: paragraph,
            continues_previous,
            hard_split: false,
            sentences: 0,
            chars: 0,
            text: String::new(),
        }
    }

    /// Number of characters the separator before `paragraph` costs.
    fn separator_len(&self, paragraph: usize) -> usize {
        if self.text.is_empty() {
            0
        } else if self.last_paragraph == paragraph {
            1
        } else {
            2
        }
    }

    fn fits(&self, paragraph: usize, sentence_chars: usize, budget: usize) -> bool {
        self.chars + self.separator_len(paragraph) + sentence_chars <= budget
    }

    fn append(&mut self, sentence: &str, paragraph: usize) {
        let separator = self.separator_len(paragraph);
        if separator == 1 {
            self.text.push(' ');
        } else if separator == 2 {
            self.text.push_str("\n\n");
        }
        self.chars += separator + sentence.chars().count();
        self.text.push_str(sentence);
        self.last_paragraph = paragraph;
        self.sentences += 1;
    }

    fn finish(&mut self) -> Chunk {
        Chunk {
            index: self.index,
            text: mem::take(&mut self.text),
            first_paragraph: self.first_paragraph,
            last_paragraph: self.last_paragraph,
            continues_previous: self.continues_previous,
            hard_split: self.hard_split,
            sentences: self.sentences,
        }
    }
}

/// Splits `paragraphs` into chunks of at most `budget` characters.
///
/// Packing is greedy and deterministic: paragraphs keep their order, sentences
/// keep their order inside a paragraph, and a sentence that fits into the
/// budget is never cut. A sentence longer than the whole budget is cut at word
/// boundaries and the chunk is marked with [`Chunk::hard_split`].
///
/// # Examples
///
/// ```
/// use booktrans::chunk::{Budget, chunk_paragraphs};
///
/// let budget = Budget::new(40)?;
/// let chunks = chunk_paragraphs(&["One. Two.", "Three."], budget);
///
/// assert_eq!(chunks.len(), 1);
/// assert_eq!(chunks[0].first_paragraph, 0);
/// assert_eq!(chunks[0].last_paragraph, 1);
/// assert_eq!(chunks[0].text, "One. Two.\n\nThree.");
/// # Ok::<(), booktrans::chunk::BudgetError>(())
/// ```
#[must_use]
pub fn chunk_paragraphs(paragraphs: &[&str], budget: Budget) -> Vec<Chunk> {
    let limit = budget.max_chars();
    let mut chunks: Vec<Chunk> = Vec::new();
    let mut current: Option<OpenChunk> = None;

    for (paragraph_index, paragraph) in paragraphs.iter().enumerate() {
        let sentences = split_sentences(paragraph);
        for (sentence_index, sentence) in sentences.iter().enumerate() {
            let starts_paragraph = sentence_index == 0;
            let sentence_chars = sentence.chars().count();

            if sentence_chars <= limit {
                let fits = current
                    .as_ref()
                    .is_some_and(|chunk| chunk.fits(paragraph_index, sentence_chars, limit));
                if fits {
                    if let Some(chunk) = current.as_mut() {
                        chunk.append(sentence, paragraph_index);
                    }
                    continue;
                }
                if let Some(mut finished) = current.take() {
                    chunks.push(finished.finish());
                }
                let mut chunk = OpenChunk::start(chunks.len(), paragraph_index, !starts_paragraph);
                chunk.append(sentence, paragraph_index);
                current = Some(chunk);
                continue;
            }

            // The sentence alone is longer than the budget: flush and cut it.
            if let Some(mut finished) = current.take() {
                chunks.push(finished.finish());
            }
            let pieces = hard_split(sentence, limit);
            for (piece_index, piece) in pieces.iter().enumerate() {
                let continued = !starts_paragraph || piece_index > 0;
                let fits = current
                    .as_ref()
                    .is_some_and(|chunk| chunk.fits(paragraph_index, piece.chars().count(), limit));
                if fits {
                    if let Some(chunk) = current.as_mut() {
                        chunk.hard_split = true;
                        chunk.append(piece, paragraph_index);
                    }
                    continue;
                }
                if let Some(mut finished) = current.take() {
                    chunks.push(finished.finish());
                }
                let mut chunk = OpenChunk::start(chunks.len(), paragraph_index, continued);
                chunk.hard_split = true;
                chunk.append(piece, paragraph_index);
                current = Some(chunk);
            }
        }
    }

    if let Some(mut finished) = current {
        chunks.push(finished.finish());
    }
    chunks
}

/// Splits a paragraph into sentences, borrowing from `text`.
///
/// A sentence ends at `.`, `!`, `?` or `…` that is followed by whitespace or
/// the end of the text, unless the dot is a decimal separator or the word
/// before it is a known abbreviation (see [`ABBREVIATIONS`]).
///
/// # Examples
///
/// ```
/// use booktrans::chunk::split_sentences;
///
/// assert_eq!(split_sentences("One. Two!"), ["One.", "Two!"]);
/// assert_eq!(split_sentences("Dr. Smith left."), ["Dr. Smith left."]);
/// assert_eq!(split_sentences("Pi is 3.14 here."), ["Pi is 3.14 here."]);
/// ```
#[must_use]
pub fn split_sentences(text: &str) -> Vec<&str> {
    let mut sentences = Vec::new();
    let mut start = 0_usize;
    let mut chars = text.char_indices().peekable();

    while let Some((index, ch)) = chars.next() {
        if !is_terminator(ch) {
            continue;
        }
        let mut end = index + ch.len_utf8();
        while let Some(&(next_index, next_ch)) = chars.peek() {
            if is_terminator(next_ch) || is_closer(next_ch) {
                end = next_index + next_ch.len_utf8();
                chars.next();
            } else {
                break;
            }
        }
        let followed_by_space = chars.peek().is_none_or(|(_, next)| next.is_whitespace());
        if !followed_by_space {
            continue;
        }
        if is_decimal_point(text, index) || ends_with_abbreviation(&text[start..end]) {
            continue;
        }
        push_sentence(&mut sentences, &text[start..end]);
        while let Some(&(_, next_ch)) = chars.peek() {
            if next_ch.is_whitespace() {
                chars.next();
            } else {
                break;
            }
        }
        start = chars
            .peek()
            .map_or(text.len(), |&(next_index, _)| next_index);
    }

    push_sentence(&mut sentences, &text[start..]);
    sentences
}

/// Cuts a sentence that is longer than the whole budget at word boundaries.
///
/// Every returned piece is at most `limit` characters; a single word longer
/// than `limit` is cut between characters, because there is no other option.
fn hard_split(sentence: &str, limit: usize) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut rest = sentence.trim();

    while !rest.is_empty() {
        let mut end = rest.len();
        let mut last_break: Option<usize> = None;
        let mut exhausted = true;

        for (taken, (index, ch)) in rest.char_indices().enumerate() {
            if taken == limit {
                end = index;
                exhausted = false;
                break;
            }
            if ch.is_whitespace() {
                last_break = Some(index);
            }
        }

        if !exhausted {
            if let Some(break_at) = last_break.filter(|&offset| offset > 0) {
                end = break_at;
            }
        }

        let piece = rest[..end].trim();
        if !piece.is_empty() {
            pieces.push(piece);
        }
        rest = rest[end..].trim_start();
    }

    pieces
}

fn is_terminator(ch: char) -> bool {
    TERMINATORS.contains(&ch)
}

fn is_closer(ch: char) -> bool {
    CLOSERS.contains(&ch)
}

fn is_decimal_point(text: &str, index: usize) -> bool {
    let before = text[..index].chars().next_back();
    let after = text[index + 1..].chars().next();
    matches!((before, after), (Some(left), Some(right)) if left.is_ascii_digit() && right.is_ascii_digit())
}

fn ends_with_abbreviation(sentence: &str) -> bool {
    let word = sentence
        .trim_end_matches(|ch: char| is_terminator(ch) || is_closer(ch))
        .rsplit(char::is_whitespace)
        .next()
        .unwrap_or_default();
    ABBREVIATIONS.contains(&word.to_ascii_lowercase().as_str())
}

fn push_sentence<'a>(sentences: &mut Vec<&'a str>, candidate: &'a str) {
    let trimmed = candidate.trim();
    if !trimmed.is_empty() {
        sentences.push(trimmed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget(chars: usize) -> Budget {
        match Budget::new(chars) {
            Ok(budget) => budget,
            Err(error) => panic!("test budget must be valid: {error}"),
        }
    }

    #[test]
    fn zero_budget_is_rejected() {
        // Arrange
        let requested = 0_usize;

        // Act
        let result = Budget::new(requested);

        // Assert
        assert_eq!(result, Err(BudgetError::Zero));
        assert_eq!(
            result.map_err(|error| error.to_string()),
            Err("budget must be at least 1".to_owned())
        );
    }

    #[test]
    fn token_budget_uses_four_characters_per_token() {
        // Arrange
        let tokens = 250_usize;

        // Act
        let budget = Budget::from_tokens(tokens);

        // Assert
        assert_eq!(budget.map(Budget::max_chars), Ok(1000));
    }

    #[test]
    fn token_budget_saturates_instead_of_overflowing() {
        // Arrange
        let tokens = usize::MAX;

        // Act
        let budget = Budget::from_tokens(tokens);

        // Assert
        assert_eq!(budget.map(Budget::max_chars), Ok(usize::MAX));
    }

    #[test]
    fn one_short_paragraph_produces_one_chunk() {
        // Arrange
        let paragraphs = ["A short paragraph."];

        // Act
        let chunks = chunk_paragraphs(&paragraphs, budget(100));

        // Assert
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].text, "A short paragraph.");
        assert_eq!(chunks[0].first_paragraph, 0);
        assert_eq!(chunks[0].last_paragraph, 0);
        assert!(!chunks[0].continues_previous);
        assert!(!chunks[0].hard_split);
    }

    #[test]
    fn empty_document_produces_no_chunks() {
        // Arrange
        let paragraphs: [&str; 0] = [];

        // Act
        let chunks = chunk_paragraphs(&paragraphs, budget(100));

        // Assert
        assert_eq!(chunks.len(), 0);
    }

    #[test]
    fn chunks_never_exceed_the_budget_when_sentences_fit() {
        // Arrange
        let paragraphs = [
            "First sentence. Second sentence here. Third one!",
            "Another paragraph with words. And its last sentence.",
            "Short.",
        ];

        // Act
        let chunks = chunk_paragraphs(&paragraphs, budget(40));

        // Assert
        assert!(chunks.len() > 1);
        for chunk in &chunks {
            assert!(
                chunk.char_count() <= 40,
                "chunk {} is {} characters: {:?}",
                chunk.index,
                chunk.char_count(),
                chunk.text
            );
        }
    }

    #[test]
    fn a_sentence_that_fits_is_never_cut_across_chunks() {
        // Arrange
        let paragraph = "Alpha beta gamma. Delta epsilon zeta. Eta theta iota.";
        let budget_chars = 30_usize;

        // Act
        let chunks = chunk_paragraphs(&[paragraph], budget(budget_chars));

        // Assert
        let rejoined = chunks
            .iter()
            .map(|chunk| chunk.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(rejoined, paragraph);
        for chunk in &chunks {
            assert!(!chunk.hard_split);
            assert!(
                paragraph.contains(chunk.text.trim()),
                "chunk text {:?} is a cut sentence",
                chunk.text
            );
        }
    }

    #[test]
    fn paragraphs_are_separated_by_a_blank_line_inside_a_chunk() {
        // Arrange
        let paragraphs = ["First paragraph.", "Second paragraph."];

        // Act
        let chunks = chunk_paragraphs(&paragraphs, budget(100));

        // Assert
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].text, "First paragraph.\n\nSecond paragraph.");
        assert_eq!(chunks[0].last_paragraph, 1);
    }

    #[test]
    fn over_long_sentence_is_hard_split_at_word_boundaries() {
        // Arrange
        let words = "aaaa bbbb cccc dddd eeee ffff gggg hhhh";
        let paragraphs = [words];

        // Act
        let chunks = chunk_paragraphs(&paragraphs, budget(10));

        // Assert
        assert!(chunks.len() > 1);
        for chunk in &chunks {
            assert!(chunk.hard_split);
            assert!(chunk.char_count() <= 10, "chunk {:?}", chunk.text);
            assert!(!chunk.text.starts_with(' '));
            assert!(!chunk.text.ends_with(' '));
        }
        let rejoined = chunks
            .iter()
            .map(|chunk| chunk.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(rejoined, words);
        assert!(chunks[1..].iter().all(|chunk| chunk.continues_previous));
    }

    #[test]
    fn chunk_indexes_are_consecutive_and_start_at_zero() {
        // Arrange
        let paragraphs = ["One. Two. Three.", "Four.", "Five. Six."];

        // Act
        let chunks = chunk_paragraphs(&paragraphs, budget(12));

        // Assert
        let indexes: Vec<usize> = chunks.iter().map(|chunk| chunk.index).collect();
        assert_eq!(indexes, (0..chunks.len()).collect::<Vec<_>>());
    }

    #[test]
    fn paragraph_ranges_never_move_backwards() {
        // Arrange
        let paragraphs = ["One. Two.", "Three. Four.", "Five."];

        // Act
        let chunks = chunk_paragraphs(&paragraphs, budget(14));

        // Assert
        let mut previous_last = 0_usize;
        for chunk in &chunks {
            assert!(chunk.first_paragraph >= previous_last);
            assert!(chunk.last_paragraph >= chunk.first_paragraph);
            previous_last = chunk.last_paragraph;
        }
        assert_eq!(chunks.last().map(|chunk| chunk.last_paragraph), Some(2));
    }

    #[test]
    fn chunking_is_deterministic() {
        // Arrange
        let paragraphs = ["Alpha. Beta.", "Gamma delta. Epsilon."];

        // Act
        let first = chunk_paragraphs(&paragraphs, budget(20));
        let second = chunk_paragraphs(&paragraphs, budget(20));

        // Assert
        assert_eq!(first, second);
    }

    #[test]
    fn sentence_split_keeps_abbreviations_and_decimals_together() {
        // Arrange
        let text = "Dr. Smith paid 3.14 dollars. Then he left! Really?";

        // Act
        let sentences = split_sentences(text);

        // Assert
        assert_eq!(
            sentences,
            ["Dr. Smith paid 3.14 dollars.", "Then he left!", "Really?"]
        );
    }

    #[test]
    fn sentence_split_keeps_closing_quotes_with_the_sentence() {
        // Arrange
        let text = "\"Stop!\" she said. He did not.";

        // Act
        let sentences = split_sentences(text);

        // Assert
        assert_eq!(sentences, ["\"Stop!\"", "she said.", "He did not."]);
    }

    #[test]
    fn sentence_split_of_blank_text_returns_nothing() {
        // Arrange
        let text = "   \n  ";

        // Act
        let sentences = split_sentences(text);

        // Assert
        assert_eq!(sentences.len(), 0);
    }

    #[test]
    fn hard_split_keeps_every_piece_within_the_limit() {
        // Arrange
        let sentence = "supercalifragilisticexpialidocious and more";

        // Act
        let pieces = hard_split(sentence, 8);

        // Assert
        assert!(pieces.len() > 1);
        for piece in &pieces {
            assert!(piece.chars().count() <= 8, "piece {piece:?}");
        }
        // A word longer than the limit has to be cut between characters, so
        // the pieces keep every non-space character of the source.
        let squash =
            |text: &str| -> String { text.chars().filter(|ch| !ch.is_whitespace()).collect() };
        assert_eq!(squash(&pieces.join("")), squash(sentence));
    }
}
