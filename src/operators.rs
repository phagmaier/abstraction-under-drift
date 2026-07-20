//! Operators — the base primitives plus the unified operator interface (§5).
//!
//! This module has two layers:
//!
//! * [`PrimitiveOperator`] — the three *base-DSL primitives* `NOT` / `AND` / `OR`
//!   with a fixed global identity and ordering.  This is what the program AST
//!   ([`crate::ast`]) references as `Node::PrimitiveCall::operator`; it knows only
//!   a primitive's name, arity, and how it applies to argument truth tables /
//!   scalars.
//!
//! * [`Operator`] — the *unified, search-facing* operator metadata (checklist
//!   §5.1, spec 14.2).  A single immutable type that describes **both** primitives
//!   and learned abstractions through one common interface: concept id, display
//!   name, arity, the operator's own arity-specific truth table, search weight,
//!   and the argument-permutation symmetry group.  The enumerator, pricing, and
//!   library bookkeeping consume [`Operator`], never the raw enum.
//!
//! # Operator truth tables (checklist §5.2)
//!
//! An operator of arity `k` is itself a Boolean function of `k` Boolean
//! arguments, so its *own* truth table has `2^k` entries — **not** to be confused
//! with a four-variable *target* truth table (16 bits, [`crate::semantics`]).
//!
//! | arity | assignments | op-tt bit width | distinct operators   |
//! |-------|-------------|-----------------|----------------------|
//! | 1     | `2`         | `2` bits        | `4`   (`2^(2^1)`)    |
//! | 2     | `4`         | `4` bits        | `16`  (`2^(2^2)`)    |
//! | 3     | `8`         | `8` bits        | `256` (`2^(2^3)`)    |
//!
//! Because [`MAX_OPERATOR_ARITY`] is 3, every operator truth table fits in a
//! `u8` — hence [`OperatorTruthTable`].
//!
//! # Operator-truth-table convention (FROZEN)
//!
//! For arity `k` there are `2^k` parameter assignments indexed `0..2^k-1`.
//! Mirroring the four-input convention in [`crate::semantics`], parameter `#0` is
//! the **most significant** bit of the assignment index and `#(k-1)` the least:
//!
//! ```text
//! #i = (index >> (k - 1 - i)) & 1
//! ```
//!
//! Bit `j` of the operator truth table is the operator's output on assignment
//! `j`.  From this, the primitives' operator truth tables are fixed constants:
//! `NOT = 0b01` (`1`), `AND = 0b1000` (`8`), `OR = 0b1110` (`14`).
//!
//! Learned operators are built from an [`crate::ast::Abstraction`] *body* via
//! [`crate::ast::learned_operator`] / [`crate::ast::operator_truth_table`] (that
//! direction lives in [`crate::ast`] because it needs the body evaluator; keeping
//! it there avoids a circular dependency).  Everything that operates purely on
//! truth tables — application, symmetry, canonicalization, concept ids — lives
//! here.

use std::fmt;
use std::sync::LazyLock;

use sha2::{Digest, Sha256};

use crate::errors::OperatorError;
use crate::semantics::{NUM_ASSIGNMENTS, TruthTable, tt_and, tt_not, tt_or};

// ---------------------------------------------------------------------------
// Arity bounds (kept in sync with crate::ast::{MIN,MAX}_ABSTRACTION_ARITY;
// defined here because crate::ast depends on this module, not the other way
// round).
// ---------------------------------------------------------------------------

/// Smallest legal operator arity.
pub const MIN_OPERATOR_ARITY: u32 = 1;
/// Largest legal operator arity.
pub const MAX_OPERATOR_ARITY: u32 = 3;

/// An operator's own arity-specific truth table (`2^arity` bits).
///
/// A `u8` because [`MAX_OPERATOR_ARITY`] is 3, so the widest table is 8 bits.
/// Distinct from [`TruthTable`], which is always a 16-bit *four-variable* table.
pub type OperatorTruthTable = u8;

// ---------------------------------------------------------------------------
// 5.1  Base-DSL primitives
// ---------------------------------------------------------------------------

/// A base-DSL primitive.
///
/// Variant order (`Not`, `And`, `Or`) is the frozen global primitive order, and
/// the derived [`Ord`] follows it — so sorting primitives is the frozen order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PrimitiveOperator {
    Not,
    And,
    Or,
}

