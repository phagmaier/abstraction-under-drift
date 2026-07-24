//! Append-only run history with a deliberately bounded policy view (§11).
//!
//! A policy is allowed to learn only from outcomes that predate the block it is
//! selecting.  Keeping `History` private to the runner and giving policies a
//! [`HistoryView`] over `0..checkpoint * checkpoint_size` makes the forbidden
//! manifest fields unrepresentable: neither a regime label nor a hidden program
//! is stored here, and the view has no path back to the full history.  The
//! runner may retain later outcomes while constructing an earlier view for an
//! audit or replay, but that view still cannot observe them.
//!
//! # Block execution (§11)
//!
//! [`run_stream`] is the spec's loop, in its order: price the current library
//! once per block, charge every task in the block its exact discovery rank or
//! the full budget `B`, and only *then* let the policy select for the next
//! block. Selection receives a view bounded at the block it is selecting for,
//! so the leakage rule holds at the runner level as well as the policy level.
//!
//! # Failure is a result, never a substitution
//!
//! Rule 5 forbids silently replacing a failed library or a failed policy
//! update, and §17 forbids dropping a block that breached the resource ceiling.
//! [`LibraryOutcome`] is the shape of that requirement:
//!
//! - [`Preserved`](LibraryOutcome::Preserved) — the update failed and the prior
//!   valid library carried the block. Nothing was swapped in for it.
//! - [`NoLibrary`](LibraryOutcome::NoLibrary) — the update failed with nothing
//!   to fall back on, so every task in the block is charged `B`. Those rows are
//!   still written; a block that cost the full budget is a finding.
//!
//! §11 ("preserve the prior valid library") and §17 ("consumes the task budget
//! for that block") read as if they conflict. They do not: the first governs a
//! failure that *has* a predecessor, the second one that does not. Both agree
//! the block stays in the results.
//!
//! # Output (§14.4)
//!
//! [`write_run_artifacts`] persists `runs/<run_id>/`. Every row is stamped by
//! the single [`RunProvenance::stamp`], so adding a row type cannot quietly
//! omit the run id, config hash, code commit, or manifest hash. An existing run
//! directory is never overwritten.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use crate::abstraction::SearchLibrary;
use crate::ast::{Node, collect_used_abstractions, expand, to_text};
use crate::benchmark::{BenchmarkManifest, TaskRecord};
use crate::enumerator::CostModel;
use crate::errors::{RunOutputError, RunnerError};
use crate::policies::{MINING_COST_KEY, PROMOTION_KEY, Policy, PolicyContext, build_policy};
use crate::pricing::{
    PricedLibrary, PricingCache, PricingCacheStats, TaskPrice, peak_memory_bytes,
};
use crate::schemas::{
    ConfigValue, ExperimentConfig, Policy as PolicyName, RunRecord, canonical_compact_json,
    canonical_config_serialization,
};
use crate::semantics::{TruthTable, serialize_truth_table};
use crate::taskgen::Regime;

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

// ---------------------------------------------------------------------------
// Block execution (§11)
// ---------------------------------------------------------------------------

/// Run-level settings shared by every stream and every policy.
///
/// There is one of these per run, not one per condition: §10 requires budget,
/// checkpoint size, and cost model to be identical across policies, so giving
/// each policy its own copy would make an asymmetry expressible.
#[derive(Debug, Clone, PartialEq)]
pub struct RunnerConfig {
    pub run_id: String,
    /// `B` — the exact rank charged to any task the library does not solve.
    pub budget: u64,
    /// `K` — attempted tasks per block.
    pub checkpoint_size: usize,
    pub cost_model: CostModel,
    /// §17's hard per-library ceiling on logical candidate applications.
    ///
    /// `None` disables it.  A breach is a recorded policy failure that consumes
    /// the block's task budget, never a row dropped from the results.
    pub resource_ceiling: Option<u64>,
}

/// Which part of a checkpoint update failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryFailureKind {
    /// The policy itself refused: `MineError`, an invalid candidate, a filter
    /// rejection, or a broken dependency closure.
    PolicyUpdate,
    /// The selected library could not be priced at all.
    Pricing,
    /// Pricing exceeded §17's hard resource ceiling.
    ResourceCeiling,
}

impl LibraryFailureKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            LibraryFailureKind::PolicyUpdate => "policy_update",
            LibraryFailureKind::Pricing => "pricing",
            LibraryFailureKind::ResourceCeiling => "resource_ceiling",
        }
    }
}

/// What became of the active library at one checkpoint.
///
/// Rule 5 is the reason this is an enum rather than a boolean: a failed update
/// must be distinguishable in the output from a successful one that happened to
/// choose the same vocabulary, and from a block that ran with no library at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryOutcome {
    /// A newly selected library was priced and activated.
    Activated,
    /// The policy re-selected a library identical to the active one.
    Unchanged,
    /// The update failed; the prior valid library was preserved (§11).
    Preserved {
        kind: LibraryFailureKind,
        message: String,
    },
    /// The update failed and there was no prior valid library to fall back on,
    /// so every task in the block is charged the full budget (§17).
    NoLibrary {
        kind: LibraryFailureKind,
        message: String,
    },
}

impl LibraryOutcome {
    pub const fn as_str(&self) -> &'static str {
        match self {
            LibraryOutcome::Activated => "activated",
            LibraryOutcome::Unchanged => "unchanged",
            LibraryOutcome::Preserved { .. } => "preserved_after_failure",
            LibraryOutcome::NoLibrary { .. } => "no_library_after_failure",
        }
    }

    /// The failure behind this outcome, if it was one.
    pub fn failure(&self) -> Option<(LibraryFailureKind, &str)> {
        match self {
            LibraryOutcome::Activated | LibraryOutcome::Unchanged => None,
            LibraryOutcome::Preserved { kind, message }
            | LibraryOutcome::NoLibrary { kind, message } => Some((*kind, message.as_str())),
        }
    }
}

/// One row of `library_events.jsonl`: the library transition at a checkpoint.
#[derive(Debug, Clone, PartialEq)]
pub struct LibraryEvent {
    pub stream_id: u32,
    pub policy: PolicyName,
    pub checkpoint: usize,
    pub library_hash: String,
    pub active_concept_ids: Vec<String>,
    pub outcome: LibraryOutcome,
    pub pricing_runtime_seconds: f64,
    pub logical_candidate_count: u64,
    pub retained_count: usize,
}

