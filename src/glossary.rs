//! Optional `EN = RU` glossary that is injected into the system prompt.
//!
//! The module is `std`-only on purpose: it is verified on the Rust Playground
//! together with the chunker.

use std::error::Error;
use std::fmt;

/// One glossary entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    /// Term in the source language.
    pub source: String,
    /// Required translation of the term.
    pub target: String,
}

/// Parsed glossary, preserving the order of the file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Glossary {
    terms: Vec<Term>,
}

impl Glossary {
    /// Parses a glossary where every non-empty, non-comment line is
    /// `source = target`.
    ///
    /// Blank lines and lines starting with `#` are ignored, so the file can
    /// carry comments. Duplicates are rejected instead of silently resolved:
    /// two translations for one term would make the prompt ambiguous.
    ///
    /// # Errors
    ///
    /// Returns [`GlossaryError::MissingSeparator`] for a line without `=`,
    /// [`GlossaryError::EmptySide`] when one side of `=` is empty, and
    /// [`GlossaryError::DuplicateTerm`] when the same source term appears
    /// twice. Every variant carries the 1-based line number.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::glossary::Glossary;
    ///
    /// let glossary = Glossary::parse("# names\nHogwarts = Хогвартс\n")?;
    /// assert_eq!(glossary.len(), 1);
    /// assert_eq!(glossary.terms()[0].target, "Хогвартс");
    /// # Ok::<(), booktrans::glossary::GlossaryError>(())
    /// ```
    pub fn parse(text: &str) -> Result<Self, GlossaryError> {
        let mut terms: Vec<Term> = Vec::new();
        for (line_index, raw_line) in text.lines().enumerate() {
            let line_number = line_index + 1;
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((source, target)) = line.split_once('=') else {
                return Err(GlossaryError::MissingSeparator { line: line_number });
            };
            let source = source.trim();
            let target = target.trim();
            if source.is_empty() || target.is_empty() {
                return Err(GlossaryError::EmptySide { line: line_number });
            }
            if terms
                .iter()
                .any(|term| term.source.eq_ignore_ascii_case(source))
            {
                return Err(GlossaryError::DuplicateTerm {
                    line: line_number,
                    term: source.to_owned(),
                });
            }
            terms.push(Term {
                source: source.to_owned(),
                target: target.to_owned(),
            });
        }
        Ok(Self { terms })
    }

    /// Returns the entries in file order.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::glossary::Glossary;
    ///
    /// assert!(Glossary::default().terms().is_empty());
    /// ```
    #[must_use]
    pub fn terms(&self) -> &[Term] {
        &self.terms
    }

    /// Returns the number of entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.terms.len()
    }

    /// Returns `true` when the glossary has no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// Renders the entries as one `- term = translation` line each.
    ///
    /// The text is meant to be embedded in the system prompt, so it ends with a
    /// newline and has no heading of its own.
    ///
    /// # Examples
    ///
    /// ```
    /// use booktrans::glossary::Glossary;
    ///
    /// let glossary = Glossary::parse("wand = палочка")?;
    /// assert_eq!(glossary.render(), "- wand = палочка\n");
    /// # Ok::<(), booktrans::glossary::GlossaryError>(())
    /// ```
    #[must_use]
    pub fn render(&self) -> String {
        let mut rendered = String::with_capacity(self.terms.len() * 32);
        for term in &self.terms {
            rendered.push_str("- ");
            rendered.push_str(&term.source);
            rendered.push_str(" = ");
            rendered.push_str(&term.target);
            rendered.push('\n');
        }
        rendered
    }
}

/// Failure of [`Glossary::parse`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum GlossaryError {
    /// A non-comment line has no `=` separator.
    MissingSeparator {
        /// 1-based line number.
        line: usize,
    },
    /// One side of `=` is empty.
    EmptySide {
        /// 1-based line number.
        line: usize,
    },
    /// The same source term is listed twice.
    DuplicateTerm {
        /// 1-based line number of the second occurrence.
        line: usize,
        /// The duplicated source term.
        term: String,
    },
}

impl fmt::Display for GlossaryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingSeparator { line } => {
                write!(f, "line {line} has no `=` separator")
            }
            Self::EmptySide { line } => {
                write!(f, "line {line} has an empty term or translation")
            }
            Self::DuplicateTerm { line, term } => {
                write!(f, "line {line} repeats the term `{term}`")
            }
        }
    }
}

impl Error for GlossaryError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_terms_with_surrounding_whitespace() {
        // Arrange
        let text = "  wand  =  палочка  \n  owl=сова\n";

        // Act
        let glossary = match Glossary::parse(text) {
            Ok(glossary) => glossary,
            Err(error) => panic!("glossary must parse: {error}"),
        };

        // Assert
        assert_eq!(glossary.len(), 2);
        assert_eq!(glossary.terms()[0].source, "wand");
        assert_eq!(glossary.terms()[0].target, "палочка");
        assert_eq!(glossary.terms()[1].source, "owl");
    }

    #[test]
    fn comments_and_blank_lines_are_ignored() {
        // Arrange
        let text = "# header\n\n  # indented comment\nkey = значение\n";

        // Act
        let glossary = Glossary::parse(text);

        // Assert
        assert_eq!(glossary.map(|glossary| glossary.len()), Ok(1));
    }

    #[test]
    fn empty_glossary_is_valid() {
        // Arrange
        let text = "";

        // Act
        let glossary = Glossary::parse(text);

        // Assert
        let parsed = match glossary {
            Ok(glossary) => glossary,
            Err(error) => panic!("empty glossary must parse: {error}"),
        };
        assert_eq!(parsed, Glossary::default());
        assert!(parsed.is_empty());
        assert_eq!(parsed.render(), "");
    }

    #[test]
    fn line_without_separator_reports_its_number() {
        // Arrange
        let text = "good = хорошо\nbroken line\n";

        // Act
        let error = Glossary::parse(text).err();

        // Assert
        assert_eq!(
            error.map(|error| error.to_string()),
            Some("line 2 has no `=` separator".to_owned())
        );
    }

    #[test]
    fn empty_side_reports_its_number() {
        // Arrange
        let text = "= перевод\n";

        // Act
        let error = Glossary::parse(text).err();

        // Assert
        assert_eq!(
            error.map(|error| error.to_string()),
            Some("line 1 has an empty term or translation".to_owned())
        );
    }

    #[test]
    fn duplicate_term_is_rejected_case_insensitively() {
        // Arrange
        let text = "Wand = палочка\nwand = жезл\n";

        // Act
        let error = Glossary::parse(text).err();

        // Assert
        assert_eq!(
            error.map(|error| error.to_string()),
            Some("line 2 repeats the term `wand`".to_owned())
        );
    }

    #[test]
    fn render_produces_one_dash_line_per_term() {
        // Arrange
        let glossary = match Glossary::parse("a = б\nc = д") {
            Ok(glossary) => glossary,
            Err(error) => panic!("glossary must parse: {error}"),
        };

        // Act
        let rendered = glossary.render();

        // Assert
        assert_eq!(rendered, "- a = б\n- c = д\n");
    }
}