impl PrimitiveOperator {
    /// Human/serialization-facing name.
    pub const fn display_name(self) -> &'static str {
        match self {
            PrimitiveOperator::Not => "NOT",
            PrimitiveOperator::And => "AND",
            PrimitiveOperator::Or => "OR",
        }
    }

    /// Look up a primitive by its display name (parsing serialized programs).
    ///
    /// Replaces Python's `PRIMITIVE_BY_NAME` dict.
    pub fn from_display_name(name: &str) -> Option<Self> {
        PRIMITIVE_ORDER
            .iter()
            .copied()
            .find(|p| p.display_name() == name)
    }

    /// Number of arguments the primitive takes.
    pub const fn arity(self) -> u32 {
        match self {
            PrimitiveOperator::Not => 1,
            PrimitiveOperator::And | PrimitiveOperator::Or => 2,
        }
    }

    /// True for symmetric primitives (`AND`, `OR`); `NOT` is unary.
    pub const fn commutative(self) -> bool {
        matches!(self, PrimitiveOperator::And | PrimitiveOperator::Or)
    }

    /// Position in the frozen primitive order (`NOT` < `AND` < `OR`).
    pub const fn order_index(self) -> u32 {
        self as u32
    }

    /// This primitive's own arity-specific operator truth table.
    ///
    /// `NOT = 0b01`, `AND = 0b1000`, `OR = 0b1110` under the frozen convention.
    pub const fn truth_table(self) -> OperatorTruthTable {
        match self {
            PrimitiveOperator::Not => 0b01,
            PrimitiveOperator::And => 0b1000,
            PrimitiveOperator::Or => 0b1110,
        }
    }

    /// Apply the primitive to argument truth tables (16-bit).
    pub fn apply_truth_table(self, args: &[TruthTable]) -> Result<TruthTable, OperatorError> {
        self.check_arg_count(args.len())?;
        Ok(match self {
            PrimitiveOperator::Not => tt_not(args[0]),
            PrimitiveOperator::And => tt_and(args[0], args[1]),
            PrimitiveOperator::Or => tt_or(args[0], args[1]),
        })
    }

    /// Apply the primitive to scalar Boolean args (`0`/`1`).
    pub fn apply_scalar(self, args: &[u8]) -> Result<u8, OperatorError> {
        self.check_arg_count(args.len())?;
        Ok(match self {
            PrimitiveOperator::Not => 1 - (args[0] & 1),
            PrimitiveOperator::And => (args[0] & 1) & (args[1] & 1),
            PrimitiveOperator::Or => (args[0] & 1) | (args[1] & 1),
        })
    }

    fn check_arg_count(self, got: usize) -> Result<(), OperatorError> {
        if got as u32 == self.arity() {
            return Ok(());
        }
        Err(OperatorError::ArgCountMismatch {
            operator: self.display_name().to_owned(),
            expected: self.arity(),
            got,
        })
    }
}

impl fmt::Display for PrimitiveOperator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

/// Frozen deterministic primitive order.  Enumeration and pricing rely on this.
pub const PRIMITIVE_ORDER: [PrimitiveOperator; 3] = [
    PrimitiveOperator::Not,
    PrimitiveOperator::And,
    PrimitiveOperator::Or,
];

// ---------------------------------------------------------------------------
// 5.2  Operator truth tables — sizing, assignments, validity
// ---------------------------------------------------------------------------

/// Number of parameter assignments for an operator of `arity` (`2^arity`).
pub const fn operator_num_assignments(arity: u32) -> u32 {
    1 << arity
}

/// Bit width of an `arity`-operator's own truth table (`2^arity`).
pub const fn operator_truth_table_bits(arity: u32) -> u32 {
    1 << arity
}

/// Mask keeping an operator truth table within its `2^arity` bits.
///
/// Errors for `arity > MAX_OPERATOR_ARITY`, where the mask would not fit a `u8`.
pub fn operator_truth_table_mask(arity: u32) -> Result<OperatorTruthTable, OperatorError> {
    if arity > MAX_OPERATOR_ARITY {
        return Err(OperatorError::ArityOutOfRange {
            arity,
            min: MIN_OPERATOR_ARITY,
            max: MAX_OPERATOR_ARITY,
        });
    }
    Ok(((1u16 << operator_truth_table_bits(arity)) - 1) as OperatorTruthTable)
}

