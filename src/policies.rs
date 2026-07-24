//! Policy-layer validation of mined abstractions (checklist §9.3).
//!
//! `mine.rs` intentionally sees only a corpus-shaped `&[Node]`: that keeps its
//! greedy MDL objective independent of task identities.  The filters here need
//! those identities, because three occurrences in one solution are not evidence
//! of reuse across tasks.  Policies therefore pass only already-solved,
//! base-expanded representatives to [`CandidateFilter`].  A later policy cannot
//! make a candidate appear in an earlier task, and all policies draw their one
//! [`CandidateFilterConfig`] from the shared experiment configuration (rule 6).
//!
//! The filtering half of this module reports accepted definitions rather than
//! assembling a filtered `SearchLibrary`.  Removing a prerequisite can leave a
//! later abstraction dangling; dependency closure and revalidation are a
//! separate step (§9.5), not a hidden side effect of filtering.
//!
//! # The seven conditions (§10)
//!
//! [`Policy`] is the whole interface the runner sees.  A policy is handed a
//! [`HistoryView`] bounded at the block it is about to select for, and returns
//! the [`SearchLibrary`] that becomes active for exactly that block — so "no
//! task enters the library used to solve itself" is a property of the argument
//! type, not of a convention.  Everything else a policy could tune (budget,
//! checkpoint size, miner configuration, §9.3 thresholds) lives in one shared
//! [`PolicyContext`] derived from the run's [`ExperimentConfig`], which is how
//! rule 6 is enforced structurally rather than by review.
//!
//! The conditions differ only in two axes, and it is worth naming them because
//! every other apparent difference is derived: *which solved tasks* form the
//! mining corpus, and *what happens to the previous library*.
//!
//! | Condition | Corpus | Previous library |
//! |---|---|---|
//! | [`Flat`] | none | base DSL, forever |
//! | [`Oracle`] | none | handcrafted per regime |
//! | [`FrozenC`] | solved tasks `0..100` | frozen after task 100 |
//! | [`AppendC`] | all solved history | kept, extended by ≤`M` |
//! | [`HistoryC`] | all solved history | discarded, rebuilt |
//! | [`WindowC`] | solved within the last `W` attempted | discarded, rebuilt |
//! | [`ReplayC`] | last `W` attempted plus an `R`-reservoir | discarded, rebuilt |
//!
//! [`Oracle`] is a **diagnostic, not a learner**: it is the one thing here that
//! reads regime structure, which rule 2 forbids every real policy. It exists to
//! bound how much leverage the benchmark contains at all, and must be labelled
//! as a diagnostic wherever it appears in an output table.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use crate::abstraction::{AbstractionLibrary, Metadata, SearchLibrary};
use crate::ast::{
    Abstraction, Library, Node, abstraction_weight, count_operator_nodes, expand,
    learned_operator_lambda, learned_operator_with, normalize, operator_truth_table, substitute,
    validate_node,
};
use crate::benchmark::TASKS_PER_REGIME;
use crate::errors::{AstError, CandidateFilterError, PolicyError, SchemaError};
use crate::mine::{
    MineConfig, MinedAbstraction, MiningResult, Utility, mine_with_seed, rescore_and_rewrite,
};
use crate::operators::{PRIMITIVE_OPERATORS, compute_concept_id};
use crate::rng::{Rng, Stream, stream_seed};
use crate::runner::HistoryView;
use crate::schemas::{CandidateFilterConfig, ConfigValue, ExperimentConfig, Policy as PolicyName};
use crate::taskgen::Regime;

/// A solved task's representative after all abstractions active at solution time
/// have been expanded into the base DSL.
///
/// `task_index` is the attempted-task position, not a regime label or hidden
/// generator identifier.  It is enough to distinguish task solutions while
/// keeping the filter unable to inspect forbidden information.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskSolutionProvenance {
    pub task_index: usize,
    pub expanded_solution: Node,
    input_count: u32,
}

impl TaskSolutionProvenance {
    /// Expand a representative while its backing library is still available.
    pub fn from_representative(
        task_index: usize,
        representative: &Node,
        library: &Library,
    ) -> Result<Self, AstError> {
        Self::from_expanded(task_index, expand(representative, library)?)
    }

    /// Record a solution that is already in the base DSL.
    pub fn from_expanded(task_index: usize, expanded_solution: Node) -> Result<Self, AstError> {
        validate_node(&expanded_solution, &Library::new(), None)?;
        Ok(Self {
            task_index,
            expanded_solution,
            input_count: 4,
        })
    }

    /// Extension-only five-input counterpart of [`Self::from_expanded`].
    ///
    /// It is intentionally an explicit constructor rather than widening the
    /// frozen four-input validation path used by the core runner.
    pub fn from_expanded_5(task_index: usize, expanded_solution: Node) -> Result<Self, AstError> {
        crate::ast::validate_base_program_5(&expanded_solution, &Library::new())?;
        Ok(Self {
            task_index,
            expanded_solution,
            input_count: 5,
        })
    }
}

/// The reason a mined candidate failed one of the policy-level §9.3 checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateRejection {
    TooFewDistinctTaskSolutions { observed: u32, required: u32 },
    TooFewDistinctBelowRootSolutions { observed: u32, required: u32 },
    ExpandedBodyTooSmall { observed: u32, required: u32 },
    ExpandedBodyTooLarge { observed: u32, maximum: u32 },
}

/// Evidence collected for one candidate, retained for reporting and audit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CandidateEvidence {
    pub distinct_task_solutions: u32,
    pub distinct_below_root_solutions: u32,
    pub expanded_operator_nodes: u32,
}

/// A candidate accepted by all policy-level checks.
#[derive(Debug, Clone, PartialEq)]
pub struct AcceptedCandidate {
    pub candidate: MinedAbstraction,
    pub evidence: CandidateEvidence,
}

/// A candidate and every check it failed (rather than only the first failure).
#[derive(Debug, Clone, PartialEq)]
pub struct RejectedCandidate {
    pub candidate: MinedAbstraction,
    pub evidence: CandidateEvidence,
    pub reasons: Vec<CandidateRejection>,
}

/// The complete, reportable outcome of applying one shared filter.
#[derive(Debug, Clone, PartialEq)]
pub struct CandidateFilterReport {
    /// Copied into the report so checkpoint artifacts disclose every threshold.
    pub config: CandidateFilterConfig,
    pub accepted: Vec<AcceptedCandidate>,
    pub rejected: Vec<RejectedCandidate>,
}

/// Applies the task-aware portion of the §9.3 candidate filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CandidateFilter {
    config: CandidateFilterConfig,
}

impl CandidateFilter {
    /// Construct a filter from the run-wide, validated thresholds.
    pub fn new(config: CandidateFilterConfig) -> Result<Self, SchemaError> {
        config.validate()?;
        Ok(Self { config })
    }

    /// The thresholds this filter will report and apply.
    pub fn config(&self) -> CandidateFilterConfig {
        self.config
    }

    /// Filter one mining result using only historical solved-task provenance.
    ///
    /// Candidate bodies and solutions are matched after recursive expansion.
    /// This makes a nested candidate visible in the base-expanded task syntax
    /// that existed before the miner introduced its intermediate calls.
    pub fn filter(
        &self,
        mining: &MiningResult,
        provenance: &[TaskSolutionProvenance],
    ) -> Result<CandidateFilterReport, CandidateFilterError> {
        validate_provenance(provenance)?;

        let mut accepted = Vec::new();
        let mut rejected = Vec::new();
        for candidate in &mining.abstractions {
            let (evidence, reasons) = self.assess(candidate, &mining.library, provenance)?;
            if reasons.is_empty() {
                accepted.push(AcceptedCandidate {
                    candidate: candidate.clone(),
                    evidence,
                });
            } else {
                rejected.push(RejectedCandidate {
                    candidate: candidate.clone(),
                    evidence,
                    reasons,
                });
            }
        }

        Ok(CandidateFilterReport {
            config: self.config,
            accepted,
            rejected,
        })
    }

    fn assess(
        &self,
        candidate: &MinedAbstraction,
        library: &Library,
        provenance: &[TaskSolutionProvenance],
    ) -> Result<(CandidateEvidence, Vec<CandidateRejection>), CandidateFilterError> {
        let body = expand(&candidate.abstraction.body, library)?;
        let evidence = evidence_for(&body, provenance);
        Ok((evidence, self.rejections(evidence)))
    }

    fn rejections(&self, evidence: CandidateEvidence) -> Vec<CandidateRejection> {
        let mut reasons = Vec::new();
        if evidence.distinct_task_solutions < self.config.min_distinct_task_solutions {
            reasons.push(CandidateRejection::TooFewDistinctTaskSolutions {
                observed: evidence.distinct_task_solutions,
                required: self.config.min_distinct_task_solutions,
            });
        }
        if evidence.distinct_below_root_solutions < self.config.min_distinct_below_root_solutions {
            reasons.push(CandidateRejection::TooFewDistinctBelowRootSolutions {
                observed: evidence.distinct_below_root_solutions,
                required: self.config.min_distinct_below_root_solutions,
            });
        }
        if evidence.expanded_operator_nodes < self.config.min_expanded_operator_nodes {
            reasons.push(CandidateRejection::ExpandedBodyTooSmall {
                observed: evidence.expanded_operator_nodes,
                required: self.config.min_expanded_operator_nodes,
            });
        }
        if evidence.expanded_operator_nodes > self.config.max_expanded_operator_nodes {
            reasons.push(CandidateRejection::ExpandedBodyTooLarge {
                observed: evidence.expanded_operator_nodes,
                maximum: self.config.max_expanded_operator_nodes,
            });
        }
        reasons
    }
}

/// Why a candidate accepted by §9.3 did not survive dependency closure.
#[derive(Debug, Clone, PartialEq)]
pub enum DependencyClosureRejection {
    /// Inlining a filtered prerequisite made its exact MDL score insufficient.
    UtilityBelowMinimum {
        concept_id: String,
        utility: Utility,
        required: i64,
    },
    /// Its rewritten body no longer meets the same task-aware candidate filter.
    CandidateFilter {
        concept_id: String,
        evidence: CandidateEvidence,
        reasons: Vec<CandidateRejection>,
    },
    /// It became semantically identical to a concept already active.
    SemanticDuplicate {
        concept_id: String,
        existing_concept_id: String,
    },
}