/// One row of `abstractions.jsonl`: an active concept at a checkpoint.
///
/// The structural fields (arity, expanded size, dependency depth, descendants,
/// search weight) are §12.6's per-checkpoint library snapshot. Everything §12.6
/// asks for that is a *history* rather than a snapshot — creation, death,
/// reappearance, lifetime, Jaccard turnover, later use count — is derived from
/// the sequence of these rows by [`crate::metrics`], not recorded here.
#[derive(Debug, Clone, PartialEq)]
pub struct AbstractionRecord {
    pub stream_id: u32,
    pub policy: PolicyName,
    pub checkpoint: usize,
    pub concept_id: String,
    pub realization_id: String,
    pub arity: u32,
    pub definition: String,
    pub expanded_operator_nodes: u32,
    /// Abstraction-call nesting beneath this definition: `0` for a body of pure
    /// primitives, `1` when it calls another learned concept, and so on.
    pub dependency_depth: u32,
    /// Every learned concept this definition transitively depends on.
    pub descendants: Vec<String>,
    /// The operator's call weight under the run's cost model — what one use of
    /// this concept adds to a candidate's language cost during search.
    pub search_weight: u32,
    /// Exact MDL net utility at the checkpoint that promoted this concept, when
    /// the policy mined it here. `None` on every later checkpoint the concept
    /// merely stays active for, and for a handcrafted (`ORACLE`) library.
    pub promotion_net_utility: Option<i64>,
    /// Call sites the promoting rewrite introduced into the mining corpus.
    pub promotion_corpus_uses: Option<u64>,
}

/// One row of `task_metrics.jsonl`.
///
/// `regime`, `complexity_bin`, and `base_mincost` are copied from the manifest
/// **into the output**, where §12.2's solve-rate breakdown needs them. They are
/// never handed back to a policy: the write direction is one-way, out of the
/// manifest and into results, which is what keeps rule 2 intact while still
/// letting the analysis slice by regime.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskMetric {
    pub stream_id: u32,
    pub policy: PolicyName,
    pub checkpoint: usize,
    pub task_index: usize,
    pub target_truth_table: TruthTable,
    pub regime: Regime,
    pub complexity_bin: usize,
    pub base_mincost: u32,
    pub solved: bool,
    pub discovery_rank: Option<u64>,
    /// `C*` (§12.1): the rank when solved within `B`, otherwise exactly `B`.
    pub charged_cost: u64,
    pub language_cost: Option<u64>,
    pub library_hash: String,
    pub active_abstractions: usize,
    pub abstractions_used: Vec<String>,
    pub representative: Option<String>,
}

/// Identity and instrumentation for one priced library, for `pricing_index.json`.
#[derive(Debug, Clone, PartialEq)]
pub struct PricedLibrarySummary {
    pub library_hash: String,
    pub budget: u64,
    pub cost_model_id: String,
    pub operator_signature: String,
    pub discovery_table_hash: String,
    pub status: String,
    pub failed: bool,
    pub logical_candidate_count: u64,
    pub retained_count: usize,
    pub runtime_seconds: f64,
    pub peak_memory_bytes: Option<u64>,
}

impl PricedLibrarySummary {
    fn of(priced: &PricedLibrary) -> Self {
        Self {
            library_hash: priced.library_hash.clone(),
            budget: priced.budget,
            cost_model_id: priced.cost_model_id.clone(),
            operator_signature: priced.operator_signature.clone(),
            discovery_table_hash: priced.discovery_table_hash.clone(),
            status: priced.status.as_str().to_owned(),
            failed: priced.failure.is_some(),
            logical_candidate_count: priced.logical_candidate_count,
            retained_count: priced.retained_count,
            runtime_seconds: priced.runtime_seconds,
            peak_memory_bytes: priced.peak_memory_bytes,
        }
    }
}

/// One row of `checkpoint_costs.jsonl`: what choosing a library cost (§12.9).
///
/// Representation quality and the cost of *choosing* a representation are
/// separate outcomes, so this is recorded for every checkpoint of every policy
/// — including the ones that never mine. `FLAT`'s near-zero row is the baseline
/// the learned policies' overhead is read against, which is only meaningful if
/// it is measured the same way rather than assumed.
///
/// `selection_seconds` covers the whole `library_for_next_block` call, which is
/// where mining happens; the candidate counts come back from the miner through
/// the selected library's (unpriced) lineage metadata. Pricing is timed
/// separately because it is charged to the library, not to the policy: two
/// policies that select the same vocabulary share one cache entry.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointCost {
    pub stream_id: u32,
    pub policy: PolicyName,
    pub checkpoint: usize,
    /// Wall-clock seconds inside the policy's selection call — mining included.
    pub selection_seconds: f64,
    /// Wall-clock seconds spent pricing the selection, `0.0` on a cache hit.
    pub pricing_seconds: f64,
    /// Whether this checkpoint asked the pricing cache for a library at all.
    pub priced: bool,
    /// Whether that request was served from cache rather than re-enumerated.
    pub pricing_cache_hit: bool,
    /// Process peak RSS after the checkpoint, when the platform reports it.
    pub peak_memory_bytes: Option<u64>,
    /// Candidate bodies the miner proposed, if the policy mined here.
    pub candidates_proposed: Option<u64>,
    /// Candidates that survived the cheap estimate into the shortlist.
    pub candidates_shortlisted: Option<u64>,
    /// Candidates scored exactly, by rewriting the corpus.
    pub candidates_exactly_scored: Option<u64>,
}

/// Everything one policy produced over one stream.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamOutcome {
    pub stream_id: u32,
    pub policy: PolicyName,
    pub task_metrics: Vec<TaskMetric>,
    pub library_events: Vec<LibraryEvent>,
    pub abstractions: Vec<AbstractionRecord>,
    pub priced_libraries: Vec<PricedLibrarySummary>,
    /// Per-checkpoint meta-cost (§12.9).
    pub checkpoint_costs: Vec<CheckpointCost>,
    /// Cumulative cache accounting after this stream; §12.9 meta-cost input.
    pub cache_stats: PricingCacheStats,
}

/// The library a block actually runs against, with its exact price.
#[derive(Debug, Clone)]
struct Active {
    library: SearchLibrary,
    priced: Rc<PricedLibrary>,
}