/// True iff `truth_table` is in range for an operator of `arity`.
pub fn is_valid_operator_truth_table(truth_table: OperatorTruthTable, arity: u32) -> bool {
    operator_truth_table_mask(arity).is_ok_and(|mask| truth_table & !mask == 0)
}

/// Decode assignment `index` into `(#0, ..., #(arity-1))` Boolean values.
///
/// Parameter `#0` is the most significant bit of `index` (see the module docs).
pub fn operator_param_assignment(index: u32, arity: u32) -> Result<Vec<u8>, OperatorError> {
    if index >= operator_num_assignments(arity) {
        return Err(OperatorError::AssignmentIndexOutOfRange { index, arity });
    }
    Ok((0..arity)
        .map(|i| ((index >> (arity - 1 - i)) & 1) as u8)
        .collect())
}

/// Encode parameter values `(#0, ...)` back to their assignment index.
pub fn operator_assignment_index(params: &[u8]) -> u32 {
    let k = params.len() as u32;
    params
        .iter()
        .enumerate()
        .map(|(i, &p)| u32::from(p & 1) << (k - 1 - i as u32))
        .sum()
}

// ---------------------------------------------------------------------------
// 5.2  Applying operator semantics to argument truth tables
// ---------------------------------------------------------------------------

/// Apply an operator's own truth table to `arity` argument truth tables.
///
/// Works uniformly for arity 1–3.  For each of the 16 four-input assignments,
/// the argument bits at that assignment select one entry of `truth_table`; that
/// bit becomes the result's bit at the same assignment.  The result is the
/// 16-bit truth table of `op(args[0], ..., args[k-1])` and must agree with
/// directly evaluating the abstraction body over the same argument truth tables
/// (see [`crate::ast::operator_truth_table`]).
pub fn apply_operator_truth_table(
    truth_table: OperatorTruthTable,
    arity: u32,
    args: &[TruthTable],
) -> Result<TruthTable, OperatorError> {
    if args.len() as u32 != arity {
        return Err(OperatorError::ArgCountMismatch {
            operator: format!("operator of arity {arity}"),
            expected: arity,
            got: args.len(),
        });
    }
    let mut result: TruthTable = 0;
    for i in 0..NUM_ASSIGNMENTS {
        let mut idx: u32 = 0;
        for (m, &arg) in args.iter().enumerate() {
            idx |= u32::from((arg >> i) & 1) << (arity - 1 - m as u32);
        }
        if (truth_table >> idx) & 1 == 1 {
            result |= 1 << i;
        }
    }
    Ok(result)
}

// ---------------------------------------------------------------------------
// 5.4  Symmetry group and canonicalization (over argument permutations)
// ---------------------------------------------------------------------------

/// Every permutation of `0..n`, in lexicographic order.
fn permutations(n: u32) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut current = Vec::with_capacity(n as usize);
    let mut used = vec![false; n as usize];
    fn walk(n: u32, current: &mut Vec<u8>, used: &mut [bool], out: &mut Vec<Vec<u8>>) {
        if current.len() as u32 == n {
            out.push(current.clone());
            return;
        }
        for i in 0..n as usize {
            if used[i] {
                continue;
            }
            used[i] = true;
            current.push(i as u8);
            walk(n, current, used, out);
            current.pop();
            used[i] = false;
        }
    }
    walk(n, &mut current, &mut used, &mut out);
    out
}

/// Return the truth table of `op` with its arguments permuted by `perm`.
///
/// `perm` is a permutation of `0..arity`: the permuted operator feeds
/// `params[perm[i]]` into original argument position `i`.  Equivalently,
/// `op_perm(p0, ..., p_{k-1}) = op(p_{perm[0]}, ..., p_{perm[k-1]})`.
pub fn permute_operator_truth_table(
    truth_table: OperatorTruthTable,
    arity: u32,
    perm: &[u8],
) -> OperatorTruthTable {
    let mut result: OperatorTruthTable = 0;
    for j in 0..operator_num_assignments(arity) {
        // `j` is in range by construction, so the decode cannot fail.
        let params = operator_param_assignment(j, arity).expect("j < 2^arity");
        let source: Vec<u8> = perm.iter().map(|&p| params[p as usize]).collect();
        if (truth_table >> operator_assignment_index(&source)) & 1 == 1 {
            result |= 1 << j;
        }
    }
    result
}

