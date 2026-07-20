//! Deterministic, cost-ordered reference enumerator (checklist §6).
//!
//! This module is the executable definition of the experiment's logical search
//! order.  It intentionally favors explicit, auditable control flow over speed.
//! Every optimized backend must reproduce its discovery ranks, representatives,
//! and candidate counters exactly.
//!
//! # Frozen order
//!
//! * variables are considered first at language cost 1, in `x0` .. `x3` order;
//! * language costs increase monotonically;
//! * operators use [`crate::operators::sort_operators`];
//! * child-cost partitions are positive, ordered tuples in lexicographic order;
//! * representatives inside a cost group remain in discovery order;
//! * an argument tuple is emitted only when its child discovery-rank tuple is
//!   the lexicographically least member of its declared symmetry orbit.
//!
//! Logical candidate rank counts variables and emitted operator applications.
//! It is incremented before semantic deduplication, so duplicate semantics still
//! cost search effort.  Tuples removed by declared symmetry are pruning
//! decisions, not logical candidates, and therefore do not receive ranks.
//!
//! # Differences from the Python reference
//!
//! Nothing about the visited order changes; two of its runtime checks simply
//! become unrepresentable.  A [`TruthTable`] is a `u16`, so every target table is
//! valid by construction, and budgets are unsigned, so a negative budget or
//! resource ceiling cannot be passed in.  The corresponding `ValueError`s have
//! no counterpart in [`EnumeratorError`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::rc::Rc;

use sha2::{Digest, Sha256};
use std::fmt::Write as _;

use crate::ast::{
    Abstraction, Library, Node, ProgramRep, collect_dependencies, expanded_tree_cost,
    operator_truth_table, to_text, validate_abstraction,
};
use crate::errors::EnumeratorError;
use crate::operators::{
    Operator, OperatorTruthTable, PrimitiveOperator, apply_operator_truth_table,
    compute_symmetry_permutations, primitive_operator_by_id, sort_operators,
};
use crate::schemas::ENUMERATION_ORDER_VERSION;
use crate::semantics::{MASK_16, NUM_INPUTS, TruthTable, VARS, tt_and, tt_not, tt_or};

/// Stable pseudo-operator id used for variable candidate instrumentation.
pub const VARIABLE_OPERATOR_ID: &str = "VARIABLE";

/// Number of four-input Boolean truth tables required for full coverage.
pub const TOTAL_TARGET_SEMANTICS: usize = MASK_16 as usize + 1;

// ---------------------------------------------------------------------------
// 6.1  Cost model
// ---------------------------------------------------------------------------

/// Deterministic language-cost model used by the reference enumerator.
///
/// Variables always cost one, as required by the frozen DSL.  Each operator's
/// call cost is its immutable [`Operator::weight`]; this supports both the
/// unit-node core model and weighted-abstraction robustness runs without
/// introducing callbacks into the search order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CostModel {
    model_id: String,
    variable_weight: u32,
}

impl Default for CostModel {
    fn default() -> Self {
        Self {
            model_id: "operator-weights-v1".to_owned(),
            variable_weight: 1,
        }
    }
}

impl CostModel {
    /// Build a cost model, rejecting the combinations the frozen DSL forbids.
    pub fn new(model_id: impl Into<String>, variable_weight: u32) -> Result<Self, EnumeratorError> {
        if variable_weight != 1 {
            return Err(EnumeratorError::VariableWeightNotOne {
                weight: variable_weight,
            });
        }
        let model_id = model_id.into();
        if model_id.is_empty() {
            return Err(EnumeratorError::EmptyCostModelId);
        }
        Ok(Self {
            model_id,
            variable_weight,
        })
    }

    /// Identifier recorded on every [`EnumerationResult`].
    pub fn model_id(&self) -> &str {
        &self.model_id
    }

    /// Language cost of a single variable leaf (always 1).
    pub fn variable_weight(&self) -> u32 {
        self.variable_weight
    }

    /// The positive call weight encoded in `operator`.
    pub fn operator_weight(&self, operator: &Operator) -> u32 {
        operator.weight()
    }
}

/// The core-run cost model: unit variables, operator-declared call weights.
pub fn core_cost_model() -> CostModel {
    CostModel::default()
}

// ---------------------------------------------------------------------------
// 6.2  Stop conditions
// ---------------------------------------------------------------------------

/// Structured reason an enumeration run stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StopStatus {
    BudgetExhausted,
    TargetFound,
    FullSemanticCoverage,
    ResourceCeilingFailure,
    MaxLanguageCostReached,
    SearchExhausted,
    InternalError,
}

impl StopStatus {
    /// The frozen serialized spelling, matching the Python `StrEnum` values.
    pub const fn as_str(self) -> &'static str {
        match self {
            StopStatus::BudgetExhausted => "budget_exhausted",
            StopStatus::TargetFound => "target_found",
            StopStatus::FullSemanticCoverage => "full_semantic_coverage",
            StopStatus::ResourceCeilingFailure => "resource_ceiling_failure",
            StopStatus::MaxLanguageCostReached => "max_language_cost_reached",
            StopStatus::SearchExhausted => "search_exhausted",
            StopStatus::InternalError => "internal_error",
        }
    }
}

impl fmt::Display for StopStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// ---------------------------------------------------------------------------
// 6.3  Candidate instrumentation
// ---------------------------------------------------------------------------

/// Candidate instrumentation for one deterministic grouping.
///
/// `raw_tuples` includes tuples subsequently removed by symmetry.  `considered`
/// is the number that received logical ranks.  Every considered candidate is
/// exactly one of `retained` or `duplicates`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CandidateCount {
    pub raw_tuples: u64,
    pub symmetry_pruned: u64,
    pub considered: u64,
    pub retained: u64,
    pub duplicates: u64,
}

/// Unambiguous key for counters grouped by child-cost partition.
///
/// The derived [`Ord`] sorts by `(language_cost, operator_id, child_costs)` —
/// the field order below — which is exactly the sort the Python snapshot applies
/// before freezing the counters.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CandidatePartitionKey {
    pub language_cost: u32,
    pub operator_id: String,
    pub child_costs: Vec<u32>,
}