/// Execute every block of one stream under one policy (§11).
///
/// The loop is the spec's, in order: price the current library once per block,
/// charge each task its exact rank or the full budget, then — only after the
/// block has finished — let the policy select the library for the *next* one.
/// A task therefore can never influence the library that solved it.
pub fn run_stream(
    policy: &mut dyn Policy,
    tasks: &[TaskRecord],
    stream_id: u32,
    config: &RunnerConfig,
    cache: &mut PricingCache,
) -> Result<StreamOutcome, RunnerError> {
    if config.checkpoint_size == 0 {
        return Err(RunnerError::ZeroCheckpointSize);
    }

    let mut history = History::new();
    let mut task_metrics = Vec::with_capacity(tasks.len());
    let mut library_events = Vec::new();
    let mut abstractions = Vec::new();
    let mut priced_libraries: Vec<PricedLibrarySummary> = Vec::new();
    let mut checkpoint_costs: Vec<CheckpointCost> = Vec::new();
    let mut active: Option<Active> = None;
    // Concepts active at the previous checkpoint, so that a promotion score is
    // attributed to the block that promoted the concept and not repeated by
    // every later block that merely keeps carrying it.
    let mut active_before: BTreeSet<String> = BTreeSet::new();
    // Only ever used to expand the (absent) representative of an unsolved task.
    let base_fallback = SearchLibrary::base();

    let blocks = tasks.len().div_ceil(config.checkpoint_size);
    for checkpoint in 0..blocks {
        // 1. Select. The view stops at this block's first task, so the policy
        //    cannot see anything the library it returns will be asked to solve.
        let view = history.view(checkpoint, config.checkpoint_size)?;
        let (next, mut outcome, summary, cost) =
            select_library(policy, &view, checkpoint, config, cache, active.as_ref());
        checkpoint_costs.push(cost.into_record(stream_id, policy.name(), checkpoint));
        // A failure with nothing to fall back on is the §17 case: the block
        // runs with no library and every task consumes the full budget.
        if next.is_none()
            && active.is_none()
            && let LibraryOutcome::Preserved { kind, message } = outcome
        {
            outcome = LibraryOutcome::NoLibrary { kind, message };
        }
        if let Some(summary) = summary
            && !priced_libraries
                .iter()
                .any(|existing| existing.library_hash == summary.library_hash)
        {
            priced_libraries.push(summary);
        }
        if next.is_some() {
            active = next;
        }

        let (library_hash, active_concept_ids, runtime, candidates, retained) = match &active {
            Some(current) => (
                current.priced.library_hash.clone(),
                current.library.abstractions().keys().cloned().collect(),
                current.priced.runtime_seconds,
                current.priced.logical_candidate_count,
                current.priced.retained_count,
            ),
            None => (String::new(), Vec::new(), 0.0, 0, 0),
        };
        library_events.push(LibraryEvent {
            stream_id,
            policy: policy.name(),
            checkpoint,
            library_hash: library_hash.clone(),
            active_concept_ids,
            outcome,
            pricing_runtime_seconds: runtime,
            logical_candidate_count: candidates,
            retained_count: retained,
        });
        let mut active_now: BTreeSet<String> = BTreeSet::new();
        if let Some(current) = &active {
            let records = abstraction_records(
                stream_id,
                policy.name(),
                checkpoint,
                &current.library,
                &active_before,
            )?;
            active_now.extend(records.iter().map(|record| record.concept_id.clone()));
            abstractions.extend(records);
        }
        active_before = active_now;

        // 2. Execute. Every task in the block is charged against one price.
        let start = checkpoint * config.checkpoint_size;
        let end = (start + config.checkpoint_size).min(tasks.len());
        for task in &tasks[start..end] {
            let (result, library) = match &active {
                Some(current) => {
                    let price =
                        current
                            .priced
                            .lookup(task.target_truth_table)
                            .map_err(|error| RunnerError::Pricing {
                                message: error.to_string(),
                            })?;
                    (
                        TaskResult::from_price(price, &current.library)?,
                        Some(&current.library),
                    )
                }
                // §17: a block with no valid library is a *result* — every task
                // consumes the full budget — not a set of excluded rows.
                None => (
                    TaskResult::from_price(unsolved_at_budget(config.budget), &base_fallback)?,
                    None,
                ),
            };

            task_metrics.push(TaskMetric {
                stream_id,
                policy: policy.name(),
                checkpoint,
                task_index: task.task_index,
                target_truth_table: task.target_truth_table,
                regime: task.regime,
                complexity_bin: task.complexity_bin,
                base_mincost: task.base_mincost,
                solved: result.solved,
                discovery_rank: result.discovery_rank,
                charged_cost: result.charged_cost,
                language_cost: result
                    .representative_ast
                    .as_ref()
                    .map(|ast| u64::from(crate::ast::language_cost(ast))),
                library_hash: library_hash.clone(),
                active_abstractions: library.map_or(0, |lib| lib.abstractions().len()),
                abstractions_used: result.abstractions_used.clone(),
                representative: result.representative_ast.as_ref().map(to_text),
            });
            history.append(result);
        }
    }

    Ok(StreamOutcome {
        stream_id,
        policy: policy.name(),
        task_metrics,
        library_events,
        abstractions,
        priced_libraries,
        checkpoint_costs,
        cache_stats: cache.stats(),
    })
}

/// The charge for a task in a block that had no valid library (§17).
fn unsolved_at_budget(budget: u64) -> TaskPrice {
    TaskPrice {
        solved: false,
        discovery_rank: None,
        charged_cost: budget,
        representative_ast: None,
        language_cost: None,
    }
}

/// Ask the policy for the next library and price it, honouring rule 5.
///
/// Returns `None` for the library on any failure, which leaves the caller's
/// prior valid library in place. Nothing here substitutes a different library
/// for a failed one: a failure changes only what gets *recorded*.
fn select_library(
    policy: &mut dyn Policy,
    view: &HistoryView<'_>,
    checkpoint: usize,
    config: &RunnerConfig,
    cache: &mut PricingCache,
    current: Option<&Active>,
) -> (
    Option<Active>,
    LibraryOutcome,
    Option<PricedLibrarySummary>,
    SelectionCost,
) {
    let mut cost = SelectionCost::default();
    let started = Instant::now();
    let selection = policy.library_for_next_block(view, checkpoint);
    cost.selection_seconds = started.elapsed().as_secs_f64();

    let selected = match selection {
        Ok(library) => library,
        Err(error) => {
            cost.finish();
            return (
                None,
                failure_outcome(LibraryFailureKind::PolicyUpdate, error.to_string()),
                None,
                cost,
            );
        }
    };
    cost.record_mining(&selected);

    let hits_before = cache.stats().hits;
    let pricing_started = Instant::now();
    let result = cache.price_with_ceiling(
        &selected,
        config.budget,
        &config.cost_model,
        config.resource_ceiling,
    );
    cost.priced = true;
    cost.pricing_seconds = pricing_started.elapsed().as_secs_f64();
    cost.pricing_cache_hit = cache.stats().hits > hits_before;

    let priced = match result {
        Ok(priced) => priced,
        Err(error) => {
            cost.finish();
            return (
                None,
                failure_outcome(LibraryFailureKind::Pricing, error.to_string()),
                None,
                cost,
            );
        }
    };
    cost.finish();

    let summary = PricedLibrarySummary::of(&priced);
    if let Some(failure) = &priced.failure {
        // A ceiling breach is reported, never retried at a looser ceiling.
        let kind = if failure.status == crate::enumerator::StopStatus::ResourceCeilingFailure {
            LibraryFailureKind::ResourceCeiling
        } else {
            LibraryFailureKind::Pricing
        };
        return (
            None,
            failure_outcome(kind, failure.message.clone()),
            Some(summary),
            cost,
        );
    }

    // The library hash covers exactly the search-relevant vocabulary, so an
    // equal hash means the policy re-selected the same operators — a real and
    // reportable distinction from having activated something new.
    let outcome = match current {
        Some(current) if current.priced.library_hash == priced.library_hash => {
            LibraryOutcome::Unchanged
        }
        _ => LibraryOutcome::Activated,
    };
    (
        Some(Active {
            library: selected,
            priced,
        }),
        outcome,
        Some(summary),
        cost,
    )
}