/// Argument-permutation symmetry group of an operator (checklist §5.4).
///
/// Returns every permutation of `0..arity` that leaves `truth_table` invariant,
/// sorted deterministically.  Always includes the identity, so the result is
/// non-empty.  A commutative binary operator yields `[[0, 1], [1, 0]]`; an
/// asymmetric one yields `[[0, 1]]`.
pub fn compute_symmetry_permutations(truth_table: OperatorTruthTable, arity: u32) -> Vec<Vec<u8>> {
    let mut invariant: Vec<Vec<u8>> = permutations(arity)
        .into_iter()
        .filter(|perm| permute_operator_truth_table(truth_table, arity, perm) == truth_table)
        .collect();
    invariant.sort();
    invariant
}

/// Least truth table over all argument permutations (concept-id canonical form).
///
/// Two operators that differ only by a permutation of their formal parameters
/// share this canonical truth table, hence share a concept id (spec 9.4).
pub fn canonical_operator_truth_table(
    truth_table: OperatorTruthTable,
    arity: u32,
) -> OperatorTruthTable {
    permutations(arity)
        .iter()
        .map(|perm| permute_operator_truth_table(truth_table, arity, perm))
        .min()
        .unwrap_or(truth_table)
}

// ---------------------------------------------------------------------------
// 5.1 / 9.4  Concept identity
// ---------------------------------------------------------------------------

/// Hex length of the content hash embedded in a learned concept id.
pub const CONCEPT_ID_HASH_LEN: usize = 16;

/// Semantic concept id of a learned operator (spec 9.4).
///
/// The id is the hash of `(arity, canonical operator truth table)` where the
/// truth table is canonicalized over all formal-parameter permutations.  Two
/// abstractions with permutation-equivalent semantics therefore get the same
/// concept id.  Primitives do **not** use this scheme — they keep their fixed
/// global identities (`"NOT"` / `"AND"` / `"OR"`).
pub fn compute_concept_id(
    arity: u32,
    truth_table: OperatorTruthTable,
) -> Result<String, OperatorError> {
    check_arity(arity)?;
    if !is_valid_operator_truth_table(truth_table, arity) {
        return Err(OperatorError::InvalidTruthTable { truth_table, arity });
    }
    let canonical = canonical_operator_truth_table(truth_table, arity);
    let digest = Sha256::digest(format!("{arity}:{canonical}").as_bytes());
    let hex: String = digest
        .iter()
        .take(CONCEPT_ID_HASH_LEN.div_ceil(2))
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(format!("c{arity}_{}", &hex[..CONCEPT_ID_HASH_LEN]))
}

fn check_arity(arity: u32) -> Result<(), OperatorError> {
    if (MIN_OPERATOR_ARITY..=MAX_OPERATOR_ARITY).contains(&arity) {
        return Ok(());
    }
    Err(OperatorError::ArityOutOfRange {
        arity,
        min: MIN_OPERATOR_ARITY,
        max: MAX_OPERATOR_ARITY,
    })
}

// ---------------------------------------------------------------------------
// 5.1  Unified operator interface
// ---------------------------------------------------------------------------

/// Immutable, search-facing metadata for one operator (spec 14.2).
///
/// A single common interface for **both** base primitives and learned
/// abstractions.  `truth_table` is the operator's *own* arity-specific truth
/// table (`2^arity` bits), never a four-variable target table.  `weight` is the
/// search cost of one call (`1` in the core run; the robustness run substitutes
/// definition-size weights).  `symmetry_permutations` is the argument-permutation
/// group used by the enumerator to prune symmetric argument orderings.
/// `is_primitive` distinguishes base primitives (fixed global identities) from
/// learned operators (content-addressed concept ids).
///
/// Fields are private so the invariants checked by [`Operator::new`] cannot be
/// broken after construction; use the accessors.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Operator {
    concept_id: String,
    display_name: String,
    arity: u32,
    truth_table: OperatorTruthTable,
    weight: u32,
    symmetry_permutations: Vec<Vec<u8>>,
    is_primitive: bool,
}