/// Candidate counts grouped by cost, operator, and child-cost partition.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CandidateCounters {
    pub by_cost: BTreeMap<u32, CandidateCount>,
    pub by_operator: BTreeMap<String, CandidateCount>,
    pub by_child_cost_partition: BTreeMap<CandidatePartitionKey, CandidateCount>,
}

impl CandidateCounters {
    /// Raw arity-three tuples, exposing ternary candidate explosion.
    pub fn ternary_raw_tuples(&self) -> u64 {
        self.ternary(|count| count.raw_tuples)
    }

    /// Arity-three tuples remaining after declared symmetry pruning.
    pub fn ternary_considered(&self) -> u64 {
        self.ternary(|count| count.considered)
    }

    fn ternary(&self, field: impl Fn(&CandidateCount) -> u64) -> u64 {
        self.by_child_cost_partition
            .iter()
            .filter(|(key, _)| key.child_costs.len() == 3)
            .map(|(_, count)| field(count))
            .sum()
    }
}

/// One ranked candidate event, emitted only when diagnostic tracing is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateTrace {
    pub rank: u64,
    pub language_cost: u32,
    pub operator_id: String,
    pub child_costs: Vec<u32>,
    pub child_discovery_ranks: Vec<u32>,
    pub semantics: TruthTable,
    pub ast_text: String,
    pub retained: bool,
}

// ---------------------------------------------------------------------------
// 6.4  Inputs
// ---------------------------------------------------------------------------

/// All search-relevant and diagnostic inputs to the reference enumerator.
///
/// Build with [`EnumeratorInputs::new`] and the `with_*` methods; every field
/// left alone keeps the default the Python keyword argument had.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumeratorInputs {
    pub operators: Vec<Operator>,
    pub budget: u64,
    pub abstraction_library: Library,
    pub cost_model: CostModel,
    pub enumeration_order_version: String,
    pub max_language_cost: Option<u32>,
    pub diagnostic_tracing: bool,
    pub resource_ceiling: Option<u64>,
    pub variable_indices: Vec<u32>,
    pub chunk_size: Option<usize>,
    pub target_truth_table: Option<TruthTable>,
}

impl EnumeratorInputs {
    /// Inputs for a core run over `operators` with a candidate `budget`.
    pub fn new(operators: Vec<Operator>, budget: u64) -> Self {
        Self {
            operators,
            budget,
            abstraction_library: Library::new(),
            cost_model: CostModel::default(),
            enumeration_order_version: ENUMERATION_ORDER_VERSION.to_owned(),
            max_language_cost: None,
            diagnostic_tracing: false,
            resource_ceiling: None,
            variable_indices: (0..NUM_INPUTS).collect(),
            chunk_size: None,
            target_truth_table: None,
        }
    }

    /// Definitions backing every learned operator in the active vocabulary.
    pub fn with_abstraction_library(mut self, library: Library) -> Self {
        self.abstraction_library = library;
        self
    }

    /// Substitute a non-core cost model (the weighted robustness run).
    pub fn with_cost_model(mut self, cost_model: CostModel) -> Self {
        self.cost_model = cost_model;
        self
    }

    /// Assert the enumeration order the caller believes it is reproducing.
    pub fn with_enumeration_order_version(mut self, version: impl Into<String>) -> Self {
        self.enumeration_order_version = version.into();
        self
    }

    /// Stop once the search would move past this language cost.
    pub fn with_max_language_cost(mut self, max_language_cost: u32) -> Self {
        self.max_language_cost = Some(max_language_cost);
        self
    }

    /// Record a [`CandidateTrace`] for every ranked candidate.
    pub fn with_diagnostic_tracing(mut self, tracing: bool) -> Self {
        self.diagnostic_tracing = tracing;
        self
    }

    /// Hard ceiling on logical candidate applications; see [`enumerate_programs`].
    pub fn with_resource_ceiling(mut self, ceiling: u64) -> Self {
        self.resource_ceiling = Some(ceiling);
        self
    }

    /// Restrict the search to a subset of `x0..x3`.
    pub fn with_variable_indices(mut self, indices: Vec<u32>) -> Self {
        self.variable_indices = indices;
        self
    }

    /// Batch size for argument tuples; never changes logical order.
    pub fn with_chunk_size(mut self, chunk_size: usize) -> Self {
        self.chunk_size = Some(chunk_size);
        self
    }

    /// Stop immediately after retaining this target semantics.
    pub fn with_target_truth_table(mut self, target: TruthTable) -> Self {
        self.target_truth_table = Some(target);
        self
    }
}

// ---------------------------------------------------------------------------
// 6.5  Result
// ---------------------------------------------------------------------------

/// Immutable-shape snapshot of retained state and diagnostics.
///
/// The semantics-keyed maps are [`BTreeMap`]s, so iterating them yields
/// ascending truth tables rather than the discovery order a Python `dict` would
/// have preserved.  Discovery order is not lost — it is what
/// `discovery_order_by_cost`, `representatives_by_cost`, and the per-entry
/// `discovery_rank` record, and those are the fields that carry it by contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumerationResult {
    pub status: StopStatus,
    pub logical_candidate_rank: u64,
    pub representatives: BTreeMap<TruthTable, ProgramRep>,
    pub discovery_rank: BTreeMap<TruthTable, u32>,
    pub minimal_language_cost: BTreeMap<TruthTable, u32>,
    pub discovery_order_by_cost: BTreeMap<u32, Vec<TruthTable>>,
    pub representatives_by_cost: BTreeMap<u32, Vec<ProgramRep>>,
    pub candidate_counters: CandidateCounters,
    pub discovery_table_hash: String,
    pub trace: Vec<CandidateTrace>,
    pub enumeration_order_version: String,
    pub cost_model_id: String,
    pub error: Option<String>,
}

impl EnumerationResult {
    /// Number of distinct target semantics retained.
    pub fn retained_count(&self) -> usize {
        self.representatives.len()
    }
}

// ---------------------------------------------------------------------------
// 6.6  Order primitives
// ---------------------------------------------------------------------------