fn failure_outcome(kind: LibraryFailureKind, message: String) -> LibraryOutcome {
    LibraryOutcome::Preserved { kind, message }
}

/// Meta-cost accumulated while one checkpoint selects and prices its library.
///
/// Built even on the failure paths: a policy update that threw after ten
/// seconds of mining still consumed those ten seconds, and §12.9 is an
/// accounting of work done, not of work that paid off.
#[derive(Debug, Clone, Default, PartialEq)]
struct SelectionCost {
    selection_seconds: f64,
    pricing_seconds: f64,
    priced: bool,
    pricing_cache_hit: bool,
    peak_memory_bytes: Option<u64>,
    candidates_proposed: Option<u64>,
    candidates_shortlisted: Option<u64>,
    candidates_exactly_scored: Option<u64>,
}

impl SelectionCost {
    /// Read the miner's candidate accounting off the selection's lineage
    /// metadata, which is excluded from the pricing hash by construction.
    fn record_mining(&mut self, selected: &SearchLibrary) {
        let Some(costs) = selected
            .lineage_metadata()
            .get(MINING_COST_KEY)
            .and_then(ConfigValue::as_map)
        else {
            return;
        };
        let count = |key: &str| {
            costs
                .get(key)
                .and_then(ConfigValue::as_int)
                .map(|value| value.max(0) as u64)
        };
        self.candidates_proposed = count("candidates_proposed");
        self.candidates_shortlisted = count("candidates_shortlisted");
        self.candidates_exactly_scored = count("candidates_exactly_scored");
    }

    /// Sample peak RSS once the checkpoint's allocation-heavy work is over.
    fn finish(&mut self) {
        self.peak_memory_bytes = peak_memory_bytes();
    }

    fn into_record(self, stream_id: u32, policy: PolicyName, checkpoint: usize) -> CheckpointCost {
        CheckpointCost {
            stream_id,
            policy,
            checkpoint,
            selection_seconds: self.selection_seconds,
            pricing_seconds: self.pricing_seconds,
            priced: self.priced,
            pricing_cache_hit: self.pricing_cache_hit,
            peak_memory_bytes: self.peak_memory_bytes,
            candidates_proposed: self.candidates_proposed,
            candidates_shortlisted: self.candidates_shortlisted,
            candidates_exactly_scored: self.candidates_exactly_scored,
        }
    }
}

fn abstraction_records(
    stream_id: u32,
    policy: PolicyName,
    checkpoint: usize,
    library: &SearchLibrary,
    active_before: &BTreeSet<String>,
) -> Result<Vec<AbstractionRecord>, RunnerError> {
    let definitions = library.abstractions();
    let promotions = library.lineage_metadata().get(PROMOTION_KEY);
    let mut records = Vec::with_capacity(definitions.len());
    for abstraction in definitions.values() {
        // A policy that re-selects or freezes a library hands back the same
        // lineage metadata every block. Only the block where the concept became
        // active promoted it; the rest are carrying it, and recording a score
        // for them would turn one promotion into twenty.
        let promotion = (!active_before.contains(&abstraction.concept_id))
            .then_some(promotions)
            .flatten()
            .and_then(ConfigValue::as_map)
            .and_then(|entries| entries.get(&abstraction.concept_id))
            .and_then(ConfigValue::as_map);
        records.push(AbstractionRecord {
            stream_id,
            policy,
            checkpoint,
            concept_id: abstraction.concept_id.clone(),
            realization_id: abstraction.realization_id.clone(),
            arity: abstraction.arity,
            definition: to_text(&abstraction.body),
            expanded_operator_nodes: crate::ast::expanded_operator_node_count(
                abstraction,
                definitions,
            )?,
            dependency_depth: crate::ast::dependency_depth(&abstraction.body, definitions)?,
            descendants: crate::ast::collect_dependencies(&abstraction.body, definitions)?
                .into_iter()
                .collect(),
            // The active operator list is the search vocabulary itself, so its
            // weight is the one the enumerator actually charged — reading it
            // from anywhere else would let the reported weight drift from the
            // priced one.
            search_weight: library
                .operators()
                .iter()
                .find(|operator| operator.concept_id() == abstraction.concept_id)
                .map_or(0, |operator| operator.weight()),
            promotion_net_utility: promotion
                .and_then(|entry| entry.get("net_utility"))
                .and_then(ConfigValue::as_int),
            promotion_corpus_uses: promotion
                .and_then(|entry| entry.get("mining_corpus_uses"))
                .and_then(ConfigValue::as_int)
                .map(|uses| uses.max(0) as u64),
        });
    }
    Ok(records)
}

// ---------------------------------------------------------------------------
// Experiment orchestration (§11)
// ---------------------------------------------------------------------------

/// Everything needed to execute a full run: streams × policies.
#[derive(Debug, Clone)]
pub struct ExperimentPlan<'a> {
    pub config: &'a ExperimentConfig,
    pub manifest: &'a BenchmarkManifest,
    pub run_id: String,
    /// §17's hard per-library ceiling; `None` disables it.
    pub resource_ceiling: Option<u64>,
    /// Run only the first `stream_limit` streams. `None` runs all of them.
    pub stream_limit: Option<usize>,
    /// Attempt only the first `task_limit` tasks of each stream.
    ///
    /// `None` means "use [`ExperimentConfig::num_tasks`]", which is the field's
    /// only consumer — a config that names a task count the runner then ignores
    /// is a config that quietly lies about what it ran.
    pub task_limit: Option<usize>,
}