impl Operator {
    /// Construct an operator, validating arity bounds and truth-table range.
    pub fn new(
        concept_id: impl Into<String>,
        display_name: impl Into<String>,
        arity: u32,
        truth_table: OperatorTruthTable,
        weight: u32,
        symmetry_permutations: Vec<Vec<u8>>,
        is_primitive: bool,
    ) -> Result<Self, OperatorError> {
        check_arity(arity)?;
        if !is_valid_operator_truth_table(truth_table, arity) {
            return Err(OperatorError::InvalidTruthTable { truth_table, arity });
        }
        Ok(Self {
            concept_id: concept_id.into(),
            display_name: display_name.into(),
            arity,
            truth_table,
            weight,
            symmetry_permutations,
            is_primitive,
        })
    }

    /// Build the unified operator for a base primitive.
    ///
    /// The concept id is the primitive's fixed display name (its frozen global
    /// identity), the weight is `1`, and the symmetry group is derived from the
    /// primitive's own truth table (so `AND` / `OR` come out commutative and
    /// `NOT` does not).
    pub fn for_primitive(primitive: PrimitiveOperator) -> Self {
        let arity = primitive.arity();
        let truth_table = primitive.truth_table();
        Self::new(
            primitive.display_name(),
            primitive.display_name(),
            arity,
            truth_table,
            1,
            compute_symmetry_permutations(truth_table, arity),
            true,
        )
        .expect("primitive arity and truth table are always valid")
    }

    /// The operator's identity: fixed name for primitives, content hash for
    /// learned operators.
    pub fn concept_id(&self) -> &str {
        &self.concept_id
    }

    /// Human/serialization-facing name.
    pub fn display_name(&self) -> &str {
        &self.display_name
    }

    /// Number of arguments the operator takes.
    pub fn arity(&self) -> u32 {
        self.arity
    }

    /// The operator's own `2^arity`-bit truth table.
    pub fn truth_table(&self) -> OperatorTruthTable {
        self.truth_table
    }

    /// Search cost of one call to this operator.
    pub fn weight(&self) -> u32 {
        self.weight
    }

    /// Argument permutations that leave this operator's truth table invariant.
    pub fn symmetry_permutations(&self) -> &[Vec<u8>] {
        &self.symmetry_permutations
    }

    /// True for base primitives, false for learned operators.
    pub fn is_primitive(&self) -> bool {
        self.is_primitive
    }

    /// True iff the argument-permutation group is larger than the identity.
    pub fn is_commutative(&self) -> bool {
        self.symmetry_permutations.len() > 1
    }

    /// Apply this operator to argument truth tables (16-bit result).
    pub fn apply_truth_table(&self, args: &[TruthTable]) -> Result<TruthTable, OperatorError> {
        apply_operator_truth_table(self.truth_table, self.arity, args)
    }
}

// ---------------------------------------------------------------------------
// 5.1  Fixed primitive operator identities
// ---------------------------------------------------------------------------

/// The three base primitives as unified operators, in frozen primitive order.
pub static PRIMITIVE_OPERATORS: LazyLock<[Operator; 3]> = LazyLock::new(|| {
    [
        Operator::for_primitive(PrimitiveOperator::Not),
        Operator::for_primitive(PrimitiveOperator::And),
        Operator::for_primitive(PrimitiveOperator::Or),
    ]
});

/// Look up a base primitive's unified operator by its fixed concept id.
pub fn primitive_operator_by_id(concept_id: &str) -> Option<&'static Operator> {
    PRIMITIVE_OPERATORS
        .iter()
        .find(|op| op.concept_id() == concept_id)
}

/// Rank of a primitive concept id in the frozen primitive order.
fn primitive_rank(concept_id: &str) -> Option<u32> {
    PRIMITIVE_ORDER
        .iter()
        .position(|p| p.display_name() == concept_id)
        .map(|i| i as u32)
}

// ---------------------------------------------------------------------------
// 5.3  Fixed operator order + pricing signature
// ---------------------------------------------------------------------------

