//! Executable form of `docs/experiment_contract.md`.
//!
//! Every assertion here corresponds to a numbered convention in that document,
//! and the document points back at this file.  The contract is what makes an
//! already-generated benchmark still meaningful: change any of these and every
//! truth table, concept id, discovery rank, and pricing hash generated so far is
//! invalid.
//!
//! These duplicate coverage that exists inside the modules, deliberately.  A
//! unit test protects a module's behavior and may legitimately be updated with
//! it; this file protects the *experiment*, and a failure here means either the
//! contract moved (regenerate everything, bump the versions) or the port drifted
//! (fix the code).

use std::collections::BTreeMap;

use aud::ast::{Abstraction, learned_operator, parse};
use aud::enumerator::{CostModel, EnumeratorInputs, core_cost_model, enumerate_programs};
use aud::operators::{
    CONCEPT_ID_HASH_LEN, Operator, PRIMITIVE_OPERATORS, PrimitiveOperator, compute_concept_id,
    library_pricing_signature, permute_operator_truth_table, sort_operators,
};
use aud::pricing::library_hash;
use aud::schemas::{DSL_VERSION, ENUMERATION_ORDER_VERSION, SCHEMA_VERSION};
use aud::semantics::{
    MASK_16, TruthTable, X0, X1, X2, X3, deserialize_truth_table, serialize_truth_table, tt_maj,
    tt_mux, tt_xor, variable,
};

// ---------------------------------------------------------------------------
// Truth-table convention
// ---------------------------------------------------------------------------

/// Bit `i` of a truth table is the function's value on assignment `i`, where the
/// assignment index is `x0*8 + x1*4 + x2*2 + x3`.
fn bit(tt: TruthTable, index: u32) -> u32 {
    (tt as u32 >> index) & 1
}

#[test]
fn frozen_variable_truth_tables() {
    assert_eq!(X0, 0xFF00);
    assert_eq!(X1, 0xF0F0);
    assert_eq!(X2, 0xCCCC);
    assert_eq!(X3, 0xAAAA);
    for (index, expected) in [X0, X1, X2, X3].into_iter().enumerate() {
        assert_eq!(variable(index as u32).unwrap(), expected);
    }
}

#[test]
fn frozen_assignment_order() {
    // The index *is* the assignment, most significant bit first.
    for index in 0..16u32 {
        let x0 = (index >> 3) & 1;
        let x1 = (index >> 2) & 1;
        let x2 = (index >> 1) & 1;
        let x3 = index & 1;
        assert_eq!(index, x0 * 8 + x1 * 4 + x2 * 2 + x3);

        assert_eq!(bit(X0, index), x0, "x0 at assignment {index}");
        assert_eq!(bit(X1, index), x1, "x1 at assignment {index}");
        assert_eq!(bit(X2, index), x2, "x2 at assignment {index}");
        assert_eq!(bit(X3, index), x3, "x3 at assignment {index}");
    }
    // bit 0 is 0000; bit 15 is 1111.
    assert_eq!(bit(X0 & X1 & X2 & X3, 15), 1);
    assert_eq!(bit(X0 | X1 | X2 | X3, 0), 0);
}

#[test]
fn frozen_truth_table_serialization() {
    assert_eq!(serialize_truth_table(0xAAAA), "0xAAAA");
    assert_eq!(serialize_truth_table(0x000F), "0x000F");
    assert_eq!(serialize_truth_table(0), "0x0000");

    // Deserialization accepts any base-16 spelling but round-trips the canonical
    // form.
    for spelling in ["0xaaaa", "0XAAAA", "AAAA", " aaaa "] {
        assert_eq!(deserialize_truth_table(spelling).unwrap(), 0xAAAA);
    }
    for tt in [0u16, 1, 0x1234, 0xFFFF] {
        assert_eq!(
            deserialize_truth_table(&serialize_truth_table(tt)).unwrap(),
            tt
        );
    }
    assert!(deserialize_truth_table("0x10000").is_err());
    assert_eq!(MASK_16, 0xFFFF);
}

#[test]
fn frozen_diagnostic_operators() {
    // Never part of the synthesis language; argument order is frozen.
    assert_eq!(tt_xor(X0, X1), (X0 & !X1) | (!X0 & X1));
    assert_eq!(tt_mux(X0, X1, X2), (X0 & X1) | (!X0 & X2));
    assert_eq!(tt_maj(X0, X1, X2), (X0 & X1) | (X0 & X2) | (X1 & X2));

    // MUX selects `if_true` where `select` is 1.
    for index in 0..16u32 {
        let selected = if bit(X0, index) == 1 {
            bit(X1, index)
        } else {
            bit(X2, index)
        };
        assert_eq!(bit(tt_mux(X0, X1, X2), index), selected);
    }
}

// ---------------------------------------------------------------------------
// Operator interface and truth-table convention
// ---------------------------------------------------------------------------