/// All positive ordered `arity`-partitions of `child_total`, lexicographically.
///
/// Empty when no such partition exists (`arity < 1`, or fewer units to
/// distribute than slots to fill).
pub fn child_cost_partitions(child_total: u32, arity: u32) -> Vec<Vec<u32>> {
    if arity < 1 || child_total < arity {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut prefix = Vec::with_capacity(arity as usize);
    generate_partitions(child_total, arity, &mut prefix, &mut out);
    out
}

fn generate_partitions(remaining: u32, slots: u32, prefix: &mut Vec<u32>, out: &mut Vec<Vec<u32>>) {
    if slots == 1 {
        if remaining >= 1 {
            let mut partition = prefix.clone();
            partition.push(remaining);
            out.push(partition);
        }
        return;
    }
    // Leave at least one unit for each of the remaining slots.
    let largest_first = remaining - (slots - 1);
    for first in 1..=largest_first {
        prefix.push(first);
        generate_partitions(remaining - first, slots - 1, prefix, out);
        prefix.pop();
    }
}

/// Whether `child_discovery_ranks` is least in its declared symmetry orbit.
///
/// `symmetry_permutations` comes from
/// [`crate::operators::compute_symmetry_permutations`]; it always contains the
/// identity, so the orbit is never empty.
pub fn is_canonical_argument_tuple(
    child_discovery_ranks: &[u32],
    symmetry_permutations: &[Vec<u8>],
) -> bool {
    symmetry_permutations.iter().all(|permutation| {
        let permuted: Vec<u32> = (0..child_discovery_ranks.len())
            .map(|i| child_discovery_ranks[permutation[i] as usize])
            .collect();
        child_discovery_ranks[..] <= permuted[..]
    })
}

/// Hash discovery ranks, costs, exact representative ASTs, and dependencies.
///
/// The digest is taken over representatives in ascending semantics order, so it
/// is independent of the order in which they happened to be discovered — two
/// runs agree iff they retained the same programs with the same ranks and costs.
pub fn discovery_table_hash(representatives: &BTreeMap<TruthTable, ProgramRep>) -> String {
    let mut digest = Sha256::new();
    for (&semantics, rep) in representatives {
        let fields = [
            format!("{semantics:04X}"),
            rep.discovery_rank.to_string(),
            rep.language_cost.to_string(),
            rep.expanded_tree_cost.to_string(),
            to_text(&rep.ast),
            rep.used_abstraction_ids.join(","),
        ];
        digest.update(fields.join("|").as_bytes());
        digest.update(b"\n");
    }
    digest
        .finalize()
        .iter()
        .fold(String::with_capacity(64), |mut acc, b| {
            let _ = write!(acc, "{b:02x}");
            acc
        })
}

// ---------------------------------------------------------------------------
// 6.7  Internal helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default)]
struct MutableCandidateCount {
    raw_tuples: u64,
    symmetry_pruned: u64,
    considered: u64,
    retained: u64,
    duplicates: u64,
}

impl MutableCandidateCount {
    fn freeze(self) -> CandidateCount {
        CandidateCount {
            raw_tuples: self.raw_tuples,
            symmetry_pruned: self.symmetry_pruned,
            considered: self.considered,
            retained: self.retained,
            duplicates: self.duplicates,
        }
    }
}

/// A bound semantics function for one operator.
///
/// The three base primitives get direct bitwise paths; everything else goes
/// through its own truth table.  Binding is a pure speed choice and never
/// changes the frozen candidate order.
#[derive(Debug, Clone, Copy)]
enum Apply {
    Not,
    And,
    Or,
    General {
        truth_table: OperatorTruthTable,
        arity: u32,
    },
}

impl Apply {
    fn bind(operator: &Operator) -> Self {
        if operator.is_primitive() {
            match operator.concept_id() {
                "NOT" => return Apply::Not,
                "AND" => return Apply::And,
                "OR" => return Apply::Or,
                _ => {}
            }
        }
        Apply::General {
            truth_table: operator.truth_table(),
            arity: operator.arity(),
        }
    }

    fn call(self, args: &[TruthTable]) -> Result<TruthTable, EnumeratorError> {
        Ok(match self {
            Apply::Not => tt_not(args[0]),
            Apply::And => tt_and(args[0], args[1]),
            Apply::Or => tt_or(args[0], args[1]),
            Apply::General { truth_table, arity } => {
                apply_operator_truth_table(truth_table, arity, args)?
            }
        })
    }
}

/// Odometer over the Cartesian product of the per-cost representative groups.
///
/// Yields tuples in the same order as Python's `itertools.product`: the last
/// group varies fastest.  `product` snapshots its inputs at construction, and so
/// does this — the groups are cloned `Rc` handles, which is also what lets the
/// search append new representatives while a product is in flight.  (It never
/// actually does: every child cost is strictly below the current language cost.)
struct ArgumentTuples {
    groups: Vec<Vec<Rc<ProgramRep>>>,
    indices: Vec<usize>,
    exhausted: bool,
}

impl ArgumentTuples {
    fn new(groups: Vec<Vec<Rc<ProgramRep>>>) -> Self {
        let exhausted = groups.iter().any(|group| group.is_empty());
        let indices = vec![0; groups.len()];
        Self {
            groups,
            indices,
            exhausted,
        }
    }
}

impl Iterator for ArgumentTuples {
    type Item = Vec<Rc<ProgramRep>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.exhausted {
            return None;
        }
        let current: Vec<Rc<ProgramRep>> = self
            .indices
            .iter()
            .enumerate()
            .map(|(g, &i)| Rc::clone(&self.groups[g][i]))
            .collect();
        // Advance the rightmost position first, carrying leftwards.
        let mut position = self.indices.len();
        loop {
            if position == 0 {
                self.exhausted = true;
                break;
            }
            position -= 1;
            self.indices[position] += 1;
            if self.indices[position] < self.groups[position].len() {
                break;
            }
            self.indices[position] = 0;
        }
        Some(current)
    }
}

// ---------------------------------------------------------------------------
// 6.8  The enumerator
// ---------------------------------------------------------------------------

/// Stateful runner implementing the frozen deterministic enumeration order.
pub struct ReferenceEnumerator {
    inputs: EnumeratorInputs,
    operators: Vec<Operator>,
    library: Library,
    variable_indices: Vec<u32>,

