//! Exact Boolean semantics for the 4-input universe (Stage 0B).
//!
//! Every task in this experiment is a Boolean function `f: {0,1}^4 -> {0,1}`.
//! There are exactly `2^16 == 65536` such functions.  Each is represented
//! *exactly* as a 16-bit truth table packed into a [`TruthTable`] (a `u16`),
//! one bit per input assignment.  All Boolean operations are bitwise; because
//! the representation is a `u16`, results are inherently 16-bit and no explicit
//! masking is needed ([`MASK_16`] is retained for range checks on wider types).
//!
//! # Truth-table convention (FROZEN — do not change after benchmark generation)
//!
//! There are 16 input assignments, indexed `0..15`.  The index *is* the
//! assignment: writing the index as a 4-bit binary string `b3 b2 b1 b0` (most
//! significant bit first), the variables are read left-to-right:
//!
//! ```text
//! index i  ->  (x0, x1, x2, x3)  with
//!     x0 = (i >> 3) & 1   // most significant bit of the index
//!     x1 = (i >> 2) & 1
//!     x2 = (i >> 1) & 1
//!     x3 = (i >> 0) & 1   // least significant bit of the index
//! ```
//!
//! Equivalently the assignment index is `i = x0*8 + x1*4 + x2*2 + x3`.  This is
//! the plain lexicographic order of the assignment tuples `(x0, x1, x2, x3)`:
//!
//! ```text
//! i=0  -> 0000        i=8  -> 1000
//! i=1  -> 0001        i=9  -> 1001
//! i=2  -> 0010        i=10 -> 1010
//! i=3  -> 0011        i=11 -> 1011
//! i=4  -> 0100        i=12 -> 1100
//! i=5  -> 0101        i=13 -> 1101
//! i=6  -> 0110        i=14 -> 1110
//! i=7  -> 0111        i=15 -> 1111
//! ```
//!
//! Bit `i` of a [`TruthTable`] holds the function's value on assignment `i`.
//! Therefore:
//!
//! * **bit 0** corresponds to assignment `0000` (`x0=x1=x2=x3=0`);
//! * **bit 15** corresponds to assignment `1111` (`x0=x1=x2=x3=1`).
//!
//! From this convention the variable truth tables are fixed constants:
//!
//! | Variable | Hex      | Set when                         |
//! |----------|----------|----------------------------------|
//! | `x0`     | `0xFF00` | index bit 3 is set (i in 8..15)  |
//! | `x1`     | `0xF0F0` | index bit 2 is set               |
//! | `x2`     | `0xCCCC` | index bit 1 is set               |
//! | `x3`     | `0xAAAA` | index bit 0 is set (i odd)       |
//!
//! XOR, MUX, and MAJ below are *diagnostic* operators.  They are **not** part of
//! the base DSL (which is exactly `x0..x3`, `NOT`, `AND`, `OR`); they exist only
//! for testing and the oracle experiment.

use crate::errors::{IndexError, TruthTableError};

// ---------------------------------------------------------------------------
// 3.2  Truth-table primitives
// ---------------------------------------------------------------------------

/// A 4-input Boolean function, packed as a 16-bit truth table.
///
/// Bit `i` is the function's value on input assignment `i` (see the module docs
/// for the convention).  Every `u16` is a valid truth table by construction.
pub type TruthTable = u16;

/// Mask covering the 16 significant bits of a truth table.
///
/// Redundant for `u16` arithmetic; used to range-check values that arrive in a
/// wider type (e.g. deserialization).
pub const MASK_16: u32 = 0xFFFF;

/// Number of Boolean inputs `x0..x3`.
pub const NUM_INPUTS: u32 = 4;

/// Number of input assignments (`16`).
pub const NUM_ASSIGNMENTS: u32 = 1 << NUM_INPUTS;

/// Build the truth table for variable `x{var_index}` from the convention.
///
/// Private and unchecked: the only call sites are the `X0..X3` constants below.
const fn build_variable_truth_table(var_index: u32) -> TruthTable {
    let shift = NUM_INPUTS - 1 - var_index;
    let mut tt: TruthTable = 0;
    let mut i = 0;
    while i < NUM_ASSIGNMENTS {
        tt |= (((i >> shift) & 1) as TruthTable) << i;
        i += 1;
    }
    tt
}

/// Truth table for `x0` (`0xFF00`).
pub const X0: TruthTable = build_variable_truth_table(0);
/// Truth table for `x1` (`0xF0F0`).
pub const X1: TruthTable = build_variable_truth_table(1);
/// Truth table for `x2` (`0xCCCC`).
pub const X2: TruthTable = build_variable_truth_table(2);
/// Truth table for `x3` (`0xAAAA`).
pub const X3: TruthTable = build_variable_truth_table(3);