/// Progress callback: `(stream_id, policy, elapsed)` after each completed pass.
pub type ProgressFn<'a> = &'a mut dyn FnMut(&StreamOutcome, std::time::Duration);

/// Execute every (stream, policy) pass of one run (§11).
///
/// **One [`PricingCache`] is shared across every stream and policy.** That is
/// §17's second escalation step, and it is a pure optimization: a hit requires
/// the full search-relevant library hash, operator signature, budget, and cost
/// model to match, so no recorded number differs from a run with caching off.
/// It matters most for FLAT and ORACLE, whose libraries repeat every block.
///
/// The task order and checkpoint indices come from the manifest, so they are
/// identical for every policy by construction rather than by agreement.
pub fn run_experiment(
    plan: &ExperimentPlan<'_>,
    progress: Option<ProgressFn<'_>>,
) -> Result<Vec<StreamOutcome>, RunnerError> {
    plan.config
        .validate()
        .map_err(|error| RunnerError::Configuration {
            message: error.to_string(),
        })?;

    let runner_config = RunnerConfig {
        run_id: plan.run_id.clone(),
        budget: plan.config.budget,
        checkpoint_size: plan.config.checkpoint_size as usize,
        cost_model: CostModel::default(),
        resource_ceiling: plan.resource_ceiling,
    };

    let mut cache = PricingCache::new();
    let mut outcomes = Vec::new();
    let mut progress = progress;

    let streams = plan
        .stream_limit
        .map_or(plan.manifest.streams.len(), |limit| {
            limit.min(plan.manifest.streams.len())
        });
    let attempted = plan.task_limit.unwrap_or(plan.config.num_tasks as usize);
    for stream in &plan.manifest.streams[..streams] {
        // Silently truncating would run a *different* experiment than the one
        // the config describes — most damagingly, a task count at or below one
        // regime block runs no distribution shift at all, which is the entire
        // phenomenon under study.
        if attempted > stream.tasks.len() {
            return Err(RunnerError::TaskLimitBeyondStream {
                stream_id: stream.stream_id,
                requested: attempted,
                available: stream.tasks.len(),
            });
        }
        let tasks = &stream.tasks[..attempted];
        for name in &plan.config.policies {
            let mut context =
                PolicyContext::from_config(plan.config, stream.stream_id).map_err(|error| {
                    RunnerError::Configuration {
                        message: error.to_string(),
                    }
                })?;
            // ORACLE must see the manifest's actual block order (§30.3); every
            // other condition ignores this field. Curriculum manifests carry the
            // default order, so this is a no-op for every pre-§30.3 run.
            context.regime_schedule = plan.manifest.config.regime_order;
            let mut policy =
                build_policy(*name, &context).map_err(|error| RunnerError::Configuration {
                    message: error.to_string(),
                })?;

            let started = std::time::Instant::now();
            let outcome = run_stream(
                policy.as_mut(),
                tasks,
                stream.stream_id,
                &runner_config,
                &mut cache,
            )?;
            let elapsed = started.elapsed();
            if let Some(report) = progress.as_deref_mut() {
                report(&outcome, elapsed);
            }
            outcomes.push(outcome);
        }
    }
    Ok(outcomes)
}

// ---------------------------------------------------------------------------
// Run output (§14.4)
// ---------------------------------------------------------------------------

/// Directory name for per-run logs; created empty so the layout is complete.
pub const LOGS_DIRNAME: &str = "logs";

/// The provenance §14.4 requires on **every** output row.
///
/// Carried as its own value rather than as four loose strings so that adding a
/// row type cannot accidentally omit one: there is a single place that stamps
/// them, [`RunProvenance::stamp`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunProvenance {
    pub run_id: String,
    pub configuration_hash: String,
    pub code_commit: String,
    pub benchmark_manifest_hash: String,
}

impl RunProvenance {
    /// Build from an already-validated run record.
    pub fn of(run: &RunRecord) -> Self {
        Self {
            run_id: run.run_id.clone(),
            configuration_hash: run.configuration_hash.clone(),
            code_commit: run.code_commit.clone(),
            benchmark_manifest_hash: run.benchmark_manifest_hash.clone(),
        }
    }

    /// Merge the provenance keys into one row.
    fn stamp(&self, row: ConfigValue) -> ConfigValue {
        let mut entries = match row {
            ConfigValue::Map(entries) => entries,
            other => {
                let mut map = BTreeMap::new();
                map.insert("value".to_owned(), other);
                map
            }
        };
        entries.insert("run_id".to_owned(), ConfigValue::str(&self.run_id));
        entries.insert(
            "configuration_hash".to_owned(),
            ConfigValue::str(&self.configuration_hash),
        );
        entries.insert(
            "code_commit".to_owned(),
            ConfigValue::str(&self.code_commit),
        );
        entries.insert(
            "benchmark_manifest_hash".to_owned(),
            ConfigValue::str(&self.benchmark_manifest_hash),
        );
        ConfigValue::Map(entries)
    }
}

fn optional_int(value: Option<u64>) -> ConfigValue {
    value.map_or(ConfigValue::Null, |value| ConfigValue::Int(value as i64))
}

fn strings<'a>(values: impl IntoIterator<Item = &'a String>) -> ConfigValue {
    ConfigValue::List(values.into_iter().map(ConfigValue::str).collect())
}

impl TaskMetric {
    /// Canonical row form. Keys are sorted by [`ConfigValue::Map`] itself.
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            ("abstractions_used", strings(self.abstractions_used.iter())),
            (
                "active_abstractions",
                ConfigValue::Int(self.active_abstractions as i64),
            ),
            (
                "base_mincost",
                ConfigValue::Int(i64::from(self.base_mincost)),
            ),
            ("charged_cost", ConfigValue::Int(self.charged_cost as i64)),
            ("checkpoint", ConfigValue::Int(self.checkpoint as i64)),
            (
                "complexity_bin",
                ConfigValue::Int(self.complexity_bin as i64),
            ),
            ("discovery_rank", optional_int(self.discovery_rank)),
            ("language_cost", optional_int(self.language_cost)),
            ("library_hash", ConfigValue::str(&self.library_hash)),
            ("policy", ConfigValue::str(self.policy.name())),
            ("regime", ConfigValue::str(self.regime.label())),
            (
                "representative",
                self.representative
                    .as_ref()
                    .map_or(ConfigValue::Null, ConfigValue::str),
            ),
            ("solved", ConfigValue::Bool(self.solved)),
            ("stream_id", ConfigValue::Int(i64::from(self.stream_id))),
            (
                "target_truth_table",
                ConfigValue::str(serialize_truth_table(self.target_truth_table)),
            ),
            ("task_index", ConfigValue::Int(self.task_index as i64)),
        ])
    }
}