    representatives: BTreeMap<TruthTable, ProgramRep>,
    discovery_rank: BTreeMap<TruthTable, u32>,
    minimal_language_cost: BTreeMap<TruthTable, u32>,
    representatives_by_cost: BTreeMap<u32, Vec<Rc<ProgramRep>>>,
    discovery_order_by_cost: BTreeMap<u32, Vec<TruthTable>>,
    by_cost: BTreeMap<u32, MutableCandidateCount>,
    by_operator: BTreeMap<String, MutableCandidateCount>,
    by_partition: BTreeMap<CandidatePartitionKey, MutableCandidateCount>,
    trace: Vec<CandidateTrace>,
    rank: u64,
}

impl ReferenceEnumerator {
    /// Validate `inputs` and prepare a run.
    ///
    /// Every configuration fault is reported here, before any candidate is
    /// ranked; faults during the search become a partial result carrying
    /// [`StopStatus::InternalError`] instead.
    pub fn new(inputs: EnumeratorInputs) -> Result<Self, EnumeratorError> {
        let operators = sort_operators(&inputs.operators);
        let library = inputs.abstraction_library.clone();
        let mut variable_indices = inputs.variable_indices.clone();
        variable_indices.sort_unstable();

        let enumerator = Self {
            inputs,
            operators,
            library,
            variable_indices,
            representatives: BTreeMap::new(),
            discovery_rank: BTreeMap::new(),
            minimal_language_cost: BTreeMap::new(),
            representatives_by_cost: BTreeMap::new(),
            discovery_order_by_cost: BTreeMap::new(),
            by_cost: BTreeMap::new(),
            by_operator: BTreeMap::new(),
            by_partition: BTreeMap::new(),
            trace: Vec::new(),
            rank: 0,
        };
        enumerator.validate_inputs()?;
        Ok(enumerator)
    }

    fn validate_inputs(&self) -> Result<(), EnumeratorError> {
        let inputs = &self.inputs;
        if inputs.enumeration_order_version != ENUMERATION_ORDER_VERSION {
            return Err(EnumeratorError::EnumerationOrderVersionMismatch {
                expected: ENUMERATION_ORDER_VERSION.to_owned(),
                got: inputs.enumeration_order_version.clone(),
            });
        }
        if inputs.max_language_cost.is_some_and(|cost| cost < 1) {
            return Err(EnumeratorError::MaxLanguageCostTooSmall);
        }
        if inputs.chunk_size.is_some_and(|size| size < 1) {
            return Err(EnumeratorError::ChunkSizeNotPositive);
        }
        if self.variable_indices.is_empty() {
            return Err(EnumeratorError::NoVariables);
        }
        if self.variable_indices.windows(2).any(|w| w[0] == w[1]) {
            return Err(EnumeratorError::DuplicateVariableIndices);
        }
        if let Some(&index) = self
            .variable_indices
            .iter()
            .find(|&&index| index >= NUM_INPUTS)
        {
            return Err(EnumeratorError::VariableIndexOutOfRange {
                index,
                max: NUM_INPUTS - 1,
            });
        }

        let concept_ids: BTreeSet<&str> = self
            .operators
            .iter()
            .map(|operator| operator.concept_id())
            .collect();
        if concept_ids.len() != self.operators.len() {
            return Err(EnumeratorError::DuplicateConceptIds);
        }

        let active_learned: BTreeSet<&str> = self
            .operators
            .iter()
            .filter(|operator| !operator.is_primitive())
            .map(|operator| operator.concept_id())
            .collect();

        for operator in &self.operators {
            self.validate_operator(operator, &active_learned)?;
        }
        Ok(())
    }

    fn validate_operator(
        &self,
        operator: &Operator,
        active_learned: &BTreeSet<&str>,
    ) -> Result<(), EnumeratorError> {
        let concept_id = operator.concept_id();
        if self.inputs.cost_model.operator_weight(operator) < 1 {
            return Err(EnumeratorError::NonPositiveOperatorWeight {
                concept_id: concept_id.to_owned(),
            });
        }
        let expected_symmetry =
            compute_symmetry_permutations(operator.truth_table(), operator.arity());
        if operator.symmetry_permutations() != expected_symmetry.as_slice() {
            return Err(EnumeratorError::NoncanonicalSymmetry {
                concept_id: concept_id.to_owned(),
            });
        }

        if operator.is_primitive() {
            return match primitive_operator_by_id(concept_id) {
                Some(expected) if expected == operator => Ok(()),
                _ => Err(EnumeratorError::InvalidPrimitiveMetadata {
                    concept_id: concept_id.to_owned(),
                }),
            };
        }

        let abstraction =
            self.library
                .get(concept_id)
                .ok_or_else(|| EnumeratorError::MissingAbstraction {
                    concept_id: concept_id.to_owned(),
                })?;
        validate_abstraction(abstraction, &self.library)?;
        if abstraction.arity != operator.arity() {
            return Err(EnumeratorError::LearnedArityMismatch {
                concept_id: concept_id.to_owned(),
            });
        }
        if operator_truth_table(abstraction, &self.library)? != operator.truth_table() {
            return Err(EnumeratorError::LearnedSemanticMismatch {
                concept_id: concept_id.to_owned(),
            });
        }
        // Resolve the transitive closure through a placeholder call, so that an
        // abstraction reachable only via a nested definition is still checked.
        let probe = Node::abstraction(
            concept_id,
            (0..operator.arity()).map(|_| Node::variable(0)).collect(),
        );
        let dependencies = collect_dependencies(&probe, &self.library)?;
        let missing: Vec<String> = dependencies
            .into_iter()
            .filter(|dependency| !active_learned.contains(dependency.as_str()))
            .collect();
        if !missing.is_empty() {
            return Err(EnumeratorError::InactiveDependencies {
                concept_id: concept_id.to_owned(),
                missing,
            });
        }
        Ok(())
    }

    /// Run until target, budget, coverage, resource ceiling, or cost limit.
    ///
    /// A mid-search failure is not propagated: it becomes a snapshot carrying
    /// [`StopStatus::InternalError`] and the error text, so the counters and
    /// representatives gathered up to that point are still returned.
    pub fn run(mut self) -> EnumerationResult {
        match self.search() {
            Ok(status) => self.snapshot(status, None),
            Err(error) => self.snapshot(StopStatus::InternalError, Some(error.to_string())),
        }
    }

