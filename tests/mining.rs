//! End-to-end: mine a library, then search with it.
//!
//! The unit tests in `mine.rs` check that mining compresses a corpus and
//! preserves its meaning.  Those are necessary but not sufficient — the reason
//! the experiment mines at all is that a learned library is supposed to change
//! what the *enumerator* does.  These tests close that loop: they take a mined
//! library through `SearchLibrary`, hand it to the enumerator, and check that it
//! is accepted, that it stays exact, and that it actually moves the search.

use aud::ast::{Library, Node, expand, language_cost};
use aud::enumerator::{EnumeratorInputs, core_cost_model, enumerate_programs};
use aud::mine::{MineConfig, mine};
use aud::operators::{
    PRIMITIVE_OPERATORS, PrimitiveOperator::And, PrimitiveOperator::Not, PrimitiveOperator::Or,
};
use aud::pricing::price_library;
use aud::semantics::{X0, X1, tt_xor};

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

/// `XOR(x_a, x_b)` written out in the base DSL.
fn xor_program(a: u32, b: u32) -> Node {
    and(or(var(a), var(b)), not(and(var(a), var(b))))
}

/// Four XOR instances: a corpus with one obvious shared abstraction.
fn xor_corpus() -> Vec<Node> {
    vec![
        xor_program(0, 1),
        xor_program(2, 3),
        xor_program(0, 2),
        xor_program(1, 3),
    ]
}

/// The enumerator independently re-validates every learned operator it is given
/// (arity, semantics, and that dependencies are themselves active).  A mined
/// library must satisfy all of it without any massaging at the call site.
#[test]
fn a_mined_library_is_accepted_by_the_enumerator() {
    let mined = mine(&xor_corpus(), &MineConfig::default()).unwrap();
    let library = mined.to_search_library();
    library.validate().unwrap();

    let inputs = EnumeratorInputs::new(library.operators().to_vec(), 500)
        .with_abstraction_library(library.abstractions().clone());
    let result = enumerate_programs(inputs).unwrap();
    assert!(result.retained_count() > 0);
}

/// Learned operators must not break exactness: every program the enumerator
/// retains has to mean what its truth table says, after full expansion.
#[test]
fn programs_built_from_mined_operators_stay_exact() {
    let mined = mine(&xor_corpus(), &MineConfig::default()).unwrap();
    let library = mined.to_search_library();

    let inputs = EnumeratorInputs::new(library.operators().to_vec(), 2_000)
        .with_abstraction_library(library.abstractions().clone());
    let result = enumerate_programs(inputs).unwrap();

    let definitions = library.abstractions();
    for (&semantics, rep) in &result.representatives {
        let expanded = expand(&rep.ast, definitions).unwrap();
        let recomputed = aud::ast::evaluate_truth_table(&expanded, &Library::new(), &[]).unwrap();
        assert_eq!(
            recomputed,
            semantics,
            "expanded program disagrees with its truth table: {}",
            aud::ast::to_text(&rep.ast)
        );
    }
}

/// The point of the whole exercise: after mining XOR, XOR should be cheap.
///
/// With the base primitives, `XOR(x0, x1)` costs 8 nodes and is found late.
/// With the mined library it is a single call, so it must be reachable at a
/// strictly lower language cost and a strictly earlier discovery rank.
#[test]
fn mining_lowers_the_cost_of_the_mined_concept() {
    let target = tt_xor(X0, X1);
    let budget = 5_000;

    let base =
        enumerate_programs(EnumeratorInputs::new(PRIMITIVE_OPERATORS.to_vec(), budget)).unwrap();
    let base_rep = base
        .representatives
        .get(&target)
        .expect("base search should find XOR within budget");

    let mined = mine(&xor_corpus(), &MineConfig::default()).unwrap();
    let library = mined.to_search_library();
    let learned = enumerate_programs(
        EnumeratorInputs::new(library.operators().to_vec(), budget)
            .with_abstraction_library(library.abstractions().clone()),
    )
    .unwrap();
    let learned_rep = learned
        .representatives
        .get(&target)
        .expect("mined search should find XOR within budget");

    assert!(
        learned_rep.language_cost < base_rep.language_cost,
        "language cost did not drop: base {} vs mined {}",
        base_rep.language_cost,
        learned_rep.language_cost
    );
    assert!(
        learned_rep.discovery_rank < base_rep.discovery_rank,
        "discovery rank did not improve: base {} vs mined {}",
        base_rep.discovery_rank,
        learned_rep.discovery_rank
    );
    // The mined abstraction is XOR itself, so one call suffices.
    assert_eq!(learned_rep.language_cost, 3);
}

