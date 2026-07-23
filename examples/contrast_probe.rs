//! Recompute the preregistered primary contrasts from a **saved** run.
//!
//! `stats_probe` exercises the same estimators, but it *runs* an experiment
//! in-process to do it. That is the wrong tool for Stage 4: a robustness arm is
//! a finished run on disk, and re-synthesizing it to read its contrasts would
//! both waste the run and risk reporting numbers that no artifact backs.
//!
//! This example closes that gap by loading `runs/<id>/` through
//! [`aud::analysis::load_run`] and handing the reconstructed [`RunIndex`] to the
//! *same* [`aud::stats`] estimators the core result was computed with. There is
//! deliberately no second implementation of any contrast here — a re-derived
//! interval would be free to drift from the one `docs/core_result.md` reports.
//!
//! ```text
//! cargo run --release --example contrast_probe                        # the core run
//! cargo run --release --example contrast_probe -- runs/stage4-n16
//! ```
//!
//! # Reading the output
//!
//! Point estimates are means of the twelve signed per-stream differences and do
//! not depend on the bootstrap. Intervals do: the RNG is threaded through the
//! contrasts in one fixed order (1, 2, 3-S, 3-T, 4-solve, 4-cost), so changing
//! the call order changes the interval widths while leaving every point
//! estimate alone. That order is frozen here to match the sequence that
//! produced `docs/core_run_report.md` §3; running this against the core run
//! reproduces those numbers exactly, which is the check that the loader and the
//! estimator path are both intact.
//!
//! Contrast 5 (compression versus leverage) is not here. It needs the §12.7
//! individual concept-pricing pass, which is `aud analyze`'s job and caches to
//! `analysis/leverage.json`.

use std::collections::BTreeSet;
use std::path::PathBuf;

use aud::analysis::load_run;
use aud::metrics::{RunIndex, mining_blackouts, validate_charged_costs};
use aud::schemas::Policy as PolicyName;
use aud::stats::{
    BootstrapConfig, ConfidenceInterval, Contrast, best_learned_policy_by_cost, bootstrap_rng,
    cumulative_charged_cost_contrast, initial_shift_cost_contrast, mcnemar_summary,
    regime_charged_cost_contrast, solve_rate_difference_ci,
};
use aud::taskgen::Regime;

/// §13.1: the stream is the replication unit and 10,000 draws is the frozen
/// draw count. Neither is a knob for a robustness arm.
const DRAWS: usize = 10_000;
const CONFIDENCE: f64 = 0.95;