/// Deterministic sort key implementing the frozen operator order (§5.3).
///
/// Primitives sort first, in their frozen order (`NOT` < `AND` < `OR`).  Learned
/// operators sort after all primitives, by ascending concept id (a
/// content-addressed, stable key).  The tuple's leading `0`/`1` group flag keeps
/// primitive ranks and learned concept ids from ever being compared to each
/// other.
pub fn operator_sort_key(operator: &Operator) -> (u8, u32, &str) {
    if operator.is_primitive() {
        // An operator flagged primitive whose id is not a known primitive would
        // be malformed; rank it last within the primitive group rather than panic.
        (
            0,
            primitive_rank(operator.concept_id()).unwrap_or(u32::MAX),
            "",
        )
    } else {
        (1, 0, operator.concept_id())
    }
}

/// Return `operators` in the frozen canonical order (see [`operator_sort_key`]).
pub fn sort_operators(operators: &[Operator]) -> Vec<Operator> {
    let mut ordered = operators.to_vec();
    ordered.sort_by(|a, b| operator_sort_key(a).cmp(&operator_sort_key(b)));
    ordered
}

/// Canonical serialization of an operator library for the pricing hash
/// (§5.3, spec 6.2).
///
/// Captures, in canonical operator order, each operator's semantic identity
/// (concept id + arity + own truth table) and search weight — the operator
/// portion of the library pricing cache key.  Because the operators are sorted
/// first, the signature includes the operator order.
///
/// The output is byte-identical to the Python implementation's
/// `json.dumps(payload, sort_keys=True, ensure_ascii=False)`: keys in
/// alphabetical order, `", "` between items and `": "` after keys.  Emitting it
/// by hand rather than via a JSON library is deliberate — serde_json's compact
/// separators would silently change every pricing hash.
pub fn library_pricing_signature(operators: &[Operator]) -> String {
    let mut out = String::from("[");
    for (i, op) in sort_operators(operators).iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        // Keys in alphabetical order — `sort_keys=True` on the Python side.
        out.push_str(&format!(
            "{{\"arity\": {}, \"concept_id\": {}, \"is_primitive\": {}, \"truth_table\": {}, \
             \"weight\": {}}}",
            op.arity(),
            json_string(op.concept_id()),
            op.is_primitive(),
            op.truth_table(),
            op.weight()
        ));
    }
    out.push(']');
    out
}

