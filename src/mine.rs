//! Greedy MDL abstraction mining over the base DSL (checklist §9).
//!
//! This module replaces the Stage 0A `stitch_adapter.py` spike.  That spike
//! delegated abstraction learning to the external `stitch_core` package and paid
//! for it in impedance: programs had to be flattened to prefix s-expressions,
//! Stitch returned *curried* applications (`(AND (fn_0 #0 x0))`), and a
//! pending-argument stack was needed just to undo the currying before anything
//! could be evaluated.  None of that survives here.  The miner below works
//! directly on [`Node`] and [`Abstraction`], so there is no serialization round
//! trip, no currying, and no external dependency.
//!
//! # The algorithm
//!
//! One mining *iteration* is:
//!
//! 1. **Propose.** For every subtree of every corpus program, enumerate the
//!    *frontiers* of that subtree — the antichains that cut every root-to-leaf
//!    path exactly once — of size `1..=max_holes`.  Replacing each frontier node
//!    with a formal parameter yields a candidate abstraction body, both with one
//!    parameter per hole and with equal arguments sharing a parameter; whichever
//!    forms stay within `max_arity` are kept.
//! 2. **Score.** Rank candidates by a cheap analytic estimate, keep the top
//!    [`MineConfig::shortlist`], then score those exactly by *actually rewriting*
//!    the corpus and measuring the language-cost reduction (see [`Utility`]).
//! 3. **Commit.** Take the single best candidate, add it to the library, rewrite
//!    the corpus, and repeat.
//!
//! Mining stops early when no candidate has positive utility, which is the same
//! termination rule Stitch used.  Later iterations see a corpus that already
//! contains calls to earlier abstractions, so abstractions may nest — the native
//! iterative extraction the spike relied on.
//!
//! # Why every leaf must be a hole
//!
//! A frontier cuts *every* root-to-leaf path, so a candidate body's leaves are
//! all parameters and it never mentions a base variable.  That is not an
//! incidental property of the enumeration, it is a hard requirement: a mined
//! abstraction only earns its place by becoming a search
//! [`Operator`](crate::operators::Operator), and an operator's truth table must
//! be a pure function of its formal parameters.  A body containing a free `x2`
//! has no such table — [`operator_truth_table`] rejects it with
//! [`AstError::FreeVariableInOperatorBody`](crate::errors::AstError::FreeVariableInOperatorBody).
//! Generating only fully-parameterized bodies means that error is unreachable
//! rather than merely handled.
//!
//! # Utility is measured, not predicted
//!
//! Replacing one occurrence of a body `b` of arity `k` saves
//! `language_cost(b) - k - 1` regardless of what fills the holes, so it is
//! tempting to score a candidate as `occurrences * saving - definition_cost`.
//! That over-counts: occurrences can overlap, and a top-down rewrite realizes
//! only some of them.  The estimate is therefore used *only* to shortlist; the
//! committed utility is the real corpus cost before minus after.  Note that
//! nested occurrences are usually still both realized, because rewriting
//! recurses into the arguments it just bound — `NOT(NOT(x0))` under `A = NOT(#0)`
//! becomes `A(A(x0))`, not `A(NOT(x0))`.
//!
//! # Determinism
//!
//! Everything here is deterministic and independent of hash iteration order:
//! candidates are keyed in a [`BTreeMap`] by their normalized text, and ties in
//! utility are broken by `(arity asc, definition cost asc, normalized text asc)`.
//! Two runs over the same corpus produce byte-identical libraries.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::abstraction::{AbstractionLibrary, SearchLibrary};
use crate::ast::{
    Abstraction, Library, MAX_ABSTRACTION_ARITY, MIN_ABSTRACTION_ARITY, Node, abstraction_weight,
    abstraction_weights, evaluate_truth_table, evaluate_truth_table_5, expand, language_cost,
    language_cost_weighted, learned_operator_lambda, operator_truth_table, to_normalized_text,
    validate_abstraction, validate_node, validate_node_5,
};
use crate::errors::{AstError, MineError};
use crate::operators::{
    Operator, PRIMITIVE_OPERATORS, canonical_operator_truth_table, compute_concept_id,
};
use crate::semantics::TruthTable;

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

/// How many candidates survive the cheap estimate and get scored exactly.
///
/// Exact scoring rewrites the whole corpus once per candidate, so this trades
/// mining time against the risk that the estimate mis-ranks the true winner.
/// The estimate only ever *over*-states utility (it assumes every occurrence is
/// realized), so a candidate cannot be shortlisted too low because of it.
pub const DEFAULT_SHORTLIST: usize = 256;

/// Default number of mining iterations, matching the spike's Stitch call.
pub const DEFAULT_ITERATIONS: usize = 3;

/// Default frontier-size budget, as a multiple of `max_arity`.
///
/// A frontier may be wider than the arity it produces, because holes binding
/// *equal* arguments collapse onto one parameter (see [`propose`]).  `XOR` is the
/// motivating case: `AND(OR(#0, #1), NOT(AND(#0, #1)))` is arity 2 but needs a
/// four-node frontier, so a budget equal to `max_arity` could never propose it.
pub const HOLE_BUDGET_MULTIPLE: u32 = 2;

/// Inputs to a mining run.
///
/// The defaults reproduce the spike's `mine(programs, max_arity=3, iterations=3)`.
///
/// `Eq` is deliberately not derived: [`cost_model_lambda`](Self::cost_model_lambda)
/// is an `f64`.  Nothing keys a map on a `MineConfig` or needs total equality.
#[derive(Debug, Clone, PartialEq)]
pub struct MineConfig {
    /// Largest abstraction arity to propose (`1..=3`; the project caps at 3).
    pub max_arity: u32,
    /// Largest frontier to consider, before equal arguments are shared.
    ///
    /// Must be at least `max_arity`.  Raising it lets the miner see wider
    /// patterns that collapse to a legal arity; see [`HOLE_BUDGET_MULTIPLE`].
    /// The proposal step is exponential in this, so it is the knob to turn down
    /// first if mining a large corpus gets slow.
    pub max_holes: u32,
    /// Maximum number of abstractions to learn.
    pub iterations: usize,
    /// Candidates scored exactly per iteration; see [`DEFAULT_SHORTLIST`].
    pub shortlist: usize,
    /// Minimum exact utility a candidate must reach to be committed.
    ///
    /// `1` means "must strictly pay for itself"; raising it mines only
    /// abstractions that earn a real margin.
    pub min_utility: i64,
    /// §5.2 macro-weight `lambda`.  A learned call costs `w_A(lambda) =
    /// 1 + ceil(lambda*(o_A - 1))` language nodes rather than 1, where `o_A` is
    /// the abstraction's expanded operator-node count.  The greedy-MDL objective
    /// prices the corpus under this same weight, so `lambda` changes *what gets
    /// mined*, not only what search costs.  `0.0` is the primary cost model and
    /// reproduces it byte-for-byte.
    pub cost_model_lambda: f64,
}

