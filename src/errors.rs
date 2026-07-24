//! Error types for the exact-semantics layer.

use std::num::ParseIntError;

use thiserror::Error;

/// An index (assignment index, variable index, ...) fell outside its legal range.
///
/// `what` names the index domain so the message is self-explanatory, e.g.
/// `"assignment index 25 is out of bounds; maximum legal index is 15"`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum IndexError {
    #[error("{what} {attempted} is out of bounds; maximum legal index is {max_allowed}")]
    OutOfBounds {
        what: &'static str,
        attempted: u32,
        max_allowed: u32,
    },
}

impl IndexError {
    /// Convenience constructor so call sites stay a single expression.
    pub(crate) fn out_of_bounds(what: &'static str, attempted: u32, max_allowed: u32) -> Self {
        IndexError::OutOfBounds {
            what,
            attempted,
            max_allowed,
        }
    }
}

/// A string could not be turned into a valid 16-bit truth table.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TruthTableError {
    #[error("could not parse {input:?} as a hexadecimal truth table")]
    Malformed {
        input: String,
        #[source]
        source: ParseIntError,
    },

    #[error("deserialized value {value:#X} is outside the 16-bit range 0x0000..=0xFFFF")]
    OutOfRange { value: u32 },
}

/// An operator's arity, truth table, or argument list violated an invariant.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum OperatorError {
    #[error("operator arity {arity} outside {min}..={max}")]
    ArityOutOfRange { arity: u32, min: u32, max: u32 },

    #[error("invalid operator truth table {truth_table:#b} for arity {arity}")]
    InvalidTruthTable { truth_table: u8, arity: u32 },

    #[error("{operator} expects {expected} args, got {got}")]
    ArgCountMismatch {
        operator: String,
        expected: u32,
        got: usize,
    },

    #[error("operator assignment index {index} out of range for arity {arity}")]
    AssignmentIndexOutOfRange { index: u32, arity: u32 },
}

/// An AST or abstraction violated a structural invariant (spec 4.5).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AstError {
    #[error("dangling abstraction reference: {concept_id:?}")]
    DanglingAbstraction { concept_id: String },

    #[error("cyclic abstraction dependency at {concept_id:?}")]
    CyclicDependency { concept_id: String },

    #[error("base program may not contain formal parameters")]
    ParameterInBaseProgram,

    #[error("parameter #{index} out of arity range 0..{arity}")]
    ParameterOutOfRange { index: u32, arity: u32 },

    #[error("abstraction {concept_id:?} expects {expected} args, got {got}")]
    AbstractionArityMismatch {
        concept_id: String,
        expected: u32,
        got: usize,
    },

    #[error("abstraction arity {arity} outside {min}..={max}")]
    AbstractionArityOutOfRange { arity: u32, min: u32, max: u32 },

    #[error(
        "operator body must be a pure function of its parameters; found free variable x{index}"
    )]
    FreeVariableInOperatorBody { index: u32 },

    #[error(transparent)]
    Index(#[from] IndexError),

    #[error(transparent)]
    Operator(#[from] OperatorError),
}

/// A reproducibility record or experiment config violated a field invariant
/// (spec 1.3 / 1.4).
///
/// Not `Eq`: [`SchemaError::LambdaOutOfRange`] carries the offending `f64`, and
/// reporting the value the user actually wrote is worth more than a trait bound
/// nothing in the crate uses.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum SchemaError {
    #[error("code_commit must be a non-empty Git SHA")]
    EmptyCodeCommit,

    #[error("{field} must be a 64-character lowercase hexadecimal string, got {value:?}")]
    InvalidHash { field: &'static str, value: String },

    #[error("random_seeds must contain at least one seed")]
    EmptyRandomSeeds,

    #[error("{field} = {value} outside its legal range {min}..={}", match max { Some(m) => m.to_string(), None => "inf".to_owned() })]
    FieldOutOfRange {
        field: &'static str,
        value: u32,
        min: u32,
        max: Option<u32>,
    },

    #[error("cost_model_lambda = {value} outside its legal range 0.0..=1.0")]
    LambdaOutOfRange { value: f64 },

    #[error("policies must name at least one condition")]
    EmptyPolicies,

    #[error(
        "unknown policy {name:?}; expected one of \
         FLAT, ORACLE, FROZEN-C, APPEND-C, HISTORY-C, WINDOW-C, REPLAY-C"
    )]
    UnknownPolicy { name: String },

    #[error("policy {name} listed more than once")]
    DuplicatePolicy { name: &'static str },

    #[error(
        "candidate_filter.max_expanded_operator_nodes = {max} is below \
         min_expanded_operator_nodes = {min}"
    )]
    CandidateFilterSizeBounds { min: u32, max: u32 },

    #[error("unknown configuration field {field:?}")]
    UnknownField { field: String },

    #[error("configuration field {field:?} must be a {expected}")]
    MalformedField {
        field: &'static str,
        expected: &'static str,
    },

    #[error(transparent)]
    Json(#[from] JsonError),
}

