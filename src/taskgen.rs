//! Hidden generator ASTs and the structured-regime grammars (§8.2, checklist §9.1–9.6).
//!
//! Tasks in this experiment are *targets* — bare 16-bit truth tables — but they
//! are not drawn uniformly.  Each structured regime has a hidden grammar biased
//! toward one recurring motif, and the whole point of the experiment is that the
//! motif is recoverable from solved programs by [`crate::mine`] while never
//! being handed to the solver directly.
//!
//! # Why a second AST
//!
//! The generator needs `XOR`, `MUX`, and `MAJ`.  The solver must never see them:
//! the base DSL is exactly `x0..x3`, `NOT`, `AND`, `OR` (§3), and adding a motif
//! to [`PrimitiveOperator`] would put it in the enumeration order and silently
//! hand every policy the answer.  So the motifs live in a *separate* AST type,
//! [`GenNode`], which exists only inside this module's grammars and in audit
//! records.  [`GenNode::lower`] rewrites the motifs into the base DSL; that
//! lowered [`Node`] is the only thing the rest of the pipeline ever sees, and
//! even it is stored for auditing rather than search (checklist §9.1).
//!
//! Keeping the types apart makes the rule mechanical rather than a convention:
//! there is no way to hand a `GenNode` to the enumerator, because it does not
//! typecheck.
//!
//! # What the grammars guarantee
//!
//! Structurally, by construction:
//!
//! * the named motif is never the root of the hidden program — every draw is
//!   wrapped in at least one base-DSL operation (§8.2, checklist §9.2–9.4);
//! * `MIX` always nests one motif family strictly inside another's argument, so
//!   the families genuinely compose rather than merely co-occur (§9.6);
//! * `P′` never repeats a truth table already claimed by the `P` block, because
//!   the returning generator owns the claimed set and re-draws on a collision
//!   (§9.5) — the disjointness is a property of the draw, not of a later filter
//!   pass over two finished pools.
//!
//! Everything else is *semantic* and cannot be guaranteed by a grammar: a
//! program that structurally cannot be a bare `XOR` can still have a truth table
//! that is one, and a program mentioning all four inputs can depend on two.  So
//! [`TargetFilter`] re-checks each candidate by evaluation — constants,
//! projections, bare motifs and their input permutations, essential dependence
//! on ≥3 inputs, and (once bins exist) the base-complexity gate — and
//! [`Generator::draw_accepted`] discards whatever fails, recording why
//! (§9.7–9.8).
//!
//! Rejected candidates are never repaired.  Nudging a program until it passes
//! would sample from the filter rather than from the grammar, and the claim
//! being made about a structured regime is precisely that its targets are
//! grammar samples.
//!
//! # Reproducibility
//!
//! Every generator owns an [`Rng`] and draws from nothing else, so a
//! `(regime, seed)` pair reproduces a pool exactly (§13.4).  The number and
//! order of draws per program is therefore part of the frozen behaviour: adding
//! a draw to one grammar variant shifts every subsequent program in that pool.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use crate::ast::Node;
use crate::errors::TaskGenError;
use crate::operators::PrimitiveOperator;
use crate::rng::Rng;
use crate::semantics::{
    NUM_INPUTS, TruthTable, VARS, tt_and, tt_maj, tt_mux, tt_not, tt_or, tt_xor,
};

// ---------------------------------------------------------------------------
// 9.1  Generator-only motifs
// ---------------------------------------------------------------------------

/// A motif operator available to the hidden generator and to nothing else.
///
/// These are the `XOR` / `MUX` / `MAJ` of [`crate::semantics`], promoted to AST
/// nodes.  They are deliberately *not* [`PrimitiveOperator`] variants: see the
/// module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Motif {
    /// `XOR(a, b)` — parity.
    Xor,
    /// `MUX(select, if_true, if_false)` — selection.  Argument order is frozen
    /// to match [`tt_mux`].
    Mux,
    /// `MAJ(a, b, c)` — majority of three, the carry-out of a full adder.
    Maj,
}

impl Motif {
    /// Every motif, in a stable order.
    pub const ALL: [Motif; 3] = [Motif::Xor, Motif::Mux, Motif::Maj];

    /// The name used in serialized hidden programs.
    pub const fn display_name(self) -> &'static str {
        match self {
            Motif::Xor => "XOR",
            Motif::Mux => "MUX",
            Motif::Maj => "MAJ",
        }
    }

    /// Number of arguments the motif takes.
    pub const fn arity(self) -> u32 {
        match self {
            Motif::Xor => 2,
            Motif::Mux | Motif::Maj => 3,
        }
    }

    /// Apply the motif to already-evaluated argument truth tables.
    ///
    /// # Panics
    ///
    /// If `args.len()` does not match [`Motif::arity`].  Every `GenNode` this
    /// module builds is well-formed by construction, so a mismatch is a bug in
    /// a grammar, not bad input.
    pub fn evaluate(self, args: &[TruthTable]) -> TruthTable {
        assert_eq!(
            args.len() as u32,
            self.arity(),
            "{} expects {} arguments",
            self.display_name(),
            self.arity()
        );
        match self {
            Motif::Xor => tt_xor(args[0], args[1]),
            Motif::Mux => tt_mux(args[0], args[1], args[2]),
            Motif::Maj => tt_maj(args[0], args[1], args[2]),
        }
    }

    /// Rewrite one motif application into the base DSL.
    ///
    /// The expansions mirror [`tt_mux`] and [`tt_maj`] exactly, so the lowered
    /// program and the motif program always agree semantically.  Arguments are
    /// duplicated (`XOR` uses each twice, `MAJ` uses each twice); that is fine
    /// because the lowered tree is an audit record, never a search cost.
    pub fn lower(self, args: &[Node]) -> Node {
        assert_eq!(
            args.len() as u32,
            self.arity(),
            "{} expects {} arguments",
            self.display_name(),
            self.arity()
        );
        let not = |n: Node| Node::primitive(PrimitiveOperator::Not, vec![n]);
        let and = |a: Node, b: Node| Node::primitive(PrimitiveOperator::And, vec![a, b]);
        let or = |a: Node, b: Node| Node::primitive(PrimitiveOperator::Or, vec![a, b]);
        match self {
            // a XOR b == (a AND NOT b) OR (NOT a AND b)
            Motif::Xor => or(
                and(args[0].clone(), not(args[1].clone())),
                and(not(args[0].clone()), args[1].clone()),
            ),
            // MUX(s, t, f) == (s AND t) OR (NOT s AND f)
            Motif::Mux => or(
                and(args[0].clone(), args[1].clone()),
                and(not(args[0].clone()), args[2].clone()),
            ),
            // MAJ(a, b, c) == ((a AND b) OR (a AND c)) OR (b AND c)
            Motif::Maj => or(
                or(
                    and(args[0].clone(), args[1].clone()),
                    and(args[0].clone(), args[2].clone()),
                ),
                and(args[1].clone(), args[2].clone()),
            ),
        }
    }
}

/// A hidden generator program: the base DSL plus [`Motif`] applications.
///
/// Structurally parallel to [`Node`], minus `Parameter` (hidden programs are
/// closed) and `AbstractionCall` (the generator knows nothing about learned
/// libraries — rule 2), plus the motifs.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GenNode {
    /// Boolean input `x{index}`, `0 <= index < 4`.
    Variable { index: u32 },
    /// A base-DSL primitive applied to `children`.
    Primitive {
        operator: PrimitiveOperator,
        children: Vec<GenNode>,
    },
    /// A generator-only motif applied to `children`.
    MotifCall {
        motif: Motif,
        children: Vec<GenNode>,
    },
}

impl GenNode {
    /// Construct `x{index}`.
    pub fn variable(index: u32) -> Self {
        GenNode::Variable { index }
    }

    /// Construct `NOT(child)`.  Named `negate` rather than `not` so it is not
    /// mistaken for `std::ops::Not`, which this type deliberately does not
    /// implement (a `GenNode` is a program, not a value).
    pub fn negate(child: GenNode) -> Self {
        GenNode::Primitive {
            operator: PrimitiveOperator::Not,
            children: vec![child],
        }
    }

