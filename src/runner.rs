//! Append-only run history with a deliberately bounded policy view (§11).
//!
//! A policy is allowed to learn only from outcomes that predate the block it is
//! selecting.  Keeping `History` private to the runner and giving policies a
//! [`HistoryView`] over `0..checkpoint * checkpoint_size` makes the forbidden
//! manifest fields unrepresentable: neither a regime label nor a hidden program
//! is stored here, and the view has no path back to the full history.  The
//! runner may retain later outcomes while constructing an earlier view for an
//! audit or replay, but that view still cannot observe them.

use std::collections::BTreeSet;

use crate::abstraction::SearchLibrary;
use crate::ast::{Node, collect_used_abstractions, expand};
use crate::errors::RunnerError;
use crate::pricing::TaskPrice;

/// The observable outcome of one attempted task.
///
/// An unsolved task has no discovery rank or representative.  For solved tasks,
/// `representative_ast` preserves the exact enumerator syntax and
/// `expanded_representative_ast` preserves the base-DSL provenance required by
/// the candidate filter.  The latter is expanded while the solving library is
/// available, so a later policy never needs access to historical libraries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskResult {
    pub charged_cost: u64,
    pub solved: bool,
    pub discovery_rank: Option<u64>,
    pub representative_ast: Option<Node>,
    pub expanded_representative_ast: Option<Node>,
    /// Sorted, deduplicated concept ids called by the enumerator representative.
    pub abstractions_used: Vec<String>,
}

impl TaskResult {
    /// Convert an exact priced lookup into the only task information a policy
    /// may later observe.
    pub fn from_price(price: TaskPrice, library: &SearchLibrary) -> Result<Self, RunnerError> {
        match (price.solved, price.discovery_rank, price.representative_ast) {
            (false, None, None) => Ok(Self {
                charged_cost: price.charged_cost,
                solved: false,
                discovery_rank: None,
                representative_ast: None,
                expanded_representative_ast: None,
                abstractions_used: Vec::new(),
            }),
            (true, Some(discovery_rank), Some(representative_ast)) => {
                let abstractions_used = collect_used_abstractions(&representative_ast)
                    .into_iter()
                    .map(str::to_owned)
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                let expanded_representative_ast =
                    expand(&representative_ast, library.abstractions())?;
                Ok(Self {
                    charged_cost: price.charged_cost,
                    solved: true,
                    discovery_rank: Some(discovery_rank),
                    representative_ast: Some(representative_ast),
                    expanded_representative_ast: Some(expanded_representative_ast),
                    abstractions_used,
                })
            }
            (solved, discovery_rank, representative_ast) => {
                Err(RunnerError::InconsistentTaskPrice {
                    solved,
                    has_discovery_rank: discovery_rank.is_some(),
                    has_representative: representative_ast.is_some(),
                })
            }
        }
    }
}

/// Append-only outcomes indexed by their attempted-task position.
///
/// There is intentionally no public indexing method on `History`: policies must
/// receive a [`HistoryView`], which carries its checkpoint boundary.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct History {
    results: Vec<TaskResult>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// Append the next attempted-task outcome and return its zero-based position.
    pub fn append(&mut self, result: TaskResult) -> usize {
        let task_index = self.results.len();
        self.results.push(result);
        task_index
    }

    pub fn len(&self) -> usize {
        self.results.len()
    }

    pub fn is_empty(&self) -> bool {
        self.results.is_empty()
    }

    /// Expose only outcomes from completed blocks before `checkpoint`.
    ///
    /// `checkpoint == 0` is the first block and therefore sees no task result.
    /// A caller cannot manufacture a partial or future view: the requested
    /// boundary must already be present in the append-only history.
    pub fn view(
        &self,
        checkpoint: usize,
        checkpoint_size: usize,
    ) -> Result<HistoryView<'_>, RunnerError> {
        if checkpoint_size == 0 {
            return Err(RunnerError::ZeroCheckpointSize);
        }
        let boundary = checkpoint.checked_mul(checkpoint_size).ok_or(
            RunnerError::CheckpointBoundaryOverflow {
                checkpoint,
                checkpoint_size,
            },
        )?;
        if boundary > self.results.len() {
            return Err(RunnerError::CheckpointBeyondHistory {
                checkpoint,
                boundary,
                attempted: self.results.len(),
            });
        }
        Ok(HistoryView {
            results: &self.results[..boundary],
            checkpoint,
            checkpoint_size,
        })
    }
}