/// A reference-enumeration run was configured with inputs that violate the
/// frozen search contract (checklist §6).
///
/// Every variant here is a *configuration* fault, surfaced by
/// `ReferenceEnumerator::new` before any candidate is ranked.  Faults that arise
/// mid-search are reported through
/// [`StopStatus::InternalError`](crate::enumerator::StopStatus::InternalError)
/// on a partial result instead, so the counters gathered so far survive.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EnumeratorError {
    #[error("enumeration-order version mismatch: expected {expected:?}, got {got:?}")]
    EnumerationOrderVersionMismatch { expected: String, got: String },

    #[error("max_language_cost must be at least 1")]
    MaxLanguageCostTooSmall,

    #[error("chunk_size must be positive")]
    ChunkSizeNotPositive,

    #[error("the frozen DSL requires variable_weight == 1, got {weight}")]
    VariableWeightNotOne { weight: u32 },

    #[error("cost-model id must be non-empty")]
    EmptyCostModelId,

    #[error("at least one variable is required")]
    NoVariables,

    #[error("variable indices must be unique")]
    DuplicateVariableIndices,

    #[error("variable indices must be in 0..{max}, got {index}")]
    VariableIndexOutOfRange { index: u32, max: u32 },

    #[error("operator concept ids must be unique")]
    DuplicateConceptIds,

    #[error("operator {concept_id:?} must have positive weight")]
    NonPositiveOperatorWeight { concept_id: String },

    #[error("operator {concept_id:?} has incomplete or noncanonical symmetry metadata")]
    NoncanonicalSymmetry { concept_id: String },

    #[error("invalid primitive operator metadata: {concept_id:?}")]
    InvalidPrimitiveMetadata { concept_id: String },

    #[error("learned operator {concept_id:?} has no abstraction definition")]
    MissingAbstraction { concept_id: String },

    #[error("arity mismatch for learned operator {concept_id:?}")]
    LearnedArityMismatch { concept_id: String },

    #[error("semantic mismatch for learned operator {concept_id:?}")]
    LearnedSemanticMismatch { concept_id: String },

    #[error("active learned operator {concept_id:?} has inactive dependencies: {missing:?}")]
    InactiveDependencies {
        concept_id: String,
        missing: Vec<String>,
    },

    #[error("logical candidate rank exceeded the representable range")]
    RankOverflow,

    #[error(transparent)]
    Ast(#[from] AstError),

    #[error(transparent)]
    Operator(#[from] OperatorError),
}

/// A JSON document could not be parsed into a [`crate::schemas::ConfigValue`].
///
/// The crate carries no serde dependency (see [`crate::schemas`]), so reading a
/// persisted artifact back goes through a hand-rolled parser and reports faults
/// with the byte offset at which the document stopped making sense.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum JsonError {
    #[error("unexpected end of JSON input")]
    UnexpectedEnd,

    #[error("unexpected character {found:?} at position {position}")]
    Unexpected { position: usize, found: char },

    #[error("invalid JSON number {text:?} at position {position}")]
    InvalidNumber { position: usize, text: String },

    #[error("invalid string escape at position {position}")]
    InvalidEscape { position: usize },

    #[error("trailing JSON input at position {position}")]
    TrailingInput { position: usize },
}