    /// Construct `AND(left, right)`.
    pub fn and(left: GenNode, right: GenNode) -> Self {
        GenNode::Primitive {
            operator: PrimitiveOperator::And,
            children: vec![left, right],
        }
    }

    /// Construct `OR(left, right)`.
    pub fn or(left: GenNode, right: GenNode) -> Self {
        GenNode::Primitive {
            operator: PrimitiveOperator::Or,
            children: vec![left, right],
        }
    }

    /// Construct a motif application.
    ///
    /// # Panics
    ///
    /// If `children.len()` does not match the motif's arity.
    pub fn motif(motif: Motif, children: Vec<GenNode>) -> Self {
        assert_eq!(
            children.len() as u32,
            motif.arity(),
            "{} expects {} arguments",
            motif.display_name(),
            motif.arity()
        );
        GenNode::MotifCall { motif, children }
    }

    /// Construct `XOR(a, b)`.
    pub fn xor(a: GenNode, b: GenNode) -> Self {
        GenNode::motif(Motif::Xor, vec![a, b])
    }

    /// Construct `MUX(select, if_true, if_false)`.
    pub fn mux(select: GenNode, if_true: GenNode, if_false: GenNode) -> Self {
        GenNode::motif(Motif::Mux, vec![select, if_true, if_false])
    }

    /// Construct `MAJ(a, b, c)`.
    pub fn maj(a: GenNode, b: GenNode, c: GenNode) -> Self {
        GenNode::motif(Motif::Maj, vec![a, b, c])
    }

    /// Direct children (empty for a variable).
    pub fn children(&self) -> &[GenNode] {
        match self {
            GenNode::Variable { .. } => &[],
            GenNode::Primitive { children, .. } | GenNode::MotifCall { children, .. } => children,
        }
    }

    /// Yield every node in the tree in pre-order (self, then children).
    pub fn iter(&self) -> GenNodeIter<'_> {
        GenNodeIter { stack: vec![self] }
    }

    /// Total node count, motifs counted as one node each.
    pub fn size(&self) -> u32 {
        1 + self.children().iter().map(GenNode::size).sum::<u32>()
    }

    /// The exact truth table of this hidden program.
    ///
    /// # Panics
    ///
    /// If a variable index is out of range, which the grammars never produce.
    pub fn truth_table(&self) -> TruthTable {
        match self {
            GenNode::Variable { index } => VARS[*index as usize],
            GenNode::Primitive { operator, children } => {
                let args: Vec<TruthTable> = children.iter().map(GenNode::truth_table).collect();
                match operator {
                    PrimitiveOperator::Not => tt_not(args[0]),
                    PrimitiveOperator::And => tt_and(args[0], args[1]),
                    PrimitiveOperator::Or => tt_or(args[0], args[1]),
                }
            }
            GenNode::MotifCall { motif, children } => {
                let args: Vec<TruthTable> = children.iter().map(GenNode::truth_table).collect();
                motif.evaluate(&args)
            }
        }
    }

    /// Rewrite every motif into the base DSL, yielding a solver-legal [`Node`].
    ///
    /// The result is semantically identical (`lower(g).truth_table == g.truth_table`)
    /// but says nothing about the motif structure — which is exactly why it is
    /// safe to persist alongside a task.
    pub fn lower(&self) -> Node {
        match self {
            GenNode::Variable { index } => Node::variable(*index),
            GenNode::Primitive { operator, children } => {
                Node::primitive(*operator, children.iter().map(GenNode::lower).collect())
            }
            GenNode::MotifCall { motif, children } => {
                let args: Vec<Node> = children.iter().map(GenNode::lower).collect();
                motif.lower(&args)
            }
        }
    }

    /// Every motif family occurring anywhere in the program.
    ///
    /// `MIX` requires at least two; the single-motif regimes require exactly
    /// their own.
    pub fn motif_families(&self) -> BTreeSet<Motif> {
        self.iter()
            .filter_map(|node| match node {
                GenNode::MotifCall { motif, .. } => Some(*motif),
                _ => None,
            })
            .collect()
    }

    /// True iff the root node is a motif application.
    ///
    /// Always false for a generated program: §8.2 forbids the motif from being
    /// the root of the entire hidden program.
    pub fn root_is_motif(&self) -> bool {
        matches!(self, GenNode::MotifCall { .. })
    }

    /// True iff some motif application appears strictly inside the argument
    /// subtree of another motif application.
    ///
    /// This is the structural form of "genuine composition" (§9.6): two motif
    /// families sitting in disjoint branches of an `AND` co-occur but do not
    /// compose.
    pub fn has_nested_motifs(&self) -> bool {
        self.iter().any(|node| match node {
            GenNode::MotifCall { children, .. } => children
                .iter()
                .any(|child| child.iter().any(GenNode::root_is_motif)),
            _ => false,
        })
    }

    /// Serialize to the [`crate::ast::to_text`] grammar extended with motifs.
    ///
    /// Motif calls render as `XOR(a, b)` / `MUX(s, t, f)` / `MAJ(a, b, c)`,
    /// which is deliberately *not* parseable by [`crate::ast::parse`]: a hidden
    /// program must never round-trip into a solver AST by accident.
    pub fn to_text(&self) -> String {
        match self {
            GenNode::Variable { index } => format!("x{index}"),
            GenNode::Primitive { operator, children } => {
                format!("{}({})", operator.display_name(), join(children))
            }
            GenNode::MotifCall { motif, children } => {
                format!("{}({})", motif.display_name(), join(children))
            }
        }
    }
}

fn join(children: &[GenNode]) -> String {
    children
        .iter()
        .map(GenNode::to_text)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Pre-order iterator over a [`GenNode`] tree.
pub struct GenNodeIter<'a> {
    stack: Vec<&'a GenNode>,
}

impl<'a> Iterator for GenNodeIter<'a> {
    type Item = &'a GenNode;

    fn next(&mut self) -> Option<Self::Item> {
        let node = self.stack.pop()?;
        // Push in reverse so children are visited left to right.
        self.stack.extend(node.children().iter().rev());
        Some(node)
    }
}

// ---------------------------------------------------------------------------
// 8.2  Regimes
// ---------------------------------------------------------------------------

/// A structured task regime (§8.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Regime {
    /// Parity-like: internal `XOR` and nested parity.
    P,
    /// Selection-like: internal `MUX`.
    S,
    /// Threshold-like: internal `MAJ` / carry-like structure.
    T,
    /// The return of the parity regime: the `P` grammar, fresh draws, disjoint
    /// targets.  Distinct from [`Regime::P`] so audit records stay separable
    /// (§9.5) even though the grammar is identical.
    PReturn,
    /// Composition: at least two motif families genuinely nested.
    Mix,
}

impl Regime {
    /// Every regime, in curriculum order (§8.5).
    pub const ALL: [Regime; 5] = [
        Regime::P,
        Regime::S,
        Regime::T,
        Regime::PReturn,
        Regime::Mix,
    ];

    /// The label written into benchmark manifests.
    pub const fn label(self) -> &'static str {
        match self {
            Regime::P => "P",
            Regime::S => "S",
            Regime::T => "T",
            Regime::PReturn => "P'",
            Regime::Mix => "MIX",
        }
    }

    /// Look up a regime by its manifest label.
    pub fn from_label(label: &str) -> Option<Self> {
        Regime::ALL.into_iter().find(|r| r.label() == label)
    }

    /// The grammar this regime draws from.  `P′` shares `P`'s grammar exactly;
    /// only the seed and the claimed set differ.
    const fn grammar(self) -> Regime {
        match self {
            Regime::PReturn => Regime::P,
            other => other,
        }
    }
}

// ---------------------------------------------------------------------------
// Grammar shape
// ---------------------------------------------------------------------------