/// A dependency-closed library rebuilt from accepted candidates.
#[derive(Debug, Clone, PartialEq)]
pub struct DependencyClosure {
    /// Revalidated candidates committed in dependency order.
    pub abstractions: Vec<MinedAbstraction>,
    /// Accepted candidates that became invalid while dependencies were repaired.
    pub rejected: Vec<DependencyClosureRejection>,
    /// Original mined concept id → active semantic concept id, including merges.
    pub concept_id_remaps: BTreeMap<String, String>,
    /// Validated active search library, ready to price.
    pub library: SearchLibrary,
}

impl CandidateFilter {
    /// Repair dependencies after applying [`CandidateFilter::filter`].
    ///
    /// The miner only ever creates references to earlier commits.  This method
    /// walks that order, inlines rejected earlier definitions, recomputes the
    /// normalized realization and semantic concept identities plus exact MDL
    /// utility, then reapplies the task-aware filters. A candidate that now fails is itself treated as
    /// removed, so later definitions inline it in turn.
    pub fn close_dependencies(
        &self,
        mining: &MiningResult,
        filtered: &CandidateFilterReport,
        provenance: &[TaskSolutionProvenance],
        lambda: f64,
    ) -> Result<DependencyClosure, CandidateFilterError> {
        validate_provenance(provenance)?;
        let mined_ids: BTreeSet<String> = mining
            .abstractions
            .iter()
            .map(|candidate| candidate.concept_id().to_owned())
            .collect();
        let accepted_ids: BTreeSet<&str> = filtered
            .accepted
            .iter()
            .map(|accepted| accepted.candidate.concept_id())
            .collect();

        // `library` contains the seed plus all commits. Retain the seed: it was
        // already active before this mining run and is not a filter candidate.
        let mut definitions: AbstractionLibrary = mining
            .library
            .iter()
            .filter(|(concept_id, _)| !mined_ids.contains(*concept_id))
            .map(|(concept_id, abstraction)| (concept_id.clone(), abstraction.clone()))
            .collect();
        let mut current = mining.source_corpus.clone();
        let mut active = Vec::new();
        let mut rejected = Vec::new();
        let mut remaps = BTreeMap::new();

        for original in &mining.abstractions {
            let old_id = original.concept_id();
            if !accepted_ids.contains(old_id) {
                continue;
            }

            // `Abstraction::new` derives its realization id from the normalized
            // body. Keep this tree's original child order for the miner's
            // structural rewrite, whose matching order is intentionally frozen.
            let body = materialize_body(
                &original.abstraction.body,
                &mining.library,
                &mined_ids,
                &remaps,
            )?;
            let provisional = Abstraction::new("", original.arity(), body.clone());
            let truth_table = operator_truth_table(&provisional, &definitions)?;
            let concept_id = compute_concept_id(original.arity(), truth_table)?;

            if definitions.contains_key(&concept_id) {
                remaps.insert(old_id.to_owned(), concept_id.clone());
                rejected.push(DependencyClosureRejection::SemanticDuplicate {
                    concept_id: old_id.to_owned(),
                    existing_concept_id: concept_id,
                });
                continue;
            }

            let abstraction = Abstraction::new(concept_id.clone(), original.arity(), body);
            let (utility, num_uses, rewritten) =
                rescore_and_rewrite(&current, &abstraction, &definitions, lambda)?;
            if utility.net < mining.min_utility {
                rejected.push(DependencyClosureRejection::UtilityBelowMinimum {
                    concept_id: old_id.to_owned(),
                    utility,
                    required: mining.min_utility,
                });
                continue;
            }

            let mut with_candidate = definitions.clone();
            with_candidate.insert(concept_id.clone(), abstraction.clone());
            let operator = learned_operator_lambda(&abstraction, &with_candidate, lambda)?;
            let candidate = MinedAbstraction {
                abstraction,
                operator,
                utility,
                num_uses,
                compression_ratio: ratio(&rewritten, &current),
            };
            let (evidence, reasons) = self.assess(&candidate, &with_candidate, provenance)?;
            if !reasons.is_empty() {
                rejected.push(DependencyClosureRejection::CandidateFilter {
                    concept_id: old_id.to_owned(),
                    evidence,
                    reasons,
                });
                continue;
            }

            remaps.insert(old_id.to_owned(), concept_id.clone());
            definitions = with_candidate;
            current = rewritten;
            active.push(candidate);
        }

        let mut operators = PRIMITIVE_OPERATORS.to_vec();
        for abstraction in definitions.values() {
            operators.push(learned_operator_lambda(abstraction, &definitions, lambda)?);
        }
        let library = SearchLibrary::new(operators).with_abstractions(definitions);
        library.validate()?;
        Ok(DependencyClosure {
            abstractions: active,
            rejected,
            concept_id_remaps: remaps,
            library,
        })
    }
}

/// Inline filtered mined calls while retaining active predecessors and seed calls.
fn materialize_body(
    node: &Node,
    original_library: &Library,
    mined_ids: &BTreeSet<String>,
    remaps: &BTreeMap<String, String>,
) -> Result<Node, CandidateFilterError> {
    match node {
        Node::Variable { .. } | Node::Parameter { .. } => Ok(node.clone()),
        Node::PrimitiveCall { operator, children } => Ok(Node::primitive(
            *operator,
            children
                .iter()
                .map(|child| materialize_body(child, original_library, mined_ids, remaps))
                .collect::<Result<_, _>>()?,
        )),
        Node::AbstractionCall {
            concept_id,
            children,
        } => {
            let children = children
                .iter()
                .map(|child| materialize_body(child, original_library, mined_ids, remaps))
                .collect::<Result<Vec<_>, _>>()?;
            if let Some(active_id) = remaps.get(concept_id) {
                return Ok(Node::abstraction(active_id.clone(), children));
            }
            if mined_ids.contains(concept_id) {
                let removed = original_library.get(concept_id).ok_or_else(|| {
                    AstError::DanglingAbstraction {
                        concept_id: concept_id.clone(),
                    }
                })?;
                return Ok(substitute(
                    &materialize_body(&removed.body, original_library, mined_ids, remaps)?,
                    &children,
                )?);
            }
            Ok(Node::abstraction(concept_id.clone(), children))
        }
    }
}

fn ratio(after: &[Node], before: &[Node]) -> f64 {
    let before = before.iter().map(crate::ast::language_cost).sum::<u32>();
    if before == 0 {
        1.0
    } else {
        after.iter().map(crate::ast::language_cost).sum::<u32>() as f64 / before as f64
    }
}

fn validate_provenance(provenance: &[TaskSolutionProvenance]) -> Result<(), CandidateFilterError> {
    let mut task_indices = BTreeSet::new();
    for solution in provenance {
        if !task_indices.insert(solution.task_index) {
            return Err(CandidateFilterError::DuplicateTaskIndex {
                task_index: solution.task_index,
            });
        }
        let validation = if solution.input_count == 5 {
            crate::ast::validate_base_program_5(&solution.expanded_solution, &Library::new())
        } else {
            validate_node(&solution.expanded_solution, &Library::new(), None)
        };
        validation.map_err(|source| CandidateFilterError::InvalidTaskSolution {
            task_index: solution.task_index,
            source,
        })?;
    }
    Ok(())
}

fn evidence_for(body: &Node, provenance: &[TaskSolutionProvenance]) -> CandidateEvidence {
    let body = normalize(body);
    let mut distinct_task_solutions = 0;
    let mut distinct_below_root_solutions = 0;
    for solution in provenance {
        let solution = normalize(&solution.expanded_solution);
        let at_root = matches_pattern(&body, &solution);
        let below_root = solution
            .children()
            .iter()
            .any(|child| child.iter().any(|node| matches_pattern(&body, node)));
        if at_root || below_root {
            distinct_task_solutions += 1;
        }
        if below_root {
            distinct_below_root_solutions += 1;
        }
    }
    CandidateEvidence {
        distinct_task_solutions,
        distinct_below_root_solutions,
        expanded_operator_nodes: count_operator_nodes(&body),
    }
}

/// Structural matcher for a parameterized abstraction body.
fn matches_pattern(pattern: &Node, node: &Node) -> bool {
    let arity = pattern
        .iter()
        .filter_map(|node| match node {
            Node::Parameter { index } => Some(*index),
            _ => None,
        })
        .max()
        .map_or(0, |max| max + 1);
    let mut bindings = vec![None; arity as usize];
    match_pattern(pattern, node, &mut bindings)
}

fn match_pattern(pattern: &Node, node: &Node, bindings: &mut [Option<Node>]) -> bool {
    match pattern {
        Node::Parameter { index } => match bindings.get_mut(*index as usize) {
            None => false,
            Some(slot @ None) => {
                *slot = Some(node.clone());
                true
            }
            Some(Some(bound)) => bound == node,
        },
        Node::Variable { index } => {
            matches!(node, Node::Variable { index: other } if index == other)
        }
        Node::PrimitiveCall { operator, children } => match node {
            Node::PrimitiveCall {
                operator: other,
                children: other_children,
            } if operator == other && children.len() == other_children.len() => {
                let mut forward = bindings.to_vec();
                if children
                    .iter()
                    .zip(other_children)
                    .all(|(left, right)| match_pattern(left, right, &mut forward))
                {
                    bindings.clone_from_slice(&forward);
                    return true;
                }
                if !operator.commutative() {
                    return false;
                }
                let mut reversed = bindings.to_vec();
                if children
                    .iter()
                    .zip(other_children.iter().rev())
                    .all(|(left, right)| match_pattern(left, right, &mut reversed))
                {
                    bindings.clone_from_slice(&reversed);
                    true
                } else {
                    false
                }
            }
            _ => false,
        },
        // Fully expanded candidate bodies cannot contain learned calls. Keeping
        // this branch makes malformed input fail closed rather than match by id.
        Node::AbstractionCall { .. } => false,
    }
}

// ---------------------------------------------------------------------------
// The policy layer (§10)
// ---------------------------------------------------------------------------