impl Default for MineConfig {
    fn default() -> Self {
        Self {
            max_arity: MAX_ABSTRACTION_ARITY,
            max_holes: MAX_ABSTRACTION_ARITY * HOLE_BUDGET_MULTIPLE,
            iterations: DEFAULT_ITERATIONS,
            shortlist: DEFAULT_SHORTLIST,
            min_utility: 1,
            cost_model_lambda: 0.0,
        }
    }
}

impl MineConfig {
    /// Check the configuration before any candidate is proposed.
    fn validate(&self) -> Result<(), MineError> {
        if !(MIN_ABSTRACTION_ARITY..=MAX_ABSTRACTION_ARITY).contains(&self.max_arity) {
            return Err(MineError::MaxArityOutOfRange {
                arity: self.max_arity,
                min: MIN_ABSTRACTION_ARITY,
                max: MAX_ABSTRACTION_ARITY,
            });
        }
        if self.shortlist == 0 {
            return Err(MineError::EmptyShortlist);
        }
        if self.max_holes < self.max_arity {
            return Err(MineError::HoleBudgetBelowArity {
                max_holes: self.max_holes,
                max_arity: self.max_arity,
            });
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Results
// ---------------------------------------------------------------------------

/// What one committed abstraction bought, in language-cost units.
///
/// `corpus_saving` is the corpus cost before the rewrite minus after; `net` is
/// that minus `definition_cost`, and is the value the miner maximizes.  Keeping
/// the three separate matters when reporting: an abstraction with a large
/// `corpus_saving` and a large body is a different phenomenon from a small,
/// cheap one, even at equal `net`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Utility {
    /// Language cost removed from the corpus by rewriting.
    pub corpus_saving: i64,
    /// Language cost of storing the abstraction body once.
    pub definition_cost: i64,
    /// `corpus_saving - definition_cost`.
    pub net: i64,
}

/// One learned abstraction and its mining statistics.
///
/// The field names mirror the spike's `AbstractionDef` so reporting code ports
/// across unchanged, but `abstraction` and `operator` are real typed values
/// rather than an s-expression string.
#[derive(Debug, Clone, PartialEq)]
pub struct MinedAbstraction {
    /// The definition, keyed by its content-addressed concept id.
    pub abstraction: Abstraction,
    /// The same definition viewed as a search operator, ready for the enumerator.
    pub operator: Operator,
    /// Cost accounting for the iteration that committed this abstraction.
    pub utility: Utility,
    /// Call sites introduced into the corpus by this abstraction's rewrite.
    pub num_uses: usize,
    /// Corpus cost after this iteration divided by the cost before it.
    pub compression_ratio: f64,
}

impl MinedAbstraction {
    /// The concept id this abstraction is called by.
    pub fn concept_id(&self) -> &str {
        &self.abstraction.concept_id
    }

    /// The abstraction's arity.
    pub fn arity(&self) -> u32 {
        self.abstraction.arity
    }
}

/// Candidate accounting for one greedy iteration (§12.9 meta-cost).
///
/// The three counts are the miner's own search effort, and they are recorded
/// rather than derived because only `proposed` is a function of the corpus:
/// `shortlisted` depends on [`MineConfig::shortlist`] and the cheap estimate,
/// and `exactly_scored` drops further still, since a candidate that is
/// semantically redundant with an already-committed operator is skipped before
/// the expensive rewrite.  A policy whose meta-search is enormous shows up here
/// and nowhere else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IterationStats {
    /// Distinct candidate bodies the frontier enumeration produced.
    pub proposed: usize,
    /// Survivors of the cheap over-estimate, after truncation to the shortlist.
    pub shortlisted: usize,
    /// Candidates that reached `rescore_and_rewrite` — the exact scoring step.
    pub exactly_scored: usize,
    /// Whether this iteration committed an abstraction.  A `false` here is the
    /// terminating iteration: the miner stops rather than spinning.
    pub committed: bool,
}

/// Everything a mining run produces.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MiningResult {
    /// Abstractions in the order they were committed; later ones may call earlier.
    pub abstractions: Vec<MinedAbstraction>,
    /// Immutable input to this mining run, retained for post-filter rescoring.
    pub source_corpus: Vec<Node>,
    /// The minimum net utility used when this result was mined.
    pub min_utility: i64,
    /// The corpus after every rewrite, index-aligned with the input programs.
    pub rewritten: Vec<Node>,
    /// Definitions for every learned call in `rewritten`, keyed by concept id.
    pub library: AbstractionLibrary,
    /// Total corpus language cost before mining.
    pub original_cost: u32,
    /// Total corpus language cost after mining.
    pub final_cost: u32,
    /// `final_cost / original_cost`; `1.0` for an empty corpus.
    pub compression_ratio: f64,
    /// Per-iteration candidate accounting, in iteration order (§12.9).
    pub iteration_stats: Vec<IterationStats>,
}

impl MiningResult {
    /// Total candidates proposed, shortlisted, and exactly scored (§12.9).
    pub fn candidate_totals(&self) -> IterationStats {
        self.iteration_stats
            .iter()
            .fold(IterationStats::default(), |mut total, iteration| {
                total.proposed += iteration.proposed;
                total.shortlisted += iteration.shortlisted;
                total.exactly_scored += iteration.exactly_scored;
                total.committed |= iteration.committed;
                total
            })
    }

    /// Index the learned abstractions by concept id.
    pub fn by_concept_id(&self) -> BTreeMap<&str, &MinedAbstraction> {
        self.abstractions
            .iter()
            .map(|a| (a.concept_id(), a))
            .collect()
    }

    /// Assemble the active search vocabulary: base primitives plus what was mined.
    ///
    /// This is the handoff to [`crate::pricing`] and the enumerator — the whole
    /// point of mining.  Operators are appended in commit order; pricing sorts
    /// them itself, so that order is only bookkeeping.
    pub fn to_search_library(&self) -> SearchLibrary {
        let mut operators = PRIMITIVE_OPERATORS.to_vec();
        operators.extend(self.abstractions.iter().map(|a| a.operator.clone()));
        SearchLibrary::new(operators).with_abstractions(self.library.clone())
    }
}