/// Tunable shape parameters shared by every regime grammar.
///
/// These are frozen alongside a benchmark manifest: changing one changes every
/// pool drawn from a given seed.  The defaults keep hidden programs small enough
/// that their targets land in reachable base-complexity bins while still varying
/// the material surrounding the motif (§9.2–9.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GrammarParams {
    /// Maximum depth of a base-DSL subexpression used as a motif argument.
    pub motif_arg_depth: u32,
    /// Maximum depth of a base-DSL subexpression used as a wrapper operand.
    pub wrapper_arg_depth: u32,
    /// Number of extra wrappers above the mandatory one, drawn from
    /// `0..=extra_wrappers`.
    pub extra_wrappers: u32,
    /// Probability numerator, out of [`GrammarParams::negation_denominator`],
    /// that a leaf is negated.
    pub negation_numerator: u64,
    /// Denominator of the leaf-negation probability.
    pub negation_denominator: u64,
}

impl Default for GrammarParams {
    fn default() -> Self {
        Self {
            motif_arg_depth: 1,
            wrapper_arg_depth: 1,
            extra_wrappers: 1,
            negation_numerator: 1,
            negation_denominator: 4,
        }
    }
}

// ---------------------------------------------------------------------------
// 8.2 / 9.7  Target constraints
// ---------------------------------------------------------------------------

/// Smallest number of inputs a target must depend on essentially (§8.2).
///
/// Four is preferred and the grammars are biased toward it (see [`VarCycle`]),
/// but requiring it outright would throw away most of the reachable target set
/// in every regime.
pub const MIN_ESSENTIAL_INPUTS: u32 = 3;

/// Flip input `variable` in every assignment, permuting the truth table.
///
/// `VARS[variable]` is exactly the mask of assignment indices in which that
/// input is set, and the index distance between an assignment and its flip is
/// the corresponding stride — so the permutation is two masked shifts.
fn flip_input(truth_table: TruthTable, variable: u32) -> TruthTable {
    let mask = VARS[variable as usize];
    let stride = 1u32 << (NUM_INPUTS - 1 - variable);
    ((truth_table & !mask) << stride) | ((truth_table & mask) >> stride)
}

/// The essential-input mask of `truth_table`: bit `k` is set iff `x{k}` is
/// essential (§9.7).
///
/// An input is *essential* when flipping it changes the output on at least one
/// assignment.  This is semantic, not syntactic: a program may mention `x2`
/// everywhere and still not depend on it.
pub fn essential_inputs(truth_table: TruthTable) -> u8 {
    let mut mask = 0u8;
    for variable in 0..NUM_INPUTS {
        if flip_input(truth_table, variable) != truth_table {
            mask |= 1 << variable;
        }
    }
    mask
}

/// Number of inputs `truth_table` depends on essentially.
pub fn essential_input_count(truth_table: TruthTable) -> u32 {
    essential_inputs(truth_table).count_ones()
}

/// True for the two constant functions.
pub fn is_constant(truth_table: TruthTable) -> bool {
    truth_table == 0 || truth_table == TruthTable::MAX
}

/// True for `x{k}` and `NOT x{k}`.
pub fn is_projection(truth_table: TruthTable) -> bool {
    VARS.iter()
        .any(|&v| truth_table == v || truth_table == tt_not(v))
}

/// Every truth table equal to a motif applied directly to distinct input
/// literals — the "bare XOR / MUX / MAJ and their simple input permutations" of
/// §8.2.
///
/// Arguments range over literals (`x{k}` and `NOT x{k}`) rather than plain
/// variables, which is both closer to "simple permutation" and, usefully,
/// closed under complement: `NOT MAJ(a,b,c) == MAJ(NOT a, NOT b, NOT c)`,
/// `NOT MUX(s,t,f) == MUX(s, NOT t, NOT f)`, `NOT XOR(a,b) == XOR(NOT a, b)`.
/// So excluding this set excludes the negated forms too, without a second rule.
///
/// Arguments are required to be *distinct* variables: a motif with a repeated
/// argument degenerates into something the base language expresses cheaply, and
/// the complexity-bin gate is the right filter for those.
fn excluded_motif_targets() -> &'static BTreeSet<TruthTable> {
    static EXCLUDED: OnceLock<BTreeSet<TruthTable>> = OnceLock::new();
    EXCLUDED.get_or_init(|| {
        let literals = |variable: u32| {
            let v = VARS[variable as usize];
            [v, tt_not(v)]
        };
        let mut excluded = BTreeSet::new();
        for motif in Motif::ALL {
            let arity = motif.arity();
            for variables in distinct_variable_tuples(arity) {
                // Every literal polarity for every argument position.
                for polarity in 0..(1u32 << arity) {
                    let args: Vec<TruthTable> = variables
                        .iter()
                        .enumerate()
                        .map(|(position, &variable)| {
                            literals(variable)[((polarity >> position) & 1) as usize]
                        })
                        .collect();
                    excluded.insert(motif.evaluate(&args));
                }
            }
        }
        excluded
    })
}

/// Every ordered tuple of `arity` distinct variable indices from `x0..x3`.
fn distinct_variable_tuples(arity: u32) -> Vec<Vec<u32>> {
    let mut tuples = vec![Vec::new()];
    for _ in 0..arity {
        let mut extended = Vec::new();
        for prefix in &tuples {
            for variable in 0..NUM_INPUTS {
                if prefix.contains(&variable) {
                    continue;
                }
                let mut tuple = prefix.clone();
                tuple.push(variable);
                extended.push(tuple);
            }
        }
        tuples = extended;
    }
    tuples
}

/// True iff `truth_table` *is* a bare motif over distinct input literals.
pub fn is_excluded_motif_form(truth_table: TruthTable) -> bool {
    excluded_motif_targets().contains(&truth_table)
}

/// Contiguous base-complexity bins, chosen from the pilot pools (§8.4, §10.1).
///
/// Boundaries are deliberately *not* hard-coded: §8.4 forbids choosing them
/// before the exact four-input cost distribution has been inspected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComplexityBins {
    ranges: Vec<(u32, u32)>,
}

impl ComplexityBins {
    /// Build bins from inclusive `(low, high)` cost ranges.
    ///
    /// # Errors
    ///
    /// [`TaskGenError::InvalidBins`] if the list is empty, a range is inverted,
    /// or two ranges overlap — an overlap would make "which bin is this target
    /// in" ambiguous, and §8.4 requires per-bin count matching across regimes.
    pub fn new(ranges: impl IntoIterator<Item = (u32, u32)>) -> Result<Self, TaskGenError> {
        let mut ranges: Vec<(u32, u32)> = ranges.into_iter().collect();
        if ranges.is_empty() {
            return Err(TaskGenError::InvalidBins {
                message: "at least one complexity bin is required".to_owned(),
            });
        }
        for &(low, high) in &ranges {
            if low > high {
                return Err(TaskGenError::InvalidBins {
                    message: format!("bin ({low}, {high}) is inverted"),
                });
            }
        }
        ranges.sort_unstable();
        for window in ranges.windows(2) {
            let (previous, next) = (window[0], window[1]);
            if next.0 <= previous.1 {
                return Err(TaskGenError::InvalidBins {
                    message: format!(
                        "bins ({}, {}) and ({}, {}) overlap",
                        previous.0, previous.1, next.0, next.1
                    ),
                });
            }
        }
        Ok(Self { ranges })
    }

    /// The bins, sorted by lower bound.
    pub fn ranges(&self) -> &[(u32, u32)] {
        &self.ranges
    }

    /// The index of the bin containing `cost`, if any.
    pub fn bin_of(&self, cost: u32) -> Option<usize> {
        self.ranges
            .iter()
            .position(|&(low, high)| low <= cost && cost <= high)
    }

    /// True iff `cost` falls in some bin.
    pub fn contains(&self, cost: u32) -> bool {
        self.bin_of(cost).is_some()
    }
}

/// Why a candidate target was rejected (§9.7, §9.8).
///
/// The variants carry the values that motivated the rejection so an audit can
/// reconstruct the decision without re-running the filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rejection {
    /// The named motif was the root of the hidden program.
    RootMotif,
    /// The truth table was already claimed.
    Duplicate,
    /// The target is constant.
    TrivialConstant,
    /// The target is `x{k}` or its negation.
    TrivialProjection,
    /// The target *is* a bare motif over distinct input literals.
    ExcludedMotifForm,
    /// The target depends essentially on too few inputs.
    InsufficientDependence { essential_inputs: u8 },
    /// The target's exact base minimal cost falls outside every selected bin.
    WrongComplexity { base_mincost: u32 },
}

