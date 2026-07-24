//! The program AST for the exact search machine (checklist section 4).
//!
//! An AST is an immutable tree built from four [`Node`] variants:
//!
//! * [`Node::Variable`] — a Boolean input `x0..x3`;
//! * [`Node::Parameter`] — a formal argument `#0..#k-1` (abstraction bodies only);
//! * [`Node::PrimitiveCall`] — a base primitive (`NOT` / `AND` / `OR`) applied to
//!   children;
//! * [`Node::AbstractionCall`] — a learned abstraction, referenced by *concept id*,
//!   applied to children.
//!
//! Nodes are value types: cloned rather than mutated, hashable, and
//! value-comparable.  Child order is explicit.  Serialization is via [`to_text`] /
//! [`parse`], which round-trip exactly.
//!
//! An [`Abstraction`] is a learned operator *definition*: semantic
//! `concept_id`, normalized-body `realization_id`, an `arity` (1–3), and a
//! `body` AST over parameters `#0..#arity-1` (and, optionally, base variables
//! and earlier abstractions). Operations that must
//! resolve abstraction calls — expansion, expanded cost, dependency analysis —
//! take a [`Library`] mapping concept id → [`Abstraction`].  A library used for
//! these operations must be dependency-closed (no dangling references) and
//! acyclic.
//!
//! Two cost concepts are kept strictly separate (spec 4.4):
//!
//! * **language cost** — cost in the active vocabulary; every call is one node.
//!   Drives enumeration.
//! * **expanded tree cost** — cost after recursively inlining every learned call;
//!   measures base-language structure.
//!
//! # Difference from the Python original
//!
//! Python spells "no library" as `library=None` and "some library" as a mapping.
//! Here every library-taking function takes `&Library`, because an *empty*
//! library is already indistinguishable from `None`: both make any abstraction
//! call a dangling reference.  Pass `&Library::new()` where the Python passes
//! `None`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use sha2::{Digest, Sha256};

use crate::errors::{AstError, IndexError, ParseError};
use crate::operators::{
    MAX_OPERATOR_ARITY, MIN_OPERATOR_ARITY, Operator, OperatorTruthTable, PrimitiveOperator,
    compute_symmetry_permutations, operator_num_assignments, operator_param_assignment,
};
use crate::semantics::{NUM_INPUTS, TruthTable, variable as variable_truth_table};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Smallest legal abstraction arity (kept in sync with [`MIN_OPERATOR_ARITY`]).
pub const MIN_ABSTRACTION_ARITY: u32 = MIN_OPERATOR_ARITY;
/// Largest legal abstraction arity (kept in sync with [`MAX_OPERATOR_ARITY`]).
pub const MAX_ABSTRACTION_ARITY: u32 = MAX_OPERATOR_ARITY;

/// Weighted-abstraction-cost lambdas (spec 4.4).  NOT active in the core run.
pub const WEIGHT_LAMBDAS: [f64; 3] = [0.25, 0.5, 1.0];

// ---------------------------------------------------------------------------
// 4.1  Node variants
// ---------------------------------------------------------------------------

/// Any AST node.
///
/// Python models this as a union of four frozen dataclasses; a Rust enum is the
/// direct equivalent and makes exhaustive matching a compile-time guarantee.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Node {
    /// A Boolean input variable `x{index}` with `0 <= index < 4`.
    Variable { index: u32 },

    /// A formal abstraction parameter `#{index}` (abstraction bodies only).
    Parameter { index: u32 },

    /// A base primitive applied to `children` (arity must match).
    PrimitiveCall {
        operator: PrimitiveOperator,
        children: Vec<Node>,
    },

    /// A learned abstraction (by `concept_id`) applied to `children`.
    AbstractionCall {
        concept_id: String,
        children: Vec<Node>,
    },
}

impl Node {
    /// Construct `x{index}`.
    pub fn variable(index: u32) -> Self {
        Node::Variable { index }
    }

    /// Construct `#{index}`.
    pub fn parameter(index: u32) -> Self {
        Node::Parameter { index }
    }

    /// Construct a primitive call.
    pub fn primitive(operator: PrimitiveOperator, children: Vec<Node>) -> Self {
        Node::PrimitiveCall { operator, children }
    }

    /// Construct an abstraction call.
    pub fn abstraction(concept_id: impl Into<String>, children: Vec<Node>) -> Self {
        Node::AbstractionCall {
            concept_id: concept_id.into(),
            children,
        }
    }

    /// Return the direct children of this node (empty for leaves).
    pub fn children(&self) -> &[Node] {
        match self {
            Node::Variable { .. } | Node::Parameter { .. } => &[],
            Node::PrimitiveCall { children, .. } | Node::AbstractionCall { children, .. } => {
                children
            }
        }
    }

    /// True for call nodes (primitive or abstraction), false for leaves.
    pub fn is_call(&self) -> bool {
        matches!(
            self,
            Node::PrimitiveCall { .. } | Node::AbstractionCall { .. }
        )
    }

    /// Yield every node in the tree in pre-order (self, then children).
    pub fn iter(&self) -> NodeIter<'_> {
        NodeIter { stack: vec![self] }
    }
}

/// Pre-order iterator over an AST, produced by [`Node::iter`].
pub struct NodeIter<'a> {
    stack: Vec<&'a Node>,
}

impl<'a> Iterator for NodeIter<'a> {
    type Item = &'a Node;

    fn next(&mut self) -> Option<Self::Item> {
        let node = self.stack.pop()?;
        // Push in reverse so children are visited left to right.
        self.stack.extend(node.children().iter().rev());
        Some(node)
    }
}

/// A learned-operator definition: semantic concept id, realization id, arity,
/// and body.
///
/// `concept_id` identifies the callable Boolean function. `realization_id`
/// identifies this normalized implementation, including calls to other concepts;
/// it is deliberately not part of search pricing.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Abstraction {
    pub concept_id: String,
    pub realization_id: String,
    pub arity: u32,
    pub body: Node,
}

impl Abstraction {
    pub fn new(concept_id: impl Into<String>, arity: u32, body: Node) -> Self {
        Self {
            concept_id: concept_id.into(),
            realization_id: compute_realization_id(arity, &body),
            arity,
            body,
        }
    }
}

/// A learned-abstraction library: concept id → definition.
///
/// A [`BTreeMap`] rather than a `HashMap` so that iteration — and therefore any
/// error surfaced by [`assert_library_acyclic`] — is deterministic across runs.
pub type Library = BTreeMap<String, Abstraction>;

fn variable_out_of_range(index: u32) -> AstError {
    AstError::Index(IndexError::OutOfBounds {
        what: "variable index",
        attempted: index,
        max_allowed: NUM_INPUTS - 1,
    })
}

fn lookup<'a>(library: &'a Library, concept_id: &str) -> Result<&'a Abstraction, AstError> {
    library
        .get(concept_id)
        .ok_or_else(|| AstError::DanglingAbstraction {
            concept_id: concept_id.to_owned(),
        })
}