// ---------------------------------------------------------------------------
// Candidate proposal
// ---------------------------------------------------------------------------

/// Placeholder parameter index used while a candidate body is being built.
///
/// Frontier nodes become `Parameter { index: HOLE }` during construction and are
/// renumbered to `#0..#k-1` in pre-order by [`index_holes`].  Building the tree
/// first and numbering second keeps the recursion from having to thread a
/// counter through every branch of the cartesian product below.
const HOLE: u32 = u32::MAX;

/// A candidate body together with the arguments one occurrence would bind.
type Generalization = (Node, Vec<Node>);

/// Enumerate every generalization of `node` with at most `max_holes` holes.
///
/// The result always contains the degenerate `(#0, [node])` — cutting at the
/// root — which is filtered out later by its non-positive utility rather than
/// by a special case here.  Argument vectors come out in pre-order, matching the
/// numbering [`index_holes`] applies.
fn generalizations(node: &Node, max_holes: u32) -> Vec<Generalization> {
    // Cutting at this node: the whole subtree becomes one argument.
    let mut out = vec![(Node::parameter(HOLE), vec![node.clone()])];

    let (rebuild, children): (&dyn Fn(Vec<Node>) -> Node, &[Node]) = match node {
        // A leaf can only be cut, never descended into.
        Node::Variable { .. } | Node::Parameter { .. } => return out,
        Node::PrimitiveCall { operator, children } => {
            (&|kids| Node::primitive(*operator, kids), children)
        }
        Node::AbstractionCall {
            concept_id,
            children,
        } => (
            &|kids| Node::abstraction(concept_id.clone(), kids),
            children,
        ),
    };

    // Descend: take the cartesian product of the children's generalizations,
    // pruning any partial combination that has already spent the hole budget.
    let mut partial: Vec<(Vec<Node>, Vec<Node>)> = vec![(Vec::new(), Vec::new())];

    for child in children {
        let child_options = generalizations(child, max_holes);
        let mut next = Vec::new();
        for (patterns, args) in &partial {
            for (child_pattern, child_args) in &child_options {
                if args.len() + child_args.len() > max_holes as usize {
                    continue;
                }
                let mut patterns = patterns.clone();
                patterns.push(child_pattern.clone());
                let mut args = args.clone();
                args.extend(child_args.iter().cloned());
                next.push((patterns, args));
            }
        }
        partial = next;
        if partial.is_empty() {
            break;
        }
    }

    out.extend(
        partial
            .into_iter()
            .filter(|(_, args)| !args.is_empty())
            .map(|(patterns, args)| (rebuild(patterns), args)),
    );
    out
}

/// Number the [`HOLE`] placeholders in pre-order from `assignment`.
///
/// `assignment[i]` is the parameter index the `i`-th hole receives.  Passing
/// `[0, 1, 2, ...]` gives every hole its own parameter; repeating an index makes
/// two holes share one, which is how an abstraction comes to use a parameter
/// more than once.  `next` counts holes consumed so far.
fn index_holes_with(node: &Node, assignment: &[u32], next: &mut usize) -> Node {
    match node {
        Node::Parameter { index } if *index == HOLE => {
            let assigned = assignment[*next];
            *next += 1;
            Node::parameter(assigned)
        }
        Node::Variable { .. } | Node::Parameter { .. } => node.clone(),
        Node::PrimitiveCall { operator, children } => Node::primitive(
            *operator,
            children
                .iter()
                .map(|c| index_holes_with(c, assignment, next))
                .collect(),
        ),
        Node::AbstractionCall {
            concept_id,
            children,
        } => Node::abstraction(
            concept_id.clone(),
            children
                .iter()
                .map(|c| index_holes_with(c, assignment, next))
                .collect(),
        ),
    }
}

/// Renumber [`HOLE`] placeholders to `#0..#k-1` in pre-order.
fn index_holes(node: &Node, next: &mut u32) -> Node {
    match node {
        Node::Parameter { index } if *index == HOLE => {
            let assigned = *next;
            *next += 1;
            Node::parameter(assigned)
        }
        Node::Variable { .. } | Node::Parameter { .. } => node.clone(),
        Node::PrimitiveCall { operator, children } => Node::primitive(
            *operator,
            children.iter().map(|c| index_holes(c, next)).collect(),
        ),
        Node::AbstractionCall {
            concept_id,
            children,
        } => Node::abstraction(
            concept_id.clone(),
            children.iter().map(|c| index_holes(c, next)).collect(),
        ),
    }
}

/// Push every subtree of `node` onto `out`, in pre-order.
fn subtrees<'a>(node: &'a Node, out: &mut Vec<&'a Node>) {
    out.push(node);
    for child in node.children() {
        subtrees(child, out);
    }
}

/// Parameter index per hole when equal arguments share one parameter.
///
/// Returns `(assignment, distinct_count)`, where holes binding structurally
/// identical arguments get the same index and indices are allocated in order of
/// first appearance.  For `AND(OR(a, b), NOT(AND(a, b)))` with holes at each of
/// the four leaves, this maps `[a, b, a, b]` to `[0, 1, 0, 1]` — turning a
/// four-hole frontier into the arity-2 abstraction `XOR`.
fn share_equal_arguments(args: &[Node]) -> (Vec<u32>, u32) {
    let mut assignment = Vec::with_capacity(args.len());
    let mut distinct: Vec<&Node> = Vec::new();
    for arg in args {
        let index = match distinct.iter().position(|d| *d == arg) {
            Some(index) => index,
            None => {
                distinct.push(arg);
                distinct.len() - 1
            }
        };
        assignment.push(index as u32);
    }
    (assignment, distinct.len() as u32)
}