impl Rejection {
    /// The stable label recorded in rejection tallies and manifests (§9.8).
    pub const fn label(&self) -> &'static str {
        match self {
            Rejection::RootMotif => "root_motif",
            Rejection::Duplicate => "duplicate",
            Rejection::TrivialConstant => "trivial_constant",
            Rejection::TrivialProjection => "trivial_projection",
            Rejection::ExcludedMotifForm => "excluded_semantic_form",
            Rejection::InsufficientDependence { .. } => "insufficient_dependence",
            Rejection::WrongComplexity { .. } => "wrong_complexity",
        }
    }

    /// Every label a tally can contain, in a stable order.
    pub const ALL_LABELS: [&'static str; 7] = [
        "root_motif",
        "duplicate",
        "trivial_constant",
        "trivial_projection",
        "excluded_semantic_form",
        "insufficient_dependence",
        "wrong_complexity",
    ];
}

/// The exact base-complexity gate: a `base_mincost` table plus the chosen bins.
#[derive(Debug, Clone, Copy)]
pub struct ComplexityGate<'a> {
    mincost: &'a [u32],
    bins: &'a ComplexityBins,
}

impl<'a> ComplexityGate<'a> {
    /// Build a gate over a full `base_mincost` table
    /// ([`crate::mincost::BaseComplexityTables::mincost`]).
    ///
    /// # Errors
    ///
    /// [`TaskGenError::MincostTableSize`] unless the table covers the whole
    /// 16-bit universe — a short table would silently accept targets whose cost
    /// was never computed.
    pub fn new(mincost: &'a [u32], bins: &'a ComplexityBins) -> Result<Self, TaskGenError> {
        let expected = 1usize << (1u32 << NUM_INPUTS);
        if mincost.len() != expected {
            return Err(TaskGenError::MincostTableSize {
                expected,
                got: mincost.len(),
            });
        }
        Ok(Self { mincost, bins })
    }

    /// The exact base minimal cost of `truth_table`.
    pub fn base_mincost(&self, truth_table: TruthTable) -> u32 {
        self.mincost[truth_table as usize]
    }
}

/// The full set of generator constraints (§8.2), as a rejection filter.
///
/// Every check is a veto: a candidate is accepted only if all of them pass.
/// Duplicate rejection is *not* here — it belongs to whatever owns the claimed
/// set, which is [`Generator`]; a stateless filter cannot answer it and a filter
/// with its own private seen-set would be a second, disagreeing source of truth.
#[derive(Debug, Clone, Copy, Default)]
pub struct TargetFilter<'a> {
    complexity: Option<ComplexityGate<'a>>,
}

impl<'a> TargetFilter<'a> {
    /// Every constraint except the complexity bins.
    ///
    /// This is not a convenience shortcut: the bins are chosen by inspecting the
    /// cost distribution of the *pilot pools* (§8.4/§10.1), so the first pools
    /// ever generated necessarily run without them.
    pub fn semantic() -> Self {
        Self { complexity: None }
    }

    /// Every constraint, including the base-complexity bin gate.
    pub fn with_complexity(gate: ComplexityGate<'a>) -> Self {
        Self {
            complexity: Some(gate),
        }
    }

    /// The complexity gate, if this filter has one.
    pub fn complexity(&self) -> Option<&ComplexityGate<'a>> {
        self.complexity.as_ref()
    }

    /// Check one candidate hidden program against every constraint.
    ///
    /// Checks run cheapest-and-most-specific first, so the recorded reason is
    /// the most informative one when several apply: a bare `XOR` fails both
    /// [`Rejection::ExcludedMotifForm`] and [`Rejection::InsufficientDependence`],
    /// and "it is a bare motif" is what an audit wants to see.
    pub fn check(&self, program: &GenNode) -> Result<TruthTable, Rejection> {
        if program.root_is_motif() {
            return Err(Rejection::RootMotif);
        }
        let truth_table = program.truth_table();
        self.check_target(truth_table)?;
        Ok(truth_table)
    }

    /// The semantic subset of [`TargetFilter::check`], on a bare truth table.
    ///
    /// Exposed because the `RANDOM` control (§8.3) samples targets directly and
    /// has no hidden program to check the root of.
    pub fn check_target(&self, truth_table: TruthTable) -> Result<(), Rejection> {
        if is_constant(truth_table) {
            return Err(Rejection::TrivialConstant);
        }
        if is_projection(truth_table) {
            return Err(Rejection::TrivialProjection);
        }
        if is_excluded_motif_form(truth_table) {
            return Err(Rejection::ExcludedMotifForm);
        }
        let essential = essential_inputs(truth_table);
        if essential.count_ones() < MIN_ESSENTIAL_INPUTS {
            return Err(Rejection::InsufficientDependence {
                essential_inputs: essential,
            });
        }
        if let Some(gate) = &self.complexity {
            let cost = gate.base_mincost(truth_table);
            if !gate.bins.contains(cost) {
                return Err(Rejection::WrongComplexity { base_mincost: cost });
            }
        }
        Ok(())
    }
}

/// Accepted and rejected draw counts, by reason (§9.8, §9.9).
///
/// Recorded alongside a pool so the acceptance rate is a reported number rather
/// than something reconstructed later from pool sizes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RejectionTally {
    accepted: u64,
    counts: BTreeMap<&'static str, u64>,
}

impl RejectionTally {
    /// Count one accepted draw.
    pub fn record_accepted(&mut self) {
        self.accepted += 1;
    }

    /// Count one rejected draw.
    pub fn record_rejected(&mut self, rejection: &Rejection) {
        *self.counts.entry(rejection.label()).or_insert(0) += 1;
    }

    /// Number of accepted draws.
    pub fn accepted(&self) -> u64 {
        self.accepted
    }

    /// Number of rejected draws.
    pub fn rejected(&self) -> u64 {
        self.counts.values().sum()
    }

    /// Rejections for one label (see [`Rejection::ALL_LABELS`]).
    pub fn count(&self, label: &str) -> u64 {
        self.counts.get(label).copied().unwrap_or(0)
    }

    /// Every non-zero rejection count, keyed by label.
    pub fn counts(&self) -> &BTreeMap<&'static str, u64> {
        &self.counts
    }

    /// Accepted draws as a fraction of all draws; `None` before the first draw.
    pub fn acceptance_rate(&self) -> Option<f64> {
        let total = self.accepted + self.rejected();
        (total > 0).then(|| self.accepted as f64 / total as f64)
    }
}

/// Maximum re-draws before a generator gives up on finding an unclaimed target.
///
/// Reached only when a grammar's reachable target set is nearly exhausted, which
/// is a real signal (the pool cannot be filled) rather than a transient failure —
/// hence an error rather than a longer loop.
pub const MAX_DRAW_ATTEMPTS: u32 = 512;

/// One hidden program together with the target it defines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedTarget {
    /// The regime that drew it (`P′` stays distinguishable from `P`).
    pub regime: Regime,
    /// The exact 16-bit target.
    pub truth_table: TruthTable,
    /// The hidden program, motifs intact.  **Audit only** — never an input to
    /// synthesis or library selection (rule 2).
    pub program: GenNode,
}

impl GeneratedTarget {
    /// The hidden program rewritten into the base DSL.
    pub fn lowered_program(&self) -> Node {
        self.program.lower()
    }
}

/// A seeded, reproducible generator for one regime.
///
/// Owns its [`Rng`] and the set of truth tables it has already emitted, so a
/// pool is a pure function of `(regime, seed, params, initial claimed set)`.
#[derive(Debug, Clone)]
pub struct Generator {
    regime: Regime,
    params: GrammarParams,
    rng: Rng,
    claimed: BTreeSet<TruthTable>,
    vars: VarCycle,
    rejections: RejectionTally,
}

impl Generator {
    /// A generator for `regime`, drawing from `rng`, claiming nothing yet.
    pub fn new(regime: Regime, rng: Rng) -> Self {
        Self::with_params(regime, rng, GrammarParams::default())
    }