impl LibraryEvent {
    pub fn to_config_value(&self) -> ConfigValue {
        let (failure_kind, failure_message) = match self.outcome.failure() {
            Some((kind, message)) => (ConfigValue::str(kind.as_str()), ConfigValue::str(message)),
            None => (ConfigValue::Null, ConfigValue::Null),
        };
        ConfigValue::map([
            (
                "active_abstractions",
                ConfigValue::Int(self.active_concept_ids.len() as i64),
            ),
            (
                "active_concept_ids",
                strings(self.active_concept_ids.iter()),
            ),
            ("checkpoint", ConfigValue::Int(self.checkpoint as i64)),
            ("failure_kind", failure_kind),
            ("failure_message", failure_message),
            ("library_hash", ConfigValue::str(&self.library_hash)),
            (
                "logical_candidate_count",
                ConfigValue::Int(self.logical_candidate_count as i64),
            ),
            ("outcome", ConfigValue::str(self.outcome.as_str())),
            ("policy", ConfigValue::str(self.policy.name())),
            (
                "pricing_runtime_seconds",
                ConfigValue::Float(self.pricing_runtime_seconds),
            ),
            (
                "retained_count",
                ConfigValue::Int(self.retained_count as i64),
            ),
            ("stream_id", ConfigValue::Int(i64::from(self.stream_id))),
        ])
    }
}

impl AbstractionRecord {
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            ("arity", ConfigValue::Int(i64::from(self.arity))),
            ("checkpoint", ConfigValue::Int(self.checkpoint as i64)),
            ("concept_id", ConfigValue::str(&self.concept_id)),
            ("definition", ConfigValue::str(&self.definition)),
            (
                "dependency_depth",
                ConfigValue::Int(i64::from(self.dependency_depth)),
            ),
            ("descendants", strings(self.descendants.iter())),
            (
                "expanded_operator_nodes",
                ConfigValue::Int(i64::from(self.expanded_operator_nodes)),
            ),
            ("policy", ConfigValue::str(self.policy.name())),
            (
                "promotion_corpus_uses",
                optional_int(self.promotion_corpus_uses),
            ),
            (
                "promotion_net_utility",
                self.promotion_net_utility
                    .map_or(ConfigValue::Null, ConfigValue::Int),
            ),
            ("realization_id", ConfigValue::str(&self.realization_id)),
            (
                "search_weight",
                ConfigValue::Int(i64::from(self.search_weight)),
            ),
            ("stream_id", ConfigValue::Int(i64::from(self.stream_id))),
        ])
    }
}

impl CheckpointCost {
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "candidates_exactly_scored",
                optional_int(self.candidates_exactly_scored),
            ),
            (
                "candidates_proposed",
                optional_int(self.candidates_proposed),
            ),
            (
                "candidates_shortlisted",
                optional_int(self.candidates_shortlisted),
            ),
            ("checkpoint", ConfigValue::Int(self.checkpoint as i64)),
            ("peak_memory_bytes", optional_int(self.peak_memory_bytes)),
            ("policy", ConfigValue::str(self.policy.name())),
            ("priced", ConfigValue::Bool(self.priced)),
            (
                "pricing_cache_hit",
                ConfigValue::Bool(self.pricing_cache_hit),
            ),
            ("pricing_seconds", ConfigValue::Float(self.pricing_seconds)),
            (
                "selection_seconds",
                ConfigValue::Float(self.selection_seconds),
            ),
            ("stream_id", ConfigValue::Int(i64::from(self.stream_id))),
        ])
    }
}

impl PricedLibrarySummary {
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            ("budget", ConfigValue::Int(self.budget as i64)),
            ("cost_model_id", ConfigValue::str(&self.cost_model_id)),
            (
                "discovery_table_hash",
                ConfigValue::str(&self.discovery_table_hash),
            ),
            ("failed", ConfigValue::Bool(self.failed)),
            ("library_hash", ConfigValue::str(&self.library_hash)),
            (
                "logical_candidate_count",
                ConfigValue::Int(self.logical_candidate_count as i64),
            ),
            (
                "operator_signature",
                ConfigValue::str(&self.operator_signature),
            ),
            ("peak_memory_bytes", optional_int(self.peak_memory_bytes)),
            (
                "retained_count",
                ConfigValue::Int(self.retained_count as i64),
            ),
            ("runtime_seconds", ConfigValue::Float(self.runtime_seconds)),
            ("status", ConfigValue::str(&self.status)),
        ])
    }
}

/// Everything one run produced, ready to persist.
#[derive(Debug, Clone)]
pub struct RunArtifacts<'a> {
    pub run: &'a RunRecord,
    pub config: &'a ExperimentConfig,
    /// The benchmark manifest, already rendered by
    /// [`crate::benchmark::BenchmarkManifest::to_config_value`].
    pub manifest: &'a ConfigValue,
    pub streams: &'a [StreamOutcome],
}

/// Paths written by [`write_run_artifacts`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunArtifactPaths {
    pub root: PathBuf,
    pub config: PathBuf,
    pub manifest: PathBuf,
    pub task_metrics: PathBuf,
    pub library_events: PathBuf,
    pub abstractions: PathBuf,
    pub checkpoint_costs: PathBuf,
    pub pricing_index: PathBuf,
    pub logs: PathBuf,
}