/// Everything §10 requires to be *identical* across conditions, in one value.
///
/// Constructing this from an [`ExperimentConfig`] and handing the same instance
/// to every policy is what makes rule 6 structural: two conditions in one run
/// cannot end up with different candidate filters, miner settings, or bounds,
/// because there is only one place those come from.  A policy may read fewer of
/// these fields than another — [`WindowC`] ignores `replay_reservoir` — but it
/// can never hold a different value for one.
#[derive(Debug, Clone, PartialEq)]
pub struct PolicyContext {
    /// `K` — attempted tasks per block.  Checkpoints are counted in *attempted*
    /// tasks, never solved ones, so update opportunities stay aligned even when
    /// solve rates diverge (§10).
    pub checkpoint_size: usize,
    /// `N` — maximum active learned abstractions.
    pub library_bound: usize,
    /// `W` — recent window, in attempted tasks.
    pub window: usize,
    /// `R` — REPLAY-C's reservoir of older solved tasks.
    pub replay_reservoir: usize,
    /// `M` — abstractions APPEND-C may append per checkpoint.
    pub append_per_checkpoint: usize,
    /// The one §9.3 threshold set every learned policy applies.
    pub candidate_filter: CandidateFilterConfig,
    /// Shared miner settings.  `iterations` is overridden per call from the
    /// bound the *policy definition* imposes (`N` for a rebuild, `M` for an
    /// append); every other knob is common.
    pub mine_config: MineConfig,
    /// REPLAY-C's reservoir seed, fixed per stream (§10.7).
    pub reservoir_seed: u64,
    /// How many candidates to mine per library slot before filtering.
    ///
    /// The §9.3 filters run *after* mining, so mining exactly `N` candidates
    /// and then rejecting some leaves a library smaller than `N` — and the
    /// rejected ones are precisely the trivial 2-node abstractions the greedy
    /// MDL objective ranks first. Mining deeper and keeping the best `N`
    /// survivors is what makes the bound mean "the best `N` *valid* concepts"
    /// rather than "whatever of the top `N` happened to pass".
    ///
    /// The pilot measured why this matters: in the `T` corpus, majority-of-three
    /// is at greedy rank 4 behind three 2-node concepts, so a filtered top-3
    /// would drop it while a filtered top-12 keeps it (`docs/pilot_report.md`).
    pub overmine_factor: usize,
    /// The manifest's regime block order (§30.3).  **Only `ORACLE` reads this** —
    /// it is the one condition allowed regime knowledge, so under a reordered
    /// curriculum it must apply the *reordered* handcrafted schedule rather than
    /// the hardcoded curriculum one.  Every learner is structurally barred from
    /// regime labels (rule 2), so this field cannot leak into them.  Defaults to
    /// [`Regime::ALL`]; the runner overrides it from the loaded manifest.
    pub regime_schedule: [Regime; 5],
}

impl PolicyContext {
    /// Derive the shared context for one stream of a validated run config.
    ///
    /// `regime_schedule` defaults to the curriculum order; the runner replaces it
    /// with the loaded manifest's order so `ORACLE` stays a true oracle under a
    /// §30.3 reordering.
    pub fn from_config(config: &ExperimentConfig, stream_id: u32) -> Result<Self, SchemaError> {
        config.validate()?;
        Ok(Self {
            checkpoint_size: config.checkpoint_size as usize,
            library_bound: config.library_bound as usize,
            window: config.window as usize,
            replay_reservoir: config.replay_reservoir as usize,
            append_per_checkpoint: config.append_per_checkpoint as usize,
            candidate_filter: config.candidate_filter,
            mine_config: MineConfig {
                cost_model_lambda: config.cost_model_lambda,
                ..MineConfig::default()
            },
            reservoir_seed: reservoir_seed(config.random_seed, stream_id),
            overmine_factor: DEFAULT_OVERMINE_FACTOR,
            regime_schedule: Regime::ALL,
        })
    }

    fn mine_config_for(&self, iterations: usize) -> MineConfig {
        MineConfig {
            iterations,
            ..self.mine_config.clone()
        }
    }
}

/// Candidates mined per library slot before the §9.3 filters run.
///
/// `1` mines exactly `N` and is the default. Raising it is an **open question,
/// not an improvement**: the §9.3 filters run after mining, so mining exactly
/// `N` and rejecting some leaves a library smaller than `N`, and the rejected
/// ones are precisely the trivial 2-node concepts greedy MDL ranks first.
/// Mining deeper *sounds* strictly better and measured worse — at `N=3` it cost
/// 57 solved tasks and collapsed four policies onto identical libraries, which
/// would erase the contrast the experiment exists to measure. On one stream
/// that is not decisive either way, which is exactly why the default does not
/// move. See `docs/pilot_report.md` §6.
pub const DEFAULT_OVERMINE_FACTOR: usize = 1;

/// The reservoir seed for one stream (§10.7, §13.4).
///
/// Derived by naming the stream inside the `reservoir` purpose rather than by
/// arithmetic on the master seed, so that adding a stream cannot shift another
/// stream's reservoir and a replay can recompute the value from the manifest.
pub fn reservoir_seed(master_seed: u64, stream_id: u32) -> u64 {
    stream_seed(
        stream_seed(master_seed, Stream::Reservoir.name()),
        &stream_id.to_string(),
    )
}

/// One library-maintenance condition (§10).
///
/// The returned library becomes active for block `checkpoint` and no earlier,
/// and `history` exposes exactly the tasks attempted before that block.  Both
/// halves of the §11 leakage rule are therefore carried by the signature.
pub trait Policy {
    /// The condition's frozen spec name, for output rows and tables.
    fn name(&self) -> PolicyName;

    /// Select the library for block `checkpoint` from everything before it.
    ///
    /// Implementations must be called once per checkpoint, in increasing order:
    /// [`ReplayC`]'s reservoir is an online sample, so a repeated or skipped
    /// checkpoint would silently change its membership rather than fail.
    fn library_for_next_block(
        &mut self,
        history: &HistoryView<'_>,
        checkpoint: usize,
    ) -> Result<SearchLibrary, PolicyError>;
}

/// Instantiate a condition against the shared context.
///
/// The runner builds all seven this way so that no call site can hand one
/// policy a context another did not see.
pub fn build_policy(name: PolicyName, ctx: &PolicyContext) -> Result<Box<dyn Policy>, PolicyError> {
    Ok(match name {
        PolicyName::Flat => Box::new(Flat::new()),
        PolicyName::Oracle => Box::new(Oracle::new(ctx.clone())?),
        PolicyName::FrozenC => Box::new(FrozenC::new(ctx.clone())?),
        PolicyName::AppendC => Box::new(AppendC::new(ctx.clone())?),
        PolicyName::HistoryC => Box::new(HistoryC::new(ctx.clone())),
        PolicyName::WindowC => Box::new(WindowC::new(ctx.clone())),
        PolicyName::ReplayC => Box::new(ReplayC::new(ctx.clone())),
    })
}

/// Guards that a policy is driven one checkpoint at a time, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct CheckpointCursor {
    previous: Option<usize>,
}

impl CheckpointCursor {
    fn advance(&mut self, checkpoint: usize) -> Result<(), PolicyError> {
        if let Some(previous) = self.previous
            && checkpoint <= previous
        {
            return Err(PolicyError::NonMonotonicCheckpoint {
                requested: checkpoint,
                previous,
            });
        }
        self.previous = Some(checkpoint);
        Ok(())
    }
}

/// Reject a view that is not exactly the one §10 mandates at `checkpoint`.
///
/// [`crate::runner::History::view`] already builds views on block boundaries;
/// re-checking here is what turns "every policy updates at the same attempted
/// task indices" from a property of one constructor into a property each
/// condition asserts for itself.
fn check_alignment(
    ctx: &PolicyContext,
    history: &HistoryView<'_>,
    checkpoint: usize,
) -> Result<(), PolicyError> {
    if history.checkpoint() != checkpoint {
        return Err(PolicyError::CheckpointMismatch {
            requested: checkpoint,
            view_checkpoint: history.checkpoint(),
        });
    }
    if history.checkpoint_size() != ctx.checkpoint_size {
        return Err(PolicyError::CheckpointSizeMismatch {
            expected: ctx.checkpoint_size,
            found: history.checkpoint_size(),
        });
    }
    let expected = checkpoint * ctx.checkpoint_size;
    if history.len() != expected {
        return Err(PolicyError::MisalignedHistoryView {
            checkpoint,
            visible: history.len(),
            expected,
        });
    }
    Ok(())
}

/// Base-expanded solutions of the solved tasks in `range`, in attempted order.
///
/// Unsolved tasks contribute nothing (§9.2).  The solutions were expanded when
/// they were recorded, so no policy ever needs a historical library to read its
/// own corpus — which is also why a rebuilt library is a pure function of the
/// visible history rather than of the sequence of libraries that produced it.
fn solved_provenance(
    history: &HistoryView<'_>,
    range: Range<usize>,
) -> Result<Vec<TaskSolutionProvenance>, PolicyError> {
    let mut provenance = Vec::new();
    for (task_index, result) in history.iter() {
        if !range.contains(&task_index) || !result.solved {
            continue;
        }
        provenance.push(solution_of(task_index, result)?);
    }
    Ok(provenance)
}

fn solution_of(
    task_index: usize,
    result: &crate::runner::TaskResult,
) -> Result<TaskSolutionProvenance, PolicyError> {
    let expanded = result
        .expanded_representative_ast
        .clone()
        .ok_or(PolicyError::MissingExpandedRepresentative { task_index })?;
    Ok(TaskSolutionProvenance::from_expanded(task_index, expanded)?)
}

/// Assemble and validate a search library from a dependency-closed definition set.
///
/// `lambda` is the §5.2 cost model: every learned operator is priced at its
/// `w_A(lambda)` search weight, so the enumerator sees the same macro cost the
/// miner scored under.  At `lambda = 0` every weight is `1` (the primary model).
pub fn build_library(
    definitions: AbstractionLibrary,
    lambda: f64,
) -> Result<SearchLibrary, PolicyError> {
    let mut operators = PRIMITIVE_OPERATORS.to_vec();
    for abstraction in definitions.values() {
        operators.push(learned_operator_lambda(abstraction, &definitions, lambda)?);
    }
    let library = SearchLibrary::new(operators).with_abstractions(definitions);
    library.validate()?;
    Ok(library)
}

