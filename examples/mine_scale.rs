//! Timing probe: mine the enumerator's own retained representatives.
use aud::enumerator::enumerate_core;
use aud::mine::{MineConfig, mine};
use aud::operators::PRIMITIVE_OPERATORS;
use std::time::Instant;

fn main() {
    for budget in [2_000u64, 5_000, 20_000] {
        let result = enumerate_core(PRIMITIVE_OPERATORS.to_vec(), budget).unwrap();
        let corpus: Vec<_> = result
            .representatives
            .values()
            .map(|r| r.ast.clone())
            .collect();
        let max_cost = corpus
            .iter()
            .map(aud::ast::language_cost)
            .max()
            .unwrap_or(0);
        let start = Instant::now();
        let mined = mine(&corpus, &MineConfig::default()).unwrap();
        let elapsed = start.elapsed();
        println!(
            "budget {budget:>6}: {:>4} programs (max cost {max_cost}) -> {} abstractions, \
             cost {} -> {} ({:.3}), {:?}",
            corpus.len(),
            mined.abstractions.len(),
            mined.original_cost,
            mined.final_cost,
            mined.compression_ratio,
            elapsed
        );
        for a in &mined.abstractions {
            println!(
                "    {} arity {} net {:+} uses {} body {}",
                a.concept_id(),
                a.arity(),
                a.utility.net,
                a.num_uses,
                aud::ast::to_text(&a.abstraction.body)
            );
        }
    }
}