    /// [`Generator::new`] with explicit grammar shape.
    pub fn with_params(regime: Regime, rng: Rng, params: GrammarParams) -> Self {
        Self::excluding(regime, rng, params, BTreeSet::new())
    }

    /// A generator that will never emit a target in `claimed`.
    ///
    /// This is how `P′` is built (§9.5): hand it the `P` block's targets and the
    /// disjointness holds for every draw, by construction. A later filter pass
    /// over two finished pools would be a different thing — it could not tell
    /// which block should keep a colliding target, and it would silently shrink
    /// one block below its required size.
    pub fn excluding(
        regime: Regime,
        mut rng: Rng,
        params: GrammarParams,
        claimed: BTreeSet<TruthTable>,
    ) -> Self {
        let vars = VarCycle::new(&mut rng);
        Self {
            regime,
            params,
            rng,
            claimed,
            vars,
            rejections: RejectionTally::default(),
        }
    }

    /// The regime this generator draws for.
    pub fn regime(&self) -> Regime {
        self.regime
    }

    /// Every truth table claimed so far, including any it started with.
    pub fn claimed(&self) -> &BTreeSet<TruthTable> {
        &self.claimed
    }

    /// Draw one hidden program whose target is not yet claimed, and claim it.
    ///
    /// Re-draws on a collision rather than mutating a colliding program: a
    /// perturbed program is no longer a sample from the grammar, and the whole
    /// point of the pool is that it *is* one.
    ///
    /// # Errors
    ///
    /// [`TaskGenError::Exhausted`] after [`MAX_DRAW_ATTEMPTS`] collisions.
    pub fn draw(&mut self) -> Result<GeneratedTarget, TaskGenError> {
        for _ in 0..MAX_DRAW_ATTEMPTS {
            let program = self.draw_program();
            let truth_table = program.truth_table();
            if self.claimed.insert(truth_table) {
                return Ok(GeneratedTarget {
                    regime: self.regime,
                    truth_table,
                    program,
                });
            }
        }
        Err(TaskGenError::Exhausted {
            regime: self.regime.label(),
            attempts: MAX_DRAW_ATTEMPTS,
            claimed: self.claimed.len(),
        })
    }

    /// Draw `count` distinct targets.
    pub fn draw_many(&mut self, count: usize) -> Result<Vec<GeneratedTarget>, TaskGenError> {
        (0..count).map(|_| self.draw()).collect()
    }

    /// Draw one target that satisfies every constraint in `filter` and is not
    /// already claimed, tallying the reason for each rejected draw (§8.2).
    ///
    /// Rejected candidates are discarded, never repaired: nudging a program
    /// until it passes would sample from the filter rather than from the
    /// grammar, and the whole claim of a structured regime is that its targets
    /// *are* grammar samples.
    ///
    /// # Errors
    ///
    /// [`TaskGenError::Exhausted`] after [`MAX_DRAW_ATTEMPTS`] rejections.
    /// Under a narrow complexity gate this is a routine signal that the bins do
    /// not fit the regime, not a transient failure — hence an error rather than
    /// a longer loop.
    pub fn draw_accepted(
        &mut self,
        filter: &TargetFilter<'_>,
    ) -> Result<GeneratedTarget, TaskGenError> {
        self.draw_accepted_within(filter, MAX_DRAW_ATTEMPTS)
    }

    /// [`Generator::draw_accepted`] with a caller-supplied attempt budget.
    ///
    /// A pool builder filling per-bin quotas has its own global budget and must
    /// not have it silently overridden by this module's default.
    pub fn draw_accepted_within(
        &mut self,
        filter: &TargetFilter<'_>,
        max_attempts: u32,
    ) -> Result<GeneratedTarget, TaskGenError> {
        for _ in 0..max_attempts {
            let program = self.draw_program();
            let truth_table = match filter.check(&program) {
                Ok(truth_table) => truth_table,
                Err(rejection) => {
                    self.rejections.record_rejected(&rejection);
                    continue;
                }
            };
            if !self.claimed.insert(truth_table) {
                self.rejections.record_rejected(&Rejection::Duplicate);
                continue;
            }
            self.rejections.record_accepted();
            return Ok(GeneratedTarget {
                regime: self.regime,
                truth_table,
                program,
            });
        }
        Err(TaskGenError::Exhausted {
            regime: self.regime.label(),
            attempts: max_attempts,
            claimed: self.claimed.len(),
        })
    }

    /// Draw `count` distinct accepted targets.
    pub fn draw_many_accepted(
        &mut self,
        count: usize,
        filter: &TargetFilter<'_>,
    ) -> Result<Vec<GeneratedTarget>, TaskGenError> {
        (0..count).map(|_| self.draw_accepted(filter)).collect()
    }

    /// Accepted and rejected draw counts accumulated by
    /// [`Generator::draw_accepted`] (§9.9).  Unfiltered [`Generator::draw`]
    /// does not contribute.
    pub fn rejections(&self) -> &RejectionTally {
        &self.rejections
    }

    /// Draw one hidden program from the grammar, without deduplication.
    ///
    /// Exposed for grammar-level tests and for callers that do their own
    /// bookkeeping; [`Generator::draw`] is what a pool builder wants.
    pub fn draw_program(&mut self) -> GenNode {
        let core = match self.regime.grammar() {
            Regime::P => self.parity_core(),
            Regime::S => self.selection_core(),
            Regime::T => self.threshold_core(),
            Regime::Mix => self.mixed_core(),
            // `grammar()` maps PReturn to P; no other regime can appear here.
            Regime::PReturn => unreachable!("PReturn delegates to the P grammar"),
        };
        self.wrap(core)
    }

    // -- 9.2  parity-like --------------------------------------------------

    /// `XOR(a, b)` or one of the two nestings of a three-way parity.
    fn parity_core(&mut self) -> GenNode {
        let depth = self.params.motif_arg_depth;
        match self.rng.next_below(3) {
            0 => {
                let a = self.base_expr(depth);
                let b = self.base_expr(depth);
                GenNode::xor(a, b)
            }
            1 => {
                let a = self.base_expr(depth);
                let b = self.base_expr(depth);
                let c = self.base_expr(depth);
                GenNode::xor(GenNode::xor(a, b), c)
            }
            _ => {
                let a = self.base_expr(depth);
                let b = self.base_expr(depth);
                let c = self.base_expr(depth);
                GenNode::xor(a, GenNode::xor(b, c))
            }
        }
    }

    // -- 9.3  selection-like -----------------------------------------------

    /// `MUX(s, a, b)`, or a `MUX` nested in one of its own branches.
    ///
    /// Selectors are drawn from the same base grammar as the branches, so the
    /// selector is not always a bare variable — §9.3 asks for varied selector
    /// and branch subexpressions.
    fn selection_core(&mut self) -> GenNode {
        let depth = self.params.motif_arg_depth;
        match self.rng.next_below(3) {
            0 => {
                let s = self.base_expr(depth);
                let a = self.base_expr(depth);
                let b = self.base_expr(depth);
                GenNode::mux(s, a, b)
            }
            1 => {
                let s = self.base_expr(depth);
                let inner_s = self.base_expr(depth);
                let a = self.base_expr(depth);
                let b = self.base_expr(depth);
                let c = self.base_expr(depth);
                GenNode::mux(s, GenNode::mux(inner_s, a, b), c)
            }
            _ => {
                let s = self.base_expr(depth);
                let a = self.base_expr(depth);
                let inner_s = self.base_expr(depth);
                let b = self.base_expr(depth);
                let c = self.base_expr(depth);
                GenNode::mux(s, a, GenNode::mux(inner_s, b, c))
            }
        }
    }

    // -- 9.4  threshold-like -----------------------------------------------