/// A discovery-index pricing run was misconfigured, or its output was queried in
/// a state that cannot answer exactly (checklist §7).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PricingError {
    #[error("budget {budget} exceeds exact rank capacity: {max}")]
    BudgetTooLarge { budget: u64, max: u64 },

    #[error("cannot query failed pricing {library_hash}: {message}")]
    FailedPricing {
        library_hash: String,
        message: String,
    },

    #[error("corrupt priced library: solved target {semantics:#06X} has unseen metadata")]
    CorruptTable { semantics: u16 },

    #[error("pricing cache metadata mismatch for {library_hash}")]
    CacheMetadataMismatch { library_hash: String },

    #[error(
        "pricing cache is pinned to resource ceiling {pinned}, but {requested} was requested; \
         one cache cannot serve two ceilings"
    )]
    CacheCeilingMismatch { pinned: String, requested: String },

    #[error("fresh pricing output does not match its cache key metadata")]
    FreshPricingMetadataMismatch,

    #[error(transparent)]
    Json(#[from] JsonError),

    #[error(transparent)]
    Ast(#[from] AstError),

    #[error(transparent)]
    Enumerator(#[from] EnumeratorError),
}

/// An exact base-complexity table, audit, or artifact violated an invariant
/// (checklist §8).
///
/// Unlike the other error types here this one is neither `Clone` nor `PartialEq`,
/// because artifact persistence surfaces [`std::io::Error`] directly rather than
/// flattening it into a string and losing the OS error code.
#[derive(Debug, Error)]
pub enum MincostError {
    #[error("base enumeration did not reach full coverage: {status}")]
    IncompleteCoverage { status: String },

    #[error("base enumeration retained {retained}, not {expected} semantics")]
    RetainedCountMismatch { retained: usize, expected: usize },

    #[error("reference enumeration-order version mismatch: expected {expected:?}, got {got:?}")]
    EnumerationOrderVersionMismatch { expected: String, got: String },

    #[error("base complexity tables must each contain exactly {expected} entries")]
    TableLengthMismatch { expected: usize },

    #[error("logical candidate count cannot be lower than retained semantics")]
    LogicalCandidateCountTooLow,

    #[error("maximum language cost does not match base_mincost")]
    MaxLanguageCostMismatch,

    #[error("missing base-complexity entry at truth table {truth_table:#06x}")]
    MissingEntry { truth_table: u32 },

    #[error("representative does not evaluate to truth table {truth_table:#06x}")]
    RepresentativeMismatch { truth_table: u32 },

    #[error("sample_size exceeds the number of target semantics")]
    SampleSizeTooLarge,

    #[error("fresh audit enumeration did not find truth table {truth_table:#06x}")]
    AuditTargetNotFound { truth_table: u32 },

    #[error("fresh audit enumeration disagrees at truth table {truth_table:#06x}")]
    AuditDisagreement { truth_table: u32 },

    #[error("base-complexity artifacts already exist: {path}")]
    ArtifactExists { path: String },

    #[error("unsupported base-complexity artifact schema")]
    UnsupportedSchema,

    #[error("base DSL version mismatch")]
    DslVersionMismatch,

    #[error("enumeration-order version mismatch")]
    OrderVersionMismatch,

    #[error("base-complexity artifact has no tables")]
    MissingTables,

    #[error("base-complexity artifact content hash mismatch")]
    ContentHashMismatch,

    #[error("base-complexity artifact field {field:?} is missing or has the wrong type")]
    MalformedField { field: &'static str },

    #[error("repeated exact base generation produced different content hashes")]
    RepeatedGenerationMismatch,

    #[error(transparent)]
    Json(#[from] JsonError),

    #[error(transparent)]
    Parse(#[from] ParseError),

    #[error(transparent)]
    Ast(#[from] AstError),

    #[error(transparent)]
    Enumerator(#[from] EnumeratorError),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// A policy-layer candidate filter received invalid historical provenance or
/// failed while expanding a mined definition (checklist §9.3).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CandidateFilterError {
    #[error("candidate-filter provenance repeats task index {task_index}")]
    DuplicateTaskIndex { task_index: usize },

    #[error("task solution {task_index} is not a valid fully expanded base program")]
    InvalidTaskSolution {
        task_index: usize,
        #[source]
        source: AstError,
    },

    #[error(transparent)]
    Ast(#[from] AstError),

    #[error(transparent)]
    Operator(#[from] OperatorError),
}

/// Abstraction mining was misconfigured, or a mined rewrite failed to preserve
/// its corpus (checklist §9).
///
/// The [`NotEquivalent`](MineError::NotEquivalent) and
/// [`RewriteNotFaithful`](MineError::RewriteNotFaithful) variants are internal
/// consistency faults, not user errors: the miner checks every rewrite it emits
/// and refuses to return a library that changed a program's meaning.  Seeing one
/// means [`crate::mine`] has a bug, which is exactly why they are hard errors
/// rather than a silently dropped candidate.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MineError {
    #[error("max_arity {arity} outside {min}..={max}")]
    MaxArityOutOfRange { arity: u32, min: u32, max: u32 },

    #[error("shortlist size must be positive")]
    EmptyShortlist,

    #[error("max_holes {max_holes} is below max_arity {max_arity}")]
    HoleBudgetBelowArity { max_holes: u32, max_arity: u32 },

    #[error("corpus program {index} is not a valid base program")]
    InvalidCorpusProgram {
        index: usize,
        #[source]
        source: AstError,
    },

    #[error(
        "rewritten program {index} is not semantically equivalent: \
         original {original:#06X}, rewritten {rewritten:#06X}"
    )]
    NotEquivalent {
        index: usize,
        original: u16,
        rewritten: u16,
    },

    #[error(
        "five-input rewritten program {index} is not semantically equivalent: \
         original {original:#010X}, rewritten {rewritten:#010X}"
    )]
    FiveInputNotEquivalent {
        index: usize,
        original: u32,
        rewritten: u32,
    },

    #[error("rewritten program {index} does not expand back to the original AST")]
    RewriteNotFaithful { index: usize },

    #[error("mined corpus size {rewritten} does not match the original {originals}")]
    CorpusSizeMismatch { originals: usize, rewritten: usize },

    #[error(transparent)]
    Ast(#[from] AstError),

    #[error(transparent)]
    Operator(#[from] OperatorError),
}

/// A structured task generator could not produce a target (specification §8.2).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TaskGenError {
    #[error(
        "regime {regime} produced no acceptable target in {attempts} draws ({claimed} already claimed)"
    )]
    Exhausted {
        regime: &'static str,
        attempts: u32,
        claimed: usize,
    },

    #[error("invalid complexity bins: {message}")]
    InvalidBins { message: String },

    #[error("base_mincost table must cover the whole universe: expected {expected}, got {got}")]
    MincostTableSize { expected: usize, got: usize },
}

/// Task-pool generation or its audit failed (specification §8.2).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PoolError {
    #[error("invalid pool configuration: {message}")]
    InvalidConfig { message: String },

    #[error("regime {regime} bin {bin} holds {got} targets, needs {required}, after {draws} draws")]
    QuotaNotMet {
        regime: &'static str,
        bin: usize,
        required: usize,
        got: usize,
        draws: u64,
    },

    #[error("regime {regime} failed the motif-recurrence check: {message}")]
    MotifRecurrence {
        regime: &'static str,
        message: String,
    },

    #[error(
        "regime {regime} accepted target {truth_table:#06x} with base cost {base_mincost}, which is in no bin"
    )]
    AcceptedTargetOutsideBins {
        regime: &'static str,
        truth_table: u16,
        base_mincost: u32,
    },

    #[error("inspection record belongs to pool {got}, not {expected}")]
    InspectionHashMismatch { expected: String, got: String },

    #[error("pool {pool_content_hash} has not been inspected")]
    MissingInspection { pool_content_hash: String },

    #[error(transparent)]
    Generation(#[from] TaskGenError),
}

/// Benchmark-manifest construction, validation, or immutable persistence failed (§8.3–§8.6).
///
/// The manifest is a scientific input rather than a convenient cache, so this
/// type treats mismatched hashes, malformed rows, and attempted overwrites as
/// hard failures instead of silently regenerating or repairing an artifact.
#[derive(Debug, Error)]
pub enum BenchmarkError {
    #[error("invalid benchmark configuration: {message}")]
    InvalidConfig { message: String },

    #[error("benchmark pool and audit disagree: {message}")]
    AuditMismatch { message: String },

    #[error(
        "cannot exactly match base cost {cost} across every regime: need {needed}, have {available}"
    )]
    InsufficientMatchedCost {
        cost: u32,
        needed: usize,
        available: usize,
    },

    #[error(
        "RANDOM control lacks {needed} eligible targets at base cost {cost}; only {available} remain"
    )]
    InsufficientRandomTargets {
        cost: u32,
        needed: usize,
        available: usize,
    },

    #[error("benchmark manifest artifacts already exist: {path}")]
    ArtifactExists { path: String },

    #[error("unsupported benchmark manifest schema")]
    UnsupportedSchema,

    #[error("benchmark manifest hash mismatch")]
    ManifestHashMismatch,

    #[error("benchmark manifest field {field:?} is missing or has the wrong type")]
    MalformedField { field: &'static str },

    #[error("benchmark manifest invariant failed: {message}")]
    InvalidManifest { message: String },

    #[error(transparent)]
    Json(#[from] JsonError),

    #[error(transparent)]
    Pool(#[from] PoolError),

    #[error(transparent)]
    TaskGen(#[from] TaskGenError),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// A continual-run history or its checkpoint-bounded view violated §11.
///
/// These errors deliberately distinguish an unavailable future task from an
/// absent optional value: a policy that reaches past its checkpoint must fail
/// loudly rather than quietly changing its learning corpus.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RunnerError {
    #[error("checkpoint size must be positive")]
    ZeroCheckpointSize,

    #[error("checkpoint {checkpoint} with size {checkpoint_size} overflows its task boundary")]
    CheckpointBoundaryOverflow {
        checkpoint: usize,
        checkpoint_size: usize,
    },

    #[error(
        "checkpoint {checkpoint} ends at task {boundary}, but history contains only {attempted} attempted tasks"
    )]
    CheckpointBeyondHistory {
        checkpoint: usize,
        boundary: usize,
        attempted: usize,
    },

    #[error(
        "task {task_index} is outside history visible at checkpoint {checkpoint} (boundary {boundary})"
    )]
    TaskBeyondCheckpoint {
        task_index: usize,
        checkpoint: usize,
        boundary: usize,
    },

    #[error("a library activated for a block could not be queried: {message}")]
    Pricing { message: String },

    #[error("run configuration is not executable: {message}")]
    Configuration { message: String },

    #[error(
        "stream {stream_id} has {available} tasks, but the run asks for {requested}; \
         a truncated stream runs a different experiment than the config describes"
    )]
    TaskLimitBeyondStream {
        stream_id: u32,
        requested: usize,
        available: usize,
    },

    #[error(
        "inconsistent priced task: solved={solved}, discovery_rank={has_discovery_rank}, representative={has_representative}"
    )]
    InconsistentTaskPrice {
        solved: bool,
        has_discovery_rank: bool,
        has_representative: bool,
    },

    #[error(transparent)]
    Ast(#[from] AstError),
}