/// Immutable, checkpoint-bounded policy input.
///
/// The fields are private and values are constructed only by [`History::view`].
/// Thus even a policy invoked after a full run can inspect no task at or after
/// `checkpoint * checkpoint_size`.
#[derive(Debug, Clone, Copy)]
pub struct HistoryView<'a> {
    results: &'a [TaskResult],
    checkpoint: usize,
    checkpoint_size: usize,
}

impl<'a> HistoryView<'a> {
    pub fn checkpoint(&self) -> usize {
        self.checkpoint
    }

    pub fn checkpoint_size(&self) -> usize {
        self.checkpoint_size
    }

    /// Number of attempted outcomes visible to this policy.
    pub fn len(&self) -> usize {
        self.results.len()
    }

    pub fn is_empty(&self) -> bool {
        self.results.is_empty()
    }

    /// Read one prior outcome by its attempted-task position.
    ///
    /// Indexing a task in the active or a future block is a hard error rather
    /// than an accidental `None`, so leakage attempts fail loudly in tests and
    /// in future policy implementations.
    pub fn task(&self, task_index: usize) -> Result<&'a TaskResult, RunnerError> {
        self.results
            .get(task_index)
            .ok_or(RunnerError::TaskBeyondCheckpoint {
                task_index,
                checkpoint: self.checkpoint,
                boundary: self.results.len(),
            })
    }

    /// Iterate prior outcomes in attempted-task order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (usize, &'a TaskResult)> + 'a {
        self.results.iter().enumerate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Node;

    fn solved(rank: u64) -> TaskResult {
        TaskResult::from_price(
            TaskPrice {
                solved: true,
                discovery_rank: Some(rank),
                charged_cost: rank,
                representative_ast: Some(Node::variable(0)),
                language_cost: Some(1),
            },
            &SearchLibrary::base(),
        )
        .unwrap()
    }

    #[test]
    fn task_result_preserves_exact_and_expanded_representatives() {
        let result = solved(7);
        assert!(result.solved);
        assert_eq!(result.discovery_rank, Some(7));
        assert_eq!(result.representative_ast, Some(Node::variable(0)));
        assert_eq!(result.expanded_representative_ast, Some(Node::variable(0)));
        assert!(result.abstractions_used.is_empty());
    }

    #[test]
    fn history_is_append_only_and_view_is_checkpoint_bounded() {
        let mut history = History::new();
        for rank in 1..=4 {
            assert_eq!(history.append(solved(rank)), (rank - 1) as usize);
        }

        let view = history.view(1, 2).unwrap();
        assert_eq!(view.len(), 2);
        assert_eq!(
            view.iter()
                .map(|(index, result)| (index, result.discovery_rank))
                .collect::<Vec<_>>(),
            vec![(0, Some(1)), (1, Some(2))]
        );
        assert_eq!(view.task(1).unwrap().charged_cost, 2);
    }

    #[test]
    fn reading_the_active_or_future_block_fails_loudly() {
        let mut history = History::new();
        for rank in 1..=4 {
            history.append(solved(rank));
        }

        let view = history.view(1, 2).unwrap();
        assert_eq!(
            view.task(2),
            Err(RunnerError::TaskBeyondCheckpoint {
                task_index: 2,
                checkpoint: 1,
                boundary: 2,
            })
        );
        assert_eq!(
            history.view(3, 2).unwrap_err(),
            RunnerError::CheckpointBeyondHistory {
                checkpoint: 3,
                boundary: 6,
                attempted: 4,
            }
        );
    }
}