    /// `MAJ(a, b, c)` or a nested majority.
    ///
    /// A full adder's carry-out *is* `MAJ`, so the nested forms are the
    /// "carry-like" structure of §8.2 rather than a separate template.
    fn threshold_core(&mut self) -> GenNode {
        let depth = self.params.motif_arg_depth;
        match self.rng.next_below(3) {
            0 => {
                let a = self.base_expr(depth);
                let b = self.base_expr(depth);
                let c = self.base_expr(depth);
                GenNode::maj(a, b, c)
            }
            1 => {
                let a = self.base_expr(depth);
                let b = self.base_expr(depth);
                let c = self.base_expr(depth);
                let d = self.base_expr(depth);
                let e = self.base_expr(depth);
                GenNode::maj(GenNode::maj(a, b, c), d, e)
            }
            _ => {
                let a = self.base_expr(depth);
                let b = self.base_expr(depth);
                let c = self.base_expr(depth);
                let d = self.base_expr(depth);
                let e = self.base_expr(depth);
                GenNode::maj(a, b, GenNode::maj(c, d, e))
            }
        }
    }

    // -- 9.6  composition --------------------------------------------------

    /// Two motif families, one strictly inside the other's argument.
    ///
    /// Every variant nests, so [`GenNode::has_nested_motifs`] holds and the
    /// families cannot be separated by a rewrite that only touches one branch.
    fn mixed_core(&mut self) -> GenNode {
        let depth = self.params.motif_arg_depth;
        match self.rng.next_below(5) {
            // MUX with a parity-bearing branch.
            0 => {
                let s = self.base_expr(depth);
                let a = self.base_expr(depth);
                let b = self.base_expr(depth);
                let c = self.base_expr(depth);
                GenNode::mux(s, GenNode::xor(a, b), c)
            }
            // MUX with a majority-bearing branch.
            1 => {
                let s = self.base_expr(depth);
                let a = self.base_expr(depth);
                let b = self.base_expr(depth);
                let c = self.base_expr(depth);
                let d = self.base_expr(depth);
                GenNode::mux(s, GenNode::maj(a, b, c), d)
            }
            // Parity over a threshold-like subexpression.
            2 => {
                let a = self.base_expr(depth);
                let b = self.base_expr(depth);
                let c = self.base_expr(depth);
                let d = self.base_expr(depth);
                GenNode::xor(GenNode::maj(a, b, c), d)
            }
            // Majority containing a parity-bearing input.
            3 => {
                let a = self.base_expr(depth);
                let b = self.base_expr(depth);
                let c = self.base_expr(depth);
                let d = self.base_expr(depth);
                GenNode::maj(GenNode::xor(a, b), c, d)
            }
            // All three families: selection over parity and majority.
            _ => {
                let s = self.base_expr(depth);
                let a = self.base_expr(depth);
                let b = self.base_expr(depth);
                let c = self.base_expr(depth);
                let d = self.base_expr(depth);
                let e = self.base_expr(depth);
                GenNode::mux(s, GenNode::xor(a, b), GenNode::maj(c, d, e))
            }
        }
    }

    // -- shared shape ------------------------------------------------------

    /// Wrap `core` in base-DSL operations so the motif is never the root.
    ///
    /// The first wrapper is always binary: a lone `NOT` would leave the program
    /// a trivial variant of the bare motif, which §8.2 excludes as a target.
    /// Further wrappers may be `NOT`.
    fn wrap(&mut self, core: GenNode) -> GenNode {
        let mut node = self.binary_wrap(core);
        let extra = self.rng.next_below(self.params.extra_wrappers as u64 + 1);
        for _ in 0..extra {
            node = if self.rng.next_below(3) == 0 {
                GenNode::negate(node)
            } else {
                self.binary_wrap(node)
            };
        }
        node
    }

    /// Combine `node` with a fresh base expression under `AND` or `OR`, on a
    /// randomly chosen side (the motif must not always sit on the left, or the
    /// grammar's output is structurally recognizable without evaluating it).
    fn binary_wrap(&mut self, node: GenNode) -> GenNode {
        let other = self.base_expr(self.params.wrapper_arg_depth);
        let use_and = self.rng.next_below(2) == 0;
        let node_on_left = self.rng.next_below(2) == 0;
        let (left, right) = if node_on_left {
            (node, other)
        } else {
            (other, node)
        };
        if use_and {
            GenNode::and(left, right)
        } else {
            GenNode::or(left, right)
        }
    }

    /// A random base-DSL expression of depth at most `depth`.
    fn base_expr(&mut self, depth: u32) -> GenNode {
        if depth == 0 {
            return self.leaf();
        }
        match self.rng.next_below(4) {
            0 => self.leaf(),
            1 => GenNode::negate(self.base_expr(depth - 1)),
            2 => {
                let left = self.base_expr(depth - 1);
                let right = self.base_expr(depth - 1);
                GenNode::and(left, right)
            }
            _ => {
                let left = self.base_expr(depth - 1);
                let right = self.base_expr(depth - 1);
                GenNode::or(left, right)
            }
        }
    }

    /// A variable, negated with probability `negation_numerator/denominator`.
    fn leaf(&mut self) -> GenNode {
        let variable = GenNode::variable(self.vars.next_var(&mut self.rng));
        if self.rng.next_below(self.params.negation_denominator) < self.params.negation_numerator {
            GenNode::negate(variable)
        } else {
            variable
        }
    }
}

/// A cycling source of variable indices.
///
/// Drawing variables uniformly and independently would leave a large fraction of
/// small programs ignoring an input entirely, and §8.2 requires essential
/// dependence on at least three of the four inputs and prefers all four.
/// Walking a shuffled permutation makes the first four leaves of a program cover
/// every input, which biases the grammar toward acceptance without ever
/// *guaranteeing* it — dependence is semantic and still has to be checked
/// (§9.7).
#[derive(Debug, Clone, PartialEq, Eq)]
struct VarCycle {
    order: [u32; NUM_INPUTS as usize],
    position: usize,
}

impl VarCycle {
    fn new(rng: &mut Rng) -> Self {
        let mut order = [0, 1, 2, 3];
        rng.shuffle(&mut order);
        Self { order, position: 0 }
    }

