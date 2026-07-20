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
