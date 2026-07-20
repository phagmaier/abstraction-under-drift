//! Learned-abstraction definitions and the active search-library container (§7).
//!
//! Two different things are called a "library" in this codebase, and keeping
//! them apart matters:
//!
//! * an [`AbstractionLibrary`] is the *definition* map, concept id →
//!   [`Abstraction`], and is what [`crate::ast`] needs in order to evaluate,
//!   expand, or validate a program containing learned calls;
//! * a [`SearchLibrary`] is the *active search vocabulary*: the complete
//!   operator list the enumerator ranks candidates over, the abstraction
//!   definitions backing its learned operators, and metadata about where those
//!   operators came from.
//!
//! [`crate::pricing`] prices a [`SearchLibrary`], and the split above is exactly
//! why: only the operators — their semantics, canonical order, and search
//! weights — can change what the enumerator does.  Realization and lineage
//! metadata ride along for provenance and are deliberately excluded from the
//! price key, so re-deriving the same vocabulary by a different route reuses a
//! cached price instead of re-enumerating.

use std::collections::BTreeMap;

use crate::ast::{Abstraction, Library, assert_library_acyclic, validate_abstraction};
use crate::errors::AstError;
use crate::operators::{Operator, PRIMITIVE_OPERATORS};
use crate::schemas::ConfigValue;

/// Concept id → learned-operator definition.
///
/// A descriptive alias for [`crate::ast::Library`], used wherever the ambiguity
/// with [`SearchLibrary`] would otherwise bite.
pub type AbstractionLibrary = Library;

/// Free-form provenance attached to a [`SearchLibrary`] but never priced.
pub type Metadata = BTreeMap<String, ConfigValue>;

/// An active search library plus metadata that must not enter its price key.
///
/// `operators` is the complete active search language, normally the base
/// primitives plus learned operators.  `abstractions` supplies the learned-call
/// definitions required to validate and expand retained ASTs.
///
/// Fields are private so an instance cannot be mutated after it has been priced
/// — the Rust equivalent of the frozen dataclass and `MappingProxyType` wrapping
/// on the Python side.  Build one with [`SearchLibrary::new`] and the `with_*`
/// methods.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SearchLibrary {
    operators: Vec<Operator>,
    abstractions: AbstractionLibrary,
    realization_metadata: Metadata,
    lineage_metadata: Metadata,
}

impl SearchLibrary {
    /// A library over `operators` with no learned definitions or metadata.
    pub fn new(operators: Vec<Operator>) -> Self {
        Self {
            operators,
            abstractions: AbstractionLibrary::new(),
            realization_metadata: Metadata::new(),
            lineage_metadata: Metadata::new(),
        }
    }

    /// The frozen base vocabulary: the three primitives, nothing learned.
    ///
    /// This is the default the Python dataclass carried on its `operators`
    /// field, spelled as a constructor because a `Vec` cannot be a `const`.
    pub fn base() -> Self {
        Self::new(PRIMITIVE_OPERATORS.to_vec())
    }

    /// Attach the definitions backing this library's learned operators.
    pub fn with_abstractions(mut self, abstractions: AbstractionLibrary) -> Self {
        self.abstractions = abstractions;
        self
    }

    /// Attach realization provenance; excluded from the pricing hash.
    pub fn with_realization_metadata(mut self, metadata: Metadata) -> Self {
        self.realization_metadata = metadata;
        self
    }

    /// Attach lineage provenance; excluded from the pricing hash.
    pub fn with_lineage_metadata(mut self, metadata: Metadata) -> Self {
        self.lineage_metadata = metadata;
        self
    }

    /// The complete active search vocabulary, in the order it was supplied.
    ///
    /// Pricing sorts this itself (see
    /// [`crate::operators::library_pricing_signature`]), so the order here is
    /// only the caller's own bookkeeping.
    pub fn operators(&self) -> &[Operator] {
        &self.operators
    }

