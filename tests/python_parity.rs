//! Cross-implementation conformance against the Python reference enumerator.
//!
//! Every expected value in this file was captured by running
//! `aud.reference_enumerator.enumerate_programs` from `src/aud/` on the same
//! inputs.  The frozen enumeration order is only meaningful if both
//! implementations agree candidate for candidate, so these are contract tests:
//! a diff here means one of the two ports drifted, not that a test needs
//! updating.

use aud::abstraction::SearchLibrary;
use aud::enumerator::{
    CandidateCount, EnumeratorInputs, StopStatus, core_cost_model, enumerate_core,
    enumerate_programs,
};
use aud::operators::{Operator, PRIMITIVE_OPERATORS};
use aud::pricing::{library_hash, price_library};

fn base() -> Vec<Operator> {
    PRIMITIVE_OPERATORS.to_vec()
}

#[test]
fn discovery_tables_match_the_python_reference() {
    let expected: [(u64, u64, usize, &str); 3] = [
        (
            200,
            200,
            86,
            "81503f031d4137e61ba7571d542531737d24f5258b48630cceb4d664b58cb165",
        ),
        (
            2_000,
            2_000,
            498,
            "b4665a664711b72753a822825800778f8c38ffdef3466fa2037e3cd82e588b3c",
        ),
        (
            5_000,
            5_000,
            1122,
            "b1cf132c9d929e076d731d7dec9be9c4fe602ee633bd851fcb613484003448bd",
        ),
    ];
    for (budget, rank, retained, hash) in expected {
        let result = enumerate_core(base(), budget).unwrap();
        assert_eq!(
            result.status,
            StopStatus::BudgetExhausted,
            "budget {budget}"
        );
        assert_eq!(result.logical_candidate_rank, rank, "budget {budget}");
        assert_eq!(result.retained_count(), retained, "budget {budget}");
        assert_eq!(result.discovery_table_hash, hash, "budget {budget}");
    }
}

#[test]
fn candidate_counters_match_the_python_reference() {
    let result = enumerate_core(base(), 3_000).unwrap();
    let counters = &result.candidate_counters;

    // (operator, raw_tuples, symmetry_pruned, considered, retained, duplicates)
    let by_operator: [(&str, u64, u64, u64, u64, u64); 4] = [
        ("AND", 3840, 1910, 1930, 371, 1559),
        ("NOT", 366, 0, 366, 148, 218),
        ("OR", 1322, 622, 700, 144, 556),
        ("VARIABLE", 4, 0, 4, 4, 0),
    ];
    assert_eq!(counters.by_operator.len(), by_operator.len());
    for (id, raw, pruned, considered, retained, duplicates) in by_operator {
        assert_eq!(
            counters.by_operator[id],
            CandidateCount {
                raw_tuples: raw,
                symmetry_pruned: pruned,
                considered,
                retained,
                duplicates,
            },
            "operator {id}"
        );
    }

    // (language_cost, raw_tuples, considered, retained)
    let by_cost: [(u32, u64, u64, u64); 8] = [
        (1, 4, 4, 4),
        (2, 4, 4, 4),
        (3, 36, 24, 12),
        (4, 76, 44, 38),
        (5, 262, 154, 32),
        (6, 832, 432, 176),
        (7, 1584, 892, 100),
        (8, 2734, 1446, 301),
    ];
    assert_eq!(counters.by_cost.len(), by_cost.len());
    for (cost, raw, considered, retained) in by_cost {
        let count = counters.by_cost[&cost];
        assert_eq!(
            (count.raw_tuples, count.considered, count.retained),
            (raw, considered, retained),
            "language cost {cost}"
        );
    }

    // The first eight partition keys, in the frozen counter order.
    let partitions: [(u32, &str, &[u32], u64, u64); 8] = [
        (1, "VARIABLE", &[], 4, 4),
        (2, "NOT", &[1], 4, 4),
        (3, "AND", &[1, 1], 16, 10),
        (3, "NOT", &[2], 4, 4),
        (3, "OR", &[1, 1], 16, 10),
        (4, "AND", &[1, 2], 16, 16),
        (4, "AND", &[2, 1], 16, 0),
        (4, "NOT", &[3], 12, 12),
    ];
    for (i, &(cost, id, children, raw, considered)) in partitions.iter().enumerate() {
        let (key, count) = counters
            .by_child_cost_partition
            .iter()
            .nth(i)
            .unwrap_or_else(|| panic!("missing partition #{i}"));
        assert_eq!(
            (
                key.language_cost,
                key.operator_id.as_str(),
                key.child_costs.as_slice(),
                count.raw_tuples,
                count.considered
            ),
            (cost, id, children, raw, considered),
            "partition #{i}"
        );
    }
}

