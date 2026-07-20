//! Survey which base-complexity bins each regime can actually fill (§8.4, §10.1).
//!
//! §8.4 forbids hard-coding bins before the exact four-input cost distribution
//! has been seen, and §10.1 asks for two things before choosing: the exact
//! `base_mincost` distribution, and the available target counts per regime.
//! This prints both, plus the per-regime reachable count for every candidate
//! contiguous three-bin split, so the choice is made from data.
//!
//! It **chooses nothing**.  Bins are a preregistered decision recorded in the
//! frozen benchmark manifest (§8.4); this only says which choices are feasible.

use std::collections::{BTreeMap, BTreeSet};

use aud::mincost::{ARTIFACT_FILENAME, DEFAULT_ARTIFACT_DIRECTORY, load_base_complexity_artifact};
use aud::rng::Rng;
use aud::semantics::TruthTable;
use aud::taskgen::{Generator, Regime, TargetFilter};

/// Draws per regime.  The reachable set saturates well before this; the run
/// prints how much the last tenth of the draws added so saturation is visible.
const DRAWS: usize = 4_000_000;

fn main() {
    let path = std::path::Path::new(DEFAULT_ARTIFACT_DIRECTORY).join(ARTIFACT_FILENAME);
    let tables = load_base_complexity_artifact(&path).expect("committed base-complexity artifact");
    let filter = TargetFilter::semantic();

    // Reachable, §8.2-valid targets per regime, and when each was first seen.
    let mut reachable: BTreeMap<&str, BTreeSet<TruthTable>> = BTreeMap::new();
    let mut late_growth: BTreeMap<&str, usize> = BTreeMap::new();
    for regime in Regime::ALL {
        let mut generator = Generator::new(regime, Rng::from_seed(20_260_720));
        let mut targets = BTreeSet::new();
        let mut at_ninety_percent = 0;
        for draw in 0..DRAWS {
            if draw == DRAWS / 10 * 9 {
                at_ninety_percent = targets.len();
            }
            if let Ok(truth_table) = filter.check(&generator.draw_program()) {
                targets.insert(truth_table);
            }
        }
        late_growth.insert(regime.label(), targets.len() - at_ninety_percent);
        reachable.insert(regime.label(), targets);
    }

    let max_cost = *tables.mincost.iter().max().unwrap();

    println!("distinct §8.2-valid targets reachable per regime, by exact base_mincost");
    println!("(from {DRAWS} draws each; 'universe' is all 65,536 functions)\n");
    print!("{:>4} {:>9}", "cost", "universe");
    for regime in Regime::ALL {
        print!(" {:>7}", regime.label());
    }
    println!();

    for cost in 1..=max_cost {
        let universe = tables.mincost.iter().filter(|&&c| c == cost).count();
        if universe == 0 {
            continue;
        }
        print!("{cost:>4} {universe:>9}");
        for regime in Regime::ALL {
            let count = reachable[regime.label()]
                .iter()
                .filter(|&&tt| tables.mincost[tt as usize] == cost)
                .count();
            print!(" {count:>7}");
        }
        println!();
    }

    println!("\nreachable totals, and growth over the final 10% of draws (saturation check)");
    for regime in Regime::ALL {
        println!(
            "  {:<5} {:>6} targets  (+{} in the last {} draws)",
            regime.label(),
            reachable[regime.label()].len(),
            late_growth[regime.label()],
            DRAWS / 10
        );
    }

    let cell = |low: u32, high: u32, regime: Regime| -> usize {
        reachable[regime.label()]
            .iter()
            .filter(|&&tt| {
                let cost = tables.mincost[tt as usize];
                low <= cost && cost <= high
            })
            .count()
    };

    // Equal-width, adjacent easy/middle/hard bins over a contiguous window.
    //
    // Ranking *all* splits by their weakest cell just rewards width — a bin
    // spanning costs 1..13 wins on volume while saying nothing about difficulty.
    // Equal width keeps the three bins comparable, which is the point of binning.
    println!("\ncontiguous equal-width easy/middle/hard splits whose weakest cell clears 340");
    println!("(the §8.5 default quota: per_bin_per_stream 34 x oversample 10)\n");
    let mut splits = Vec::new();
    for width in 1..=4u32 {
        for low in 1..=max_cost.saturating_sub(3 * width - 1) {
            let bins = [
                (low, low + width - 1),
                (low + width, low + 2 * width - 1),
                (low + 2 * width, low + 3 * width - 1),
            ];
            let weakest = Regime::ALL
                .into_iter()
                .flat_map(|regime| bins.iter().map(move |&(low, high)| cell(low, high, regime)))
                .min()
                .unwrap_or(0);
            if weakest >= 340 {
                splits.push((weakest, width, bins));
            }
        }
    }
    splits.sort_by_key(|split| std::cmp::Reverse(split.0));
    for (weakest, width, bins) in splits.iter().take(8) {
        println!(
            "  weakest cell {weakest:>5}   width {width}   easy {:?}  middle {:?}  hard {:?}",
            bins[0], bins[1], bins[2]
        );
        print!("      per regime ");
        for regime in Regime::ALL {
            let counts: Vec<usize> = bins
                .iter()
                .map(|&(low, high)| cell(low, high, regime))
                .collect();
            print!(" {}{:?}", regime.label(), counts);
        }
        println!("\n");
    }
    if splits.is_empty() {
        println!("  none — no equal-width contiguous split fills every regime");
    }
    println!(
        "Global dedup makes the regimes compete for overlapping targets, so a cell\n\
         should clear 340 with real margin, not just barely."
    );
}
