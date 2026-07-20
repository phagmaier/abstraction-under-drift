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