/// Collect distinct candidate bodies across the corpus with an occurrence count.
///
/// Each frontier yields up to two candidates: one where every hole is its own
/// parameter, and — when some arguments coincide — one where equal arguments
/// share a parameter.  The shared form is strictly more specific: it matches
/// fewer sites but removes more cost at each, so both are scored and the corpus
/// decides.
///
/// Keyed by normalized text so the map is deterministic and two structurally
/// identical bodies from different programs collapse to one candidate.
fn propose(
    corpus: &[Node],
    max_arity: u32,
    max_holes: u32,
) -> BTreeMap<String, (Node, u32, usize)> {
    let mut candidates: BTreeMap<String, (Node, u32, usize)> = BTreeMap::new();
    let mut record = |body: Node, arity: u32| {
        // A bare `#0` abstracts nothing; skip it before it reaches scoring.
        if matches!(body, Node::Parameter { .. }) {
            return;
        }
        let key = to_normalized_text(&body);
        let entry = candidates.entry(key).or_insert((body, arity, 0));
        entry.2 += 1;
    };

    for program in corpus {
        let mut nodes = Vec::new();
        subtrees(program, &mut nodes);
        for node in nodes {
            for (body, args) in generalizations(node, max_holes) {
                let holes = args.len() as u32;
                if holes == 0 {
                    continue;
                }
                // One parameter per hole, when that stays within the arity cap.
                if holes <= max_arity {
                    let mut next = 0;
                    record(index_holes(&body, &mut next), holes);
                }
                // Equal arguments collapsed onto shared parameters.
                let (assignment, distinct) = share_equal_arguments(&args);
                if distinct < holes && distinct <= max_arity {
                    let mut next = 0;
                    record(index_holes_with(&body, &assignment, &mut next), distinct);
                }
            }
        }
    }
    candidates
}

// ---------------------------------------------------------------------------
// Matching and rewriting
// ---------------------------------------------------------------------------

/// Try to match `body` against `node`, binding arguments by parameter index.
///
/// `bindings` is pre-sized to the abstraction's arity.  A parameter that appears
/// more than once must bind the *same* subtree everywhere — that consistency
/// check is what gives a shared-argument body such as `XOR` its meaning; without
/// it `AND(OR(#0, #1), NOT(AND(#0, #1)))` would match any four subtrees and the
/// rewrite would silently change the program.
fn try_match(body: &Node, node: &Node, bindings: &mut [Option<Node>]) -> bool {
    match body {
        Node::Parameter { index } => match bindings.get_mut(*index as usize) {
            None => false,
            Some(slot @ None) => {
                *slot = Some(node.clone());
                true
            }
            Some(Some(bound)) => bound == node,
        },
        Node::Variable { index } => matches!(node, Node::Variable { index: i } if i == index),
        Node::PrimitiveCall { operator, children } => match node {
            Node::PrimitiveCall {
                operator: other,
                children: other_children,
            } => {
                operator == other
                    && children.len() == other_children.len()
                    && children
                        .iter()
                        .zip(other_children)
                        .all(|(b, n)| try_match(b, n, bindings))
            }
            _ => false,
        },
        Node::AbstractionCall {
            concept_id,
            children,
        } => match node {
            Node::AbstractionCall {
                concept_id: other,
                children: other_children,
            } => {
                concept_id == other
                    && children.len() == other_children.len()
                    && children
                        .iter()
                        .zip(other_children)
                        .all(|(b, n)| try_match(b, n, bindings))
            }
            _ => false,
        },
    }
}

/// Match `body` at `node`, returning the bound arguments in parameter order.
///
/// Returns `None` if the shapes disagree, or if a repeated parameter would have
/// to bind two different subtrees.
fn match_at(body: &Node, node: &Node, arity: u32) -> Option<Vec<Node>> {
    let mut bindings = vec![None; arity as usize];
    if !try_match(body, node, &mut bindings) {
        return None;
    }
    // Every parameter `#0..#arity-1` occurs in the body by construction, so a
    // successful match leaves no slot unbound.
    bindings.into_iter().collect()
}

/// Rewrite every top-down occurrence of `body` in `node` into a call to `concept_id`.
///
/// Matching outermost-first maximizes the cost removed per call site.  The
/// arguments bound by a match are themselves rewritten, so occurrences nested
/// inside an argument are captured too.
fn rewrite(node: &Node, body: &Node, arity: u32, concept_id: &str, uses: &mut usize) -> Node {
    if let Some(args) = match_at(body, node, arity) {
        *uses += 1;
        return Node::abstraction(
            concept_id,
            args.iter()
                .map(|a| rewrite(a, body, arity, concept_id, uses))
                .collect(),
        );
    }
    match node {
        Node::Variable { .. } | Node::Parameter { .. } => node.clone(),
        Node::PrimitiveCall { operator, children } => Node::primitive(
            *operator,
            children
                .iter()
                .map(|c| rewrite(c, body, arity, concept_id, uses))
                .collect(),
        ),
        Node::AbstractionCall {
            concept_id: called,
            children,
        } => Node::abstraction(
            called.clone(),
            children
                .iter()
                .map(|c| rewrite(c, body, arity, concept_id, uses))
                .collect(),
        ),
    }
}

/// Total language cost of a corpus under the §5.2 per-abstraction weight table.
///
/// At `lambda = 0` every weight in `weights` is `1`, so this equals
/// [`corpus_cost`] exactly.
fn corpus_cost_weighted(corpus: &[Node], weights: &HashMap<String, u32>) -> u32 {
    corpus
        .iter()
        .map(|program| language_cost_weighted(program, weights))
        .sum()
}

/// Re-score one definition exactly and rewrite its top-down occurrences.
///
/// Policy-layer dependency closure uses this after inlining a rejected
/// prerequisite. It is intentionally the same rewrite and accounting path as
/// mining, so a post-filter candidate cannot retain stale utility statistics.
///
/// `library` holds the definitions already in scope (every call `corpus` and
/// `abstraction.body` may make), and `lambda` is the §5.2 cost model.  The
/// abstraction's own call is priced at `w_A(lambda)` alongside them, so a macro
/// that is expensive to invoke compresses the corpus by less — the objective the
/// enumerator prices under.  At `lambda = 0` all weights are `1` and this is the
/// primary MDL objective exactly.
pub fn rescore_and_rewrite(
    corpus: &[Node],
    abstraction: &Abstraction,
    library: &Library,
    lambda: f64,
) -> Result<(Utility, usize, Vec<Node>), AstError> {
    let mut weights = abstraction_weights(library, lambda)?;
    weights.insert(
        abstraction.concept_id.clone(),
        abstraction_weight(abstraction, lambda, library)?,
    );
    let cost_before = corpus_cost_weighted(corpus, &weights);
    let mut uses = 0;
    let rewritten: Vec<Node> = corpus
        .iter()
        .map(|program| {
            rewrite(
                program,
                &abstraction.body,
                abstraction.arity,
                &abstraction.concept_id,
                &mut uses,
            )
        })
        .collect();
    let definition_cost = language_cost_weighted(&abstraction.body, &weights) as i64;
    let corpus_saving = cost_before as i64 - corpus_cost_weighted(&rewritten, &weights) as i64;
    Ok((
        Utility {
            corpus_saving,
            definition_cost,
            net: corpus_saving - definition_cost,
        },
        uses,
        rewritten,
    ))
}

