//! Library crate behind the `booktrans` command line tool.
//!
//! The crate translates a `.txt`, `.md`, `.epub`, or `.pdf` book through any
//! OpenAI-compatible `/chat/completions` endpoint. Document parsing produces a
//! [`model::Book`] of sections and blocks; the text core — paragraph splitting,
//! chunking, prompt assembly, spreading the translation over the blocks, and
//! resume bookkeeping — is `std`-only and is therefore verifiable on the Rust
//! Playground; the network layer sits behind the [`Translator`] trait.
//!
//! # Examples
//!
//! ```
//! use booktrans::assembler::assemble;
//! use booktrans::chunk::{Budget, chunk_paragraphs};
//! use booktrans::text::split_paragraphs;
//!
//! let source = "First paragraph.\n\nSecond paragraph.";
//! let paragraphs = split_paragraphs(source);
//! let chunks = chunk_paragraphs(&paragraphs, Budget::new(6000)?);
//! let translations = vec!["Первый абзац.\n\nВторой абзац.".to_owned()];
//!
//! assert_eq!(
//!     assemble(paragraphs.len(), &chunks, &translations)?,
//!     "Первый абзац.\n\nВторой абзац.",
//! );
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![forbid(unsafe_code)]

pub mod assembler;
pub mod chunk;
pub mod config;
pub mod epubpkg;
pub mod epubtrans;
pub mod epubxhtml;
pub mod error;
pub mod glossary;
pub mod ingest;
pub mod markdown;
pub mod model;
pub mod pdftext;
pub mod pipeline;
pub mod prompt;
pub mod report;
pub mod resume;
pub mod state;
pub mod text;
pub mod translator;
pub mod ui;
pub mod xhtml;

pub use error::Error;
pub use translator::{EchoTranslator, OpenAiCompatTranslator, Translator};