/// A library policy could not produce the next block's library (§10, §11).
///
/// Rule 5 forbids silently substituting a library when a policy update fails, so
/// every failure mode here is a value the runner must record — never a fallback
/// the policy applies on its own.  The alignment variants exist because §10's
/// central control is that all policies update at *identical* attempted-task
/// indices: a view that does not end exactly on its checkpoint boundary means
/// the conditions are no longer comparable, which must fail loudly rather than
/// quietly shift one policy's corpus.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum PolicyError {
    #[error(
        "policy was asked for checkpoint {requested} after checkpoint {previous}; \
         policies advance one checkpoint at a time"
    )]
    NonMonotonicCheckpoint { requested: usize, previous: usize },

    #[error(
        "history view is bounded at checkpoint {view_checkpoint}, but the policy was \
         asked for checkpoint {requested}"
    )]
    CheckpointMismatch {
        requested: usize,
        view_checkpoint: usize,
    },

    #[error("policy expects checkpoint size {expected}, but the history view uses {found}")]
    CheckpointSizeMismatch { expected: usize, found: usize },

    #[error(
        "history view at checkpoint {checkpoint} exposes {visible} attempted tasks, \
         expected exactly {expected}"
    )]
    MisalignedHistoryView {
        checkpoint: usize,
        visible: usize,
        expected: usize,
    },

    #[error("solved task {task_index} has no expanded representative program")]
    MissingExpandedRepresentative { task_index: usize },

    #[error(transparent)]
    Mine(#[from] MineError),

    #[error(transparent)]
    CandidateFilter(#[from] CandidateFilterError),

    #[error(transparent)]
    Runner(#[from] RunnerError),

    #[error(transparent)]
    Schema(#[from] SchemaError),

    #[error(transparent)]
    Ast(#[from] AstError),
}

/// Persisting a run's artifacts failed (§14.4).
///
/// Like [`MincostError`], this type is neither `Clone` nor `PartialEq`: it
/// surfaces [`std::io::Error`] directly rather than flattening it to a string
/// and losing the OS error code, which is exactly what you need when a run that
/// took hours cannot write its results.
#[derive(Debug, Error)]
pub enum RunOutputError {
    #[error(
        "run directory {path} already exists; results are an input to every \
         downstream claim and are never overwritten"
    )]
    RunDirectoryExists { path: String },

    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// A run's recorded rows cannot support the §12 metrics asked of them.
///
/// Every variant is a *refusal to compute a comparable number*, never a
/// silently degraded one: a transfer gain against a missing or misaligned
/// `FLAT` baseline, or a charged cost that contradicts §12.1, would be a
/// plausible-looking figure with nothing behind it.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MetricsError {
    #[error("no rows recorded for policy {policy} on stream {stream_id}")]
    MissingCondition {
        policy: &'static str,
        stream_id: u32,
    },

    #[error(
        "stream {stream_id}: policy {policy} attempted {policy_tasks} tasks but FLAT \
         attempted {flat_tasks}; a paired comparison needs the same task sequence"
    )]
    UnpairedStream {
        stream_id: u32,
        policy: &'static str,
        policy_tasks: usize,
        flat_tasks: usize,
    },

    #[error(
        "stream {stream_id} task {task_index}: policy {policy} and FLAT disagree about the \
         task ({field}); these rows did not come from the same benchmark stream"
    )]
    TaskMismatch {
        stream_id: u32,
        task_index: usize,
        policy: &'static str,
        field: &'static str,
    },

    #[error(
        "stream {stream_id} task {task_index} ({policy}): charged cost {charged} contradicts \
         §12.1, which requires the discovery rank when solved and exactly the budget {budget} \
         otherwise"
    )]
    ChargedCostViolation {
        stream_id: u32,
        task_index: usize,
        policy: &'static str,
        charged: u64,
        budget: u64,
    },

    #[error("policy {policy} appears twice for stream {stream_id}")]
    DuplicateCondition {
        policy: &'static str,
        stream_id: u32,
    },
}