/// Persist one run under `runs_root/<run_id>/` (§14.4).
///
/// An existing run directory is never overwritten. Results are the input to
/// every downstream claim, so replacing them has to be a deliberate act — the
/// same rule `mincost::write_base_complexity_artifacts` applies to the base
/// tables, for the same reason.
pub fn write_run_artifacts(
    artifacts: &RunArtifacts<'_>,
    runs_root: &Path,
) -> Result<RunArtifactPaths, RunOutputError> {
    let provenance = RunProvenance::of(artifacts.run);
    let root = runs_root.join(&artifacts.run.run_id);
    if root.exists() {
        return Err(RunOutputError::RunDirectoryExists {
            path: root.display().to_string(),
        });
    }
    fs::create_dir_all(&root)?;
    let logs = root.join(LOGS_DIRNAME);
    fs::create_dir_all(&logs)?;

    let paths = RunArtifactPaths {
        config: root.join("config.json"),
        manifest: root.join("manifest.json"),
        task_metrics: root.join("task_metrics.jsonl"),
        library_events: root.join("library_events.jsonl"),
        abstractions: root.join("abstractions.jsonl"),
        checkpoint_costs: root.join("checkpoint_costs.jsonl"),
        pricing_index: root.join("pricing_index.json"),
        logs,
        root,
    };

    write_json(
        &paths.config,
        &ConfigValue::map([
            ("experiment", artifacts.config.to_config_value()),
            ("run", artifacts.run.to_config_value()),
        ]),
    )?;
    write_json(&paths.manifest, artifacts.manifest)?;

    write_jsonl(
        &paths.task_metrics,
        artifacts
            .streams
            .iter()
            .flat_map(|stream| stream.task_metrics.iter())
            .map(|row| provenance.stamp(row.to_config_value())),
    )?;
    write_jsonl(
        &paths.library_events,
        artifacts
            .streams
            .iter()
            .flat_map(|stream| stream.library_events.iter())
            .map(|row| provenance.stamp(row.to_config_value())),
    )?;
    write_jsonl(
        &paths.abstractions,
        artifacts
            .streams
            .iter()
            .flat_map(|stream| stream.abstractions.iter())
            .map(|row| provenance.stamp(row.to_config_value())),
    )?;
    write_jsonl(
        &paths.checkpoint_costs,
        artifacts
            .streams
            .iter()
            .flat_map(|stream| stream.checkpoint_costs.iter())
            .map(|row| provenance.stamp(row.to_config_value())),
    )?;

    // One entry per distinct library hash: identical vocabularies are priced
    // once and shared, so the index is keyed by identity, not by occurrence.
    let mut index: BTreeMap<String, ConfigValue> = BTreeMap::new();
    for stream in artifacts.streams {
        for summary in &stream.priced_libraries {
            index
                .entry(summary.library_hash.clone())
                .or_insert_with(|| summary.to_config_value());
        }
    }
    write_json(
        &paths.pricing_index,
        &provenance.stamp(ConfigValue::map([
            ("libraries", ConfigValue::Map(index)),
            (
                "cache_stats",
                ConfigValue::map([
                    (
                        "entries",
                        ConfigValue::Int(
                            artifacts
                                .streams
                                .last()
                                .map_or(0, |stream| stream.cache_stats.entries)
                                as i64,
                        ),
                    ),
                    (
                        "hits",
                        ConfigValue::Int(
                            artifacts
                                .streams
                                .last()
                                .map_or(0, |stream| stream.cache_stats.hits)
                                as i64,
                        ),
                    ),
                    (
                        "misses",
                        ConfigValue::Int(
                            artifacts
                                .streams
                                .last()
                                .map_or(0, |stream| stream.cache_stats.misses)
                                as i64,
                        ),
                    ),
                ]),
            ),
        ])),
    )?;

    Ok(paths)
}

fn write_json(path: &Path, value: &ConfigValue) -> Result<(), RunOutputError> {
    let mut text = canonical_config_serialization(value);
    text.push('\n');
    fs::write(path, text)?;
    Ok(())
}

