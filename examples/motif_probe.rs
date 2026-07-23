//! Why is XOR mined but MAJ never is?
//!
//! Splits the question into the three places a candidate can die:
//!
//! 1. it never **occurs** in the solved representatives, so nothing can propose it;
//! 2. it occurs but does not **pay** (net MDL utility below `min_utility`);
//! 3. it occurs and pays, but the greedy miner **prefers something else**.
//!
//! Each has a different fix, and only the third is a miner-configuration
//! problem. `rescore_and_rewrite` answers 1 and 2 directly: it reports how many
//! times a handcrafted body actually matches the corpus and what committing it
//! would be worth. Mining the same corpus answers 3.
//!
//! ```text
//! cargo run --release --example motif_probe -- benchmarks/manifest/benchmark_manifest.json
//! ```

use aud::abstraction::SearchLibrary;
use aud::ast::{Abstraction, Library, Node, operator_truth_table, to_text};
use aud::benchmark::load_benchmark_manifest;
use aud::enumerator::CostModel;
use aud::mine::{MineConfig, mine, rescore_and_rewrite};
use aud::operators::PrimitiveOperator::{And, Not, Or};
use aud::operators::compute_concept_id;
use aud::pricing::price_library;
use aud::taskgen::Regime;

fn param(index: u32) -> Node {
    Node::parameter(index)
}

fn and(left: Node, right: Node) -> Node {
    Node::primitive(And, vec![left, right])
}

fn or(left: Node, right: Node) -> Node {
    Node::primitive(Or, vec![left, right])
}

fn not(child: Node) -> Node {
    Node::primitive(Not, vec![child])
}

/// The three generator-only motifs, written exactly as `taskgen` lowers them.
fn motifs() -> Vec<(&'static str, Abstraction)> {
    vec![
        (
            "XOR",
            Abstraction::new(
                "xor",
                2,
                and(or(param(0), param(1)), not(and(param(0), param(1)))),
            ),
        ),
        (
            "MUX",
            Abstraction::new(
                "mux",
                3,
                or(and(param(0), param(1)), and(not(param(0)), param(2))),
            ),
        ),
        (
            "MAJ",
            Abstraction::new(
                "maj",
                3,
                or(
                    or(and(param(0), param(1)), and(param(0), param(2))),
                    and(param(1), param(2)),
                ),
            ),
        ),
    ]
}

fn main() {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "benchmarks/manifest/benchmark_manifest.json".to_owned());
    let manifest = load_benchmark_manifest(std::path::Path::new(&path)).expect("manifest");
    let budget = 372_542;

    println!("Pricing the base DSL at B={budget} ...");
    let priced =
        price_library(&SearchLibrary::base(), budget, &CostModel::default()).expect("base pricing");

    let stream = &manifest.streams[0];
    for regime in Regime::ALL {
        // The mining corpus a policy would actually see: the representatives the
        // base enumerator retained for the targets it solved (§9.2).
        let corpus: Vec<Node> = stream
            .tasks
            .iter()
            .filter(|task| task.regime == regime)
            .filter_map(|task| priced.lookup(task.target_truth_table).ok())
            .filter_map(|price| price.representative_ast)
            .collect();

        println!(
            "\n=== {} — {} solved of 100 ===",
            regime.label(),
            corpus.len()
        );
        if corpus.is_empty() {
            continue;
        }

        for (name, abstraction) in motifs() {
            // The motifs are base-primitive definitions with no library
            // dependencies, probed under the primary (`lambda = 0`) cost model.
            let (utility, uses, _) =
                rescore_and_rewrite(&corpus, &abstraction, &Library::new(), 0.0).expect("rescore");
            println!(
                "  {name}  occurs in corpus: {uses:>4} uses   \
                 net utility {:>6}  (saving {}, definition {})",
                utility.net, utility.corpus_saving, utility.definition_cost
            );
        }

        // What the miner actually commits when left to its own objective.
        let mined = mine(
            &corpus,
            &MineConfig {
                iterations: 3,
                ..MineConfig::default()
            },
        )
        .expect("mining");
        println!("  miner commits (3 iterations):");
        for candidate in &mined.abstractions {
            println!(
                "    arity {} net {:>5} uses {:>4}  {}",
                candidate.arity(),
                candidate.utility.net,
                candidate.num_uses,
                to_text(&candidate.abstraction.body)
            );
        }

        // Semantic check, immune to how the syntactic matcher treats
        // commutativity and re-association: concept ids are content-addressed
        // over (arity, canonical truth table), so *any* realization of MAJ
        // hashes to MAJ's id. If 20 greedy iterations never reach it, the
        // motif is genuinely absent rather than merely written differently.
        let deep = mine(
            &corpus,
            &MineConfig {
                iterations: 20,
                ..MineConfig::default()
            },
        )
        .expect("deep mining");
        let committed: Vec<&str> = deep
            .abstractions
            .iter()
            .map(|candidate| candidate.concept_id())
            .collect();
        let mut hits = Vec::new();
        for (name, abstraction) in motifs() {
            let truth_table = operator_truth_table(&abstraction, &Library::new()).unwrap();
            let id = compute_concept_id(abstraction.arity, truth_table).unwrap();
            if committed.contains(&id.as_str()) {
                hits.push(name);
            }
        }
        println!(
            "  20 iterations commit {} concepts; motifs reached semantically: {}",
            committed.len(),
            if hits.is_empty() {
                "none".to_owned()
            } else {
                hits.join(", ")
            }
        );

        // Where does a motif sit in the greedy order, and would a size filter
        // have let it into a bounded library? `N` truncates this list.
        let motif_ids: Vec<(&str, String)> = motifs()
            .iter()
            .map(|(name, abstraction)| {
                let tt = operator_truth_table(abstraction, &Library::new()).unwrap();
                (*name, compute_concept_id(abstraction.arity, tt).unwrap())
            })
            .collect();
        println!("  greedy order (rank, expanded nodes, net, body):");
        for (rank, candidate) in deep.abstractions.iter().enumerate() {
            let nodes =
                aud::ast::expanded_operator_node_count(&candidate.abstraction, &deep.library)
                    .unwrap();
            let tag = motif_ids
                .iter()
                .find(|(_, id)| *id == candidate.concept_id())
                .map_or("", |(name, _)| *name);
            println!(
                "    {:>2}  nodes {:>2}  net {:>5}  {:<4} {}",
                rank + 1,
                nodes,
                candidate.utility.net,
                tag,
                to_text(&candidate.abstraction.body)
            );
        }
    }
}