// ---------------------------------------------------------------------------
// Mining
// ---------------------------------------------------------------------------

/// The `(arity, canonical truth table)` identity of an operator.
///
/// Concept ids are content-addressed over exactly this pair (spec 9.4), so it is
/// the right key for "do we already have this operator?".  Primitives are
/// included even though they carry fixed ids rather than hashed ones, which is
/// what stops the miner re-learning `AND` under a new name.
fn semantic_key(arity: u32, truth_table: u8) -> (u32, u8) {
    (arity, canonical_operator_truth_table(truth_table, arity))
}

/// Learn abstractions from `corpus` by greedy MDL compression.
///
/// `corpus` must contain valid *base* programs — no formal parameters, and any
/// abstraction call already present must resolve in `seed`.  Pass an empty
/// `seed` for a fresh run; pass an existing library to mine on top of it, which
/// is how a policy extends a library it already holds.
///
/// Every rewrite is verified to expand back to the program it replaced, so a
/// returned [`MiningResult`] is semantically airtight by construction.
pub fn mine_with_seed_in_domain(
    corpus: &[Node],
    seed: &AbstractionLibrary,
    config: &MineConfig,
    num_inputs: u32,
) -> Result<MiningResult, MineError> {
    if num_inputs != 4 && num_inputs != 5 {
        return Err(MineError::InvalidCorpusProgram {
            index: 0,
            source: AstError::Index(crate::errors::IndexError::out_of_bounds(
                "number of inputs",
                num_inputs,
                5,
            )),
        });
    }
    config.validate()?;

    let mut library = seed.clone();
    for (index, program) in corpus.iter().enumerate() {
        (if num_inputs == 4 {
            validate_node(program, &library, None)
        } else {
            validate_node_5(program, &library, None)
        })
        .map_err(|source| MineError::InvalidCorpusProgram { index, source })?;
    }

    let original_cost = corpus_cost_weighted(
        corpus,
        &abstraction_weights(&library, config.cost_model_lambda)?,
    );
    let mut current: Vec<Node> = corpus.to_vec();
    let mut mined: Vec<MinedAbstraction> = Vec::new();

    // Operator identities already in play: the primitives, plus anything seeded.
    let mut seen: BTreeSet<(u32, u8)> = PRIMITIVE_OPERATORS
        .iter()
        .map(|op| semantic_key(op.arity(), op.truth_table()))
        .collect();
    for abstraction in seed.values() {
        let truth_table = operator_truth_table(abstraction, seed)?;
        seen.insert(semantic_key(abstraction.arity, truth_table));
    }

    let mut iteration_stats: Vec<IterationStats> = Vec::new();

    for _ in 0..config.iterations {
        let cost_before = corpus_cost_weighted(
            &current,
            &abstraction_weights(&library, config.cost_model_lambda)?,
        );
        let candidates = propose(&current, config.max_arity, config.max_holes);
        let mut stats = IterationStats {
            proposed: candidates.len(),
            ..IterationStats::default()
        };

        // Cheap pre-rank: assume every occurrence is realized.  This only ever
        // over-states utility, so nothing that deserves the shortlist misses it.
        let mut shortlisted: Vec<(i64, String, Node, u32)> = candidates
            .into_iter()
            .map(|(key, (body, arity, occurrences))| {
                let definition = language_cost(&body) as i64;
                let saving_each = definition - arity as i64 - 1;
                let estimate = occurrences as i64 * saving_each - definition;
                (estimate, key, body, arity)
            })
            .filter(|(estimate, ..)| *estimate >= config.min_utility)
            .collect();
        // Descending utility; ties by the deterministic candidate key.
        shortlisted.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        shortlisted.truncate(config.shortlist);
        stats.shortlisted = shortlisted.len();

        let mut best: Option<(MinedAbstraction, Vec<Node>)> = None;
        for (_, key, body, arity) in shortlisted {
            // Name the abstraction by its semantics.  The id depends on the
            // truth table, which needs an `Abstraction` to compute, so build one
            // under a placeholder id and rebuild it once the real id is known.
            let provisional = Abstraction::new("", arity, body.clone());
            let truth_table = operator_truth_table(&provisional, &library)?;
            if seen.contains(&semantic_key(arity, truth_table)) {
                // Semantically redundant: an active operator already computes
                // this function, so a second name for it buys the search nothing.
                //
                // Only *committed* operators live in `seen`.  A candidate that
                // merely lost a round must stay proposable, because the next
                // round scores it against a corpus that has since been rewritten.
                continue;
            }
            let concept_id = compute_concept_id(arity, truth_table)?;
            let abstraction = Abstraction::new(concept_id.clone(), arity, body);

            stats.exactly_scored += 1;
            let (utility, uses, rewritten) =
                rescore_and_rewrite(&current, &abstraction, &library, config.cost_model_lambda)?;
            if utility.net < config.min_utility {
                // Did not pay for itself once overlaps were accounted for.
                continue;
            }

            let candidate_key = (
                utility.net,
                std::cmp::Reverse(arity),
                std::cmp::Reverse(utility.definition_cost),
                std::cmp::Reverse(key),
            );
            let is_better = match &best {
                None => true,
                Some((incumbent, _)) => {
                    let incumbent_key = (
                        incumbent.utility.net,
                        std::cmp::Reverse(incumbent.arity()),
                        std::cmp::Reverse(incumbent.utility.definition_cost),
                        std::cmp::Reverse(to_normalized_text(&incumbent.abstraction.body)),
                    );
                    candidate_key > incumbent_key
                }
            };
            if !is_better {
                continue;
            }

            let mut with_candidate = library.clone();
            with_candidate.insert(concept_id.clone(), abstraction.clone());
            let operator =
                learned_operator_lambda(&abstraction, &with_candidate, config.cost_model_lambda)?;
            // `cost_before` prices `current` under the library weights; the
            // candidate is absent from `current`, so it equals the weighted
            // pre-rewrite cost `rescore_and_rewrite` used, and the weighted
            // post-rewrite cost is exactly `cost_before - corpus_saving`.
            let cost_after = (cost_before as i64 - utility.corpus_saving) as u32;
            best = Some((
                MinedAbstraction {
                    abstraction,
                    operator,
                    utility,
                    num_uses: uses,
                    compression_ratio: ratio(cost_after, cost_before),
                },
                rewritten,
            ));
        }

        let Some((winner, rewritten)) = best else {
            // No compressive abstraction remains; stop rather than spin.  The
            // iteration is still recorded: the search effort was spent.
            iteration_stats.push(stats);
            break;
        };
        stats.committed = true;
        iteration_stats.push(stats);
        library.insert(winner.concept_id().to_owned(), winner.abstraction.clone());
        validate_abstraction(&winner.abstraction, &library)?;
        seen.insert(semantic_key(winner.arity(), winner.operator.truth_table()));
        mined.push(winner);
        current = rewritten;
    }

    // The rewrites are only worth anything if they preserved every program.
    // The originals resolve against `seed`, not the mined library: when mining
    // on top of an existing library the corpus already contains learned calls.
    if num_inputs == 4 {
        assert_semantic_equivalence(corpus, seed, &current, &library)?;
    } else {
        assert_semantic_equivalence_5(corpus, seed, &current, &library)?;
    }

    let final_cost = corpus_cost_weighted(
        &current,
        &abstraction_weights(&library, config.cost_model_lambda)?,
    );
    Ok(MiningResult {
        abstractions: mined,
        source_corpus: corpus.to_vec(),
        min_utility: config.min_utility,
        rewritten: current,
        library,
        original_cost,
        final_cost,
        compression_ratio: ratio(final_cost, original_cost),
        iteration_stats,
    })
}