/// Minimal JSON string escaping, matching `json.dumps(..., ensure_ascii=False)`.
///
/// Shared with [`crate::schemas`], whose canonical config serialization must use
/// byte-identical escaping for its hashes to match the reference implementation.
pub(crate) fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// SHA-256 of [`library_pricing_signature`] — the operator-order price key.
pub fn operator_order_hash(operators: &[Operator]) -> String {
    let digest = Sha256::digest(library_pricing_signature(operators).as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primitive_truth_tables_match_the_frozen_constants() {
        // The hard-coded constants must agree with evaluating each primitive
        // over every parameter assignment.
        for p in PRIMITIVE_ORDER {
            let mut computed: OperatorTruthTable = 0;
            for j in 0..operator_num_assignments(p.arity()) {
                let params = operator_param_assignment(j, p.arity()).unwrap();
                if p.apply_scalar(&params).unwrap() == 1 {
                    computed |= 1 << j;
                }
            }
            assert_eq!(computed, p.truth_table(), "{p}");
        }
        assert_eq!(PrimitiveOperator::Not.truth_table(), 1);
        assert_eq!(PrimitiveOperator::And.truth_table(), 8);
        assert_eq!(PrimitiveOperator::Or.truth_table(), 14);
    }

    #[test]
    fn primitive_lookup_round_trips_through_display_name() {
        for p in PRIMITIVE_ORDER {
            assert_eq!(
                PrimitiveOperator::from_display_name(p.display_name()),
                Some(p)
            );
        }
        assert_eq!(PrimitiveOperator::from_display_name("XOR"), None);
    }

    #[test]
    fn arg_count_mismatch_is_rejected() {
        assert!(PrimitiveOperator::Not.apply_truth_table(&[1, 2]).is_err());
        assert!(PrimitiveOperator::And.apply_scalar(&[1]).is_err());
    }

    #[test]
    fn assignment_index_round_trips() {
        for arity in MIN_OPERATOR_ARITY..=MAX_OPERATOR_ARITY {
            for j in 0..operator_num_assignments(arity) {
                let params = operator_param_assignment(j, arity).unwrap();
                assert_eq!(operator_assignment_index(&params), j);
            }
            assert!(operator_param_assignment(operator_num_assignments(arity), arity).is_err());
        }
    }

    #[test]
    fn symmetry_groups_match_commutativity() {
        assert_eq!(
            compute_symmetry_permutations(PrimitiveOperator::And.truth_table(), 2),
            vec![vec![0, 1], vec![1, 0]]
        );
        assert_eq!(
            compute_symmetry_permutations(PrimitiveOperator::Or.truth_table(), 2),
            vec![vec![0, 1], vec![1, 0]]
        );
        assert_eq!(
            compute_symmetry_permutations(PrimitiveOperator::Not.truth_table(), 1),
            vec![vec![0]]
        );
        // Projection onto #0 (0b1100) is asymmetric: only the identity survives.
        assert_eq!(compute_symmetry_permutations(0b1100, 2), vec![vec![0, 1]]);
    }

    #[test]
    fn applying_an_operator_truth_table_matches_the_primitive() {
        let a = crate::semantics::X0;
        let b = crate::semantics::X1;
        assert_eq!(
            apply_operator_truth_table(PrimitiveOperator::And.truth_table(), 2, &[a, b]).unwrap(),
            PrimitiveOperator::And.apply_truth_table(&[a, b]).unwrap()
        );
        assert_eq!(
            apply_operator_truth_table(PrimitiveOperator::Or.truth_table(), 2, &[a, b]).unwrap(),
            PrimitiveOperator::Or.apply_truth_table(&[a, b]).unwrap()
        );
        assert_eq!(
            apply_operator_truth_table(PrimitiveOperator::Not.truth_table(), 1, &[a]).unwrap(),
            PrimitiveOperator::Not.apply_truth_table(&[a]).unwrap()
        );
    }

    #[test]
    fn concept_ids_are_permutation_invariant() {
        // 0b1000 (AND) and its argument-swap are the same concept.
        let and = compute_concept_id(2, 0b1000).unwrap();
        assert!(and.starts_with("c2_"));
        assert_eq!(and.len(), 3 + CONCEPT_ID_HASH_LEN);
        // Two tables related by a swap share an id.
        let projection_0 = compute_concept_id(2, 0b1100).unwrap();
        let projection_1 =
            compute_concept_id(2, permute_operator_truth_table(0b1100, 2, &[1, 0])).unwrap();
        assert_eq!(projection_0, projection_1);
        assert!(compute_concept_id(4, 0).is_err());
    }

    #[test]
    fn operators_sort_primitives_first_in_frozen_order() {
        let learned = Operator::new("c2_aaaa", "F", 2, 0b0110, 1, vec![vec![0, 1]], false).unwrap();
        let unsorted = vec![
            learned.clone(),
            Operator::for_primitive(PrimitiveOperator::Or),
            Operator::for_primitive(PrimitiveOperator::Not),
            Operator::for_primitive(PrimitiveOperator::And),
        ];
        let ids: Vec<String> = sort_operators(&unsorted)
            .iter()
            .map(|op| op.concept_id().to_owned())
            .collect();
        assert_eq!(ids, ["NOT", "AND", "OR", "c2_aaaa"]);
    }

    #[test]
    fn pricing_signature_matches_the_python_json_format() {
        let sig = library_pricing_signature(&[Operator::for_primitive(PrimitiveOperator::Not)]);
        assert_eq!(
            sig,
            "[{\"arity\": 1, \"concept_id\": \"NOT\", \"is_primitive\": true, \
             \"truth_table\": 1, \"weight\": 1}]"
        );
        // The hash is a pure function of the signature.
        assert_eq!(operator_order_hash(&[]).len(), 64);
    }

    #[test]
    fn invalid_operators_are_rejected_at_construction() {
        assert!(Operator::new("x", "x", 0, 0, 1, vec![], false).is_err());
        assert!(Operator::new("x", "x", 4, 0, 1, vec![], false).is_err());
        // arity 1 has a 2-bit table; 0b100 is out of range.
        assert!(Operator::new("x", "x", 1, 0b100, 1, vec![], false).is_err());
    }
}