/// Variable truth tables indexed by variable number: `VARS[k]` is `x{k}`.
pub const VARS: [TruthTable; NUM_INPUTS as usize] = [X0, X1, X2, X3];

/// Return `(x0, x1, x2, x3)` for assignment `index` (`0..15`).
///
/// `x0` is the most significant bit of the 4-bit index, `x3` the least.
pub fn assignment_for_index(index: u32) -> Result<(u8, u8, u8, u8), IndexError> {
    if index >= NUM_ASSIGNMENTS {
        return Err(IndexError::out_of_bounds(
            "assignment index",
            index,
            NUM_ASSIGNMENTS - 1,
        ));
    }
    Ok(unchecked_assignment_for_index(index))
}

/// Unchecked core of [`assignment_for_index`], for callers that already know
/// `index < NUM_ASSIGNMENTS` (the internal `0..NUM_ASSIGNMENTS` loops).
const fn unchecked_assignment_for_index(index: u32) -> (u8, u8, u8, u8) {
    (
        ((index >> 3) & 1) as u8,
        ((index >> 2) & 1) as u8,
        ((index >> 1) & 1) as u8,
        (index & 1) as u8,
    )
}

/// Inverse of [`assignment_for_index`]: pack an assignment to its index.
///
/// Each input is treated as a truth value; any non-zero value counts as `1`.
pub const fn index_for_assignment(x0: u8, x1: u8, x2: u8, x3: u8) -> u32 {
    (((x0 != 0) as u32) << 3)
        | (((x1 != 0) as u32) << 2)
        | (((x2 != 0) as u32) << 1)
        | ((x3 != 0) as u32)
}

/// Return the truth table for variable `x{var_index}` (`0..3`).
pub fn variable(var_index: u32) -> Result<TruthTable, IndexError> {
    VARS.get(var_index as usize)
        .copied()
        .ok_or_else(|| IndexError::out_of_bounds("variable index", var_index, NUM_INPUTS - 1))
}

// ---------------------------------------------------------------------------
// 3.2  Bitwise Boolean operations
// ---------------------------------------------------------------------------

/// Bitwise NOT over the 16 truth-table bits.
pub const fn tt_not(a: TruthTable) -> TruthTable {
    !a
}

/// Bitwise AND.
pub const fn tt_and(a: TruthTable, b: TruthTable) -> TruthTable {
    a & b
}

/// Bitwise OR.
pub const fn tt_or(a: TruthTable, b: TruthTable) -> TruthTable {
    a | b
}

// ---------------------------------------------------------------------------
// 3.2  Scalar evaluation and construction
// ---------------------------------------------------------------------------

/// Evaluate truth table `tt` on a single assignment; return `0` or `1`.
pub const fn eval_scalar(tt: TruthTable, x0: u8, x1: u8, x2: u8, x3: u8) -> u8 {
    let index = index_for_assignment(x0, x1, x2, x3);
    ((tt >> index) & 1) as u8
}

/// Build a truth table by evaluating scalar Boolean function `f` everywhere.
///
/// `f` receives `(x0, x1, x2, x3)` as 0/1 bytes and returns the function's
/// value on that assignment.
pub fn truth_table_from_function<F>(mut f: F) -> TruthTable
where
    F: FnMut(u8, u8, u8, u8) -> bool,
{
    let mut tt: TruthTable = 0;
    for i in 0..NUM_ASSIGNMENTS {
        let (x0, x1, x2, x3) = unchecked_assignment_for_index(i);
        if f(x0, x1, x2, x3) {
            tt |= 1 << i;
        }
    }
    tt
}

// ---------------------------------------------------------------------------
// 3.3  Diagnostic operators (NOT part of the base DSL)
// ---------------------------------------------------------------------------

/// Diagnostic XOR.
pub const fn tt_xor(a: TruthTable, b: TruthTable) -> TruthTable {
    a ^ b
}

/// Diagnostic 2:1 multiplexer.
///
/// Argument order is FROZEN as `MUX(select, if_true, if_false)`: where `select`
/// is 1 the result is `if_true`, otherwise `if_false`.
pub const fn tt_mux(select: TruthTable, if_true: TruthTable, if_false: TruthTable) -> TruthTable {
    tt_or(tt_and(select, if_true), tt_and(tt_not(select), if_false))
}