/// A statistical estimate cannot be computed from the sample it was handed.
///
/// Like [`MetricsError`], every variant is a *refusal to invent a number*: a
/// bootstrap over an empty sample, a confidence level that is not a probability,
/// or a p-value outside `[0, 1]` would each produce a figure with no defensible
/// meaning.  [`MetricsError`] flows through here transparently because the
/// experiment-facing estimators in `stats` read their samples out of a
/// [`crate::metrics::RunIndex`], and a mispaired run must fail the analysis, not
/// be silently summarized.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum StatsError {
    #[error("cannot compute a statistic over an empty sample")]
    EmptySample,

    #[error("cannot run a hierarchical bootstrap over zero streams")]
    NoStreams,

    #[error("bootstrap draws must be at least 1")]
    ZeroBootstrapDraws,

    #[error("confidence level {level} is not a probability in the open interval 0..1")]
    InvalidConfidenceLevel { level: f64 },

    #[error("significance level {alpha} is not a probability in the open interval 0..1")]
    InvalidAlpha { alpha: f64 },

    #[error("p-value {value} is outside the valid range 0..=1")]
    InvalidPValue { value: f64 },

    #[error(transparent)]
    Metrics(#[from] MetricsError),
}

/// A serialized program string could not be parsed back into an AST.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ParseError {
    #[error("unexpected end of input: {input:?}")]
    UnexpectedEnd { input: String },

    #[error("expected {expected:?} at position {position} in {input:?}")]
    Expected {
        expected: char,
        position: usize,
        input: String,
    },

    #[error("expected identifier at position {position} in {input:?}")]
    ExpectedIdentifier { position: usize, input: String },

    #[error("expected integer at position {position} in {input:?}")]
    ExpectedInteger { position: usize, input: String },

    #[error("integer literal at position {position} does not fit in u32 in {input:?}")]
    IntegerOverflow { position: usize, input: String },

    #[error("unknown symbol {symbol:?} in {input:?}")]
    UnknownSymbol { symbol: String, input: String },

    #[error("trailing input at position {position} in {input:?}")]
    TrailingInput { position: usize, input: String },
}