    fn search(&mut self) -> Result<StopStatus, EnumeratorError> {
        if let Some(status) = self.generate_variables()? {
            return Ok(status);
        }
        if self.operators.is_empty() {
            return Ok(StopStatus::SearchExhausted);
        }
        if self.inputs.max_language_cost == Some(1) {
            return Ok(StopStatus::MaxLanguageCostReached);
        }

        let mut language_cost = 2u32;
        loop {
            if self
                .inputs
                .max_language_cost
                .is_some_and(|max| language_cost > max)
            {
                return Ok(StopStatus::MaxLanguageCostReached);
            }
            if let Some(status) = self.generate_operator_cost(language_cost)? {
                return Ok(status);
            }
            language_cost += 1;
        }
    }

    fn pre_candidate_stop(&self) -> Option<StopStatus> {
        if self.rank >= self.inputs.budget {
            return Some(StopStatus::BudgetExhausted);
        }
        if self
            .inputs
            .resource_ceiling
            .is_some_and(|ceiling| self.rank >= ceiling)
        {
            return Some(StopStatus::ResourceCeilingFailure);
        }
        None
    }

    fn generate_variables(&mut self) -> Result<Option<StopStatus>, EnumeratorError> {
        let language_cost = self.inputs.cost_model.variable_weight();
        for index in self.variable_indices.clone() {
            if let Some(status) = self.pre_candidate_stop() {
                return Ok(Some(status));
            }
            let key = CandidatePartitionKey {
                language_cost,
                operator_id: VARIABLE_OPERATOR_ID.to_owned(),
                child_costs: Vec::new(),
            };
            self.bump(&key, |counter| {
                counter.raw_tuples += 1;
                counter.considered += 1;
            });

            let node = Node::variable(index);
            let semantics = VARS[index as usize];
            self.rank += 1;
            let rank = self.checked_rank()?;
            let retained = self.retain(
                semantics,
                &node,
                language_cost,
                rank,
                Some(1),
                Some(Vec::new()),
            )?;
            self.record_outcome(&key, retained);
            self.record_trace(&key, &[], semantics, &node, retained);

            if retained && Some(semantics) == self.inputs.target_truth_table {
                return Ok(Some(StopStatus::TargetFound));
            }
            if self.representatives.len() == TOTAL_TARGET_SEMANTICS {
                return Ok(Some(StopStatus::FullSemanticCoverage));
            }
        }
        Ok(self.pre_candidate_stop())
    }

    fn generate_operator_cost(
        &mut self,
        language_cost: u32,
    ) -> Result<Option<StopStatus>, EnumeratorError> {
        for operator_index in 0..self.operators.len() {
            let operator = self.operators[operator_index].clone();
            let weight = self.inputs.cost_model.operator_weight(&operator);
            // A call that already costs more than the whole budget of this cost
            // level leaves nothing for its children.
            let Some(child_total) = language_cost.checked_sub(weight) else {
                continue;
            };
            let apply = Apply::bind(&operator);
            let symmetry = operator.symmetry_permutations().to_vec();
            let has_identity_symmetry_only = symmetry.len() == 1;
            let has_binary_swap_symmetry = symmetry == [vec![0u8, 1], vec![1, 0]];

            for partition in child_cost_partitions(child_total, operator.arity()) {
                let groups: Vec<Vec<Rc<ProgramRep>>> = partition
                    .iter()
                    .map(|cost| {
                        self.representatives_by_cost
                            .get(cost)
                            .cloned()
                            .unwrap_or_default()
                    })
                    .collect();
                if groups.iter().any(|group| group.is_empty()) {
                    continue;
                }
                let key = CandidatePartitionKey {
                    language_cost,
                    operator_id: operator.concept_id().to_owned(),
                    child_costs: partition.clone(),
                };

                for children in self.argument_tuples(groups) {
                    if let Some(status) = self.pre_candidate_stop() {
                        return Ok(Some(status));
                    }
                    self.bump(&key, |counter| counter.raw_tuples += 1);

                    let child_ranks: Vec<u32> =
                        children.iter().map(|child| child.discovery_rank).collect();
                    let canonical = if has_identity_symmetry_only {
                        true
                    } else if has_binary_swap_symmetry {
                        child_ranks[0] <= child_ranks[1]
                    } else {
                        is_canonical_argument_tuple(&child_ranks, &symmetry)
                    };
                    if !canonical {
                        self.bump(&key, |counter| counter.symmetry_pruned += 1);
                        continue;
                    }

                    self.bump(&key, |counter| counter.considered += 1);
                    let child_semantics: Vec<TruthTable> =
                        children.iter().map(|child| child.semantics).collect();
                    let semantics = apply.call(&child_semantics)?;
                    self.rank += 1;
                    let rank = self.checked_rank()?;
                    let retained = !self.representatives.contains_key(&semantics);

                    // Duplicates need no AST unless diagnostic tracing wants one.
                    let node = if retained || self.inputs.diagnostic_tracing {
                        Some(make_call(
                            &operator,
                            children.iter().map(|child| child.ast.clone()).collect(),
                        )?)
                    } else {
                        None
                    };
                    if let Some(node) = node.as_ref().filter(|_| retained) {
                        self.retain(semantics, node, language_cost, rank, None, None)?;
                    }
                    self.record_outcome(&key, retained);
                    if let Some(node) = node.as_ref().filter(|_| self.inputs.diagnostic_tracing) {
                        self.record_trace(&key, &child_ranks, semantics, node, retained);
                    }

                    if retained && Some(semantics) == self.inputs.target_truth_table {
                        return Ok(Some(StopStatus::TargetFound));
                    }
                    if self.representatives.len() == TOTAL_TARGET_SEMANTICS {
                        return Ok(Some(StopStatus::FullSemanticCoverage));
                    }
                }
            }
        }
        Ok(self.pre_candidate_stop())
    }

    /// Stable argument tuples, optionally batched.
    ///
    /// `chunk_size` exists to bound how many tuples are materialised at once and
    /// is validated for positivity, but the odometer already yields tuples one
    /// at a time in the frozen order, so batching cannot alter what is emitted.
    fn argument_tuples(&self, groups: Vec<Vec<Rc<ProgramRep>>>) -> ArgumentTuples {
        ArgumentTuples::new(groups)
    }

