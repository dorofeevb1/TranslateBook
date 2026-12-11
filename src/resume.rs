//! Which chunks still need a request when a run is resumed.
//!
//! The module is `std`-only on purpose: it is verified on the Rust Playground
//! together with the chunker.

use std::collections::BTreeSet;

/// Planned work for one pipeline run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumePlan {
    /// Chunk indices without a stored translation, ascending.
    pub pending: Vec<usize>,
    /// Number of chunks that already have a translation.
    pub completed: usize,
    /// Number of chunks in the document.
    pub total: usize,
}

impl ResumePlan {
    /// Returns `true` when every chunk already has a translation.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeSet;
    ///
    /// use booktrans::resume::plan;
    ///
    /// let done: BTreeSet<usize> = [0, 1].into_iter().collect();
    /// assert!(plan(2, &done).is_complete());
    /// ```
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.pending.is_empty()
    }
}

/// Computes the chunks that still need a translation.
///
/// Indices in `stored` that are outside `0..total` are ignored: a corrupted
/// progress file must not shrink the work, and a document that changed size
/// must still be translated from scratch for the new chunks.
///
/// # Examples
///
/// ```
/// use std::collections::BTreeSet;
///
/// use booktrans::resume::plan;
///
/// let done: BTreeSet<usize> = [0].into_iter().collect();
/// let plan = plan(3, &done);
/// assert_eq!(plan.pending, [1, 2]);
/// assert_eq!(plan.completed, 1);
/// ```
#[must_use]
pub fn plan(total: usize, stored: &BTreeSet<usize>) -> ResumePlan {
    let mut pending = Vec::new();
    let mut completed = 0_usize;
    for index in 0..total {
        if stored.contains(&index) {
            completed += 1;
        } else {
            pending.push(index);
        }
    }
    ResumePlan {
        pending,
        completed,
        total,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(indices: &[usize]) -> BTreeSet<usize> {
        indices.iter().copied().collect()
    }

    #[test]
    fn empty_progress_means_every_chunk_is_pending() {
        // Arrange
        let done = stored(&[]);

        // Act
        let plan = plan(3, &done);

        // Assert
        assert_eq!(plan.pending, [0, 1, 2]);
        assert_eq!(plan.completed, 0);
        assert!(!plan.is_complete());
    }

    #[test]
    fn full_progress_means_nothing_is_pending() {
        // Arrange
        let done = stored(&[2, 0, 1]);

        // Act
        let plan = plan(3, &done);

        // Assert
        assert_eq!(plan.pending.len(), 0);
        assert_eq!(plan.completed, 3);
        assert!(plan.is_complete());
    }

    #[test]
    fn pending_indices_skip_stored_ones_and_keep_order() {
        // Arrange
        let done = stored(&[1, 3]);

        // Act
        let plan = plan(5, &done);

        // Assert
        assert_eq!(plan.pending, [0, 2, 4]);
        assert_eq!(plan.completed, 2);
        assert_eq!(plan.total, 5);
    }

    #[test]
    fn indices_outside_the_document_are_ignored() {
        // Arrange
        let done = stored(&[7, 1]);

        // Act
        let plan = plan(2, &done);

        // Assert
        assert_eq!(plan.pending, [0]);
        assert_eq!(plan.completed, 1);
    }

    #[test]
    fn empty_document_is_complete_immediately() {
        // Arrange
        let done = stored(&[]);

        // Act
        let plan = plan(0, &done);

        // Assert
        assert_eq!(plan.pending.len(), 0);
        assert!(plan.is_complete());
    }
}
