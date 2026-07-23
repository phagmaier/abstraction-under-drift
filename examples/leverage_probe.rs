//! Time the §12.7 individual concept-pricing pass and summarize what it finds.
//!
//! `aud analyze` runs the same pass and caches it; this exists to answer "how
//! long, and is the distribution sane?" without touching the cached
//! `analysis/leverage.json` a published figure was drawn from.  It writes
//! nothing.
//!
//! ```text
//! cargo run --release --example leverage_probe
//! cargo run --release --example leverage_probe -- runs/phase5-full-12s
//! ```

use std::collections::BTreeMap;
use std::path::PathBuf;

use aud::analysis::{load_run, measure_concept_leverage};
use aud::enumerator::CostModel;
use aud::stats::median;
use aud::taskgen::Regime;

fn main() {
    let root = PathBuf::from(
        std::env::args()
            .nth(1)
            .unwrap_or_else(|| "runs/stage3-core-12s".to_owned()),
    );
    let run = load_run(&root).expect("the run reloads");
    let started = std::time::Instant::now();
    let measured = measure_concept_leverage(&run, &CostModel::default(), &mut |done, total, id| {
        eprintln!(
            "[{done}/{total}] pricing {id} ({:.1}s)",
            started.elapsed().as_secs_f64()
        );
    })
    .expect("individual concept pricing");

    println!(
        "\n{} promotions, {} distinct concepts, {:.1}s at B = {}",
        measured.rows.len(),
        measured.concepts_priced,
        measured.pricing_seconds,
        measured.budget
    );

    let next: Vec<f64> = measured
        .rows
        .iter()
        .filter_map(|row| row.next_block_leverage)
        .collect();
    println!(
        "next-block leverage: median {:.4}  positive {}  zero {}  negative {}",
        median(&next).unwrap_or(f64::NAN),
        next.iter().filter(|value| **value > 0.0).count(),
        next.iter().filter(|value| **value == 0.0).count(),
        next.iter().filter(|value| **value < 0.0).count(),
    );

    // Regime at creation is where the compression/leverage split shows up, so
    // it is the one breakdown worth printing before the figure exists.
    let mut by_regime: BTreeMap<Regime, Vec<f64>> = BTreeMap::new();
    for row in &measured.rows {
        if let Some(value) = row.next_block_leverage {
            by_regime
                .entry(row.promotion_regime)
                .or_default()
                .push(value);
        }
    }
    println!(
        "\n{:>6}  {:>10}  {:>22}",
        "regime", "promotions", "median next-block gain"
    );
    for (regime, values) in &by_regime {
        println!(
            "{:>6}  {:>10}  {:>22.4}",
            regime.label(),
            values.len(),
            median(values).unwrap_or(f64::NAN)
        );
    }
}