    fn checked_rank(&self) -> Result<u32, EnumeratorError> {
        u32::try_from(self.rank).map_err(|_| EnumeratorError::RankOverflow)
    }

    #[allow(clippy::too_many_arguments)]
    fn retain(
        &mut self,
        semantics: TruthTable,
        node: &Node,
        language_cost: u32,
        rank: u32,
        expanded_cost: Option<u32>,
        used_abstractions: Option<Vec<String>>,
    ) -> Result<bool, EnumeratorError> {
        if self.representatives.contains_key(&semantics) {
            return Ok(false);
        }
        let expanded_cost = match expanded_cost {
            Some(cost) => cost,
            None => expanded_tree_cost(node, &self.library)?,
        };
        let used_abstraction_ids = match used_abstractions {
            Some(ids) => ids,
            None => collect_dependencies(node, &self.library)?
                .into_iter()
                .collect(),
        };
        let representative = ProgramRep {
            semantics,
            ast: node.clone(),
            language_cost,
            expanded_tree_cost: expanded_cost,
            discovery_rank: rank,
            used_abstraction_ids,
        };
        self.representatives
            .insert(semantics, representative.clone());
        self.discovery_rank.insert(semantics, rank);
        self.minimal_language_cost.insert(semantics, language_cost);
        self.representatives_by_cost
            .entry(language_cost)
            .or_default()
            .push(Rc::new(representative));
        self.discovery_order_by_cost
            .entry(language_cost)
            .or_default()
            .push(semantics);
        Ok(true)
    }

    /// Apply `update` to all three counter groupings this candidate belongs to.
    ///
    /// Creates the entries on first touch, mirroring the Python `setdefault`.
    fn bump(&mut self, key: &CandidatePartitionKey, update: impl Fn(&mut MutableCandidateCount)) {
        update(self.by_cost.entry(key.language_cost).or_default());
        update(self.by_operator.entry(key.operator_id.clone()).or_default());
        update(self.by_partition.entry(key.clone()).or_default());
    }

    fn record_outcome(&mut self, key: &CandidatePartitionKey, retained: bool) {
        self.bump(key, |counter| {
            if retained {
                counter.retained += 1;
            } else {
                counter.duplicates += 1;
            }
        });
    }

    fn record_trace(
        &mut self,
        key: &CandidatePartitionKey,
        child_ranks: &[u32],
        semantics: TruthTable,
        node: &Node,
        retained: bool,
    ) {
        if !self.inputs.diagnostic_tracing {
            return;
        }
        self.trace.push(CandidateTrace {
            rank: self.rank,
            language_cost: key.language_cost,
            operator_id: key.operator_id.clone(),
            child_costs: key.child_costs.clone(),
            child_discovery_ranks: child_ranks.to_vec(),
            semantics,
            ast_text: to_text(node),
            retained,
        });
    }

    fn snapshot(self, status: StopStatus, error: Option<String>) -> EnumerationResult {
        let counters = CandidateCounters {
            by_cost: self
                .by_cost
                .into_iter()
                .map(|(key, value)| (key, value.freeze()))
                .collect(),
            by_operator: self
                .by_operator
                .into_iter()
                .map(|(key, value)| (key, value.freeze()))
                .collect(),
            by_child_cost_partition: self
                .by_partition
                .into_iter()
                .map(|(key, value)| (key, value.freeze()))
                .collect(),
        };
        EnumerationResult {
            status,
            logical_candidate_rank: self.rank,
            discovery_table_hash: discovery_table_hash(&self.representatives),
            representatives: self.representatives,
            discovery_rank: self.discovery_rank,
            minimal_language_cost: self.minimal_language_cost,
            discovery_order_by_cost: self.discovery_order_by_cost,
            representatives_by_cost: self
                .representatives_by_cost
                .into_iter()
                .map(|(cost, reps)| {
                    (
                        cost,
                        reps.into_iter()
                            .map(|rep| Rc::try_unwrap(rep).unwrap_or_else(|rc| (*rc).clone()))
                            .collect(),
                    )
                })
                .collect(),
            candidate_counters: counters,
            trace: self.trace,
            enumeration_order_version: self.inputs.enumeration_order_version,
            cost_model_id: self.inputs.cost_model.model_id,
            error,
        }
    }
}

/// Build the AST node for one operator application.
///
/// The AST stores the [`PrimitiveOperator`] enum rather than the unified search
/// metadata, so a primitive's concept id is resolved back to its variant here.
fn make_call(operator: &Operator, children: Vec<Node>) -> Result<Node, EnumeratorError> {
    if operator.is_primitive() {
        let primitive =
            PrimitiveOperator::from_display_name(operator.concept_id()).ok_or_else(|| {
                EnumeratorError::InvalidPrimitiveMetadata {
                    concept_id: operator.concept_id().to_owned(),
                }
            })?;
        return Ok(Node::primitive(primitive, children));
    }
    Ok(Node::abstraction(operator.concept_id(), children))
}

// ---------------------------------------------------------------------------
// 6.9  Entry point
// ---------------------------------------------------------------------------

/// Enumerate deterministic first representatives under an active library.
///
/// `resource_ceiling` is a deterministic hard ceiling on logical candidate
/// applications.  When lower than `budget` it produces an explicit resource
/// failure rather than normal budget exhaustion.  `target_truth_table` is a
/// diagnostic target-specific mode that stops immediately after retaining that
/// target.  `chunk_size` only changes how stable argument tuples are batched; it
/// must never change logical order.
///
/// A configuration fault is returned as an `Err`; a fault raised mid-search
/// becomes an `Ok` result carrying [`StopStatus::InternalError`].
pub fn enumerate_programs(inputs: EnumeratorInputs) -> Result<EnumerationResult, EnumeratorError> {
    Ok(ReferenceEnumerator::new(inputs)?.run())
}

/// Convenience wrapper for a core run: base operators, no learned library.
pub fn enumerate_core(
    operators: Vec<Operator>,
    budget: u64,
) -> Result<EnumerationResult, EnumeratorError> {
    enumerate_programs(EnumeratorInputs::new(operators, budget))
}