/// Diagnostic majority-of-three: 1 where at least two of `a`, `b`, `c` are 1.
pub const fn tt_maj(a: TruthTable, b: TruthTable, c: TruthTable) -> TruthTable {
    tt_or(tt_or(tt_and(a, b), tt_and(a, c)), tt_and(b, c))
}

// ---------------------------------------------------------------------------
// 3.4  Validity and serialization
// ---------------------------------------------------------------------------

/// True iff `value` is within the closed range `0x0000..=0xFFFF`.
///
/// A [`TruthTable`] is always valid by construction; this exists for values
/// arriving from a wider type (parsing, FFI, external manifests).
pub const fn is_valid_truth_table(value: u32) -> bool {
    value <= MASK_16
}

/// Serialize a truth table to a stable canonical hex string, e.g. `"0xAAAA"`.
///
/// The format is fixed (`0x` prefix, exactly 4 uppercase hex digits) so that
/// serialized manifests are byte-stable across runs and platforms.
pub fn serialize_truth_table(tt: TruthTable) -> String {
    format!("0x{tt:04X}")
}

/// Inverse of [`serialize_truth_table`]; accepts any base-16 spelling.
///
/// An optional `0x`/`0X` prefix and surrounding whitespace are tolerated.
pub fn deserialize_truth_table(s: &str) -> Result<TruthTable, TruthTableError> {
    let trimmed = s.trim();
    let digits = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);

    let value = u32::from_str_radix(digits, 16).map_err(|source| TruthTableError::Malformed {
        input: s.to_owned(),
        source,
    })?;

    if !is_valid_truth_table(value) {
        return Err(TruthTableError::OutOfRange { value });
    }
    Ok(value as TruthTable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variable_constants_match_the_frozen_convention() {
        assert_eq!(X0, 0xFF00);
        assert_eq!(X1, 0xF0F0);
        assert_eq!(X2, 0xCCCC);
        assert_eq!(X3, 0xAAAA);
    }

    #[test]
    fn assignment_index_roundtrips() {
        for i in 0..NUM_ASSIGNMENTS {
            let (x0, x1, x2, x3) = assignment_for_index(i).unwrap();
            assert_eq!(index_for_assignment(x0, x1, x2, x3), i);
        }
    }

    #[test]
    fn out_of_range_indices_are_rejected() {
        assert!(assignment_for_index(NUM_ASSIGNMENTS).is_err());
        assert!(variable(NUM_INPUTS).is_err());
        for k in 0..NUM_INPUTS {
            assert_eq!(variable(k).unwrap(), VARS[k as usize]);
        }
    }

    #[test]
    fn eval_scalar_agrees_with_the_variable_tables() {
        for i in 0..NUM_ASSIGNMENTS {
            let (x0, x1, x2, x3) = assignment_for_index(i).unwrap();
            assert_eq!(eval_scalar(X0, x0, x1, x2, x3), x0);
            assert_eq!(eval_scalar(X1, x0, x1, x2, x3), x1);
            assert_eq!(eval_scalar(X2, x0, x1, x2, x3), x2);
            assert_eq!(eval_scalar(X3, x0, x1, x2, x3), x3);
        }
    }

    #[test]
    fn truth_table_from_function_rebuilds_known_tables() {
        assert_eq!(truth_table_from_function(|x0, _, _, _| x0 != 0), X0);
        assert_eq!(truth_table_from_function(|_, _, _, x3| x3 != 0), X3);
        assert_eq!(
            truth_table_from_function(|x0, x1, _, _| (x0 & x1) != 0),
            tt_and(X0, X1)
        );
    }

    #[test]
    fn diagnostic_operators_match_their_definitions() {
        assert_eq!(
            tt_xor(X0, X1),
            truth_table_from_function(|a, b, _, _| a != b)
        );
        assert_eq!(
            tt_mux(X0, X1, X2),
            truth_table_from_function(|s, t, f, _| if s != 0 { t != 0 } else { f != 0 })
        );
        assert_eq!(
            tt_maj(X0, X1, X2),
            truth_table_from_function(|a, b, c, _| a + b + c >= 2)
        );
    }

    #[test]
    fn serialization_roundtrips_over_the_whole_universe() {
        for tt in 0..=TruthTable::MAX {
            assert_eq!(deserialize_truth_table(&serialize_truth_table(tt)), Ok(tt));
        }
        assert_eq!(serialize_truth_table(0xAAAA), "0xAAAA");
        assert_eq!(deserialize_truth_table("aaaa"), Ok(0xAAAA));
        assert!(deserialize_truth_table("0x10000").is_err());
        assert!(deserialize_truth_table("nope").is_err());
    }
}