#[test]
fn frozen_primitive_operator_truth_tables() {
    assert_eq!(PrimitiveOperator::Not.truth_table(), 0b01);
    assert_eq!(PrimitiveOperator::And.truth_table(), 0b1000);
    assert_eq!(PrimitiveOperator::Or.truth_table(), 0b1110);

    assert_eq!(PrimitiveOperator::Not.arity(), 1);
    assert_eq!(PrimitiveOperator::And.arity(), 2);
    assert_eq!(PrimitiveOperator::Or.arity(), 2);
}

#[test]
fn frozen_operator_truth_table_convention() {
    // An arity-k operator's own table has 2^k bits; parameter #0 is the most
    // significant bit of the assignment index, #(k-1) the least.  Bit j is the
    // output on assignment j.
    let and = PrimitiveOperator::And.truth_table();
    for assignment in 0..4u32 {
        let p0 = (assignment >> 1) & 1;
        let p1 = assignment & 1;
        assert_eq!((and as u32 >> assignment) & 1, p0 & p1);
    }
    let or = PrimitiveOperator::Or.truth_table();
    for assignment in 0..4u32 {
        let p0 = (assignment >> 1) & 1;
        let p1 = assignment & 1;
        assert_eq!((or as u32 >> assignment) & 1, p0 | p1);
    }
    let not = PrimitiveOperator::Not.truth_table();
    for assignment in 0..2u32 {
        assert_eq!((not as u32 >> assignment) & 1, 1 - assignment);
    }
}

#[test]
fn frozen_concept_identity() {
    // Primitives keep fixed global identities.
    for primitive in [
        PrimitiveOperator::Not,
        PrimitiveOperator::And,
        PrimitiveOperator::Or,
    ] {
        let op = Operator::for_primitive(primitive);
        assert!(op.is_primitive());
        assert!(matches!(op.concept_id(), "NOT" | "AND" | "OR"));
    }

    // Learned ids are `c{arity}_{16 lowercase hex}`.
    let xor = compute_concept_id(2, 0b0110).unwrap();
    assert!(xor.starts_with("c2_"));
    assert_eq!(xor.len(), 3 + CONCEPT_ID_HASH_LEN);
    assert!(
        xor[3..]
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );

    // Permutation-equivalent abstractions share a concept id; genuinely
    // different semantics do not.
    let projection = compute_concept_id(2, 0b1100).unwrap();
    let swapped = compute_concept_id(2, permute_operator_truth_table(0b1100, 2, &[1, 0])).unwrap();
    assert_eq!(projection, swapped);
    assert_ne!(projection, xor);

    // Arity is part of the identity, so the same bit pattern at a different
    // arity is a different concept.
    assert_ne!(compute_concept_id(1, 0b10).unwrap(), projection);
}

#[test]
fn frozen_operator_order() {
    // Primitives first in frozen order, then learned operators by ascending
    // concept id — regardless of the order they are supplied in.
    let learned_a = Operator::new("c2_0000000000000001", "F", 2, 0b0110, 3, vec![], false).unwrap();
    let learned_b = Operator::new("c2_0000000000000002", "G", 2, 0b0001, 3, vec![], false).unwrap();
    let unsorted = vec![
        learned_b.clone(),
        Operator::for_primitive(PrimitiveOperator::Or),
        learned_a.clone(),
        Operator::for_primitive(PrimitiveOperator::Not),
        Operator::for_primitive(PrimitiveOperator::And),
    ];
    let sorted = sort_operators(&unsorted);
    let ids: Vec<&str> = sorted.iter().map(|op| op.concept_id()).collect();
    assert_eq!(
        ids,
        vec![
            "NOT",
            "AND",
            "OR",
            "c2_0000000000000001",
            "c2_0000000000000002"
        ]
    );

    // The frozen primitive list is already in that order.
    let primitives: Vec<&str> = PRIMITIVE_OPERATORS
        .iter()
        .map(|op| op.concept_id())
        .collect();
    assert_eq!(primitives, vec!["NOT", "AND", "OR"]);
}

// ---------------------------------------------------------------------------
// Pricing hash
// ---------------------------------------------------------------------------

fn xor_library() -> aud::abstraction::SearchLibrary {
    // XOR(#0, #1) = AND(OR(#0,#1), NOT(AND(#0,#1)))
    let body = parse("AND(OR(#0, #1), NOT(AND(#0, #1)))").unwrap();
    let abstraction = Abstraction::new("XOR", 2, body);
    let mut definitions = BTreeMap::new();
    let operator = learned_operator(&abstraction, &definitions).unwrap();
    definitions.insert(operator.concept_id().to_owned(), abstraction);

    let mut operators = PRIMITIVE_OPERATORS.to_vec();
    operators.push(operator);
    aud::abstraction::SearchLibrary::new(operators).with_abstractions(definitions)
}

#[test]
fn frozen_pricing_signature_fields() {
    let signature = library_pricing_signature(&PRIMITIVE_OPERATORS.to_vec());
    assert_eq!(
        signature,
        "[{\"arity\": 1, \"concept_id\": \"NOT\", \"is_primitive\": true, \
         \"truth_table\": 1, \"weight\": 1}, \
         {\"arity\": 2, \"concept_id\": \"AND\", \"is_primitive\": true, \
         \"truth_table\": 8, \"weight\": 1}, \
         {\"arity\": 2, \"concept_id\": \"OR\", \"is_primitive\": true, \
         \"truth_table\": 14, \"weight\": 1}]"
    );
}