fn main() {
    let root = PathBuf::from(
        std::env::args()
            .nth(1)
            .unwrap_or_else(|| "runs/stage3-core-12s".to_owned()),
    );

    let run = load_run(&root).expect("the run reloads");
    validate_charged_costs(&run.streams, run.config.budget).expect("every C* obeys §12.1");
    let index = RunIndex::new(&run.streams, run.config.budget).expect("conditions are pairable");

    println!("run {}", run.provenance.run_id);
    println!("  commit         {}", run.provenance.code_commit);
    println!("  config hash    {}", run.provenance.configuration_hash);
    println!(
        "  manifest hash  {}",
        run.provenance.benchmark_manifest_hash
    );
    println!(
        "  B = {}  N = {}  K = {}  W = {}  R = {}  M = {}  lambda = {}",
        run.config.budget,
        run.config.library_bound,
        run.config.checkpoint_size,
        run.config.window,
        run.config.replay_reservoir,
        run.config.append_per_checkpoint,
        run.config.cost_model_lambda,
    );
    println!(
        "  {} streams x {} conditions",
        index.stream_ids().len(),
        index.policies().len()
    );

    // §5.3 before any contrast: a silently lost replicate changes every number
    // below and must not be discovered afterwards.
    let blackouts = mining_blackouts(&run.streams);
    if blackouts.is_empty() {
        println!("\nmining blackouts (§5.3): none");
    } else {
        println!("\nmining blackouts (§5.3): {}", blackouts.len());
        for participation in &blackouts {
            println!(
                "  {} stream {} — empty all {} checkpoints, {} solved",
                participation.policy.name(),
                participation.stream_id,
                participation.checkpoints,
                participation.solved_tasks,
            );
        }
    }

    println!("\n=== Per-condition totals ===");
    println!(
        "{:>22}  {:>16}  {:>10}",
        "condition", "charged cost", "solve rate"
    );
    for policy in index.policies() {
        let mut charged: i128 = 0;
        let mut solved = 0usize;
        let mut attempted = 0usize;
        for stream_id in index.stream_ids() {
            let outcome = index.condition(policy, stream_id).expect("condition");
            for task in &outcome.task_metrics {
                charged += i128::from(task.charged_cost);
                attempted += 1;
                if task.solved {
                    solved += 1;
                }
            }
        }
        let rate = 100.0 * solved as f64 / attempted as f64;
        println!("{:>22}  {charged:>16}  {rate:>9.2}%", policy.name());
    }

    let boot = BootstrapConfig::new(DRAWS, CONFIDENCE).expect("valid bootstrap config");
    let mut rng = bootstrap_rng(run.config.random_seed);
    let present: BTreeSet<PolicyName> = index.policies();
    let has = |policy: PolicyName| present.contains(&policy);

    println!("\n=== Preregistered primary contrasts (§13.2) ===");
    println!(
        "(negative cost favours A; {DRAWS} draws, {:.0}% percentile bootstrap)",
        CONFIDENCE * 100.0
    );

    if has(PolicyName::HistoryC) && has(PolicyName::AppendC) {
        print_contrast(
            "1.   HISTORY-C − APPEND-C, cumulative charged cost",
            &cumulative_charged_cost_contrast(
                &index,
                PolicyName::HistoryC,
                PolicyName::AppendC,
                &boot,
                &mut rng,
            )
            .expect("contrast 1"),
        );
    }

    if has(PolicyName::ReplayC) && has(PolicyName::WindowC) {
        print_contrast(
            "2.   REPLAY-C − WINDOW-C, charged cost in P'",
            &regime_charged_cost_contrast(
                &index,
                PolicyName::ReplayC,
                PolicyName::WindowC,
                Regime::PReturn,
                &boot,
                &mut rng,
            )
            .expect("contrast 2"),
        );
    }

    if has(PolicyName::AppendC) {
        for regime in [Regime::S, Regime::T] {
            print_contrast(
                &format!(
                    "3-{}. APPEND-C − FLAT, first 10 tasks after the {} shift",
                    regime.label(),
                    regime.label()
                ),
                &initial_shift_cost_contrast(
                    &index,
                    PolicyName::AppendC,
                    PolicyName::Flat,
                    regime,
                    10,
                    &boot,
                    &mut rng,
                )
                .expect("contrast 3"),
            );
        }
    }

    match best_learned_policy_by_cost(&index).expect("selection") {
        Some(best) => {
            println!(
                "\n4.   Best learned policy by mean cumulative cost: {}",
                best.name()
            );
            let solve = solve_rate_difference_ci(&index, best, &boot, &mut rng).expect("solve ci");
            print_interval("4b.  solve-rate difference vs FLAT", &solve);
            print_contrast(
                &format!("4a.  {} − FLAT, cumulative charged cost", best.name()),
                &cumulative_charged_cost_contrast(&index, best, PolicyName::Flat, &boot, &mut rng)
                    .expect("contrast 4"),
            );
            let mcnemar = mcnemar_summary(&index, best).expect("mcnemar");
            println!(
                "     McNemar vs FLAT (descriptive): policy_only {}, flat_only {}, discordant {}",
                mcnemar.policy_only,
                mcnemar.flat_only,
                mcnemar.discordant(),
            );
        }
        None => println!("\n4.   no learned policy present — selection skipped"),
    }

    println!(
        "\ncontrast 5 (compression vs leverage) needs the §12.7 pricing pass:\n  \
         aud analyze --run {}",
        root.display()
    );
}

fn print_contrast(label: &str, contrast: &Contrast) {
    let mean = contrast
        .differences
        .iter()
        .map(|difference| difference.value)
        .sum::<f64>()
        / contrast.differences.len() as f64;
    println!(
        "{label}\n     estimate {mean:>18.1}   95% [{:.1}, {:.1}]{}",
        contrast.interval.lower,
        contrast.interval.upper,
        if contrast.interval.excludes_zero() {
            ""
        } else {
            "   (includes zero)"
        }
    );
}

fn print_interval(label: &str, interval: &ConfidenceInterval) {
    println!(
        "{label}\n     estimate {:>18.4}   95% [{:.4}, {:.4}]{}",
        interval.point,
        interval.lower,
        interval.upper,
        if interval.excludes_zero() {
            ""
        } else {
            "   (includes zero)"
        }
    );
}