/// Learn abstractions in the frozen four-input domain.
pub fn mine_with_seed(
    corpus: &[Node],
    seed: &AbstractionLibrary,
    config: &MineConfig,
) -> Result<MiningResult, MineError> {
    mine_with_seed_in_domain(corpus, seed, config, 4)
}

/// Learn abstractions from `corpus` starting from an empty library.
///
/// The direct replacement for the spike's `stitch_adapter.mine`.
pub fn mine(corpus: &[Node], config: &MineConfig) -> Result<MiningResult, MineError> {
    mine_with_seed(corpus, &AbstractionLibrary::new(), config)
}

/// Five-input counterpart of [`assert_semantic_equivalence`].
pub fn assert_semantic_equivalence_5(
    originals: &[Node],
    original_library: &Library,
    rewritten: &[Node],
    rewritten_library: &Library,
) -> Result<(), MineError> {
    if originals.len() != rewritten.len() {
        return Err(MineError::CorpusSizeMismatch {
            originals: originals.len(),
            rewritten: rewritten.len(),
        });
    }
    for (index, (original, rewrite)) in originals.iter().zip(rewritten).enumerate() {
        let original_tt = evaluate_truth_table_5(original, original_library, &[])?;
        let rewritten_tt = evaluate_truth_table_5(rewrite, rewritten_library, &[])?;
        if original_tt != rewritten_tt {
            return Err(MineError::FiveInputNotEquivalent {
                index,
                original: original_tt,
                rewritten: rewritten_tt,
            });
        }
        if expand(rewrite, rewritten_library)? != expand(original, original_library)? {
            return Err(MineError::RewriteNotFaithful { index });
        }
    }
    Ok(())
}

/// `after / before`, with an empty corpus reported as no compression.
fn ratio(after: u32, before: u32) -> f64 {
    if before == 0 {
        1.0
    } else {
        f64::from(after) / f64::from(before)
    }
}

// ---------------------------------------------------------------------------
// Verification
// ---------------------------------------------------------------------------

/// The truth table of `program`, resolving learned calls through `library`.
///
/// The exact analogue of the spike's `truth_table()`, except that it uses the
/// frozen four-input convention from [`crate::semantics`] (`x0 == 0xFF00`).  The
/// spike used the opposite bit order (`x0 == 0xAAAA`); tables produced by the two
/// are **not** comparable.
pub fn program_truth_table(
    program: &Node,
    library: &Library,
) -> Result<TruthTable, crate::errors::AstError> {
    evaluate_truth_table(program, library, &[])
}