fn write_jsonl(path: &Path, rows: impl Iterator<Item = ConfigValue>) -> Result<(), RunOutputError> {
    let mut text = String::new();
    for row in rows {
        text.push_str(&canonical_compact_json(&row));
        text.push('\n');
    }
    fs::write(path, text)?;
    Ok(())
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

    // -----------------------------------------------------------------------
    // Block execution and failure handling (§11, §17)
    // -----------------------------------------------------------------------

    use crate::errors::PolicyError;
    use crate::pricing::PricingCache;
    use crate::schemas::{ExperimentConfig, RunRecord, dependency_versions};

    /// A small budget keeps these tests fast: pricing enumerates the whole
    /// 4-input universe, so the cost is dominated by `budget`, not task count.
    const TEST_BUDGET: u64 = 400;

    fn test_config() -> RunnerConfig {
        RunnerConfig {
            run_id: "test-run".to_owned(),
            budget: TEST_BUDGET,
            checkpoint_size: 2,
            cost_model: CostModel::default(),
            resource_ceiling: None,
        }
    }

    fn task(task_index: usize, target: TruthTable) -> TaskRecord {
        TaskRecord {
            stream_id: 0,
            task_index,
            target_truth_table: target,
            regime: Regime::P,
            base_mincost: 7,
            complexity_bin: 0,
            generator_seed: 1,
            hidden_program_hash: "0".repeat(64),
        }
    }

    /// Four cheap targets plus one that no small budget will reach.
    fn test_tasks() -> Vec<TaskRecord> {
        vec![
            task(0, 0xAAAA),
            task(1, 0xCCCC),
            task(2, 0x8888),
            task(3, 0xEEEE),
        ]
    }

    /// A policy whose update fails at the checkpoints named in `fail_at`.
    struct ScriptedPolicy {
        fail_at: Vec<usize>,
        calls: Vec<usize>,
    }

    impl ScriptedPolicy {
        fn new(fail_at: &[usize]) -> Self {
            Self {
                fail_at: fail_at.to_vec(),
                calls: Vec::new(),
            }
        }
    }

    impl Policy for ScriptedPolicy {
        fn name(&self) -> PolicyName {
            PolicyName::Flat
        }

        fn library_for_next_block(
            &mut self,
            _history: &HistoryView<'_>,
            checkpoint: usize,
        ) -> Result<SearchLibrary, PolicyError> {
            self.calls.push(checkpoint);
            if self.fail_at.contains(&checkpoint) {
                // Stands in for a `MineError` or an invalid candidate: what the
                // runner must do is identical for every policy-side failure.
                return Err(PolicyError::MissingExpandedRepresentative {
                    task_index: checkpoint,
                });
            }
            Ok(SearchLibrary::base())
        }
    }

    #[test]
    fn a_block_charges_each_task_its_exact_rank_or_the_full_budget() {
        let mut cache = PricingCache::new();
        let config = test_config();
        let tasks = test_tasks();
        let outcome = run_stream(
            &mut ScriptedPolicy::new(&[]),
            &tasks,
            0,
            &config,
            &mut cache,
        )
        .unwrap();

        assert_eq!(outcome.task_metrics.len(), tasks.len());
        for metric in &outcome.task_metrics {
            if metric.solved {
                let rank = metric.discovery_rank.unwrap();
                assert_eq!(metric.charged_cost, rank);
                assert!(rank <= TEST_BUDGET, "charged rank above the budget");
                assert!(metric.representative.is_some());
            } else {
                assert_eq!(metric.charged_cost, TEST_BUDGET);
                assert!(metric.discovery_rank.is_none());
            }
        }

        // One price per block, and both blocks share the base library, so the
        // cache turns the second into a hit without changing any charge.
        assert_eq!(outcome.library_events.len(), 2);
        assert_eq!(cache.stats().misses, 1);
        assert_eq!(cache.stats().hits, 1);
    }

    #[test]
    fn a_policy_failure_preserves_the_previous_library_and_records_an_event() {
        let mut cache = PricingCache::new();
        let config = test_config();
        let mut policy = ScriptedPolicy::new(&[1]);
        let outcome = run_stream(&mut policy, &test_tasks(), 0, &config, &mut cache).unwrap();

        // Rule 5: no silent substitution. The failed checkpoint keeps the exact
        // library the previous block used, and says so in the record.
        let events = &outcome.library_events;
        assert_eq!(events[0].outcome, LibraryOutcome::Activated);
        assert!(matches!(
            events[1].outcome,
            LibraryOutcome::Preserved {
                kind: LibraryFailureKind::PolicyUpdate,
                ..
            }
        ));
        assert_eq!(events[1].library_hash, events[0].library_hash);
        assert_eq!(events[1].active_concept_ids, events[0].active_concept_ids);

        // The block still ran: a failure is a recorded event, not a gap.
        assert_eq!(outcome.task_metrics.len(), 4);
        assert!(
            outcome.task_metrics[2..]
                .iter()
                .all(|metric| metric.library_hash == events[0].library_hash)
        );
    }

    #[test]
    fn a_failure_with_no_prior_library_consumes_the_block_budget() {
        let mut cache = PricingCache::new();
        let config = test_config();
        // Failing at checkpoint 0 leaves nothing to preserve (§17).
        let mut policy = ScriptedPolicy::new(&[0]);
        let outcome = run_stream(&mut policy, &test_tasks(), 0, &config, &mut cache).unwrap();

        assert!(matches!(
            outcome.library_events[0].outcome,
            LibraryOutcome::NoLibrary {
                kind: LibraryFailureKind::PolicyUpdate,
                ..
            }
        ));
        // A result, not an excluded row: the tasks are present and charged `B`.
        let first_block = &outcome.task_metrics[..2];
        assert_eq!(first_block.len(), 2);
        for metric in first_block {
            assert!(!metric.solved);
            assert_eq!(metric.charged_cost, TEST_BUDGET);
            assert_eq!(metric.active_abstractions, 0);
        }
        // The next checkpoint recovers rather than staying broken.
        assert_eq!(outcome.library_events[1].outcome, LibraryOutcome::Activated);
    }

    #[test]
    fn a_resource_ceiling_breach_is_a_recorded_failure_not_an_error() {
        let mut cache = PricingCache::new();
        let config = RunnerConfig {
            // Far below what pricing needs, so every library breaches it.
            resource_ceiling: Some(5),
            ..test_config()
        };
        let outcome = run_stream(
            &mut ScriptedPolicy::new(&[]),
            &test_tasks(),
            0,
            &config,
            &mut cache,
        )
        .unwrap();

        assert!(matches!(
            outcome.library_events[0].outcome,
            LibraryOutcome::NoLibrary {
                kind: LibraryFailureKind::ResourceCeiling,
                ..
            }
        ));
        assert!(
            outcome
                .task_metrics
                .iter()
                .all(|metric| !metric.solved && metric.charged_cost == TEST_BUDGET)
        );
        // The breached library is still indexed, so the failure is auditable.
        assert!(
            outcome
                .priced_libraries
                .iter()
                .any(|summary| summary.failed)
        );
    }

    #[test]
    fn one_pricing_cache_cannot_serve_two_resource_ceilings() {
        let mut cache = PricingCache::new();
        let library = SearchLibrary::base();
        cache
            .price_with_ceiling(&library, TEST_BUDGET, &CostModel::default(), None)
            .unwrap();
        let error = cache
            .price_with_ceiling(&library, TEST_BUDGET, &CostModel::default(), Some(10))
            .unwrap_err();
        assert!(error.to_string().contains("resource ceiling"));
    }

    #[test]
    fn a_selected_library_activates_only_for_the_next_block() {
        // The policy records the checkpoint at every call. Selection must happen
        // once per block, before it, and in order — which is what makes "no task
        // influences the library that solved it" true at the runner level too.
        let mut cache = PricingCache::new();
        let config = test_config();
        let mut policy = ScriptedPolicy::new(&[]);
        let outcome = run_stream(&mut policy, &test_tasks(), 0, &config, &mut cache).unwrap();

        assert_eq!(policy.calls, vec![0, 1]);
        for (checkpoint, event) in outcome.library_events.iter().enumerate() {
            assert_eq!(event.checkpoint, checkpoint);
        }
        for metric in &outcome.task_metrics {
            assert_eq!(
                metric.checkpoint,
                metric.task_index / config.checkpoint_size
            );
        }
    }

    #[test]
    fn run_artifacts_are_written_once_with_provenance_on_every_row() {
        let mut cache = PricingCache::new();
        let config = test_config();
        let outcome = run_stream(
            &mut ScriptedPolicy::new(&[]),
            &test_tasks(),
            0,
            &config,
            &mut cache,
        )
        .unwrap();

        let experiment = ExperimentConfig::default();
        let manifest_hash = "a".repeat(64);
        let run = RunRecord::at(
            "test-run",
            "2026-07-21T00:00:00Z",
            "abc123",
            experiment.config_hash(),
            &manifest_hash,
            dependency_versions(),
            BTreeMap::from([("experiment/master".to_owned(), 42)]),
        )
        .unwrap();
        let manifest = ConfigValue::map([("tasks", ConfigValue::List(Vec::new()))]);
        let artifacts = RunArtifacts {
            run: &run,
            config: &experiment,
            manifest: &manifest,
            streams: std::slice::from_ref(&outcome),
        };

        let root = std::env::temp_dir().join(format!("aud-runs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let paths = write_run_artifacts(&artifacts, &root).unwrap();

        for path in [
            &paths.config,
            &paths.manifest,
            &paths.task_metrics,
            &paths.library_events,
            &paths.abstractions,
            &paths.pricing_index,
        ] {
            assert!(path.exists(), "{} was not written", path.display());
        }
        assert!(paths.logs.is_dir());

        // §14.4: every row carries the full provenance quadruple.
        let metrics = fs::read_to_string(&paths.task_metrics).unwrap();
        assert_eq!(metrics.lines().count(), 4);
        for line in metrics.lines() {
            for key in [
                "\"run_id\"",
                "\"stream_id\"",
                "\"policy\"",
                "\"checkpoint\"",
                "\"configuration_hash\"",
                "\"code_commit\"",
                "\"benchmark_manifest_hash\"",
            ] {
                assert!(line.contains(key), "row is missing {key}: {line}");
            }
        }

        // Results are never silently replaced.
        assert!(write_run_artifacts(&artifacts, &root).is_err());
        fs::remove_dir_all(&root).unwrap();
    }
}