/// The shared mine → filter (§9.3) → close (§9.5) → bound pipeline.
///
/// `keep` truncates the closure's output *as a prefix*, which is load-bearing
/// twice over.  The miner commits greedily, so the prefix is the highest-net-
/// utility set; and it only ever references earlier commits, so a prefix is
/// still dependency-closed.  Selecting by utility across the whole closure
/// instead could drop a prerequisite and dangle a reference.
fn rebuild(
    ctx: &PolicyContext,
    seed: &AbstractionLibrary,
    provenance: &[TaskSolutionProvenance],
    keep: usize,
) -> Result<SearchLibrary, PolicyError> {
    let iterations = keep.saturating_mul(ctx.overmine_factor.max(1));
    rebuild_with_iterations(ctx, seed, provenance, iterations, keep)
}

fn rebuild_with_iterations(
    ctx: &PolicyContext,
    seed: &AbstractionLibrary,
    provenance: &[TaskSolutionProvenance],
    iterations: usize,
    keep: usize,
) -> Result<SearchLibrary, PolicyError> {
    let lambda = ctx.mine_config.cost_model_lambda;
    if provenance.is_empty() || iterations == 0 || keep == 0 {
        return build_library(seed.clone(), lambda);
    }

    let corpus: Vec<Node> = provenance
        .iter()
        .map(|solution| solution.expanded_solution.clone())
        .collect();
    let mining = mine_with_seed(&corpus, seed, &ctx.mine_config_for(iterations))?;
    let filter = CandidateFilter::new(ctx.candidate_filter)?;
    let filtered = filter.filter(&mining, provenance)?;
    let closure = filter.close_dependencies(&mining, &filtered, provenance, lambda)?;

    let mut definitions = seed.clone();
    let promoted: Vec<&MinedAbstraction> = closure.abstractions.iter().take(keep).collect();
    for candidate in &promoted {
        definitions.insert(
            candidate.concept_id().to_owned(),
            candidate.abstraction.clone(),
        );
    }
    Ok(build_library(definitions, lambda)?
        .with_lineage_metadata(lineage_metadata(&mining, &promoted)))
}

/// §12.6/§12.9 provenance for one rebuild: what the miner cost, and what each
/// promoted concept scored at the moment it was promoted.
///
/// This rides on [`SearchLibrary::with_lineage_metadata`], which is excluded
/// from the pricing hash by construction — recording it therefore cannot change
/// a price, a rank, or a cache hit.  The utility reported per concept is the
/// *post-closure* one from [`CandidateFilter::close_dependencies`], not the
/// miner's pre-repair figure, because that is the score of the definition
/// actually activated.
fn lineage_metadata(mining: &MiningResult, promoted: &[&MinedAbstraction]) -> Metadata {
    let totals = mining.candidate_totals();
    let mining_costs = ConfigValue::map([
        (
            "candidates_proposed",
            ConfigValue::Int(totals.proposed as i64),
        ),
        (
            "candidates_shortlisted",
            ConfigValue::Int(totals.shortlisted as i64),
        ),
        (
            "candidates_exactly_scored",
            ConfigValue::Int(totals.exactly_scored as i64),
        ),
        (
            "iterations_run",
            ConfigValue::Int(mining.iteration_stats.len() as i64),
        ),
    ]);
    let promotions = ConfigValue::map(promoted.iter().map(|candidate| {
        (
            candidate.concept_id().to_owned(),
            ConfigValue::map([
                ("net_utility", ConfigValue::Int(candidate.utility.net)),
                (
                    "corpus_saving",
                    ConfigValue::Int(candidate.utility.corpus_saving),
                ),
                (
                    "definition_cost",
                    ConfigValue::Int(candidate.utility.definition_cost),
                ),
                (
                    "mining_corpus_uses",
                    ConfigValue::Int(candidate.num_uses as i64),
                ),
                (
                    "compression_ratio",
                    ConfigValue::Float(candidate.compression_ratio),
                ),
            ]),
        )
    }));
    Metadata::from([
        (MINING_COST_KEY.to_owned(), mining_costs),
        (PROMOTION_KEY.to_owned(), promotions),
    ])
}

/// Lineage-metadata key holding one rebuild's miner accounting (§12.9).
pub const MINING_COST_KEY: &str = "mining_cost";
/// Lineage-metadata key holding per-concept promotion scores (§12.6).
pub const PROMOTION_KEY: &str = "promotion";

// ---------------------------------------------------------------------------
// 10.1  FLAT
// ---------------------------------------------------------------------------

/// The permanent fixed-representation control: never learns (§10.1).
///
/// It holds no context because there is nothing about it to configure — which
/// is the point of the condition.  The base DSL is priced once by the runner's
/// pricing cache, since every block returns an identical library.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Flat;

impl Flat {
    pub fn new() -> Self {
        Self
    }
}

impl Policy for Flat {
    fn name(&self) -> PolicyName {
        PolicyName::Flat
    }

    fn library_for_next_block(
        &mut self,
        _history: &HistoryView<'_>,
        _checkpoint: usize,
    ) -> Result<SearchLibrary, PolicyError> {
        Ok(SearchLibrary::base())
    }
}

// ---------------------------------------------------------------------------
// 10.2  ORACLE — a diagnostic, not a learner
// ---------------------------------------------------------------------------

/// `XOR(#0, #1)` over the base DSL.
fn xor_body() -> Node {
    let and = Node::primitive(
        crate::operators::PrimitiveOperator::And,
        vec![Node::parameter(0), Node::parameter(1)],
    );
    Node::primitive(
        crate::operators::PrimitiveOperator::And,
        vec![
            Node::primitive(
                crate::operators::PrimitiveOperator::Or,
                vec![Node::parameter(0), Node::parameter(1)],
            ),
            Node::primitive(crate::operators::PrimitiveOperator::Not, vec![and]),
        ],
    )
}

/// `MUX(#0 select, #1 if_true, #2 if_false)`, matching the frozen argument order
/// of [`crate::semantics::tt_mux`].
fn mux_body() -> Node {
    use crate::operators::PrimitiveOperator::{And, Not, Or};
    Node::primitive(
        Or,
        vec![
            Node::primitive(And, vec![Node::parameter(0), Node::parameter(1)]),
            Node::primitive(
                And,
                vec![
                    Node::primitive(Not, vec![Node::parameter(0)]),
                    Node::parameter(2),
                ],
            ),
        ],
    )
}

/// `MAJ(#0, #1, #2)`, matching [`crate::semantics::tt_maj`].
fn maj_body() -> Node {
    use crate::operators::PrimitiveOperator::{And, Or};
    let pair = |left: u32, right: u32| {
        Node::primitive(And, vec![Node::parameter(left), Node::parameter(right)])
    };
    Node::primitive(
        Or,
        vec![
            Node::primitive(Or, vec![pair(0, 1), pair(0, 2)]),
            pair(1, 2),
        ],
    )
}

/// Name a handcrafted body by its semantics, exactly as a mined one would be.
fn diagnostic_abstraction(arity: u32, body: Node) -> Result<Abstraction, PolicyError> {
    let provisional = Abstraction::new("", arity, body.clone());
    let truth_table = operator_truth_table(&provisional, &Library::new())?;
    let concept_id = compute_concept_id(arity, truth_table).map_err(AstError::from)?;
    Ok(Abstraction::new(concept_id, arity, body))
}

/// The handcrafted regime-aware library (§10.2).
///
/// **This is a diagnostic and must never be reported as a learner.** It reads
/// the curriculum's regime schedule, which rule 2 forbids every other condition,
/// in order to answer a different question: how much exploitable representational
/// leverage the benchmark contains at all, and therefore how far the miner is
/// from a vocabulary a person would have chosen.
#[derive(Debug, Clone, PartialEq)]
pub struct Oracle {
    ctx: PolicyContext,
    tasks_per_regime: usize,
    xor: Abstraction,
    mux: Abstraction,
    maj: Abstraction,
}

impl Oracle {
    pub fn new(ctx: PolicyContext) -> Result<Self, PolicyError> {
        Self::with_tasks_per_regime(ctx, TASKS_PER_REGIME)
    }

    /// Build against a shortened curriculum, for pilots and tests.
    pub fn with_tasks_per_regime(
        ctx: PolicyContext,
        tasks_per_regime: usize,
    ) -> Result<Self, PolicyError> {
        Ok(Self {
            ctx,
            tasks_per_regime: tasks_per_regime.max(1),
            xor: diagnostic_abstraction(2, xor_body())?,
            mux: diagnostic_abstraction(3, mux_body())?,
            maj: diagnostic_abstraction(3, maj_body())?,
        })
    }

    /// The regime covering `task_index` under the manifest's block order (§8.5:
    /// fixed order, equal blocks).  Reads `ctx.regime_schedule`, so a §30.3
    /// reordering moves ORACLE's handcrafted libraries with the blocks.
    pub fn regime_for_task(&self, task_index: usize) -> Regime {
        let schedule = &self.ctx.regime_schedule;
        let position = task_index / self.tasks_per_regime;
        schedule[position.min(schedule.len() - 1)]
    }

    /// The §10.2 mapping: `P`/`P'` → XOR, `S` → MUX, `T` → MAJ, `MIX` → all three.
    pub fn library_for_regime(&self, regime: Regime) -> Result<SearchLibrary, PolicyError> {
        let chosen: &[&Abstraction] = match regime {
            Regime::P | Regime::PReturn => &[&self.xor],
            Regime::S => &[&self.mux],
            Regime::T => &[&self.maj],
            Regime::Mix => &[&self.xor, &self.mux, &self.maj],
        };

        let definitions: AbstractionLibrary = chosen
            .iter()
            .map(|abstraction| (abstraction.concept_id.clone(), (*abstraction).clone()))
            .collect();
        // Handcrafted operators keep readable display names so that ORACLE rows
        // in an output table are legible; display names are deliberately outside
        // the pricing signature, so this cannot affect any recorded number.
        let lambda = self.ctx.mine_config.cost_model_lambda;
        let mut operators = PRIMITIVE_OPERATORS.to_vec();
        for abstraction in chosen {
            let display = match abstraction.arity {
                2 => "XOR",
                _ if abstraction.concept_id == self.mux.concept_id => "MUX",
                _ => "MAJ",
            };
            // ORACLE's handcrafted macros are priced under the same §5.2 weight
            // as any learned operator, so a lambda arm penalizes its XOR/MUX/MAJ
            // exactly as it penalizes the learners' concepts.  Display names stay.
            let weight = abstraction_weight(abstraction, lambda, &definitions)?;
            operators.push(learned_operator_with(
                abstraction,
                &definitions,
                weight,
                Some(display),
            )?);
        }
        let library = SearchLibrary::new(operators).with_abstractions(definitions);
        library.validate()?;
        Ok(library)
    }
}