/// Assert that rewriting preserved every program in the corpus.
///
/// Checks the strong property — each rewritten program expands to the same base
/// tree the original does — and the semantic one, so a failure reports the
/// differing truth tables the way the spike's assertion did.  Structural
/// equality implies semantic equality, but both are checked because they fail
/// differently: a structural mismatch localizes a rewriting bug, while a
/// semantic mismatch localizes a bad abstraction definition.
///
/// The two libraries are separate because the corpus need not be in the base
/// language: mining on top of a seed library hands in originals that already
/// contain learned calls, which resolve through `original_library` while the
/// rewrites resolve through `rewritten_library`.  Both are compared after full
/// expansion, so the comparison is in the base language either way.
pub fn assert_semantic_equivalence(
    originals: &[Node],
    original_library: &Library,
    rewritten: &[Node],
    rewritten_library: &Library,
) -> Result<(), MineError> {
    if originals.len() != rewritten.len() {
        return Err(MineError::CorpusSizeMismatch {
            originals: originals.len(),
            rewritten: rewritten.len(),
        });
    }
    for (index, (original, rewrite)) in originals.iter().zip(rewritten).enumerate() {
        let original_tt = program_truth_table(original, original_library)?;
        let rewritten_tt = program_truth_table(rewrite, rewritten_library)?;
        if original_tt != rewritten_tt {
            return Err(MineError::NotEquivalent {
                index,
                original: original_tt,
                rewritten: rewritten_tt,
            });
        }
        if expand(rewrite, rewritten_library)? != expand(original, original_library)? {
            return Err(MineError::RewriteNotFaithful { index });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::parse;
    use crate::operators::PrimitiveOperator::{And, Not, Or};

    fn and(a: Node, b: Node) -> Node {
        Node::primitive(And, vec![a, b])
    }
    fn or(a: Node, b: Node) -> Node {
        Node::primitive(Or, vec![a, b])
    }
    fn not(a: Node) -> Node {
        Node::primitive(Not, vec![a])
    }
    fn var(i: u32) -> Node {
        Node::variable(i)
    }
    fn param(i: u32) -> Node {
        Node::parameter(i)
    }

    /// `XOR(a, b) = AND(OR(a, b), NOT(AND(a, b)))`, over two variables.
    fn xor_program(a: u32, b: u32) -> Node {
        and(or(var(a), var(b)), not(and(var(a), var(b))))
    }

    // -- generalization ----------------------------------------------------

    #[test]
    fn a_leaf_generalizes_only_to_a_bare_hole() {
        let options = generalizations(&var(0), 3);
        assert_eq!(options.len(), 1);
        assert_eq!(options[0].0, Node::parameter(HOLE));
        assert_eq!(options[0].1, vec![var(0)]);
    }

    #[test]
    fn every_generalization_has_only_parameters_at_its_leaves() {
        let program = xor_program(0, 1);
        let mut nodes = Vec::new();
        subtrees(&program, &mut nodes);
        for node in nodes {
            for (body, args) in generalizations(node, 3) {
                let mut next = 0;
                let body = index_holes(&body, &mut next);
                assert_eq!(next as usize, args.len(), "hole count must match args");
                let mut leaves = Vec::new();
                subtrees(&body, &mut leaves);
                for leaf in leaves.into_iter().filter(|n| n.children().is_empty()) {
                    assert!(
                        matches!(leaf, Node::Parameter { .. }),
                        "free variable {leaf:?} leaked into candidate body {body:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_hole_budget_is_respected() {
        let program = xor_program(0, 1);
        for (_, args) in generalizations(&program, 2) {
            assert!(
                args.len() <= 2,
                "produced {} holes for a budget of 2",
                args.len()
            );
        }
    }

    #[test]
    fn substituting_the_arguments_back_reconstructs_the_subtree() {
        let program = xor_program(0, 1);
        for (body, args) in generalizations(&program, 3) {
            let mut next = 0;
            let body = index_holes(&body, &mut next);
            assert_eq!(crate::ast::substitute(&body, &args).unwrap(), program);
        }
    }

    // -- matching and rewriting -------------------------------------------

    #[test]
    fn nested_occurrences_are_both_rewritten() {
        let program = not(not(var(0)));
        let body = not(param(0));
        let mut uses = 0;
        let rewritten = rewrite(&program, &body, 1, "c1_test", &mut uses);
        assert_eq!(uses, 2);
        assert_eq!(
            rewritten,
            Node::abstraction("c1_test", vec![Node::abstraction("c1_test", vec![var(0)])])
        );
    }

    #[test]
    fn a_non_matching_program_is_returned_unchanged() {
        let program = or(var(0), var(1));
        let mut uses = 0;
        let rewritten = rewrite(&program, &and(param(0), param(1)), 2, "c2_test", &mut uses);
        assert_eq!(uses, 0);
        assert_eq!(rewritten, program);
    }

    // -- argument sharing --------------------------------------------------

    #[test]
    fn equal_arguments_collapse_onto_one_parameter() {
        let (assignment, distinct) = share_equal_arguments(&[var(0), var(1), var(0), var(1)]);
        assert_eq!(assignment, vec![0, 1, 0, 1]);
        assert_eq!(distinct, 2);
    }

    #[test]
    fn distinct_arguments_are_left_alone() {
        let (assignment, distinct) = share_equal_arguments(&[var(0), var(1), var(2)]);
        assert_eq!(assignment, vec![0, 1, 2]);
        assert_eq!(distinct, 3);
    }

    /// A shared parameter must bind the same subtree at every occurrence, or a
    /// rewrite would change the program's meaning.
    #[test]
    fn a_repeated_parameter_must_bind_the_same_subtree() {
        let body = and(param(0), param(0));
        assert_eq!(match_at(&body, &and(var(0), var(0)), 1), Some(vec![var(0)]));
        assert_eq!(match_at(&body, &and(var(0), var(1)), 1), None);
    }

    #[test]
    fn a_shared_argument_body_is_proposed() {
        let candidates = propose(&[xor_program(0, 1)], 3, 6);
        // `XOR` needs a four-hole frontier collapsed to arity 2.
        let xor_body = and(or(param(0), param(1)), not(and(param(0), param(1))));
        assert!(
            candidates.contains_key(&to_normalized_text(&xor_body)),
            "shared-argument XOR body was not proposed"
        );
    }

    // -- end-to-end mining -------------------------------------------------

    /// A corpus of four XOR instances shares one large repeated structure, so a
    /// single arity-2 abstraction should capture it.
    fn xor_corpus() -> Vec<Node> {
        vec![
            xor_program(0, 1),
            xor_program(2, 3),
            xor_program(0, 2),
            xor_program(1, 3),
        ]
    }

    #[test]
    fn mining_a_repeated_structure_learns_it_and_compresses() {
        let result = mine(&xor_corpus(), &MineConfig::default()).unwrap();

        assert!(!result.abstractions.is_empty(), "nothing was learned");
        assert!(
            result.final_cost < result.original_cost,
            "cost did not shrink: {} -> {}",
            result.original_cost,
            result.final_cost
        );
        assert!(result.compression_ratio < 1.0);

        let first = &result.abstractions[0];
        assert_eq!(first.arity(), 2);
        assert!(first.utility.net >= 1);
        assert!(first.num_uses >= 4, "expected one use per program");
    }

    #[test]
    fn the_first_mined_abstraction_is_xor() {
        let result = mine(&xor_corpus(), &MineConfig::default()).unwrap();
        let first = &result.abstractions[0];
        // XOR over two parameters: `#0 != #1`, i.e. bits 01 and 10 set.
        assert_eq!(first.operator.truth_table(), 0b0110);
    }

    #[test]
    fn lambda_zero_prices_a_mined_operator_at_one() {
        // The §5.2 regression: at lambda = 0 every learned operator weighs 1, so
        // the whole existing suite (which runs at lambda = 0) is the guarantee
        // that the primary cost model is untouched.  XOR's expanded body has four
        // operator nodes, so this is a case where a bug would be visible.
        let result = mine(&xor_corpus(), &MineConfig::default()).unwrap();
        assert_eq!(result.abstractions[0].operator.weight(), 1);
    }

    #[test]
    fn lambda_reaches_the_miner_objective_and_the_operator_weights() {
        let corpus = xor_corpus();
        let base = mine(&corpus, &MineConfig::default()).unwrap();
        assert_eq!(base.abstractions[0].operator.truth_table(), 0b0110);

        let heavy = mine(
            &corpus,
            &MineConfig {
                cost_model_lambda: 1.0,
                ..MineConfig::default()
            },
        )
        .unwrap();

        // A silently-inert lambda — the defect this feature fixes — would make
        // `heavy` byte-identical to `base`.  At lambda = 1, XOR is priced at its
        // real four-node expansion, so either it stops paying for itself or it is
        // mined at weight 4; both are observable, an unchanged result is not.
        let changed = heavy.abstractions.len() != base.abstractions.len()
            || heavy.abstractions.iter().any(|a| a.operator.weight() != 1);
        assert!(changed, "lambda = 1 produced an unchanged mining result");

        // Every operator the lambda run does mine carries exactly its w_A(lambda).
        for a in &heavy.abstractions {
            let expected = abstraction_weight(&a.abstraction, 1.0, &heavy.library).unwrap();
            assert_eq!(a.operator.weight(), expected);
        }
    }

    #[test]
    fn mined_output_is_semantically_equivalent_to_the_corpus() {
        let corpus = xor_corpus();
        let result = mine(&corpus, &MineConfig::default()).unwrap();
        // `mine` already asserts this internally; re-run it as a public check.
        assert_semantic_equivalence(&corpus, &Library::new(), &result.rewritten, &result.library)
            .unwrap();
        for (original, rewritten) in corpus.iter().zip(&result.rewritten) {
            assert_eq!(&expand(rewritten, &result.library).unwrap(), original);
        }
    }

    #[test]
    fn mining_is_deterministic() {
        let corpus = xor_corpus();
        let first = mine(&corpus, &MineConfig::default()).unwrap();
        let second = mine(&corpus, &MineConfig::default()).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn concept_ids_are_content_addressed_by_semantics() {
        let result = mine(&xor_corpus(), &MineConfig::default()).unwrap();
        for mined in &result.abstractions {
            let expected = compute_concept_id(mined.arity(), mined.operator.truth_table()).unwrap();
            assert_eq!(mined.concept_id(), expected);
        }
    }

    #[test]
    fn the_primitives_are_never_re_learned() {
        // A corpus of bare ANDs offers `AND(#0, #1)` as its most frequent
        // pattern, but that operator already exists and must be rejected.
        let corpus = vec![
            and(var(0), var(1)),
            and(var(1), var(2)),
            and(var(2), var(3)),
            and(var(0), var(3)),
        ];
        let result = mine(&corpus, &MineConfig::default()).unwrap();
        for mined in &result.abstractions {
            assert_ne!(
                semantic_key(mined.arity(), mined.operator.truth_table()),
                semantic_key(2, 0b0001)
            );
        }
    }

    #[test]
    fn an_incompressible_corpus_learns_nothing() {
        let corpus = vec![var(0), var(1), var(2), var(3)];
        let result = mine(&corpus, &MineConfig::default()).unwrap();
        assert!(result.abstractions.is_empty());
        assert_eq!(result.original_cost, result.final_cost);
        assert_eq!(result.compression_ratio, 1.0);
    }

    #[test]
    fn an_empty_corpus_is_handled() {
        let result = mine(&[], &MineConfig::default()).unwrap();
        assert!(result.abstractions.is_empty());
        assert_eq!(result.original_cost, 0);
        assert_eq!(result.compression_ratio, 1.0);
    }

    #[test]
    fn iterations_bound_the_number_of_abstractions() {
        let config = MineConfig {
            iterations: 1,
            ..MineConfig::default()
        };
        let result = mine(&xor_corpus(), &config).unwrap();
        assert_eq!(result.abstractions.len(), 1);
    }

    #[test]
    fn max_arity_bounds_the_learned_arity() {
        let config = MineConfig {
            max_arity: 1,
            ..MineConfig::default()
        };
        let result = mine(&xor_corpus(), &config).unwrap();
        for mined in &result.abstractions {
            assert_eq!(mined.arity(), 1);
        }
    }

    // -- library handoff ---------------------------------------------------

    #[test]
    fn the_search_library_validates_and_carries_the_learned_operators() {
        let result = mine(&xor_corpus(), &MineConfig::default()).unwrap();
        let library = result.to_search_library();
        library.validate().unwrap();
        assert_eq!(
            library.operators().len(),
            PRIMITIVE_OPERATORS.len() + result.abstractions.len()
        );
        for mined in &result.abstractions {
            assert!(library.abstraction(mined.concept_id()).is_some());
        }
    }

    #[test]
    fn mining_on_top_of_a_seed_library_keeps_the_seed() {
        let corpus = xor_corpus();
        let first = mine(
            &corpus,
            &MineConfig {
                iterations: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let seeded =
            mine_with_seed(&first.rewritten, &first.library, &MineConfig::default()).unwrap();
        for concept_id in first.library.keys() {
            assert!(seeded.library.contains_key(concept_id));
        }
    }

    // -- configuration and error paths -------------------------------------

    #[test]
    fn an_out_of_range_max_arity_is_rejected() {
        let config = MineConfig {
            max_arity: 4,
            ..MineConfig::default()
        };
        assert!(matches!(
            mine(&xor_corpus(), &config),
            Err(MineError::MaxArityOutOfRange { arity: 4, .. })
        ));
    }

    #[test]
    fn an_empty_shortlist_is_rejected() {
        let config = MineConfig {
            shortlist: 0,
            ..MineConfig::default()
        };
        assert!(matches!(
            mine(&xor_corpus(), &config),
            Err(MineError::EmptyShortlist)
        ));
    }

    #[test]
    fn a_corpus_program_with_a_free_parameter_is_rejected() {
        let corpus = vec![and(param(0), var(1))];
        assert!(matches!(
            mine(&corpus, &MineConfig::default()),
            Err(MineError::InvalidCorpusProgram { index: 0, .. })
        ));
    }

    #[test]
    fn equivalence_checking_reports_a_size_mismatch() {
        assert!(matches!(
            assert_semantic_equivalence(&[var(0)], &Library::new(), &[], &Library::new()),
            Err(MineError::CorpusSizeMismatch {
                originals: 1,
                rewritten: 0
            })
        ));
    }

    #[test]
    fn equivalence_checking_catches_a_changed_program() {
        assert!(matches!(
            assert_semantic_equivalence(&[var(0)], &Library::new(), &[var(1)], &Library::new()),
            Err(MineError::NotEquivalent { index: 0, .. })
        ));
    }

    #[test]
    fn a_hole_budget_below_the_arity_cap_is_rejected() {
        let config = MineConfig {
            max_arity: 3,
            max_holes: 2,
            ..MineConfig::default()
        };
        assert!(matches!(
            mine(&xor_corpus(), &config),
            Err(MineError::HoleBudgetBelowArity {
                max_holes: 2,
                max_arity: 3
            })
        ));
    }

    /// The frozen convention differs from the Stage 0A spike, which used the
    /// reverse bit order; this pins the one the port must use.
    #[test]
    fn program_truth_tables_use_the_frozen_semantics_convention() {
        assert_eq!(
            program_truth_table(&var(0), &Library::new()).unwrap(),
            crate::semantics::X0
        );
        assert_eq!(
            program_truth_table(&var(0), &Library::new()).unwrap(),
            0xFF00
        );
    }

    #[test]
    fn mined_programs_round_trip_through_text() {
        let result = mine(&xor_corpus(), &MineConfig::default()).unwrap();
        for program in &result.rewritten {
            assert_eq!(&parse(&crate::ast::to_text(program)).unwrap(), program);
        }
    }
}