    fn next_var(&mut self, rng: &mut Rng) -> u32 {
        let variable = self.order[self.position];
        self.position += 1;
        if self.position == self.order.len() {
            self.position = 0;
            rng.shuffle(&mut self.order);
        }
        variable
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{Library, evaluate_truth_table, validate_node};
    use crate::rng::Stream;
    use crate::semantics::{X0, X1, X2, X3};

    fn generator(regime: Regime) -> Generator {
        Generator::new(
            regime,
            Rng::for_stream(20_260_720, Stream::BenchmarkGeneration),
        )
    }

    #[test]
    fn motifs_evaluate_like_the_semantics_layer() {
        assert_eq!(Motif::Xor.evaluate(&[X0, X1]), tt_xor(X0, X1));
        assert_eq!(Motif::Mux.evaluate(&[X0, X1, X2]), tt_mux(X0, X1, X2));
        assert_eq!(Motif::Maj.evaluate(&[X1, X2, X3]), tt_maj(X1, X2, X3));
    }

    #[test]
    fn lowering_preserves_semantics_for_every_motif() {
        let leaves = [
            GenNode::variable(0),
            GenNode::negate(GenNode::variable(1)),
            GenNode::and(GenNode::variable(2), GenNode::variable(3)),
        ];
        for motif in Motif::ALL {
            let children: Vec<GenNode> = (0..motif.arity())
                .map(|i| leaves[i as usize % leaves.len()].clone())
                .collect();
            let node = GenNode::motif(motif, children);
            let lowered = node.lower();
            assert_eq!(
                evaluate_truth_table(&lowered, &Library::new(), &[]).unwrap(),
                node.truth_table(),
                "{} lowered incorrectly",
                motif.display_name()
            );
        }
    }

    #[test]
    fn lowered_programs_are_valid_base_dsl() {
        let library = Library::new();
        for regime in Regime::ALL {
            let mut drawer = generator(regime);
            for _ in 0..64 {
                let target = drawer.draw().unwrap();
                let lowered = target.lowered_program();
                validate_node(&lowered, &library, None).unwrap();
                // No motif survives lowering: the solver never sees one.
                assert_eq!(
                    evaluate_truth_table(&lowered, &library, &[]).unwrap(),
                    target.truth_table
                );
            }
        }
    }

    #[test]
    fn a_motif_is_never_the_root_of_a_hidden_program() {
        for regime in Regime::ALL {
            let mut drawer = generator(regime);
            for _ in 0..256 {
                let program = drawer.draw_program();
                assert!(
                    !program.root_is_motif(),
                    "{} produced a bare motif root: {}",
                    regime.label(),
                    program.to_text()
                );
            }
        }
    }

    #[test]
    fn each_regime_uses_its_own_motif_family() {
        let expected = [
            (Regime::P, Motif::Xor),
            (Regime::S, Motif::Mux),
            (Regime::T, Motif::Maj),
            (Regime::PReturn, Motif::Xor),
        ];
        for (regime, motif) in expected {
            let mut drawer = generator(regime);
            for _ in 0..128 {
                let families = drawer.draw_program().motif_families();
                assert_eq!(
                    families,
                    BTreeSet::from([motif]),
                    "{} drew the wrong motif families",
                    regime.label()
                );
            }
        }
    }

    #[test]
    fn mix_composes_at_least_two_families() {
        let mut drawer = generator(Regime::Mix);
        for _ in 0..256 {
            let program = drawer.draw_program();
            assert!(
                program.motif_families().len() >= 2,
                "MIX drew a single-family program: {}",
                program.to_text()
            );
            assert!(
                program.has_nested_motifs(),
                "MIX motifs merely co-occur: {}",
                program.to_text()
            );
        }
    }

    #[test]
    fn a_generator_is_reproducible_from_its_seed() {
        for regime in Regime::ALL {
            let first = generator(regime).draw_many(64).unwrap();
            let second = generator(regime).draw_many(64).unwrap();
            assert_eq!(first, second, "{} is not reproducible", regime.label());
        }
    }

    #[test]
    fn different_seeds_produce_different_pools() {
        let mut left = Generator::new(Regime::P, Rng::from_seed(1));
        let mut right = Generator::new(Regime::P, Rng::from_seed(2));
        assert_ne!(
            left.draw_many(32).unwrap(),
            right.draw_many(32).unwrap(),
            "two seeds produced identical parity pools"
        );
    }

    #[test]
    fn a_pool_never_repeats_a_target() {
        for regime in Regime::ALL {
            let mut drawer = generator(regime);
            let pool = drawer.draw_many(128).unwrap();
            let distinct: BTreeSet<TruthTable> = pool.iter().map(|t| t.truth_table).collect();
            assert_eq!(
                distinct.len(),
                pool.len(),
                "{} repeated a target",
                regime.label()
            );
        }
    }

    #[test]
    fn p_return_is_disjoint_from_the_p_block_by_construction() {
        let mut p = generator(Regime::P);
        let p_block = p.draw_many(128).unwrap();
        let p_targets: BTreeSet<TruthTable> = p_block.iter().map(|t| t.truth_table).collect();

        // A different seed *and* the P block's claimed set: fresh draws, and no
        // possibility of a collision surviving to the manifest.
        let mut p_return = Generator::excluding(
            Regime::PReturn,
            Rng::from_purpose(20_260_720, "benchmark_generation/p_return"),
            GrammarParams::default(),
            p_targets.clone(),
        );
        let return_block = p_return.draw_many(128).unwrap();

        for target in &return_block {
            assert!(
                !p_targets.contains(&target.truth_table),
                "P' repeated a P target: {:#06X}",
                target.truth_table
            );
            assert_eq!(
                target.regime,
                Regime::PReturn,
                "P' records must stay labelled"
            );
        }
    }

    #[test]
    fn exhaustion_is_reported_rather_than_looped_on() {
        // Claim the entire universe: every draw collides, so the generator must
        // give up with an error instead of spinning.
        let claimed: BTreeSet<TruthTable> = (0..=TruthTable::MAX).collect();
        let mut drawer = Generator::excluding(
            Regime::P,
            Rng::from_seed(7),
            GrammarParams::default(),
            claimed,
        );
        assert!(matches!(drawer.draw(), Err(TaskGenError::Exhausted { .. })));
    }

    #[test]
    fn regime_labels_round_trip() {
        for regime in Regime::ALL {
            assert_eq!(Regime::from_label(regime.label()), Some(regime));
        }
        assert_eq!(Regime::from_label("nope"), None);
    }

    // -- 8.2 / 9.7  constraints ------------------------------------------

    /// `x{k}` as a `GenNode`, for readable hand-built cases.
    fn x(index: u32) -> GenNode {
        GenNode::variable(index)
    }

    #[test]
    fn essential_inputs_are_semantic_not_syntactic() {
        // AND(x0, x1) depends on x0 and x1 only.
        assert_eq!(essential_inputs(tt_and(X0, X1)), 0b0011);
        // MAJ(x1, x2, x3) depends on three inputs, none of them x0.
        assert_eq!(essential_inputs(tt_maj(X1, X2, X3)), 0b1110);
        // Constants depend on nothing; a projection on exactly one input.
        assert_eq!(essential_inputs(0), 0);
        assert_eq!(essential_inputs(X2), 0b0100);
        // XOR(x0, x0) mentions x0 twice and depends on it not at all.
        assert_eq!(essential_input_count(tt_xor(X0, X0)), 0);
        // All four: MUX over a parity branch.
        assert_eq!(essential_inputs(tt_mux(X0, tt_xor(X1, X2), X3)), 0b1111);
    }

    #[test]
    fn a_motif_at_the_root_is_rejected() {
        let filter = TargetFilter::semantic();
        // Negative: the motif *is* the program.
        let bare = GenNode::maj(x(0), x(1), x(2));
        assert_eq!(filter.check(&bare), Err(Rejection::RootMotif));
        // Positive: the same motif one level down, genuinely combined.
        let wrapped = GenNode::and(GenNode::maj(x(0), x(1), x(2)), GenNode::or(x(3), x(1)));
        assert!(filter.check(&wrapped).is_ok());
    }

    #[test]
    fn bare_motifs_and_their_permutations_are_excluded_semantically() {
        let filter = TargetFilter::semantic();
        // Negative: root is AND, so the structural check passes — but
        // OR(x0, NOT x0) is constant-true, so the target *is* bare MAJ.
        let disguised = GenNode::and(
            GenNode::maj(x(0), x(1), x(2)),
            GenNode::or(x(0), GenNode::negate(x(0))),
        );
        assert_eq!(disguised.truth_table(), tt_maj(X0, X1, X2));
        assert_eq!(filter.check(&disguised), Err(Rejection::ExcludedMotifForm));

        // Every input permutation of every motif is excluded, in both
        // polarities: the exclusion set is closed under complement.
        for (a, b, c) in [(0, 1, 2), (3, 1, 0), (2, 3, 1)] {
            for tt in [
                tt_maj(VARS[a], VARS[b], VARS[c]),
                tt_mux(VARS[a], VARS[b], VARS[c]),
                tt_xor(VARS[a], VARS[b]),
            ] {
                assert!(is_excluded_motif_form(tt), "{tt:#06X} should be excluded");
                assert!(
                    is_excluded_motif_form(tt_not(tt)),
                    "complement of {tt:#06X}"
                );
            }
        }

        // Positive: a genuine composition is not a bare motif.
        let composed = GenNode::or(
            GenNode::mux(x(0), GenNode::xor(x(1), x(2)), x(3)),
            GenNode::and(x(1), x(3)),
        );
        assert!(!is_excluded_motif_form(composed.truth_table()));
        assert!(filter.check(&composed).is_ok());
    }

    #[test]
    fn a_motif_with_a_repeated_argument_is_not_treated_as_bare() {
        // MUX(x0, x0, x1) == OR(x0, x1): degenerate, but the right filter for
        // it is the complexity gate, not the bare-motif exclusion.
        assert_eq!(tt_mux(X0, X0, X1), tt_or(X0, X1));
        assert!(!is_excluded_motif_form(tt_or(X0, X1)));
    }

    #[test]
    fn constants_are_rejected() {
        let filter = TargetFilter::semantic();
        // Negative: AND of a parity term with its own negation is constant 0.
        let contradiction = GenNode::and(
            GenNode::xor(x(0), x(1)),
            GenNode::negate(GenNode::xor(x(0), x(1))),
        );
        assert_eq!(contradiction.truth_table(), 0);
        assert_eq!(
            filter.check(&contradiction),
            Err(Rejection::TrivialConstant)
        );
        assert!(is_constant(TruthTable::MAX));
        // Positive: a non-constant program of the same shape.
        let satisfiable = GenNode::and(GenNode::xor(x(0), x(1)), GenNode::or(x(2), x(3)));
        assert!(!is_constant(satisfiable.truth_table()));
        assert!(filter.check(&satisfiable).is_ok());
    }

    #[test]
    fn projections_are_rejected() {
        let filter = TargetFilter::semantic();
        // Negative: XOR(x0, x0) is 0, so the OR collapses to x2.
        let projection = GenNode::or(GenNode::xor(x(0), x(0)), x(2));
        assert_eq!(projection.truth_table(), X2);
        assert_eq!(filter.check(&projection), Err(Rejection::TrivialProjection));
        // Negated projections too.
        assert!(is_projection(tt_not(X3)));
        // Positive: a function of three inputs is not a projection.
        assert!(!is_projection(tt_and(tt_xor(X0, X1), X2)));
    }

    #[test]
    fn targets_depending_on_fewer_than_three_inputs_are_rejected() {
        let filter = TargetFilter::semantic();
        // Negative: AND(XOR(x0,x1), x0) == x0 AND NOT x1 — two essential
        // inputs, and not a bare motif or projection.
        let two_inputs = GenNode::and(GenNode::xor(x(0), x(1)), x(0));
        assert_eq!(two_inputs.truth_table(), tt_and(X0, tt_not(X1)));
        assert_eq!(
            filter.check(&two_inputs),
            Err(Rejection::InsufficientDependence {
                essential_inputs: 0b0011
            })
        );
        // Positive at the boundary: exactly three essential inputs passes.
        let three_inputs = GenNode::or(GenNode::xor(x(0), x(1)), GenNode::and(x(2), x(0)));
        assert_eq!(essential_input_count(three_inputs.truth_table()), 3);
        assert!(filter.check(&three_inputs).is_ok());
    }

    /// A `base_mincost` table that is `default_cost` everywhere except the
    /// listed overrides.  Synthetic on purpose: the exact table needs a
    /// full-universe enumeration, which is `mincost.rs`'s job, not this test's.
    fn mincost_table(default_cost: u32, overrides: &[(TruthTable, u32)]) -> Vec<u32> {
        let mut table = vec![default_cost; 1 << 16];
        for &(truth_table, cost) in overrides {
            table[truth_table as usize] = cost;
        }
        table
    }

    #[test]
    fn targets_outside_the_selected_bins_are_rejected() {
        let program = GenNode::or(
            GenNode::mux(x(0), GenNode::xor(x(1), x(2)), x(3)),
            GenNode::and(x(1), x(3)),
        );
        let target = program.truth_table();
        let bins = ComplexityBins::new([(7, 9), (10, 12)]).unwrap();

        // Positive: in the second bin.
        let table = mincost_table(3, &[(target, 11)]);
        let gate = ComplexityGate::new(&table, &bins).unwrap();
        assert!(TargetFilter::with_complexity(gate).check(&program).is_ok());

        // Negative: the identical target, one cost below every bin.
        let table = mincost_table(3, &[(target, 6)]);
        let gate = ComplexityGate::new(&table, &bins).unwrap();
        assert_eq!(
            TargetFilter::with_complexity(gate).check(&program),
            Err(Rejection::WrongComplexity { base_mincost: 6 })
        );

        // And the semantic filter alone accepts it either way: the bin gate is
        // the only thing that changed.
        assert!(TargetFilter::semantic().check(&program).is_ok());
    }

    #[test]
    fn complexity_bins_reject_malformed_definitions() {
        assert!(ComplexityBins::new([]).is_err());
        assert!(ComplexityBins::new([(9, 7)]).is_err());
        assert!(ComplexityBins::new([(7, 9), (9, 12)]).is_err());

        let bins = ComplexityBins::new([(10, 12), (7, 9)]).unwrap();
        assert_eq!(bins.ranges(), &[(7, 9), (10, 12)]);
        assert_eq!(bins.bin_of(8), Some(0));
        assert_eq!(bins.bin_of(12), Some(1));
        assert_eq!(bins.bin_of(13), None);

        // A short table cannot be a gate: it would accept targets whose cost
        // was never computed.
        let short = vec![0u32; 16];
        assert!(matches!(
            ComplexityGate::new(&short, &bins),
            Err(TaskGenError::MincostTableSize { .. })
        ));
    }

    #[test]
    fn duplicate_targets_are_rejected_and_tallied() {
        // Claim the whole universe: every draw is a duplicate, so the loop must
        // terminate with an error and blame the right filter.
        let claimed: BTreeSet<TruthTable> = (0..=TruthTable::MAX).collect();
        let mut drawer = Generator::excluding(
            Regime::T,
            Rng::from_seed(11),
            GrammarParams::default(),
            claimed,
        );
        let outcome = drawer.draw_accepted(&TargetFilter::semantic());
        assert!(matches!(outcome, Err(TaskGenError::Exhausted { .. })));

        let tally = drawer.rejections();
        assert_eq!(tally.accepted(), 0);
        assert_eq!(tally.rejected(), u64::from(MAX_DRAW_ATTEMPTS));
        assert!(
            tally.count("duplicate") > 0,
            "no duplicate rejections recorded: {:?}",
            tally.counts()
        );
    }

    #[test]
    fn filtered_pools_satisfy_every_constraint() {
        let filter = TargetFilter::semantic();
        for regime in Regime::ALL {
            let mut drawer = generator(regime);
            let pool = drawer.draw_many_accepted(64, &filter).unwrap();
            let mut seen = BTreeSet::new();
            for target in &pool {
                assert!(!target.program.root_is_motif());
                assert!(!is_constant(target.truth_table));
                assert!(!is_projection(target.truth_table));
                assert!(!is_excluded_motif_form(target.truth_table));
                assert!(essential_input_count(target.truth_table) >= MIN_ESSENTIAL_INPUTS);
                assert!(seen.insert(target.truth_table), "duplicate target in pool");
            }
            let tally = drawer.rejections();
            assert_eq!(tally.accepted(), pool.len() as u64);
            assert!(
                tally.acceptance_rate().unwrap() > 0.0,
                "{} accepted nothing",
                regime.label()
            );
        }
    }

    #[test]
    fn filtering_is_reproducible_from_the_seed() {
        for regime in Regime::ALL {
            let filter = TargetFilter::semantic();
            let mut left = generator(regime);
            let mut right = generator(regime);
            assert_eq!(
                left.draw_many_accepted(48, &filter).unwrap(),
                right.draw_many_accepted(48, &filter).unwrap()
            );
            assert_eq!(left.rejections(), right.rejections());
        }
    }

    #[test]
    fn rejection_labels_are_stable_and_complete() {
        let examples = [
            Rejection::RootMotif,
            Rejection::Duplicate,
            Rejection::TrivialConstant,
            Rejection::TrivialProjection,
            Rejection::ExcludedMotifForm,
            Rejection::InsufficientDependence {
                essential_inputs: 3,
            },
            Rejection::WrongComplexity { base_mincost: 4 },
        ];
        let labels: Vec<&str> = examples.iter().map(Rejection::label).collect();
        assert_eq!(labels, Rejection::ALL_LABELS.to_vec());
    }

    #[test]
    fn hidden_programs_render_with_their_motifs() {
        let program = GenNode::or(
            GenNode::mux(
                GenNode::variable(0),
                GenNode::xor(GenNode::variable(1), GenNode::negate(GenNode::variable(2))),
                GenNode::variable(3),
            ),
            GenNode::variable(1),
        );
        assert_eq!(program.to_text(), "OR(MUX(x0, XOR(x1, NOT(x2)), x3), x1)");
        assert_eq!(program.size(), 9);
        assert!(program.has_nested_motifs());
    }
}