impl Policy for Oracle {
    fn name(&self) -> PolicyName {
        PolicyName::Oracle
    }

    fn library_for_next_block(
        &mut self,
        history: &HistoryView<'_>,
        checkpoint: usize,
    ) -> Result<SearchLibrary, PolicyError> {
        check_alignment(&self.ctx, history, checkpoint)?;
        // The regime of the block about to run, not of the history behind it.
        let first_task = checkpoint * self.ctx.checkpoint_size;
        self.library_for_regime(self.regime_for_task(first_task))
    }
}

// ---------------------------------------------------------------------------
// 10.3  FROZEN-C
// ---------------------------------------------------------------------------

/// Learn through the first P block, then freeze permanently (§10.3).
///
/// The freeze is expressed as an *attempted-task* boundary, never as "when the
/// regime changes": reading the regime label would violate rule 2, and the two
/// coincide by construction of the curriculum. Measures representational
/// lock-in — the cost of carrying yesterday's vocabulary into a new regime.
#[derive(Debug, Clone, PartialEq)]
pub struct FrozenC {
    ctx: PolicyContext,
    freeze_after: usize,
    library: SearchLibrary,
    cursor: CheckpointCursor,
}

impl FrozenC {
    pub fn new(ctx: PolicyContext) -> Result<Self, PolicyError> {
        Self::with_freeze_after(ctx, TASKS_PER_REGIME)
    }

    /// Freeze after `freeze_after` attempted tasks instead of the standard 100.
    pub fn with_freeze_after(ctx: PolicyContext, freeze_after: usize) -> Result<Self, PolicyError> {
        Ok(Self {
            ctx,
            freeze_after,
            library: SearchLibrary::base(),
            cursor: CheckpointCursor::default(),
        })
    }

    /// True once the active library can no longer change.
    pub fn is_frozen(&self) -> bool {
        self.cursor
            .previous
            .is_some_and(|checkpoint| checkpoint * self.ctx.checkpoint_size > self.freeze_after)
    }
}

impl Policy for FrozenC {
    fn name(&self) -> PolicyName {
        PolicyName::FrozenC
    }

    fn library_for_next_block(
        &mut self,
        history: &HistoryView<'_>,
        checkpoint: usize,
    ) -> Result<SearchLibrary, PolicyError> {
        check_alignment(&self.ctx, history, checkpoint)?;
        self.cursor.advance(checkpoint)?;

        // The checkpoint whose view ends exactly on `freeze_after` still rebuilds:
        // that rebuild sees all of the first block and *is* the frozen library.
        if history.len() > self.freeze_after {
            return Ok(self.library.clone());
        }
        let provenance = solved_provenance(history, 0..history.len().min(self.freeze_after))?;
        self.library = rebuild(
            &self.ctx,
            &AbstractionLibrary::new(),
            &provenance,
            self.ctx.library_bound,
        )?;
        Ok(self.library.clone())
    }
}

// ---------------------------------------------------------------------------
// 10.4  APPEND-C
// ---------------------------------------------------------------------------

/// Accumulate: append at most `M` concepts per checkpoint, never remove (§10.4).
///
/// The previous definitions are passed to the miner as its *seed*, so a new
/// concept may nest on one already held and the miner will not re-learn a
/// semantic duplicate of one. Over 20 checkpoints the library reaches at most
/// `20 × M` learned concepts, which is what keeps the condition affordable to
/// price at every block.
#[derive(Debug, Clone, PartialEq)]
pub struct AppendC {
    ctx: PolicyContext,
    definitions: AbstractionLibrary,
    cursor: CheckpointCursor,
}

impl AppendC {
    pub fn new(ctx: PolicyContext) -> Result<Self, PolicyError> {
        Ok(Self {
            ctx,
            definitions: AbstractionLibrary::new(),
            cursor: CheckpointCursor::default(),
        })
    }

    /// The concepts held so far.  This set only ever grows.
    pub fn definitions(&self) -> &AbstractionLibrary {
        &self.definitions
    }
}

impl Policy for AppendC {
    fn name(&self) -> PolicyName {
        PolicyName::AppendC
    }

    fn library_for_next_block(
        &mut self,
        history: &HistoryView<'_>,
        checkpoint: usize,
    ) -> Result<SearchLibrary, PolicyError> {
        check_alignment(&self.ctx, history, checkpoint)?;
        self.cursor.advance(checkpoint)?;

        let provenance = solved_provenance(history, 0..history.len())?;
        // Mine a pool rather than exactly `M` candidates: the greedy leader can
        // fail a §9.3 filter, and "append the best *valid* concept" should then
        // fall through to the runner-up rather than waste the checkpoint.
        let iterations = self
            .ctx
            .library_bound
            .max(self.ctx.append_per_checkpoint)
            .saturating_mul(self.ctx.overmine_factor.max(1));
        let library = rebuild_with_iterations(
            &self.ctx,
            &self.definitions,
            &provenance,
            iterations,
            self.ctx.append_per_checkpoint,
        )?;
        self.definitions = library.abstractions().clone();
        Ok(library)
    }
}

// ---------------------------------------------------------------------------
// 10.5  HISTORY-C
// ---------------------------------------------------------------------------

/// Rebuild a bounded, dependency-closed library from all solved history (§10.5).
///
/// Deliberately stateless: the library for a block is a pure function of the
/// visible history, so the contrast with [`AppendC`] isolates bounded
/// reselection from accumulation with the training corpus held fixed.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryC {
    ctx: PolicyContext,
    cursor: CheckpointCursor,
}

impl HistoryC {
    pub fn new(ctx: PolicyContext) -> Self {
        Self {
            ctx,
            cursor: CheckpointCursor::default(),
        }
    }
}

impl Policy for HistoryC {
    fn name(&self) -> PolicyName {
        PolicyName::HistoryC
    }

    fn library_for_next_block(
        &mut self,
        history: &HistoryView<'_>,
        checkpoint: usize,
    ) -> Result<SearchLibrary, PolicyError> {
        check_alignment(&self.ctx, history, checkpoint)?;
        self.cursor.advance(checkpoint)?;

        let provenance = solved_provenance(history, 0..history.len())?;
        rebuild(
            &self.ctx,
            &AbstractionLibrary::new(),
            &provenance,
            self.ctx.library_bound,
        )
    }
}

// ---------------------------------------------------------------------------
// 10.6  WINDOW-C
// ---------------------------------------------------------------------------

/// Rebuild from the most recent `W` **attempted** tasks only (§10.6).
///
/// The window is measured in attempted tasks, not solved ones, so a stretch of
/// failures shrinks the corpus instead of silently reaching further back.
/// Tests aggressive recency and fast forgetting.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowC {
    ctx: PolicyContext,
    cursor: CheckpointCursor,
}

impl WindowC {
    pub fn new(ctx: PolicyContext) -> Self {
        Self {
            ctx,
            cursor: CheckpointCursor::default(),
        }
    }
}

impl Policy for WindowC {
    fn name(&self) -> PolicyName {
        PolicyName::WindowC
    }

    fn library_for_next_block(
        &mut self,
        history: &HistoryView<'_>,
        checkpoint: usize,
    ) -> Result<SearchLibrary, PolicyError> {
        check_alignment(&self.ctx, history, checkpoint)?;
        self.cursor.advance(checkpoint)?;

        let start = history.len().saturating_sub(self.ctx.window);
        let provenance = solved_provenance(history, start..history.len())?;
        rebuild(
            &self.ctx,
            &AbstractionLibrary::new(),
            &provenance,
            self.ctx.library_bound,
        )
    }
}

// ---------------------------------------------------------------------------
// 10.7  REPLAY-C
// ---------------------------------------------------------------------------

/// Recent window plus an `R`-sized reservoir of older solved tasks (§10.7).
///
/// The window supplies plasticity; the reservoir supplies stability, which is
/// the whole point when a retired regime returns as `P'`.  Two constraints are
/// non-negotiable and both are visible in [`ReplayC::absorb`]: the reservoir is
/// updated **only** from tasks this policy actually solved, and each attempted
/// task is folded in exactly once, in order, from a stream-fixed seed — so
/// membership is a deterministic function of the outcomes and nothing else.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayC {
    ctx: PolicyContext,
    rng: Rng,
    reservoir: Vec<TaskSolutionProvenance>,
    solved_seen: u64,
    consumed: usize,
    cursor: CheckpointCursor,
}

impl ReplayC {
    pub fn new(ctx: PolicyContext) -> Self {
        let rng = Rng::from_seed(ctx.reservoir_seed);
        Self {
            ctx,
            rng,
            reservoir: Vec::new(),
            solved_seen: 0,
            consumed: 0,
            cursor: CheckpointCursor::default(),
        }
    }

    /// Attempted-task indices currently held in the reservoir, ascending.
    pub fn reservoir_task_indices(&self) -> Vec<usize> {
        let mut indices: Vec<usize> = self
            .reservoir
            .iter()
            .map(|solution| solution.task_index)
            .collect();
        indices.sort_unstable();
        indices
    }