#[test]
fn pricing_hash_is_order_independent_but_weight_sensitive() {
    let cost_model = core_cost_model();
    let base = aud::abstraction::SearchLibrary::new(PRIMITIVE_OPERATORS.to_vec());
    let shuffled = aud::abstraction::SearchLibrary::new(vec![
        Operator::for_primitive(PrimitiveOperator::Or),
        Operator::for_primitive(PrimitiveOperator::Not),
        Operator::for_primitive(PrimitiveOperator::And),
    ]);
    assert_eq!(
        library_hash(&base, 1_000, &cost_model).unwrap(),
        library_hash(&shuffled, 1_000, &cost_model).unwrap(),
        "the signature sorts operators, so supply order cannot change the price key"
    );

    // Budget, cost-model id, and library membership are all in the key.
    let hash = library_hash(&base, 1_000, &cost_model).unwrap();
    assert_ne!(hash, library_hash(&base, 1_001, &cost_model).unwrap());
    assert_ne!(
        hash,
        library_hash(&base, 1_000, &CostModel::new("other_model", 1).unwrap()).unwrap()
    );
    assert_ne!(
        hash,
        library_hash(&xor_library(), 1_000, &cost_model).unwrap()
    );
    assert_eq!(hash.len(), 64);
}

#[test]
fn realization_metadata_is_excluded_from_the_pricing_hash() {
    // Re-deriving the same vocabulary by a different route must hit the cache.
    let cost_model = core_cost_model();
    let plain = xor_library();
    let annotated = xor_library().with_lineage_metadata(BTreeMap::from([(
        "mined_at_checkpoint".to_owned(),
        aud::schemas::ConfigValue::Int(7),
    )]));
    assert_eq!(
        library_hash(&plain, 5_000, &cost_model).unwrap(),
        library_hash(&annotated, 5_000, &cost_model).unwrap()
    );
}

// ---------------------------------------------------------------------------
// Reference enumeration order
// ---------------------------------------------------------------------------

#[test]
fn frozen_version_strings() {
    assert_eq!(DSL_VERSION, "0.1.0");
    assert_eq!(ENUMERATION_ORDER_VERSION, "1.0.0");
    assert_eq!(SCHEMA_VERSION, "1.0.0");
}

#[test]
fn variables_receive_the_first_ranks_in_index_order() {
    let result = enumerate_programs(EnumeratorInputs::new(PRIMITIVE_OPERATORS.to_vec(), 200))
        .expect("base enumeration is well configured");

    // Terminal variables are logical candidates at language cost 1 and are
    // ranked before any operator application, in x0, x1, x2, x3 order.
    for (offset, tt) in [X0, X1, X2, X3].into_iter().enumerate() {
        let rep = &result.representatives[&tt];
        assert_eq!(rep.language_cost, 1);
        assert_eq!(rep.discovery_rank, offset as u32 + 1, "rank of variable");
    }
    assert_eq!(result.discovery_order_by_cost[&1], vec![X0, X1, X2, X3]);

    // Language costs increase monotonically: each cost level's first discovery
    // ranks after every earlier level's last.
    let mut previous_max = 0;
    for reps in result.representatives_by_cost.values() {
        let min_rank = reps.iter().map(|r| r.discovery_rank).min().unwrap();
        let max_rank = reps.iter().map(|r| r.discovery_rank).max().unwrap();
        assert!(min_rank > previous_max);
        previous_max = max_rank;
    }
}

#[test]
fn duplicate_semantics_consume_budget_and_first_representative_wins() {
    let result = enumerate_programs(EnumeratorInputs::new(PRIMITIVE_OPERATORS.to_vec(), 5_000))
        .expect("base enumeration is well configured");

    // A rank is assigned before semantic deduplication, so ranks outnumber
    // retained semantics.
    assert!(result.logical_candidate_rank > result.retained_count() as u64);

    // The retained representative is the first one discovered: its own recorded
    // rank matches the discovery table, and no later program replaced it.
    for (tt, rank) in &result.discovery_rank {
        assert_eq!(result.representatives[tt].discovery_rank, *rank);
    }
}

#[test]
fn chunk_size_and_tracing_do_not_change_results() {
    let run = |chunk: usize, tracing: bool| {
        enumerate_programs(
            EnumeratorInputs::new(PRIMITIVE_OPERATORS.to_vec(), 3_000)
                .with_chunk_size(chunk)
                .with_diagnostic_tracing(tracing),
        )
        .unwrap()
    };
    let baseline = run(1, false);
    for (chunk, tracing) in [(7usize, false), (64, true), (1_000, false)] {
        let other = run(chunk, tracing);
        assert_eq!(other.discovery_table_hash, baseline.discovery_table_hash);
        assert_eq!(other.discovery_rank, baseline.discovery_rank);
        assert_eq!(
            other.logical_candidate_rank,
            baseline.logical_candidate_rank
        );
    }
}