// ---------------------------------------------------------------------------
// 4.3  Structural traversal
// ---------------------------------------------------------------------------

/// Count primitive- and abstraction-call nodes (i.e. non-leaf nodes).
pub fn count_operator_nodes(node: &Node) -> u32 {
    node.iter().filter(|n| n.is_call()).count() as u32
}

/// Return the set of formal-parameter indices referenced in `node`.
pub fn collect_parameters(node: &Node) -> BTreeSet<u32> {
    node.iter()
        .filter_map(|n| match n {
            Node::Parameter { index } => Some(*index),
            _ => None,
        })
        .collect()
}

/// Return the concept ids called *directly* in `node`, sorted and unique.
pub fn direct_abstractions(node: &Node) -> Vec<&str> {
    node.iter()
        .filter_map(|n| match n {
            Node::AbstractionCall { concept_id, .. } => Some(concept_id.as_str()),
            _ => None,
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Alias for [`direct_abstractions`] (concept ids used in this AST).
pub fn collect_used_abstractions(node: &Node) -> Vec<&str> {
    direct_abstractions(node)
}

/// Return the transitive closure of concept ids `node` depends on.
pub fn collect_dependencies(node: &Node, library: &Library) -> Result<BTreeSet<String>, AstError> {
    let mut result: BTreeSet<String> = BTreeSet::new();
    let mut stack: Vec<String> = direct_abstractions(node)
        .into_iter()
        .map(str::to_owned)
        .collect();
    while let Some(cid) = stack.pop() {
        if result.contains(&cid) {
            continue;
        }
        let abstraction = lookup(library, &cid)?;
        stack.extend(
            direct_abstractions(&abstraction.body)
                .into_iter()
                .map(str::to_owned),
        );
        result.insert(cid);
    }
    Ok(result)
}

// ---------------------------------------------------------------------------
// 4.3  Evaluation
// ---------------------------------------------------------------------------

/// Evaluate `node` to its 16-bit truth table.
///
/// `params` binds formal parameters to argument truth tables (used while
/// resolving an abstraction body).  `library` resolves abstraction calls; pass an
/// empty one for a base program.
pub fn evaluate_truth_table(
    node: &Node,
    library: &Library,
    params: &[TruthTable],
) -> Result<TruthTable, AstError> {
    match node {
        Node::Variable { index } => Ok(variable_truth_table(*index)?),
        Node::Parameter { index } => {
            params
                .get(*index as usize)
                .copied()
                .ok_or(AstError::ParameterOutOfRange {
                    index: *index,
                    arity: params.len() as u32,
                })
        }
        Node::PrimitiveCall { operator, children } => {
            let args = children
                .iter()
                .map(|c| evaluate_truth_table(c, library, params))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(operator.apply_truth_table(&args)?)
        }
        Node::AbstractionCall {
            concept_id,
            children,
        } => {
            let abstraction = lookup(library, concept_id)?;
            let args = children
                .iter()
                .map(|c| evaluate_truth_table(c, library, params))
                .collect::<Result<Vec<_>, _>>()?;
            evaluate_truth_table(&abstraction.body, library, &args)
        }
    }
}

/// Evaluate `node` in the five-input extension domain.
///
/// This is intentionally separate from [`evaluate_truth_table`]: its `u16`
/// return type and four-input conventions are frozen into the Stage 3 artifact
/// contracts. The extension has 32 assignments, with `x0` as the most
/// significant input bit and `x4` as the least significant bit.
pub fn evaluate_truth_table_5(
    node: &Node,
    library: &Library,
    params: &[u32],
) -> Result<u32, AstError> {
    match node {
        Node::Variable { index } => five_input_variable(*index),
        Node::Parameter { index } => {
            params
                .get(*index as usize)
                .copied()
                .ok_or(AstError::ParameterOutOfRange {
                    index: *index,
                    arity: params.len() as u32,
                })
        }
        Node::PrimitiveCall { operator, children } => {
            let args = children
                .iter()
                .map(|child| evaluate_truth_table_5(child, library, params))
                .collect::<Result<Vec<_>, _>>()?;
            match operator {
                PrimitiveOperator::Not => Ok(!args[0]),
                PrimitiveOperator::And => Ok(args[0] & args[1]),
                PrimitiveOperator::Or => Ok(args[0] | args[1]),
            }
        }
        Node::AbstractionCall {
            concept_id,
            children,
        } => {
            let abstraction = lookup(library, concept_id)?;
            let args = children
                .iter()
                .map(|child| evaluate_truth_table_5(child, library, params))
                .collect::<Result<Vec<_>, _>>()?;
            evaluate_truth_table_5(&abstraction.body, library, &args)
        }
    }
}

/// Validate a program in the five-input extension without changing the frozen
/// four-input validator used by all existing artifacts.
pub fn validate_node_5(node: &Node, library: &Library, arity: Option<u32>) -> Result<(), AstError> {
    for n in node.iter() {
        match n {
            Node::Variable { index } if *index >= 5 => {
                return Err(AstError::Index(IndexError::out_of_bounds(
                    "variable index",
                    *index,
                    4,
                )));
            }
            Node::Variable { .. } => {}
            Node::Parameter { index } => {
                let Some(arity) = arity else {
                    return Err(AstError::ParameterInBaseProgram);
                };
                if *index >= arity {
                    return Err(AstError::ParameterOutOfRange {
                        index: *index,
                        arity,
                    });
                }
            }
            Node::PrimitiveCall { operator, children } => {
                if children.len() as u32 != operator.arity() {
                    return Err(AstError::Operator(
                        crate::errors::OperatorError::ArgCountMismatch {
                            operator: operator.display_name().to_owned(),
                            expected: operator.arity(),
                            got: children.len(),
                        },
                    ));
                }
            }
            Node::AbstractionCall {
                concept_id,
                children,
            } => {
                let expected = lookup(library, concept_id)?.arity;
                if children.len() as u32 != expected {
                    return Err(AstError::AbstractionArityMismatch {
                        concept_id: concept_id.clone(),
                        expected,
                        got: children.len(),
                    });
                }
            }
        }
    }
    Ok(())
}

/// Construct five-input provenance for the extension-only policy pipeline.
///
/// The ordinary constructor deliberately retains the frozen four-input
/// validation rule. Keeping this separate prevents an `x4` program from ever
/// entering a Stage 3 policy history by accident.
pub fn validate_base_program_5(node: &Node, library: &Library) -> Result<(), AstError> {
    validate_node_5(node, library, None)
}

fn five_input_variable(index: u32) -> Result<u32, AstError> {
    if index >= 5 {
        return Err(AstError::Index(IndexError::out_of_bounds(
            "variable index",
            index,
            4,
        )));
    }
    let mut table = 0u32;
    for assignment in 0..32 {
        if (assignment >> (4 - index)) & 1 == 1 {
            table |= 1 << assignment;
        }
    }
    Ok(table)
}

/// Evaluate `node` on a single input `assignment` to a `0`/`1` bit.
pub fn evaluate_scalar(
    node: &Node,
    assignment: [u8; NUM_INPUTS as usize],
    library: &Library,
    params: &[u8],
) -> Result<u8, AstError> {
    match node {
        Node::Variable { index } => assignment
            .get(*index as usize)
            .copied()
            .ok_or_else(|| variable_out_of_range(*index)),
        Node::Parameter { index } => {
            params
                .get(*index as usize)
                .copied()
                .ok_or(AstError::ParameterOutOfRange {
                    index: *index,
                    arity: params.len() as u32,
                })
        }
        Node::PrimitiveCall { operator, children } => {
            let args = children
                .iter()
                .map(|c| evaluate_scalar(c, assignment, library, params))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(operator.apply_scalar(&args)?)
        }
        Node::AbstractionCall {
            concept_id,
            children,
        } => {
            let abstraction = lookup(library, concept_id)?;
            let args = children
                .iter()
                .map(|c| evaluate_scalar(c, assignment, library, params))
                .collect::<Result<Vec<_>, _>>()?;
            evaluate_scalar(&abstraction.body, assignment, library, &args)
        }
    }
}

// ---------------------------------------------------------------------------
// 4.3  Substitution and expansion
// ---------------------------------------------------------------------------

/// Replace every `Parameter { index: i }` in `node` with `args[i]`.
pub fn substitute(node: &Node, args: &[Node]) -> Result<Node, AstError> {
    match node {
        Node::Variable { .. } => Ok(node.clone()),
        Node::Parameter { index } => {
            args.get(*index as usize)
                .cloned()
                .ok_or(AstError::ParameterOutOfRange {
                    index: *index,
                    arity: args.len() as u32,
                })
        }
        Node::PrimitiveCall { operator, children } => Ok(Node::PrimitiveCall {
            operator: *operator,
            children: children
                .iter()
                .map(|c| substitute(c, args))
                .collect::<Result<_, _>>()?,
        }),
        Node::AbstractionCall {
            concept_id,
            children,
        } => Ok(Node::AbstractionCall {
            concept_id: concept_id.clone(),
            children: children
                .iter()
                .map(|c| substitute(c, args))
                .collect::<Result<_, _>>()?,
        }),
    }
}

/// Recursively inline every abstraction call into base primitives.
///
/// The result contains only [`Node::Variable`], [`Node::Parameter`] and
/// [`Node::PrimitiveCall`] nodes.  Assumes `library` is acyclic (validate first;
/// a cyclic library makes this recurse until the stack is exhausted).
pub fn expand(node: &Node, library: &Library) -> Result<Node, AstError> {
    match node {
        Node::Variable { .. } | Node::Parameter { .. } => Ok(node.clone()),
        Node::PrimitiveCall { operator, children } => Ok(Node::PrimitiveCall {
            operator: *operator,
            children: children
                .iter()
                .map(|c| expand(c, library))
                .collect::<Result<_, _>>()?,
        }),
        Node::AbstractionCall {
            concept_id,
            children,
        } => {
            let abstraction = lookup(library, concept_id)?;
            let expanded_children = children
                .iter()
                .map(|c| expand(c, library))
                .collect::<Result<Vec<_>, _>>()?;
            let expanded_body = expand(&abstraction.body, library)?;
            substitute(&expanded_body, &expanded_children)
        }
    }
}

// ---------------------------------------------------------------------------
// 4.3  Dependency depth
// ---------------------------------------------------------------------------

/// Depth of one abstraction, tracking the current DFS path to detect cycles.
fn abstraction_depth(
    concept_id: &str,
    library: &Library,
    visiting: &mut HashSet<String>,
) -> Result<u32, AstError> {
    if visiting.contains(concept_id) {
        return Err(AstError::CyclicDependency {
            concept_id: concept_id.to_owned(),
        });
    }
    let abstraction = lookup(library, concept_id)?;
    let deps: Vec<String> = direct_abstractions(&abstraction.body)
        .into_iter()
        .map(str::to_owned)
        .collect();

    visiting.insert(concept_id.to_owned());
    let mut deepest = 0;
    for dep in &deps {
        deepest = deepest.max(abstraction_depth(dep, library, visiting)?);
    }
    visiting.remove(concept_id);

    Ok(1 + deepest)
}

/// Return the maximum abstraction-nesting depth reachable from `node`.
///
/// A base program (no abstraction calls) has depth `0`.  Calling an abstraction
/// whose body is pure primitives gives depth `1`; calling one that itself calls
/// another gives depth `2`; and so on.  Returns [`AstError::CyclicDependency`] if
/// the library has a cycle.
pub fn dependency_depth(node: &Node, library: &Library) -> Result<u32, AstError> {
    let mut deepest = 0;
    for dep in direct_abstractions(node) {
        deepest = deepest.max(abstraction_depth(dep, library, &mut HashSet::new())?);
    }
    Ok(deepest)
}

// ---------------------------------------------------------------------------
// 4.4  Costs
// ---------------------------------------------------------------------------

/// Language cost of `node` in the active vocabulary (spec 5.1).
///
/// Variables and parameters cost 1; every call costs 1 plus the sum of its
/// children's costs.  This is the core-run model, where every call weighs 1; see
/// [`language_cost_weighted`] for the robustness run.
pub fn language_cost(node: &Node) -> u32 {
    language_cost_inner(node, None)
}

/// Language cost with per-abstraction call weights (spec 4.4).
///
/// An abstraction call costs `weights[concept_id]`, defaulting to 1 when absent;
/// primitives always weigh 1.
pub fn language_cost_weighted(node: &Node, weights: &HashMap<String, u32>) -> u32 {
    language_cost_inner(node, Some(weights))
}

fn language_cost_inner(node: &Node, weights: Option<&HashMap<String, u32>>) -> u32 {
    match node {
        Node::Variable { .. } | Node::Parameter { .. } => 1,
        Node::PrimitiveCall { children, .. } => {
            1 + children
                .iter()
                .map(|c| language_cost_inner(c, weights))
                .sum::<u32>()
        }
        Node::AbstractionCall {
            concept_id,
            children,
        } => {
            let w = weights
                .and_then(|w| w.get(concept_id).copied())
                .unwrap_or(1);
            w + children
                .iter()
                .map(|c| language_cost_inner(c, weights))
                .sum::<u32>()
        }
    }
}

/// Language cost of the fully expanded (base-language) tree (spec 4.4).
pub fn expanded_tree_cost(node: &Node, library: &Library) -> Result<u32, AstError> {
    Ok(language_cost(&expand(node, library)?))
}

/// Number of operator nodes in `abstraction`'s fully expanded body.
pub fn expanded_operator_node_count(
    abstraction: &Abstraction,
    library: &Library,
) -> Result<u32, AstError> {
    Ok(count_operator_nodes(&expand(&abstraction.body, library)?))
}

/// Optional weighted search cost of an abstraction (spec 4.4).
///
/// `weight(A, lambda) = 1 + ceil(lambda * (expanded_operator_nodes(A) - 1))`.
/// Not activated in the initial core run.
///
/// A degenerate abstraction whose expanded body has *no* operator nodes (a bare
/// parameter or variable) would give a negative weight for `lambda > 1`; the
/// result is clamped at 0.  Every lambda in [`WEIGHT_LAMBDAS`] stays non-negative
/// regardless, so this clamp never fires in practice.
pub fn abstraction_weight(
    abstraction: &Abstraction,
    lambda: f64,
    library: &Library,
) -> Result<u32, AstError> {
    let nodes = expanded_operator_node_count(abstraction, library)? as i64;
    let scaled = (lambda * (nodes - 1) as f64).ceil() as i64;
    Ok((1 + scaled).max(0) as u32)
}

/// The §5.2 search-weight table `w_A(lambda)` for every abstraction in `library`.
///
/// This is the map [`language_cost_weighted`] consumes: an abstraction call costs
/// its `w_A(lambda)`, everything else costs 1.  At `lambda = 0` every weight is
/// exactly `1` (`1 + ceil(0) = 1`), so a weighted cost equals the unweighted
/// [`language_cost`] and the primary (`lambda = 0`) cost model is recovered
/// byte-for-byte — the regression that guards this whole feature.
pub fn abstraction_weights(
    library: &Library,
    lambda: f64,
) -> Result<HashMap<String, u32>, AstError> {
    let mut weights = HashMap::with_capacity(library.len());
    for abstraction in library.values() {
        weights.insert(
            abstraction.concept_id.clone(),
            abstraction_weight(abstraction, lambda, library)?,
        );
    }
    Ok(weights)
}

// ---------------------------------------------------------------------------
// 5.1 / 5.2  Learned operators (bridge from an abstraction body to operators)
// ---------------------------------------------------------------------------

/// Evaluate an abstraction *body* on a scalar parameter assignment.
///
/// Like [`evaluate_scalar`], but the operator's own truth table is a pure
/// function of its formal parameters, so a free base [`Node::Variable`] in the
/// body is rejected rather than silently read from a four-input assignment.
fn evaluate_operator_body(node: &Node, params: &[u8], library: &Library) -> Result<u8, AstError> {
    match node {
        Node::Parameter { index } => {
            params
                .get(*index as usize)
                .copied()
                .ok_or(AstError::ParameterOutOfRange {
                    index: *index,
                    arity: params.len() as u32,
                })
        }
        Node::Variable { index } => Err(AstError::FreeVariableInOperatorBody { index: *index }),
        Node::PrimitiveCall { operator, children } => {
            let args = children
                .iter()
                .map(|c| evaluate_operator_body(c, params, library))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(operator.apply_scalar(&args)?)
        }
        Node::AbstractionCall {
            concept_id,
            children,
        } => {
            let abstraction = lookup(library, concept_id)?;
            let args = children
                .iter()
                .map(|c| evaluate_operator_body(c, params, library))
                .collect::<Result<Vec<_>, _>>()?;
            evaluate_operator_body(&abstraction.body, &args, library)
        }
    }
}

/// Return `abstraction`'s own arity-specific operator truth table (§5.2).
///
/// This is the abstraction viewed as a Boolean function of its `arity` formal
/// parameters: a `2^arity`-bit value, **not** a four-variable target table.  Bit
/// `j` is the body's output on parameter assignment `j` under the frozen
/// operator-truth-table convention (`#0` is the most significant bit of `j`; see
/// [`crate::operators`]).  Nested abstraction calls resolve through `library`.
pub fn operator_truth_table(
    abstraction: &Abstraction,
    library: &Library,
) -> Result<OperatorTruthTable, AstError> {
    let arity = abstraction.arity;
    let mut truth_table: OperatorTruthTable = 0;
    for j in 0..operator_num_assignments(arity) {
        let params = operator_param_assignment(j, arity)?;
        if evaluate_operator_body(&abstraction.body, &params, library)? == 1 {
            truth_table |= 1 << j;
        }
    }
    Ok(truth_table)
}

/// Build the unified [`Operator`] for a learned abstraction, with `weight = 1`
/// and the concept id as the display name (the core-run defaults).
pub fn learned_operator(
    abstraction: &Abstraction,
    library: &Library,
) -> Result<Operator, AstError> {
    learned_operator_with(abstraction, library, 1, None)
}

/// Build the unified [`Operator`] for a learned abstraction under cost model
/// `lambda` (§5.2), i.e. with search weight `w_A(lambda)` rather than a fixed 1.
///
/// At `lambda = 0` this is identical to [`learned_operator`] (`w_A(0) = 1`), so
/// every priced library reduces to the primary cost model when `lambda` is off.
pub fn learned_operator_lambda(
    abstraction: &Abstraction,
    library: &Library,
    lambda: f64,
) -> Result<Operator, AstError> {
    let weight = abstraction_weight(abstraction, lambda, library)?;
    learned_operator_with(abstraction, library, weight, None)
}

/// Build the unified [`Operator`] for a learned abstraction.
///
/// The operator's own truth table is computed from the body via
/// [`operator_truth_table`] and its symmetry group is derived from that table,
/// giving primitives and learned operators one common interface.  The operator
/// keeps the abstraction's `concept_id` (the identity used for calls and
/// deduplication).  `weight` is `1` in the core run.
pub fn learned_operator_with(
    abstraction: &Abstraction,
    library: &Library,
    weight: u32,
    display_name: Option<&str>,
) -> Result<Operator, AstError> {
    let truth_table = operator_truth_table(abstraction, library)?;
    Ok(Operator::new(
        abstraction.concept_id.as_str(),
        display_name.unwrap_or(&abstraction.concept_id),
        abstraction.arity,
        truth_table,
        weight,
        compute_symmetry_permutations(truth_table, abstraction.arity),
        false,
    )?)
}

// ---------------------------------------------------------------------------
// 4.5  Invariants
// ---------------------------------------------------------------------------

/// Validate structural invariants of `node` (spec 4.5).
///
/// `arity` is the enclosing abstraction's arity when validating an abstraction
/// *body*; pass `None` for a base program, in which case any
/// [`Node::Parameter`] is rejected.  Every [`Node::AbstractionCall`] must resolve
/// in `library` with matching arity (no dangling references).
pub fn validate_node(node: &Node, library: &Library, arity: Option<u32>) -> Result<(), AstError> {
    for n in node.iter() {
        match n {
            Node::Variable { index } => {
                if *index >= NUM_INPUTS {
                    return Err(variable_out_of_range(*index));
                }
            }
            Node::Parameter { index } => {
                let Some(arity) = arity else {
                    return Err(AstError::ParameterInBaseProgram);
                };
                if *index >= arity {
                    return Err(AstError::ParameterOutOfRange {
                        index: *index,
                        arity,
                    });
                }
            }
            Node::PrimitiveCall { operator, children } => {
                if children.len() as u32 != operator.arity() {
                    return Err(AstError::Operator(
                        crate::errors::OperatorError::ArgCountMismatch {
                            operator: operator.display_name().to_owned(),
                            expected: operator.arity(),
                            got: children.len(),
                        },
                    ));
                }
            }
            Node::AbstractionCall {
                concept_id,
                children,
            } => {
                let expected = lookup(library, concept_id)?.arity;
                if children.len() as u32 != expected {
                    return Err(AstError::AbstractionArityMismatch {
                        concept_id: concept_id.clone(),
                        expected,
                        got: children.len(),
                    });
                }
            }
        }
    }
    Ok(())
}

/// Validate an abstraction *definition* (spec 4.5).
///
/// Checks arity bounds (1–3), that the body only references parameters in range,
/// that all referenced abstractions resolve, and that adding this definition
/// introduces no dependency cycle.  `library` should contain every abstraction
/// this one may reference (and may already contain `abstraction`).
pub fn validate_abstraction(abstraction: &Abstraction, library: &Library) -> Result<(), AstError> {
    if !(MIN_ABSTRACTION_ARITY..=MAX_ABSTRACTION_ARITY).contains(&abstraction.arity) {
        return Err(AstError::AbstractionArityOutOfRange {
            arity: abstraction.arity,
            min: MIN_ABSTRACTION_ARITY,
            max: MAX_ABSTRACTION_ARITY,
        });
    }
    // Validate the body against the library *including this abstraction*, so a
    // recursive self-reference is caught below as a cycle rather than reported
    // as a dangling reference.
    let mut closed = library.clone();
    closed.insert(abstraction.concept_id.clone(), abstraction.clone());
    validate_node(&abstraction.body, &closed, Some(abstraction.arity))?;
    // Cycle detection: resolve the definition's own dependency depth.
    abstraction_depth(&abstraction.concept_id, &closed, &mut HashSet::new())?;
    Ok(())
}

/// Return [`AstError::CyclicDependency`] if `library` contains any cycle.
pub fn assert_library_acyclic(library: &Library) -> Result<(), AstError> {
    for cid in library.keys() {
        abstraction_depth(cid, library, &mut HashSet::new())?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 4.3  Serialization: to_text / parse / normalized / pretty
// ---------------------------------------------------------------------------

/// Serialize `node` to a stable, exactly-parseable string.
///
/// `x{i}` for variables, `#{i}` for parameters, `OP(a, b)` for primitives, and
/// `@concept(a, b)` for abstraction calls.  Child order is preserved, so
/// [`parse`] reconstructs the identical tree.
pub fn to_text(node: &Node) -> String {
    match node {
        Node::Variable { index } => format!("x{index}"),
        Node::Parameter { index } => format!("#{index}"),
        Node::PrimitiveCall { operator, children } => {
            format!(
                "{}({})",
                operator.display_name(),
                join_children(children, to_text)
            )
        }
        Node::AbstractionCall {
            concept_id,
            children,
        } => format!("@{concept_id}({})", join_children(children, to_text)),
    }
}

/// Serialize to a canonical form: commutative primitive children are sorted.
///
/// Used as the structural key for realization identity.  Two ASTs that differ
/// only in the argument order of `AND` / `OR` produce the same string.
/// Abstraction-call argument order is preserved (commutativity of a learned
/// operator is not decidable structurally).
pub fn to_normalized_text(node: &Node) -> String {
    match node {
        Node::Variable { index } => format!("x{index}"),
        Node::Parameter { index } => format!("#{index}"),
        Node::PrimitiveCall { operator, children } => {
            let mut parts: Vec<String> = children.iter().map(to_normalized_text).collect();
            if operator.commutative() {
                parts.sort();
            }
            format!("{}({})", operator.display_name(), parts.join(", "))
        }
        Node::AbstractionCall {
            concept_id,
            children,
        } => {
            let parts: Vec<String> = children.iter().map(to_normalized_text).collect();
            format!("@{concept_id}({})", parts.join(", "))
        }
    }
}

/// Return the AST whose rendering is [`to_normalized_text`].
///
/// Only base commutative primitives are reordered. Learned-call argument order
/// remains significant because structural normalization cannot infer a learned
/// operator's symmetry group.
pub fn normalize(node: &Node) -> Node {
    match node {
        Node::Variable { .. } | Node::Parameter { .. } => node.clone(),
        Node::PrimitiveCall { operator, children } => {
            let mut normalized: Vec<Node> = children.iter().map(normalize).collect();
            if operator.commutative() {
                normalized.sort_by_key(to_normalized_text);
            }
            Node::primitive(*operator, normalized)
        }
        Node::AbstractionCall {
            concept_id,
            children,
        } => Node::abstraction(concept_id.clone(), children.iter().map(normalize).collect()),
    }
}

/// Hex length embedded in a realization id.
pub const REALIZATION_ID_HASH_LEN: usize = 16;

/// Content identity for one normalized abstraction implementation (§9.4).
///
/// The preimage includes the declared arity and normalized body. Calls in that
/// body render by concept id, never by a referenced definition, so two different
/// hierarchies implementing the same Boolean operator retain distinct lineage.
pub fn compute_realization_id(arity: u32, body: &Node) -> String {
    let normalized = to_normalized_text(body);
    let digest = Sha256::digest(format!("{arity}:{normalized}").as_bytes());
    let hex: String = digest
        .iter()
        .take(REALIZATION_ID_HASH_LEN.div_ceil(2))
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("r{arity}_{}", &hex[..REALIZATION_ID_HASH_LEN])
}

fn join_children(children: &[Node], render: fn(&Node) -> String) -> String {
    children.iter().map(render).collect::<Vec<_>>().join(", ")
}

/// Return a multi-line, indented rendering of `node` for human inspection.
pub fn pretty(node: &Node) -> String {
    pretty_indented(node, 0)
}

fn pretty_indented(node: &Node, indent: usize) -> String {
    let pad = "  ".repeat(indent);
    let head = match node {
        Node::Variable { index } => return format!("{pad}x{index}"),
        Node::Parameter { index } => return format!("{pad}#{index}"),
        Node::PrimitiveCall { operator, .. } => operator.display_name().to_owned(),
        Node::AbstractionCall { concept_id, .. } => format!("@{concept_id}"),
    };
    let mut lines = vec![format!("{pad}{head}(")];
    lines.extend(
        node.children()
            .iter()
            .map(|c| pretty_indented(c, indent + 1)),
    );
    lines.push(format!("{pad})"));
    lines.join("\n")
}

/// Recursive-descent parser for the [`to_text`] grammar.
struct Parser {
    /// Chars rather than bytes so reported positions are character offsets,
    /// matching the Python implementation on non-ASCII input.
    chars: Vec<char>,
    input: String,
    pos: usize,
}

impl Parser {
    fn new(text: &str) -> Self {
        Self {
            chars: text.chars().collect(),
            input: text.to_owned(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Result<char, ParseError> {
        self.skip_ws();
        self.chars
            .get(self.pos)
            .copied()
            .ok_or_else(|| ParseError::UnexpectedEnd {
                input: self.input.clone(),
            })
    }

    fn expect(&mut self, ch: char) -> Result<(), ParseError> {
        self.skip_ws();
        if self.chars.get(self.pos) != Some(&ch) {
            return Err(ParseError::Expected {
                expected: ch,
                position: self.pos,
                input: self.input.clone(),
            });
        }
        self.pos += 1;
        Ok(())
    }

    fn read_ident(&mut self) -> Result<String, ParseError> {
        self.skip_ws();
        let start = self.pos;
        while self
            .chars
            .get(self.pos)
            .is_some_and(|c| c.is_alphanumeric() || *c == '_')
        {
            self.pos += 1;
        }
        if self.pos == start {
            return Err(ParseError::ExpectedIdentifier {
                position: start,
                input: self.input.clone(),
            });
        }
        Ok(self.chars[start..self.pos].iter().collect())
    }

    fn read_int(&mut self) -> Result<u32, ParseError> {
        self.skip_ws();
        let start = self.pos;
        while self.chars.get(self.pos).is_some_and(char::is_ascii_digit) {
            self.pos += 1;
        }
        if self.pos == start {
            return Err(ParseError::ExpectedInteger {
                position: start,
                input: self.input.clone(),
            });
        }
        let digits: String = self.chars[start..self.pos].iter().collect();
        digits.parse().map_err(|_| ParseError::IntegerOverflow {
            position: start,
            input: self.input.clone(),
        })
    }

    fn parse_args(&mut self) -> Result<Vec<Node>, ParseError> {
        self.expect('(')?;
        let mut args = Vec::new();
        if self.peek()? != ')' {
            args.push(self.parse_node()?);
            while self.peek()? == ',' {
                self.expect(',')?;
                args.push(self.parse_node()?);
            }
        }
        self.expect(')')?;
        Ok(args)
    }

    fn parse_node(&mut self) -> Result<Node, ParseError> {
        match self.peek()? {
            '#' => {
                self.expect('#')?;
                Ok(Node::Parameter {
                    index: self.read_int()?,
                })
            }
            '@' => {
                self.expect('@')?;
                let concept_id = self.read_ident()?;
                Ok(Node::AbstractionCall {
                    concept_id,
                    children: self.parse_args()?,
                })
            }
            _ => {
                let ident = self.read_ident()?;
                if let Some(operator) = PrimitiveOperator::from_display_name(&ident) {
                    return Ok(Node::PrimitiveCall {
                        operator,
                        children: self.parse_args()?,
                    });
                }
                if let Some(digits) = ident.strip_prefix('x')
                    && !digits.is_empty()
                    && digits.chars().all(|c| c.is_ascii_digit())
                {
                    return digits
                        .parse()
                        .map(|index| Node::Variable { index })
                        .map_err(|_| ParseError::IntegerOverflow {
                            position: self.pos,
                            input: self.input.clone(),
                        });
                }
                Err(ParseError::UnknownSymbol {
                    symbol: ident,
                    input: self.input.clone(),
                })
            }
        }
    }

    fn parse(&mut self) -> Result<Node, ParseError> {
        let node = self.parse_node()?;
        self.skip_ws();
        if self.pos != self.chars.len() {
            return Err(ParseError::TrailingInput {
                position: self.pos,
                input: self.input.clone(),
            });
        }
        Ok(node)
    }
}

/// Parse a [`to_text`] string back into an AST (exact inverse).
pub fn parse(text: &str) -> Result<Node, ParseError> {
    Parser::new(text).parse()
}

// ---------------------------------------------------------------------------
// 4.2  Program metadata
// ---------------------------------------------------------------------------

/// A retained program and its cached metadata (spec 4.4).
///
/// `used_abstraction_ids` is stored directly as a sorted vector (the transitive
/// closure of the abstractions the program depends on).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProgramRep {
    pub semantics: TruthTable,
    pub ast: Node,
    pub language_cost: u32,
    pub expanded_tree_cost: u32,
    pub discovery_rank: u32,
    pub used_abstraction_ids: Vec<String>,
}

/// Build a [`ProgramRep`] for a *base* program, computing its metadata.
///
/// `validate` mirrors the Python keyword argument: skip it only for nodes
/// already known to satisfy [`validate_node`].
pub fn make_program_rep(
    node: &Node,
    discovery_rank: u32,
    library: &Library,
    validate: bool,
) -> Result<ProgramRep, AstError> {
    if validate {
        validate_node(node, library, None)?;
    }
    Ok(ProgramRep {
        semantics: evaluate_truth_table(node, library, &[])?,
        ast: node.clone(),
        language_cost: language_cost(node),
        expanded_tree_cost: expanded_tree_cost(node, library)?,
        discovery_rank,
        used_abstraction_ids: collect_dependencies(node, library)?.into_iter().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operators::PrimitiveOperator::{And, Not, Or};
    use crate::semantics::{X0, X1, X2, tt_and, tt_not, tt_or};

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

    /// `xor(#0, #1) = OR(AND(#0, NOT #1), AND(NOT #0, #1))`.
    fn xor_abstraction() -> Abstraction {
        Abstraction::new(
            "xor",
            2,
            or(and(param(0), not(param(1))), and(not(param(0)), param(1))),
        )
    }

    fn xor_library() -> Library {
        let mut lib = Library::new();
        lib.insert("xor".to_owned(), xor_abstraction());
        lib
    }

    #[test]
    fn traversal_visits_in_pre_order() {
        let node = and(var(0), not(var(1)));
        let rendered: Vec<String> = node.iter().map(to_text).collect();
        assert_eq!(rendered, ["AND(x0, NOT(x1))", "x0", "NOT(x1)", "x1"]);
        assert_eq!(count_operator_nodes(&node), 2);
        assert!(collect_parameters(&node).is_empty());
        assert_eq!(
            collect_parameters(&and(param(1), param(0))),
            BTreeSet::from([0, 1])
        );
    }

    #[test]
    fn evaluation_matches_direct_truth_table_algebra() {
        let lib = Library::new();
        let node = and(var(0), not(var(1)));
        assert_eq!(
            evaluate_truth_table(&node, &lib, &[]).unwrap(),
            tt_and(X0, tt_not(X1))
        );
        assert_eq!(
            evaluate_truth_table(&or(var(0), var(2)), &lib, &[]).unwrap(),
            tt_or(X0, X2)
        );
    }

    #[test]
    fn scalar_evaluation_agrees_with_truth_table_evaluation() {
        let lib = xor_library();
        let node = Node::abstraction("xor", vec![var(0), var(1)]);
        let tt = evaluate_truth_table(&node, &lib, &[]).unwrap();
        for i in 0..crate::semantics::NUM_ASSIGNMENTS {
            let (x0, x1, x2, x3) = crate::semantics::assignment_for_index(i).unwrap();
            let bit = evaluate_scalar(&node, [x0, x1, x2, x3], &lib, &[]).unwrap();
            assert_eq!(bit, crate::semantics::eval_scalar(tt, x0, x1, x2, x3));
        }
    }

    #[test]
    fn expansion_inlines_abstractions_and_preserves_semantics() {
        let lib = xor_library();
        let node = Node::abstraction("xor", vec![var(0), var(1)]);
        let expanded = expand(&node, &lib).unwrap();
        assert!(
            expanded
                .iter()
                .all(|n| !matches!(n, Node::AbstractionCall { .. }))
        );
        assert_eq!(
            evaluate_truth_table(&expanded, &lib, &[]).unwrap(),
            evaluate_truth_table(&node, &lib, &[]).unwrap()
        );
        // A call is 1 node in the language, but 7 once expanded.
        assert_eq!(language_cost(&node), 3);
        assert_eq!(
            expanded_tree_cost(&node, &lib).unwrap(),
            language_cost(&expanded)
        );
    }

    #[test]
    fn dangling_references_are_reported() {
        let empty = Library::new();
        let node = Node::abstraction("nope", vec![var(0)]);
        assert!(matches!(
            evaluate_truth_table(&node, &empty, &[]),
            Err(AstError::DanglingAbstraction { .. })
        ));
        assert!(matches!(
            expand(&node, &empty),
            Err(AstError::DanglingAbstraction { .. })
        ));
        assert!(matches!(
            validate_node(&node, &empty, None),
            Err(AstError::DanglingAbstraction { .. })
        ));
    }

    #[test]
    fn dependency_depth_counts_nesting_and_detects_cycles() {
        let mut lib = xor_library();
        assert_eq!(dependency_depth(&and(var(0), var(1)), &lib).unwrap(), 0);
        let call = Node::abstraction("xor", vec![var(0), var(1)]);
        assert_eq!(dependency_depth(&call, &lib).unwrap(), 1);

        lib.insert(
            "xor3".to_owned(),
            Abstraction::new(
                "xor3",
                3,
                Node::abstraction(
                    "xor",
                    vec![Node::abstraction("xor", vec![param(0), param(1)]), param(2)],
                ),
            ),
        );
        assert_eq!(
            dependency_depth(
                &Node::abstraction("xor3", vec![var(0), var(1), var(2)]),
                &lib
            )
            .unwrap(),
            2
        );
        assert_eq!(
            collect_dependencies(&Node::abstraction("xor3", vec![]), &lib)
                .unwrap()
                .len(),
            2
        );

        // Self-reference is a cycle.
        let mut cyclic = Library::new();
        cyclic.insert(
            "loop".to_owned(),
            Abstraction::new("loop", 1, Node::abstraction("loop", vec![param(0)])),
        );
        assert!(matches!(
            assert_library_acyclic(&cyclic),
            Err(AstError::CyclicDependency { .. })
        ));
        // A diamond is *not* a cycle: the same id on two sibling branches is fine.
        let mut diamond = xor_library();
        diamond.insert(
            "d".to_owned(),
            Abstraction::new(
                "d",
                2,
                or(
                    Node::abstraction("xor", vec![param(0), param(1)]),
                    Node::abstraction("xor", vec![param(1), param(0)]),
                ),
            ),
        );
        assert!(assert_library_acyclic(&diamond).is_ok());
    }

    #[test]
    fn validation_enforces_the_structural_invariants() {
        let lib = xor_library();
        assert!(validate_node(&and(var(0), var(3)), &lib, None).is_ok());
        // Variable index out of range.
        assert!(validate_node(&var(4), &lib, None).is_err());
        // Parameters are illegal in a base program, legal in a body of that arity.
        assert!(matches!(
            validate_node(&param(0), &lib, None),
            Err(AstError::ParameterInBaseProgram)
        ));
        assert!(validate_node(&param(0), &lib, Some(1)).is_ok());
        assert!(matches!(
            validate_node(&param(1), &lib, Some(1)),
            Err(AstError::ParameterOutOfRange { .. })
        ));
        // Primitive arity mismatch.
        assert!(validate_node(&Node::primitive(Not, vec![var(0), var(1)]), &lib, None).is_err());
        // Abstraction arity mismatch.
        assert!(matches!(
            validate_node(&Node::abstraction("xor", vec![var(0)]), &lib, None),
            Err(AstError::AbstractionArityMismatch { .. })
        ));
    }

    #[test]
    fn abstraction_validation_checks_arity_bounds_and_cycles() {
        let lib = Library::new();
        assert!(validate_abstraction(&xor_abstraction(), &lib).is_ok());
        assert!(matches!(
            validate_abstraction(&Abstraction::new("z", 0, param(0)), &lib),
            Err(AstError::AbstractionArityOutOfRange { .. })
        ));
        assert!(matches!(
            validate_abstraction(&Abstraction::new("z", 4, param(0)), &lib),
            Err(AstError::AbstractionArityOutOfRange { .. })
        ));
        // Self-recursive body is reported as a cycle, not a dangling reference.
        assert!(matches!(
            validate_abstraction(
                &Abstraction::new("z", 1, Node::abstraction("z", vec![param(0)])),
                &lib
            ),
            Err(AstError::CyclicDependency { .. })
        ));
    }

    #[test]
    fn operator_truth_table_and_learned_operator_agree_with_the_body() {
        let lib = Library::new();
        let xor = xor_abstraction();
        // XOR of two params: 0b0110 == 6 under the frozen convention.
        assert_eq!(operator_truth_table(&xor, &lib).unwrap(), 0b0110);

        let op = learned_operator(&xor, &lib).unwrap();
        assert_eq!(op.arity(), 2);
        assert!(!op.is_primitive());
        assert!(op.is_commutative());
        // Applying the operator's own table must match evaluating the call.
        let call = Node::abstraction("xor", vec![var(0), var(1)]);
        assert_eq!(
            op.apply_truth_table(&[X0, X1]).unwrap(),
            evaluate_truth_table(&call, &xor_library(), &[]).unwrap()
        );
    }

    #[test]
    fn operator_body_rejects_free_variables() {
        let lib = Library::new();
        let bad = Abstraction::new("bad", 1, and(param(0), var(2)));
        assert!(matches!(
            operator_truth_table(&bad, &lib),
            Err(AstError::FreeVariableInOperatorBody { index: 2 })
        ));
    }

    #[test]
    fn abstraction_weight_follows_the_spec_formula() {
        let lib = Library::new();
        let xor = xor_abstraction();
        // Expanded body has 5 operator nodes: OR, 2x AND, 2x NOT.
        assert_eq!(expanded_operator_node_count(&xor, &lib).unwrap(), 5);
        assert_eq!(abstraction_weight(&xor, 0.25, &lib).unwrap(), 2); // 1 + ceil(1.0)
        assert_eq!(abstraction_weight(&xor, 0.5, &lib).unwrap(), 3); // 1 + ceil(2.0)
        assert_eq!(abstraction_weight(&xor, 1.0, &lib).unwrap(), 5); // 1 + 4
        // Degenerate body: 0 operator nodes, so `nodes - 1` is negative.
        // ceil(-0.25) == ceil(-0.5) == 0, but ceil(-1.0) == -1.
        let ident = Abstraction::new("id", 1, param(0));
        assert_eq!(abstraction_weight(&ident, 0.25, &lib).unwrap(), 1);
        assert_eq!(abstraction_weight(&ident, 0.5, &lib).unwrap(), 1);
        assert_eq!(abstraction_weight(&ident, 1.0, &lib).unwrap(), 0);
    }

    #[test]
    fn language_cost_honours_per_abstraction_weights() {
        let call = Node::abstraction("xor", vec![var(0), var(1)]);
        assert_eq!(language_cost(&call), 3);
        let weights = HashMap::from([("xor".to_owned(), 5)]);
        assert_eq!(language_cost_weighted(&call, &weights), 7);
        // Absent ids default to 1.
        assert_eq!(language_cost_weighted(&call, &HashMap::new()), 3);
    }

    #[test]
    fn text_round_trips_exactly() {
        let cases = [
            var(0),
            param(2),
            not(var(1)),
            and(var(0), or(var(1), not(var(2)))),
            Node::abstraction("xor", vec![var(0), and(var(1), var(2))]),
            Node::abstraction("c2_deadbeef", vec![]),
        ];
        for node in cases {
            let text = to_text(&node);
            assert_eq!(parse(&text).unwrap(), node, "round trip failed for {text}");
        }
        assert_eq!(to_text(&and(var(0), var(1))), "AND(x0, x1)");
        assert_eq!(to_text(&Node::abstraction("f", vec![param(0)])), "@f(#0)");
        // Whitespace is insignificant.
        assert_eq!(parse("  AND( x0 ,  x1 )  ").unwrap(), and(var(0), var(1)));
    }

    #[test]
    fn parse_rejects_malformed_input() {
        assert!(matches!(parse(""), Err(ParseError::UnexpectedEnd { .. })));
        // Truncation runs out of input while looking for `,` or `)`.
        assert!(matches!(
            parse("AND(x0"),
            Err(ParseError::UnexpectedEnd { .. })
        ));
        assert!(matches!(
            parse("AND[x0, x1]"),
            Err(ParseError::Expected { .. })
        ));
        assert!(matches!(
            parse("AND(x0, x1) junk"),
            Err(ParseError::TrailingInput { .. })
        ));
        assert!(matches!(
            parse("XOR(x0, x1)"),
            Err(ParseError::UnknownSymbol { .. })
        ));
        assert!(matches!(parse("x"), Err(ParseError::UnknownSymbol { .. })));
        assert!(matches!(
            parse("#"),
            Err(ParseError::ExpectedInteger { .. })
        ));
        assert!(matches!(
            parse("x99999999999999999999"),
            Err(ParseError::IntegerOverflow { .. })
        ));
        // Parsing does not range-check variable indices; validate_node does.
        assert_eq!(parse("x9").unwrap(), var(9));
    }

    #[test]
    fn normalized_text_canonicalizes_commutative_arguments_only() {
        assert_eq!(
            to_normalized_text(&and(var(1), var(0))),
            to_normalized_text(&and(var(0), var(1)))
        );
        assert_eq!(
            to_normalized_text(&or(var(2), var(0))),
            to_normalized_text(&or(var(0), var(2)))
        );
        // Abstraction argument order is preserved.
        assert_ne!(
            to_normalized_text(&Node::abstraction("f", vec![var(1), var(0)])),
            to_normalized_text(&Node::abstraction("f", vec![var(0), var(1)]))
        );
        // NOT is unary, so nothing to sort, but nesting still normalizes.
        assert_eq!(
            to_normalized_text(&not(and(var(1), var(0)))),
            "NOT(AND(x0, x1))"
        );
    }

    #[test]
    fn equivalent_hierarchical_definitions_have_one_concept_and_two_realizations() {
        let identity = Abstraction::new("identity", 1, not(not(param(0))));
        let mut library = Library::new();
        library.insert("identity".to_owned(), identity);

        let flat_body = and(param(0), param(1));
        let hierarchical_body = and(Node::abstraction("identity", vec![param(0)]), param(1));
        let flat_id = crate::operators::compute_concept_id(
            2,
            operator_truth_table(&Abstraction::new("", 2, flat_body.clone()), &library).unwrap(),
        )
        .unwrap();
        let hierarchical_id = crate::operators::compute_concept_id(
            2,
            operator_truth_table(
                &Abstraction::new("", 2, hierarchical_body.clone()),
                &library,
            )
            .unwrap(),
        )
        .unwrap();
        let flat = Abstraction::new(flat_id.clone(), 2, flat_body);
        let hierarchical = Abstraction::new(hierarchical_id.clone(), 2, hierarchical_body);

        assert_eq!(flat.concept_id, hierarchical.concept_id);
        assert_ne!(flat.realization_id, hierarchical.realization_id);
        assert_eq!(
            flat.realization_id,
            compute_realization_id(flat.arity, &flat.body)
        );
    }

    #[test]
    fn pretty_renders_indented_tree() {
        assert_eq!(
            pretty(&and(var(0), not(var(1)))),
            "AND(\n  x0\n  NOT(\n    x1\n  )\n)"
        );
    }

    #[test]
    fn program_rep_caches_consistent_metadata() {
        let lib = xor_library();
        let node = Node::abstraction("xor", vec![var(0), var(1)]);
        let rep = make_program_rep(&node, 7, &lib, true).unwrap();
        assert_eq!(
            rep.semantics,
            evaluate_truth_table(&node, &lib, &[]).unwrap()
        );
        assert_eq!(rep.language_cost, 3);
        // OR(AND(x0, NOT(x1)), AND(NOT(x0), x1)): 4 leaves + 2 NOT + 2 AND + 1 OR.
        assert_eq!(rep.expanded_tree_cost, 9);
        assert_eq!(rep.discovery_rank, 7);
        assert_eq!(rep.used_abstraction_ids, ["xor"]);
        // Validation rejects a base program containing a parameter.
        assert!(make_program_rep(&param(0), 0, &lib, true).is_err());
        assert!(make_program_rep(&param(0), 0, &lib, false).is_err()); // unbound at eval
    }
}