/// A mined library must be priceable, since pricing is how the experiment
/// measures search effort.  Its hash must also be stable across runs.
#[test]
fn a_mined_library_can_be_priced_reproducibly() {
    let mined = mine(&xor_corpus(), &MineConfig::default()).unwrap();
    let library = mined.to_search_library();
    let model = core_cost_model();

    let first = price_library(&library, 1_000, &model).unwrap();
    let second = price_library(&library, 1_000, &model).unwrap();
    assert_eq!(first.discovery_table_hash, second.discovery_table_hash);
    assert_eq!(first.retained_count, second.retained_count);

    // Pricing must disagree with the base library, or mining changed nothing.
    let base = price_library(&aud::abstraction::SearchLibrary::base(), 1_000, &model).unwrap();
    assert_ne!(first.discovery_table_hash, base.discovery_table_hash);
}

/// Mining must never make a corpus program more expensive to write down.
#[test]
fn every_rewritten_program_is_at_least_as_cheap() {
    let corpus = xor_corpus();
    let mined = mine(&corpus, &MineConfig::default()).unwrap();
    for (original, rewritten) in corpus.iter().zip(&mined.rewritten) {
        assert!(
            language_cost(rewritten) <= language_cost(original),
            "rewrite grew a program: {} -> {}",
            aud::ast::to_text(original),
            aud::ast::to_text(rewritten)
        );
    }
    assert!(mined.final_cost < mined.original_cost);
}

/// Mining a corpus drawn from all four variables must not smuggle a specific
/// variable into an abstraction body — bodies are pure functions of parameters.
///
/// The corpus covers all six variable pairs, so every variable appears in
/// several occurrences of the winning pattern.  If the miner were keying on
/// variable identity anywhere, a body here would come back mentioning one.
#[test]
fn mined_bodies_never_reference_a_base_variable() {
    let corpus: Vec<Node> = [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)]
        .into_iter()
        .map(|(a, b)| xor_program(a, b))
        .collect();

    let mined = mine(&corpus, &MineConfig::default()).unwrap();
    assert!(!mined.abstractions.is_empty(), "nothing was mined");
    for abstraction in mined.abstractions.iter().map(|a| &a.abstraction) {
        let mut stack = vec![&abstraction.body];
        while let Some(node) = stack.pop() {
            assert!(
                !matches!(node, Node::Variable { .. }),
                "abstraction {} references a base variable",
                abstraction.concept_id
            );
            stack.extend(node.children());
        }
    }
}

/// An incompressible corpus must mine nothing rather than pay for an
/// abstraction that does not earn its definition cost.
///
/// `AND(#0, OR(#1, #2))` occurs in all four programs and saves one node per
/// site, but costs five to define — a net loss of one. The MDL objective has to
/// reject it.
#[test]
fn an_abstraction_that_does_not_pay_for_itself_is_rejected() {
    let corpus = vec![
        and(var(0), or(var(1), var(2))),
        and(var(1), or(var(2), var(3))),
        and(var(2), or(var(3), var(0))),
        and(var(3), or(var(0), var(1))),
    ];
    let mined = mine(&corpus, &MineConfig::default()).unwrap();
    assert!(mined.abstractions.is_empty());
    assert_eq!(mined.original_cost, mined.final_cost);
}