/// A saved run could not be read back, or could not support a §18 output.
///
/// Reloading is the only path §18's figures have to the evidence, so every
/// variant here is a refusal to draw a plot from rows that do not mean what the
/// figure would claim.  A missing file, a row that names a policy the run never
/// declared, or an abstraction whose recorded definition no longer hashes to its
/// recorded concept id are all cases where a chart would still render — and
/// would be wrong.
#[derive(Debug, Error)]
pub enum AnalysisError {
    #[error("run directory {path} has no {file}; §18 figures regenerate from saved rows only")]
    MissingArtifact { path: String, file: &'static str },

    #[error("{file} line {line}: {message}")]
    MalformedRow {
        file: &'static str,
        line: usize,
        message: String,
    },

    #[error("{file}: missing or malformed field {field}")]
    MalformedField { file: &'static str, field: String },

    #[error(
        "stream {stream_id} ({policy}) records library hash {library_hash}, which the pricing \
         index does not contain; the saved run is incomplete"
    )]
    UnknownLibraryHash {
        stream_id: u32,
        policy: &'static str,
        library_hash: String,
    },

    #[error(
        "concept {concept_id} has recorded definition {definition:?}, which expands to concept \
         id {computed}; the saved abstraction rows are inconsistent"
    )]
    ConceptIdentityMismatch {
        concept_id: String,
        definition: String,
        computed: String,
    },

    #[error(
        "the saved leverage measurements were taken under cost model {found:?} at budget \
         {found_budget}, but this run used {expected:?} at budget {expected_budget}"
    )]
    LeverageProvenanceMismatch {
        found: String,
        found_budget: u64,
        expected: String,
        expected_budget: u64,
    },

    #[error(transparent)]
    Json(#[from] JsonError),

    #[error(transparent)]
    Schema(#[from] SchemaError),

    #[error(transparent)]
    Ast(#[from] AstError),

    #[error(transparent)]
    Parse(#[from] ParseError),

    #[error(transparent)]
    Operator(#[from] OperatorError),

    #[error(transparent)]
    Pricing(#[from] PricingError),

    #[error(transparent)]
    Metrics(#[from] MetricsError),

    #[error(transparent)]
    Stats(#[from] StatsError),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}