    /// The learned-operator definitions, keyed by concept id.
    pub fn abstractions(&self) -> &AbstractionLibrary {
        &self.abstractions
    }

    /// Realization provenance; never part of a price key.
    pub fn realization_metadata(&self) -> &Metadata {
        &self.realization_metadata
    }

    /// Lineage provenance; never part of a price key.
    pub fn lineage_metadata(&self) -> &Metadata {
        &self.lineage_metadata
    }

    /// Look up one learned definition by concept id.
    pub fn abstraction(&self, concept_id: &str) -> Option<&Abstraction> {
        self.abstractions.get(concept_id)
    }

    /// Realization identity for one active definition, for lineage reporting.
    pub fn realization_id(&self, concept_id: &str) -> Option<&str> {
        self.abstraction(concept_id)
            .map(|abstraction| abstraction.realization_id.as_str())
    }

    /// Check that every definition is well-formed and the library is acyclic.
    ///
    /// The enumerator re-checks the learned operators it is handed, so this is
    /// not a precondition of pricing — it is the cheap standalone check to run
    /// when a library is *assembled*, so a malformed abstraction is caught at
    /// the point it was introduced rather than several stages downstream.
    pub fn validate(&self) -> Result<(), AstError> {
        assert_library_acyclic(&self.abstractions)?;
        for abstraction in self.abstractions.values() {
            validate_abstraction(abstraction, &self.abstractions)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Node;

    fn param(index: u32) -> Node {
        Node::parameter(index)
    }

    fn xor() -> Abstraction {
        Abstraction::new(
            "xor",
            2,
            Node::primitive(
                crate::operators::PrimitiveOperator::And,
                vec![
                    Node::primitive(
                        crate::operators::PrimitiveOperator::Or,
                        vec![param(0), param(1)],
                    ),
                    Node::primitive(
                        crate::operators::PrimitiveOperator::Not,
                        vec![Node::primitive(
                            crate::operators::PrimitiveOperator::And,
                            vec![param(0), param(1)],
                        )],
                    ),
                ],
            ),
        )
    }

    #[test]
    fn base_library_is_the_three_primitives_and_nothing_learned() {
        let library = SearchLibrary::base();
        assert_eq!(library.operators().len(), 3);
        assert!(library.abstractions().is_empty());
        assert!(library.realization_metadata().is_empty());
        assert!(library.lineage_metadata().is_empty());
        library.validate().unwrap();
    }

    #[test]
    fn abstractions_are_retrievable_by_concept_id() {
        let mut definitions = AbstractionLibrary::new();
        definitions.insert("xor".to_owned(), xor());
        let library = SearchLibrary::base().with_abstractions(definitions);

        assert_eq!(library.abstraction("xor").map(|a| a.arity), Some(2));
        assert!(library.realization_id("xor").is_some());
        assert!(library.abstraction("nand").is_none());
        library.validate().unwrap();
    }

    #[test]
    fn validate_rejects_a_cyclic_library() {
        let mut definitions = AbstractionLibrary::new();
        definitions.insert(
            "loop".to_owned(),
            Abstraction::new("loop", 1, Node::abstraction("loop", vec![param(0)])),
        );
        let library = SearchLibrary::base().with_abstractions(definitions);

        assert!(matches!(
            library.validate(),
            Err(AstError::CyclicDependency { .. })
        ));
    }

    #[test]
    fn metadata_does_not_affect_operator_or_abstraction_content() {
        let metadata = Metadata::from([("source".to_owned(), ConfigValue::str("stitch"))]);
        let plain = SearchLibrary::base();
        let annotated = SearchLibrary::base()
            .with_realization_metadata(metadata.clone())
            .with_lineage_metadata(metadata);

        assert_eq!(plain.operators(), annotated.operators());
        assert_eq!(plain.abstractions(), annotated.abstractions());
        assert_ne!(plain, annotated);
    }
}