/// The learned-abstraction library type, re-exported for callers building inputs.
pub type AbstractionLibrary = BTreeMap<String, Abstraction>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operators::PRIMITIVE_OPERATORS;
    use crate::semantics::{X0, X1, X2, X3};

    fn base_operators() -> Vec<Operator> {
        PRIMITIVE_OPERATORS.to_vec()
    }

    fn run(budget: u64) -> EnumerationResult {
        enumerate_core(base_operators(), budget).unwrap()
    }

    #[test]
    fn partitions_are_positive_ordered_and_lexicographic() {
        assert_eq!(child_cost_partitions(4, 1), vec![vec![4]]);
        assert_eq!(
            child_cost_partitions(4, 2),
            vec![vec![1, 3], vec![2, 2], vec![3, 1]]
        );
        assert_eq!(
            child_cost_partitions(5, 3),
            vec![
                vec![1, 1, 3],
                vec![1, 2, 2],
                vec![1, 3, 1],
                vec![2, 1, 2],
                vec![2, 2, 1],
                vec![3, 1, 1],
            ]
        );
        // Too few units for the slots, and a nonsensical arity.
        assert!(child_cost_partitions(2, 3).is_empty());
        assert!(child_cost_partitions(4, 0).is_empty());
    }

    #[test]
    fn canonicality_follows_the_declared_symmetry_orbit() {
        let identity = vec![vec![0u8, 1]];
        let swap = vec![vec![0u8, 1], vec![1, 0]];
        assert!(is_canonical_argument_tuple(&[5, 2], &identity));
        assert!(is_canonical_argument_tuple(&[2, 5], &swap));
        assert!(!is_canonical_argument_tuple(&[5, 2], &swap));
        // Equal ranks are canonical under any permutation.
        assert!(is_canonical_argument_tuple(&[3, 3], &swap));
    }

    #[test]
    fn variables_come_first_in_index_order_at_cost_one() {
        let result = run(4);
        assert_eq!(result.status, StopStatus::BudgetExhausted);
        assert_eq!(result.logical_candidate_rank, 4);
        assert_eq!(
            result.discovery_order_by_cost.get(&1),
            Some(&vec![X0, X1, X2, X3])
        );
        for (rank, &tt) in [X0, X1, X2, X3].iter().enumerate() {
            assert_eq!(result.discovery_rank[&tt], rank as u32 + 1);
            assert_eq!(result.minimal_language_cost[&tt], 1);
        }
    }

    #[test]
    fn first_operator_candidates_are_not_of_x0_through_x3() {
        // Cost 2 = NOT (weight 1) applied to each cost-1 variable, in order.
        let result = run(8);
        let order = &result.discovery_order_by_cost[&2];
        assert_eq!(order, &vec![tt_not(X0), tt_not(X1), tt_not(X2), tt_not(X3)]);
        assert_eq!(result.representatives[&tt_not(X0)].language_cost, 2);
        assert_eq!(result.representatives[&tt_not(X0)].discovery_rank, 5);
    }

    #[test]
    fn budget_zero_stops_before_any_candidate() {
        let result = run(0);
        assert_eq!(result.status, StopStatus::BudgetExhausted);
        assert_eq!(result.logical_candidate_rank, 0);
        assert_eq!(result.retained_count(), 0);
        assert!(result.error.is_none());
    }

    #[test]
    fn no_operators_exhausts_the_search_after_the_variables() {
        let result = enumerate_core(Vec::new(), 100).unwrap();
        assert_eq!(result.status, StopStatus::SearchExhausted);
        assert_eq!(result.retained_count(), 4);
    }

    #[test]
    fn max_language_cost_one_stops_after_variables() {
        let inputs = EnumeratorInputs::new(base_operators(), 1000).with_max_language_cost(1);
        let result = enumerate_programs(inputs).unwrap();
        assert_eq!(result.status, StopStatus::MaxLanguageCostReached);
        assert_eq!(result.retained_count(), 4);
        assert!(!result.representatives_by_cost.contains_key(&2));
    }

    #[test]
    fn resource_ceiling_below_budget_reports_a_resource_failure() {
        let inputs = EnumeratorInputs::new(base_operators(), 1_000).with_resource_ceiling(10);
        let result = enumerate_programs(inputs).unwrap();
        assert_eq!(result.status, StopStatus::ResourceCeilingFailure);
        assert_eq!(result.logical_candidate_rank, 10);
    }

    #[test]
    fn target_mode_stops_on_the_retaining_candidate() {
        let target = tt_and(X0, X1);
        let inputs =
            EnumeratorInputs::new(base_operators(), 100_000).with_target_truth_table(target);
        let result = enumerate_programs(inputs).unwrap();
        assert_eq!(result.status, StopStatus::TargetFound);
        assert!(result.representatives.contains_key(&target));
        // The target is the last thing retained: nothing is ranked after it.
        assert_eq!(
            result.representatives[&target].discovery_rank as u64,
            result.logical_candidate_rank
        );
    }

    #[test]
    fn symmetric_operators_prune_swapped_argument_orders() {
        let inputs = EnumeratorInputs::new(base_operators(), 2_000);
        let result = enumerate_programs(inputs).unwrap();
        let and = result.candidate_counters.by_operator["AND"];
        let not = result.candidate_counters.by_operator["NOT"];
        // AND is commutative, so roughly half of its raw tuples are pruned.
        assert!(and.symmetry_pruned > 0);
        assert_eq!(and.raw_tuples, and.symmetry_pruned + and.considered);
        assert_eq!(and.considered, and.retained + and.duplicates);
        // NOT is unary: its only symmetry is the identity, so nothing is pruned.
        assert_eq!(not.symmetry_pruned, 0);
        assert_eq!(not.raw_tuples, not.considered);
    }

    #[test]
    fn counter_groupings_agree_on_every_total() {
        let result = run(3_000);
        let total = |counts: &CandidateCount| counts.considered;
        let by_cost: u64 = result.candidate_counters.by_cost.values().map(total).sum();
        let by_operator: u64 = result
            .candidate_counters
            .by_operator
            .values()
            .map(total)
            .sum();
        let by_partition: u64 = result
            .candidate_counters
            .by_child_cost_partition
            .values()
            .map(total)
            .sum();
        assert_eq!(by_cost, by_operator);
        assert_eq!(by_cost, by_partition);
        assert_eq!(by_cost, result.logical_candidate_rank);
        // The base DSL is unary and binary only.
        assert_eq!(result.candidate_counters.ternary_raw_tuples(), 0);
        assert_eq!(result.candidate_counters.ternary_considered(), 0);
    }

    #[test]
    fn chunk_size_does_not_change_the_frozen_order() {
        let unchunked = run(5_000);
        for chunk in [1usize, 7, 1_000] {
            let inputs = EnumeratorInputs::new(base_operators(), 5_000).with_chunk_size(chunk);
            let chunked = enumerate_programs(inputs).unwrap();
            assert_eq!(chunked.discovery_table_hash, unchunked.discovery_table_hash);
            assert_eq!(chunked.discovery_rank, unchunked.discovery_rank);
            assert_eq!(chunked.trace, unchunked.trace);
        }
    }

    #[test]
    fn enumeration_is_reproducible_across_runs() {
        assert_eq!(
            run(5_000).discovery_table_hash,
            run(5_000).discovery_table_hash
        );
        // The hash is sensitive to how far the search got.
        assert_ne!(
            run(5_000).discovery_table_hash,
            run(500).discovery_table_hash
        );
    }

    #[test]
    fn tracing_records_every_ranked_candidate_and_nothing_else() {
        let inputs = EnumeratorInputs::new(base_operators(), 200).with_diagnostic_tracing(true);
        let result = enumerate_programs(inputs).unwrap();
        assert_eq!(result.trace.len() as u64, result.logical_candidate_rank);
        for (i, event) in result.trace.iter().enumerate() {
            assert_eq!(event.rank, i as u64 + 1);
        }
        let retained = result.trace.iter().filter(|e| e.retained).count();
        assert_eq!(retained, result.retained_count());
        // The first four events are the variables, with no children.
        assert_eq!(result.trace[0].operator_id, VARIABLE_OPERATOR_ID);
        assert_eq!(result.trace[0].ast_text, "x0");
        assert!(result.trace[0].child_discovery_ranks.is_empty());
    }

    #[test]
    fn tracing_does_not_change_the_search() {
        let plain = run(2_000);
        let inputs = EnumeratorInputs::new(base_operators(), 2_000).with_diagnostic_tracing(true);
        let traced = enumerate_programs(inputs).unwrap();
        assert_eq!(traced.discovery_table_hash, plain.discovery_table_hash);
        assert_eq!(traced.logical_candidate_rank, plain.logical_candidate_rank);
        assert!(plain.trace.is_empty());
    }

    #[test]
    fn restricted_variable_sets_are_honoured() {
        let inputs = EnumeratorInputs::new(base_operators(), 50).with_variable_indices(vec![2, 0]);
        let result = enumerate_programs(inputs).unwrap();
        // Sorted into frozen index order regardless of how they were passed.
        assert_eq!(result.discovery_order_by_cost[&1], vec![X0, X2]);
    }

    #[test]
    fn configuration_faults_are_reported_before_the_search() {
        let bad_version =
            EnumeratorInputs::new(base_operators(), 10).with_enumeration_order_version("9.9.9");
        assert!(matches!(
            enumerate_programs(bad_version),
            Err(EnumeratorError::EnumerationOrderVersionMismatch { .. })
        ));

        let no_vars = EnumeratorInputs::new(base_operators(), 10).with_variable_indices(vec![]);
        assert!(matches!(
            enumerate_programs(no_vars),
            Err(EnumeratorError::NoVariables)
        ));

        let dup_vars =
            EnumeratorInputs::new(base_operators(), 10).with_variable_indices(vec![1, 1]);
        assert!(matches!(
            enumerate_programs(dup_vars),
            Err(EnumeratorError::DuplicateVariableIndices)
        ));

        let out_of_range =
            EnumeratorInputs::new(base_operators(), 10).with_variable_indices(vec![0, 9]);
        assert!(matches!(
            enumerate_programs(out_of_range),
            Err(EnumeratorError::VariableIndexOutOfRange { index: 9, .. })
        ));

        let mut duplicated = base_operators();
        duplicated.push(Operator::for_primitive(PrimitiveOperator::And));
        assert!(matches!(
            enumerate_core(duplicated, 10),
            Err(EnumeratorError::DuplicateConceptIds)
        ));
    }

    #[test]
    fn a_learned_operator_needs_a_matching_definition() {
        // A learned operator whose concept id is absent from the library.
        let orphan = Operator::new(
            "c2_deadbeef",
            "XOR",
            2,
            0b0110,
            1,
            vec![vec![0, 1], vec![1, 0]],
            false,
        )
        .unwrap();
        assert!(matches!(
            enumerate_core(vec![orphan], 10),
            Err(EnumeratorError::MissingAbstraction { .. })
        ));
    }

    #[test]
    fn cost_model_rejects_a_non_unit_variable_weight() {
        assert!(matches!(
            CostModel::new("weighted", 2),
            Err(EnumeratorError::VariableWeightNotOne { weight: 2 })
        ));
        assert!(matches!(
            CostModel::new("", 1),
            Err(EnumeratorError::EmptyCostModelId)
        ));
        assert_eq!(core_cost_model().model_id(), "operator-weights-v1");
        assert_eq!(core_cost_model().variable_weight(), 1);
    }

    #[test]
    fn stop_statuses_keep_their_frozen_spellings() {
        assert_eq!(StopStatus::BudgetExhausted.to_string(), "budget_exhausted");
        assert_eq!(StopStatus::TargetFound.to_string(), "target_found");
        assert_eq!(
            StopStatus::FullSemanticCoverage.to_string(),
            "full_semantic_coverage"
        );
        assert_eq!(
            StopStatus::ResourceCeilingFailure.to_string(),
            "resource_ceiling_failure"
        );
        assert_eq!(
            StopStatus::MaxLanguageCostReached.to_string(),
            "max_language_cost_reached"
        );
        assert_eq!(StopStatus::SearchExhausted.to_string(), "search_exhausted");
        assert_eq!(StopStatus::InternalError.to_string(), "internal_error");
    }
}