#[test]
fn the_trace_matches_the_python_reference_candidate_for_candidate() {
    let inputs = EnumeratorInputs::new(base(), 14).with_diagnostic_tracing(true);
    let result = enumerate_programs(inputs).unwrap();

    /// `(rank, operator, child_costs, child_ranks, semantics, ast_text, retained)`
    type TraceRow = (
        u64,
        &'static str,
        &'static [u32],
        &'static [u32],
        u16,
        &'static str,
        bool,
    );

    let expected: [TraceRow; 14] = [
        (1, "VARIABLE", &[], &[], 0xFF00, "x0", true),
        (2, "VARIABLE", &[], &[], 0xF0F0, "x1", true),
        (3, "VARIABLE", &[], &[], 0xCCCC, "x2", true),
        (4, "VARIABLE", &[], &[], 0xAAAA, "x3", true),
        (5, "NOT", &[1], &[1], 0x00FF, "NOT(x0)", true),
        (6, "NOT", &[1], &[2], 0x0F0F, "NOT(x1)", true),
        (7, "NOT", &[1], &[3], 0x3333, "NOT(x2)", true),
        (8, "NOT", &[1], &[4], 0x5555, "NOT(x3)", true),
        (9, "NOT", &[2], &[5], 0xFF00, "NOT(NOT(x0))", false),
        (10, "NOT", &[2], &[6], 0xF0F0, "NOT(NOT(x1))", false),
        (11, "NOT", &[2], &[7], 0xCCCC, "NOT(NOT(x2))", false),
        (12, "NOT", &[2], &[8], 0xAAAA, "NOT(NOT(x3))", false),
        (13, "AND", &[1, 1], &[1, 1], 0xFF00, "AND(x0, x0)", false),
        (14, "AND", &[1, 1], &[1, 2], 0xF000, "AND(x0, x1)", true),
    ];
    assert_eq!(result.trace.len(), expected.len());
    for (event, (rank, id, costs, ranks, semantics, text, retained)) in
        result.trace.iter().zip(expected)
    {
        assert_eq!(
            (
                event.rank,
                event.operator_id.as_str(),
                event.child_costs.as_slice(),
                event.child_discovery_ranks.as_slice(),
                event.semantics,
                event.ast_text.as_str(),
                event.retained
            ),
            (rank, id, costs, ranks, semantics, text, retained),
            "trace event #{rank}"
        );
    }
}

#[test]
fn the_resource_ceiling_matches_the_python_reference() {
    let inputs = EnumeratorInputs::new(base(), 1_000).with_resource_ceiling(10);
    let result = enumerate_programs(inputs).unwrap();
    assert_eq!(result.status, StopStatus::ResourceCeilingFailure);
    assert_eq!(result.logical_candidate_rank, 10);
}

/// The pricing cache key must be byte-identical across the two ports, or a
/// price computed by one implementation is silently invisible to the other.
///
/// Expected digests were produced by `aud.pricing.library_hash` over the base
/// primitives and the core cost model.  The value depends on the *compact*
/// separators the payload is dumped with — the operator signature itself uses
/// `json.dumps` defaults — so this pins that distinction too.
#[test]
fn library_pricing_hashes_match_the_python_reference() {
    let library = SearchLibrary::base();
    let model = core_cost_model();
    let expected: [(u64, &str); 3] = [
        (
            0,
            "be6d0cc4036ab0a64e8c1a93a93fe8e5d746b218b4ab66d503263371a674c56e",
        ),
        (
            200,
            "3752bc7168c6c98c513d64f36a08de1c6b97daa214342c64815ea94c55989687",
        ),
        (
            5_000,
            "55366894f10ae437db6009720a8915088e135e4812608a523b93747e687e2e76",
        ),
    ];
    for (budget, digest) in expected {
        assert_eq!(
            library_hash(&library, budget, &model).unwrap(),
            digest,
            "library hash at budget {budget}"
        );
    }
}

/// A priced table must agree with the enumeration it was built from, entry for
/// entry, and its discovery-table hash must match the frozen Python digest.
#[test]
fn priced_tables_agree_with_the_reference_enumeration() {
    let priced = price_library(&SearchLibrary::base(), 2_000, &core_cost_model()).unwrap();
    assert_eq!(
        priced.discovery_table_hash,
        "b4665a664711b72753a822825800778f8c38ffdef3466fa2037e3cd82e588b3c"
    );
    assert_eq!(priced.retained_count, 498);
    assert_eq!(priced.logical_candidate_count, 2_000);

    let result = enumerate_core(base(), 2_000).unwrap();
    for (&semantics, rep) in &result.representatives {
        let price = priced.lookup(semantics).unwrap();
        assert!(price.solved);
        assert_eq!(price.discovery_rank, Some(u64::from(rep.discovery_rank)));
        assert_eq!(price.language_cost, Some(u64::from(rep.language_cost)));
        assert_eq!(price.representative_ast.as_ref(), Some(&rep.ast));
    }
}