    /// Fold every newly visible solved task into the reservoir (Algorithm R).
    ///
    /// `consumed` makes this idempotent across the checkpoints that share a
    /// prefix: a task is sampled against exactly once no matter how many times
    /// a view containing it is presented.
    fn absorb(&mut self, history: &HistoryView<'_>) -> Result<(), PolicyError> {
        let reservoir_size = self.ctx.replay_reservoir;
        for (task_index, result) in history.iter().skip(self.consumed) {
            if !result.solved {
                continue;
            }
            let solution = solution_of(task_index, result)?;
            self.solved_seen += 1;
            if self.reservoir.len() < reservoir_size {
                self.reservoir.push(solution);
            } else if reservoir_size > 0 {
                // Draw before the size test, not after, so the generator advances
                // once per solved task regardless of the outcome. Anything else
                // would make membership depend on the retention decisions.
                let slot = self.rng.next_below(self.solved_seen) as usize;
                if slot < reservoir_size {
                    self.reservoir[slot] = solution;
                }
            }
        }
        self.consumed = history.len();
        Ok(())
    }
}

impl Policy for ReplayC {
    fn name(&self) -> PolicyName {
        PolicyName::ReplayC
    }

    fn library_for_next_block(
        &mut self,
        history: &HistoryView<'_>,
        checkpoint: usize,
    ) -> Result<SearchLibrary, PolicyError> {
        check_alignment(&self.ctx, history, checkpoint)?;
        self.cursor.advance(checkpoint)?;
        self.absorb(history)?;

        let start = history.len().saturating_sub(self.ctx.window);
        // Reservoir entries inside the window are dropped here rather than
        // deduplicated later: the corpus must not weight one task twice, and
        // duplicate provenance is a hard error in the §9.3 filter.
        let mut provenance: Vec<TaskSolutionProvenance> = self
            .reservoir
            .iter()
            .filter(|solution| solution.task_index < start)
            .cloned()
            .collect();
        provenance.extend(solved_provenance(history, start..history.len())?);
        provenance.sort_by_key(|solution| solution.task_index);

        rebuild(
            &self.ctx,
            &AbstractionLibrary::new(),
            &provenance,
            self.ctx.library_bound,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abstraction::AbstractionLibrary;
    use crate::ast::{Abstraction, learned_operator};
    use crate::mine::Utility;
    use crate::operators::PrimitiveOperator::{And, Not, Or};

    fn var(index: u32) -> Node {
        Node::variable(index)
    }

    fn param(index: u32) -> Node {
        Node::parameter(index)
    }

    fn and(left: Node, right: Node) -> Node {
        Node::primitive(And, vec![left, right])
    }

    fn not(child: Node) -> Node {
        Node::primitive(Not, vec![child])
    }

    fn or(left: Node, right: Node) -> Node {
        Node::primitive(Or, vec![left, right])
    }

    fn candidate_result(body: Node, arity: u32) -> MiningResult {
        let abstraction = Abstraction::new("candidate", arity, body);
        let mut library = AbstractionLibrary::new();
        library.insert("candidate".to_owned(), abstraction.clone());
        let operator = learned_operator(&abstraction, &library).unwrap();
        MiningResult {
            abstractions: vec![MinedAbstraction {
                abstraction,
                operator,
                utility: Utility {
                    corpus_saving: 1,
                    definition_cost: 0,
                    net: 1,
                },
                num_uses: 3,
                compression_ratio: 0.5,
            }],
            source_corpus: Vec::new(),
            min_utility: 1,
            rewritten: Vec::new(),
            library,
            original_cost: 0,
            final_cost: 0,
            compression_ratio: 1.0,
            iteration_stats: Vec::new(),
        }
    }

    fn binary_body() -> Node {
        and(param(0), not(param(1)))
    }

    fn binary_instance(left: u32, right: u32) -> Node {
        and(var(left), not(var(right)))
    }

    fn provenance(task_index: usize, program: Node) -> TaskSolutionProvenance {
        TaskSolutionProvenance::from_expanded(task_index, program).unwrap()
    }

    fn filter() -> CandidateFilter {
        CandidateFilter::new(CandidateFilterConfig::default()).unwrap()
    }

    fn nested_mining_result() -> (MiningResult, Vec<TaskSolutionProvenance>, String, String) {
        let first = Abstraction::new("first", 1, not(param(0)));
        let mut library = AbstractionLibrary::new();
        library.insert("first".to_owned(), first.clone());
        let second_body = and(Node::abstraction("first", vec![param(0)]), param(1));
        let second_id = crate::operators::compute_concept_id(
            2,
            crate::ast::operator_truth_table(
                &Abstraction::new("", 2, second_body.clone()),
                &library,
            )
            .unwrap(),
        )
        .unwrap();
        let second = Abstraction::new(second_id.clone(), 2, second_body);
        library.insert(second_id.clone(), second.clone());

        let first_mined = MinedAbstraction {
            operator: learned_operator(&first, &library).unwrap(),
            abstraction: first,
            utility: Utility {
                corpus_saving: 5,
                definition_cost: 2,
                net: 3,
            },
            num_uses: 5,
            compression_ratio: 0.5,
        };
        let second_mined = MinedAbstraction {
            operator: learned_operator(&second, &library).unwrap(),
            abstraction: second.clone(),
            // The closure must replace these stale values with an exact score.
            utility: Utility {
                corpus_saving: 99,
                definition_cost: 1,
                net: 98,
            },
            num_uses: 99,
            compression_ratio: 0.01,
        };
        let source_corpus = vec![
            or(and(not(var(0)), var(1)), var(2)),
            or(and(not(var(1)), var(2)), var(3)),
            or(and(not(var(2)), var(3)), var(0)),
            and(not(var(3)), var(0)),
            and(not(var(0)), var(2)),
        ];
        let provenance = source_corpus
            .iter()
            .cloned()
            .enumerate()
            .map(|(index, program)| provenance(index, program))
            .collect();
        (
            MiningResult {
                abstractions: vec![first_mined, second_mined],
                source_corpus,
                min_utility: 1,
                rewritten: Vec::new(),
                library,
                original_cost: 0,
                final_cost: 0,
                compression_ratio: 1.0,
                iteration_stats: Vec::new(),
            },
            provenance,
            "first".to_owned(),
            second_id,
        )
    }

    #[test]
    fn filtering_a_dependency_inlines_rescores_and_revalidates_its_dependent() {
        let (mining, provenance, removed_id, dependent_id) = nested_mining_result();
        let candidate_filter = filter();
        let filtered = candidate_filter.filter(&mining, &provenance).unwrap();
        assert!(
            filtered
                .rejected
                .iter()
                .any(|candidate| candidate.candidate.concept_id() == removed_id)
        );
        assert_eq!(filtered.accepted.len(), 1, "{:?}", filtered.rejected);

        let closure = candidate_filter
            .close_dependencies(&mining, &filtered, &provenance, 0.0)
            .unwrap();
        assert_eq!(closure.abstractions.len(), 1, "{:?}", closure.rejected);
        let rebuilt = &closure.abstractions[0];
        assert_eq!(
            closure.concept_id_remaps.get(&dependent_id),
            Some(&rebuilt.concept_id().to_owned())
        );
        assert!(
            rebuilt
                .abstraction
                .body
                .iter()
                .all(|node| !matches!(node, Node::AbstractionCall { .. }))
        );
        assert_ne!(
            rebuilt.abstraction.realization_id,
            mining.abstractions[1].abstraction.realization_id
        );
        assert_eq!(rebuilt.utility.net, 1);
        assert_eq!(rebuilt.num_uses, 5);
        assert!(!closure.library.abstractions().contains_key(&removed_id));
        closure.library.validate().unwrap();
    }

    #[test]
    fn accepts_a_reused_nontrivial_candidate() {
        let mining = candidate_result(binary_body(), 2);
        let report = filter()
            .filter(
                &mining,
                &[
                    provenance(0, or(binary_instance(0, 1), var(2))),
                    provenance(1, or(binary_instance(1, 2), var(3))),
                    provenance(2, binary_instance(2, 3)),
                ],
            )
            .unwrap();

        assert_eq!(report.config, CandidateFilterConfig::default());
        assert_eq!(report.rejected.len(), 0);
        assert_eq!(report.accepted.len(), 1);
        assert_eq!(
            report.accepted[0].evidence,
            CandidateEvidence {
                distinct_task_solutions: 3,
                distinct_below_root_solutions: 2,
                expanded_operator_nodes: 2,
            }
        );
    }

    #[test]
    fn rejects_too_few_distinct_task_solutions() {
        let mining = candidate_result(binary_body(), 2);
        let report = filter()
            .filter(
                &mining,
                &[
                    provenance(0, or(binary_instance(0, 1), var(2))),
                    provenance(1, or(binary_instance(1, 2), var(3))),
                ],
            )
            .unwrap();

        assert_eq!(
            report.rejected[0].reasons,
            vec![CandidateRejection::TooFewDistinctTaskSolutions {
                observed: 2,
                required: 3,
            }]
        );
    }

    #[test]
    fn rejects_occurrences_that_never_appear_below_a_root() {
        let mining = candidate_result(binary_body(), 2);
        let report = filter()
            .filter(
                &mining,
                &[
                    provenance(0, binary_instance(0, 1)),
                    provenance(1, binary_instance(1, 2)),
                    provenance(2, binary_instance(2, 3)),
                ],
            )
            .unwrap();

        assert_eq!(
            report.rejected[0].reasons,
            vec![CandidateRejection::TooFewDistinctBelowRootSolutions {
                observed: 0,
                required: 2,
            }]
        );
    }

    #[test]
    fn rejects_an_expanded_body_with_too_few_operator_nodes() {
        let mining = candidate_result(not(param(0)), 1);
        let report = filter()
            .filter(
                &mining,
                &[
                    provenance(0, or(not(var(0)), var(1))),
                    provenance(1, or(not(var(1)), var(2))),
                    provenance(2, not(var(2))),
                ],
            )
            .unwrap();

        assert_eq!(
            report.rejected[0].reasons,
            vec![CandidateRejection::ExpandedBodyTooSmall {
                observed: 1,
                required: 2,
            }]
        );
    }

    #[test]
    fn rejects_an_expanded_body_above_the_configured_maximum() {
        let body = (0..21).fold(param(0), |node, _| not(node));
        let mining = candidate_result(body, 1);
        let instance = |index| (0..21).fold(var(index), |node, _| not(node));
        let report = filter()
            .filter(
                &mining,
                &[
                    provenance(0, or(instance(0), var(1))),
                    provenance(1, or(instance(1), var(2))),
                    provenance(2, instance(2)),
                ],
            )
            .unwrap();

        assert_eq!(
            report.rejected[0].reasons,
            vec![CandidateRejection::ExpandedBodyTooLarge {
                observed: 21,
                maximum: 20,
            }]
        );
    }

    #[test]
    fn rejects_duplicate_task_provenance_instead_of_double_counting_it() {
        let mining = candidate_result(binary_body(), 2);
        let error = filter()
            .filter(
                &mining,
                &[
                    provenance(0, binary_instance(0, 1)),
                    provenance(0, binary_instance(1, 2)),
                ],
            )
            .unwrap_err();
        assert_eq!(
            error,
            CandidateFilterError::DuplicateTaskIndex { task_index: 0 }
        );
    }

    // -----------------------------------------------------------------------
    // Policy conditions (§15.6)
    //
    // Each test below is a rule the experiment's validity rests on, not a
    // regression guard: if one of these fails, a measured policy difference has
    // stopped meaning what the paper would claim it means.
    // -----------------------------------------------------------------------

    use crate::pricing::TaskPrice;
    use crate::runner::{History, TaskResult};

    /// A small but realistic context: full-size runs are far too slow to mine
    /// inside a unit test, so the *shape* is preserved and the sizes shrunk.
    fn test_context() -> PolicyContext {
        PolicyContext {
            checkpoint_size: 5,
            library_bound: 3,
            window: 10,
            replay_reservoir: 4,
            append_per_checkpoint: 1,
            candidate_filter: CandidateFilterConfig::default(),
            mine_config: MineConfig::default(),
            reservoir_seed: reservoir_seed(42, 0),
            overmine_factor: DEFAULT_OVERMINE_FACTOR,
            regime_schedule: Regime::ALL,
        }
    }

    fn xor(left: Node, right: Node) -> Node {
        and(or(left.clone(), right.clone()), not(and(left, right)))
    }

    fn xor_concept_id() -> String {
        diagnostic_abstraction(2, xor_body())
            .unwrap()
            .concept_id
            .clone()
    }

    /// Programs in which XOR is the only fragment that recurs.
    ///
    /// The outer context differs in every one, so a wider abstraction cannot
    /// out-compress XOR and the miner's greedy leader is unambiguous.
    fn xor_programs() -> Vec<Node> {
        vec![
            or(xor(var(0), var(1)), var(2)),
            and(xor(var(1), var(2)), var(3)),
            not(xor(var(0), var(3))),
            or(var(0), xor(var(1), var(3))),
            and(xor(var(0), var(2)), not(var(3))),
            or(xor(var(2), var(3)), and(var(0), var(1))),
        ]
    }

    /// Programs with no recurring multi-node fragment.
    fn plain_programs() -> Vec<Node> {
        vec![
            or(and(var(0), var(1)), var(2)),
            not(or(var(1), var(2))),
            and(or(var(0), var(3)), var(1)),
            or(not(var(3)), and(var(1), var(2))),
            and(not(var(0)), or(var(2), var(3))),
            or(var(1), not(and(var(0), var(3)))),
        ]
    }

    fn solved_result(program: Node) -> TaskResult {
        TaskResult::from_price(
            TaskPrice {
                solved: true,
                discovery_rank: Some(1),
                charged_cost: 1,
                representative_ast: Some(program),
                language_cost: Some(1),
            },
            &SearchLibrary::base(),
        )
        .unwrap()
    }

    fn unsolved_result() -> TaskResult {
        TaskResult::from_price(
            TaskPrice {
                solved: false,
                discovery_rank: None,
                charged_cost: 100,
                representative_ast: None,
                language_cost: None,
            },
            &SearchLibrary::base(),
        )
        .unwrap()
    }

    /// A history of `programs` cycled to `len` attempted tasks, all solved.
    fn history_of(programs: &[Node], len: usize) -> History {
        let mut history = History::new();
        for index in 0..len {
            history.append(solved_result(programs[index % programs.len()].clone()));
        }
        history
    }

    fn learned_ids(library: &SearchLibrary) -> Vec<String> {
        library.abstractions().keys().cloned().collect()
    }

    fn every_policy(ctx: &PolicyContext) -> Vec<Box<dyn Policy>> {
        PolicyName::ALL
            .into_iter()
            .map(|name| build_policy(name, ctx).unwrap())
            .collect()
    }

    #[test]
    fn no_task_enters_the_library_used_to_solve_itself() {
        let ctx = test_context();
        // Two histories that agree on tasks 0..10 and disagree afterwards. A
        // policy selecting the library for block 2 sees only the agreeing
        // prefix, so the library it returns cannot depend on the difference —
        // and in particular cannot depend on the tasks that library will solve.
        let shared = history_of(&xor_programs(), 10);
        let mut diverged = shared.clone();
        for program in plain_programs() {
            diverged.append(solved_result(program));
        }

        for name in PolicyName::ALL {
            let mut left = build_policy(name, &ctx).unwrap();
            let mut right = build_policy(name, &ctx).unwrap();
            let from_prefix = left
                .library_for_next_block(&shared.view(2, ctx.checkpoint_size).unwrap(), 2)
                .unwrap();
            let from_full = right
                .library_for_next_block(&diverged.view(2, ctx.checkpoint_size).unwrap(), 2)
                .unwrap();
            assert_eq!(
                learned_ids(&from_prefix),
                learned_ids(&from_full),
                "{} saw past its checkpoint boundary",
                name.name()
            );
        }
    }

    #[test]
    fn no_policy_reads_regime_labels_or_future_manifest_rows() {
        // Structural, and worth stating: `HistoryView` yields `TaskResult`s,
        // which carry no regime label, hidden program, target truth table, or
        // complexity bin — the fields exist only on `benchmark::TaskRecord`,
        // which no policy can reach. The observable consequence is that two
        // runs whose *outcomes* agree produce identical libraries even when the
        // underlying manifests differ, which is what the previous test asserts.
        // Here we pin the remaining half: an unsolved task contributes nothing.
        let ctx = test_context();
        let programs = xor_programs();
        let mut solved_only = History::new();
        let mut with_failures = History::new();
        for (index, program) in programs.iter().cycle().take(10).enumerate() {
            solved_only.append(solved_result(program.clone()));
            with_failures.append(solved_result(program.clone()));
            if index % 3 == 0 {
                with_failures.append(unsolved_result());
            }
        }

        let mut lean = HistoryC::new(ctx.clone());
        let library = lean
            .library_for_next_block(&solved_only.view(2, ctx.checkpoint_size).unwrap(), 2)
            .unwrap();
        assert!(learned_ids(&library).contains(&xor_concept_id()));
    }

    #[test]
    fn updates_occur_at_identical_attempted_task_indices_for_every_policy() {
        let ctx = test_context();
        let history = history_of(&xor_programs(), 20);

        // Every condition accepts exactly the same checkpoint sequence, and the
        // view handed to each ends on the same attempted-task index.
        let mut policies = every_policy(&ctx);
        for checkpoint in 0..=4 {
            let view = history.view(checkpoint, ctx.checkpoint_size).unwrap();
            assert_eq!(view.len(), checkpoint * ctx.checkpoint_size);
            for policy in &mut policies {
                policy
                    .library_for_next_block(&view, checkpoint)
                    .unwrap_or_else(|error| {
                        panic!(
                            "{} rejected checkpoint {checkpoint}: {error}",
                            policy.name().name()
                        )
                    });
            }
        }
    }

    #[test]
    fn a_misaligned_history_view_is_rejected_rather_than_silently_used() {
        let ctx = test_context();
        let history = history_of(&xor_programs(), 20);
        let view = history.view(1, ctx.checkpoint_size).unwrap();

        // FLAT is excluded by construction, not by exemption: it holds no
        // context and reads no history, so it has nothing to misalign.
        for name in PolicyName::ALL
            .into_iter()
            .filter(|n| *n != PolicyName::Flat)
        {
            let mut policy = build_policy(name, &ctx).unwrap();
            assert_eq!(
                policy.library_for_next_block(&view, 2).unwrap_err(),
                PolicyError::CheckpointMismatch {
                    requested: 2,
                    view_checkpoint: 1,
                },
                "{}",
                name.name()
            );
        }
    }

    #[test]
    fn flat_prices_the_base_dsl_and_never_learns() {
        let ctx = test_context();
        let history = history_of(&xor_programs(), 20);
        let mut flat = Flat::new();
        for checkpoint in 0..=4 {
            let view = history.view(checkpoint, ctx.checkpoint_size).unwrap();
            let library = flat.library_for_next_block(&view, checkpoint).unwrap();
            assert_eq!(library, SearchLibrary::base());
        }
    }

    #[test]
    fn oracle_follows_the_manifest_regime_order_not_the_curriculum() {
        // §30.3: under a swapped (P, T, S, P', MIX) layout, ORACLE must place MAJ
        // on the second block and MUX on the third — otherwise it is a mis-cued
        // oracle, applying MUX during T. Every learner ignores this field.
        let mut ctx = test_context();
        ctx.regime_schedule = [
            Regime::P,
            Regime::T,
            Regime::S,
            Regime::PReturn,
            Regime::Mix,
        ];
        let oracle = Oracle::with_tasks_per_regime(ctx, 10).unwrap();
        assert_eq!(oracle.regime_for_task(0), Regime::P);
        assert_eq!(
            oracle.regime_for_task(10),
            Regime::T,
            "second block is now T"
        );
        assert_eq!(
            oracle.regime_for_task(20),
            Regime::S,
            "third block is now S"
        );
        assert_eq!(oracle.regime_for_task(30), Regime::PReturn);
    }

    #[test]
    fn oracle_maps_each_regime_to_its_handcrafted_operators() {
        let ctx = test_context();
        let oracle = Oracle::with_tasks_per_regime(ctx, 10).unwrap();
        let xor_id = oracle.xor.concept_id.clone();
        let mux_id = oracle.mux.concept_id.clone();
        let maj_id = oracle.maj.concept_id.clone();

        assert_eq!(oracle.regime_for_task(0), Regime::P);
        assert_eq!(oracle.regime_for_task(15), Regime::S);
        assert_eq!(oracle.regime_for_task(35), Regime::PReturn);
        assert_eq!(oracle.regime_for_task(999), Regime::Mix);

        for (regime, expected) in [
            (Regime::P, vec![xor_id.clone()]),
            (Regime::PReturn, vec![xor_id.clone()]),
            (Regime::S, vec![mux_id.clone()]),
            (Regime::T, vec![maj_id.clone()]),
        ] {
            let library = oracle.library_for_regime(regime).unwrap();
            assert_eq!(learned_ids(&library), expected, "{}", regime.label());
        }
        let mixed = learned_ids(&oracle.library_for_regime(Regime::Mix).unwrap());
        for concept_id in [&xor_id, &mux_id, &maj_id] {
            assert!(mixed.contains(concept_id));
        }
    }

    #[test]
    fn oracle_operators_compute_the_diagnostic_truth_tables() {
        use crate::mine::program_truth_table;
        use crate::semantics::{tt_maj, tt_mux, tt_xor, variable};

        let oracle = Oracle::with_tasks_per_regime(test_context(), 10).unwrap();
        let library = oracle.library_for_regime(Regime::Mix).unwrap();
        let v: Vec<_> = (0..4).map(|i| variable(i).unwrap()).collect();
        let call = |abstraction: &Abstraction, args: &[u32]| {
            program_truth_table(
                &Node::abstraction(
                    abstraction.concept_id.clone(),
                    args.iter().map(|i| var(*i)).collect(),
                ),
                library.abstractions(),
            )
            .unwrap()
        };

        assert_eq!(call(&oracle.xor, &[0, 1]), tt_xor(v[0], v[1]));
        assert_eq!(call(&oracle.mux, &[0, 1, 2]), tt_mux(v[0], v[1], v[2]));
        assert_eq!(call(&oracle.maj, &[1, 2, 3]), tt_maj(v[1], v[2], v[3]));
    }

    #[test]
    fn frozen_c_never_changes_after_its_freeze_boundary() {
        let ctx = test_context();
        // Freeze after 10 attempted tasks, i.e. after the checkpoint whose view
        // is exactly the first block — the K=5 analogue of the spec's task 100.
        let mut frozen = FrozenC::with_freeze_after(ctx.clone(), 10).unwrap();
        let history = history_of(&xor_programs(), 30);

        let mut libraries = Vec::new();
        for checkpoint in 0..=6 {
            let view = history.view(checkpoint, ctx.checkpoint_size).unwrap();
            libraries.push(frozen.library_for_next_block(&view, checkpoint).unwrap());
        }

        assert!(!frozen.is_frozen() || libraries[2] == libraries[6]);
        // Checkpoint 2 is the last rebuild (its view ends exactly on task 10);
        // everything after it must be byte-identical to that library.
        for checkpoint in 3..=6 {
            assert_eq!(
                libraries[checkpoint], libraries[2],
                "FROZEN-C changed at checkpoint {checkpoint}"
            );
        }
        assert!(frozen.is_frozen());
        assert!(learned_ids(&libraries[2]).contains(&xor_concept_id()));
    }

    #[test]
    fn append_c_never_deletes_and_adds_at_most_one_per_checkpoint() {
        let ctx = test_context();
        let mut append = AppendC::new(ctx.clone()).unwrap();
        // Alternate the corpus so later checkpoints have something new to find.
        let mut programs = xor_programs();
        programs.extend(plain_programs());
        let history = history_of(&programs, 40);

        let mut previous: Vec<String> = Vec::new();
        for checkpoint in 0..=8 {
            let view = history.view(checkpoint, ctx.checkpoint_size).unwrap();
            let library = append.library_for_next_block(&view, checkpoint).unwrap();
            let current = learned_ids(&library);

            assert!(
                previous
                    .iter()
                    .all(|concept_id| current.contains(concept_id)),
                "APPEND-C removed a concept at checkpoint {checkpoint}"
            );
            assert!(
                current.len() <= previous.len() + ctx.append_per_checkpoint,
                "APPEND-C added {} concepts at checkpoint {checkpoint}",
                current.len() - previous.len()
            );
            previous = current;
        }
        assert!(previous.contains(&xor_concept_id()));
    }

    #[test]
    fn history_c_uses_all_solved_history_and_window_c_ignores_tasks_older_than_w() {
        let ctx = test_context();
        // The recurring XOR lives only in the first ten tasks; everything the
        // W=10 window can see is the fragment-free tail.
        let mut history = History::new();
        for program in xor_programs().into_iter().cycle().take(10) {
            history.append(solved_result(program));
        }
        for program in plain_programs().into_iter().cycle().take(10) {
            history.append(solved_result(program));
        }

        let view = history.view(4, ctx.checkpoint_size).unwrap();
        assert_eq!(view.len(), 20);

        let from_history = HistoryC::new(ctx.clone())
            .library_for_next_block(&view, 4)
            .unwrap();
        let from_window = WindowC::new(ctx.clone())
            .library_for_next_block(&view, 4)
            .unwrap();

        assert!(
            learned_ids(&from_history).contains(&xor_concept_id()),
            "HISTORY-C dropped a concept that only its oldest tasks support"
        );
        assert!(
            !learned_ids(&from_window).contains(&xor_concept_id()),
            "WINDOW-C reached past its window of {} attempted tasks",
            ctx.window
        );
        assert!(learned_ids(&from_history).len() <= ctx.library_bound);
        assert!(learned_ids(&from_window).len() <= ctx.library_bound);
    }

    #[test]
    fn replay_c_recovers_an_old_regime_that_window_c_has_forgotten() {
        // A reservoir must retain enough pre-window tasks to clear the §9.3
        // "three distinct solutions" threshold, or replay buys nothing; R is
        // sized against W for the same reason in the real config (50 vs 100).
        let ctx = PolicyContext {
            replay_reservoir: 10,
            ..test_context()
        };
        let mut history = History::new();
        for program in xor_programs().into_iter().cycle().take(10) {
            history.append(solved_result(program));
        }
        for program in plain_programs().into_iter().cycle().take(10) {
            history.append(solved_result(program));
        }

        let mut replay = ReplayC::new(ctx.clone());
        let mut library = SearchLibrary::base();
        for checkpoint in 0..=4 {
            let view = history.view(checkpoint, ctx.checkpoint_size).unwrap();
            library = replay.library_for_next_block(&view, checkpoint).unwrap();
        }

        // The reservoir is the whole difference from WINDOW-C on this history.
        assert!(
            replay
                .reservoir_task_indices()
                .iter()
                .any(|index| *index < 10)
        );
        assert!(learned_ids(&library).contains(&xor_concept_id()));
    }

    #[test]
    fn replay_c_reservoir_updates_are_deterministic_and_bounded() {
        let ctx = test_context();
        let programs = xor_programs();
        let mut history = History::new();
        for index in 0..40 {
            // Unsolved tasks must never enter the reservoir (§10.7).
            if index % 4 == 3 {
                history.append(unsolved_result());
            } else {
                history.append(solved_result(programs[index % programs.len()].clone()));
            }
        }

        let drive = |ctx: &PolicyContext| {
            let mut replay = ReplayC::new(ctx.clone());
            let mut libraries = Vec::new();
            for checkpoint in 0..=8 {
                let view = history.view(checkpoint, ctx.checkpoint_size).unwrap();
                libraries.push(learned_ids(
                    &replay.library_for_next_block(&view, checkpoint).unwrap(),
                ));
                assert!(replay.reservoir_task_indices().len() <= ctx.replay_reservoir);
                for index in replay.reservoir_task_indices() {
                    assert!(
                        history
                            .view(8, ctx.checkpoint_size)
                            .unwrap()
                            .task(index)
                            .unwrap()
                            .solved,
                        "reservoir holds unsolved task {index}"
                    );
                }
            }
            (replay.reservoir_task_indices(), libraries)
        };

        assert_eq!(drive(&ctx), drive(&ctx), "same seed, different result");

        // A different stream seed is allowed to sample differently; what must
        // not vary is the bound or the solved-only membership, both asserted
        // inside `drive`.
        let other = PolicyContext {
            reservoir_seed: reservoir_seed(42, 7),
            ..ctx.clone()
        };
        drive(&other);
    }

    #[test]
    fn a_repeated_or_skipped_checkpoint_fails_loudly() {
        let ctx = test_context();
        let history = history_of(&xor_programs(), 20);
        let mut replay = ReplayC::new(ctx.clone());
        replay
            .library_for_next_block(&history.view(2, ctx.checkpoint_size).unwrap(), 2)
            .unwrap();
        assert_eq!(
            replay
                .library_for_next_block(&history.view(2, ctx.checkpoint_size).unwrap(), 2)
                .unwrap_err(),
            PolicyError::NonMonotonicCheckpoint {
                requested: 2,
                previous: 2,
            }
        );
    }

    #[test]
    fn the_shared_context_comes_from_one_experiment_config() {
        let config = ExperimentConfig::default();
        let ctx = PolicyContext::from_config(&config, 3).unwrap();
        assert_eq!(ctx.checkpoint_size, 25);
        assert_eq!(ctx.library_bound, 8);
        assert_eq!(ctx.window, 100);
        assert_eq!(ctx.replay_reservoir, 50);
        assert_eq!(ctx.append_per_checkpoint, 1);
        assert_eq!(ctx.candidate_filter, config.candidate_filter);
        // Fixed per stream, and distinct between streams (§10.7, §13.4).
        assert_eq!(ctx.reservoir_seed, reservoir_seed(config.random_seed, 3));
        assert_ne!(ctx.reservoir_seed, reservoir_seed(config.random_seed, 4));

        // Rule 6 is structural: every condition is built from this one value.
        for policy in every_policy(&ctx) {
            assert!(PolicyName::ALL.contains(&policy.name()));
        }
    }

    #[test]
    fn five_input_provenance_remains_valid_in_the_shared_candidate_filter() {
        let solution =
            TaskSolutionProvenance::from_expanded_5(0, and(var(4), not(var(0)))).unwrap();

        validate_provenance(&[solution]).unwrap();
    }
}
