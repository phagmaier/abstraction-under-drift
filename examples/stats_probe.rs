//! Run a short experiment in-process and print the §13 estimates it supports.
//!
//! The statistics counterpart of `metrics_probe`: it exercises [`aud::stats`]
//! against *real* runner output rather than fixtures, which is the only way to
//! confirm the primary contrasts actually compute over real regime sequences,
//! complexity bins, and solve patterns — not just the hand-built [`RunIndex`]es
//! of the unit tests.  It writes nothing.
//!
//! ```text
//! cargo run --release --example stats_probe             # 400 tasks x 3 streams
//! cargo run --release --example stats_probe -- 500 6    # full curriculum x 6
//! ```
//!
//! The bootstrap is deterministic under the run's master seed (§13.4).  With
//! only a handful of streams the intervals are necessarily wide — the point here
//! is that every estimator runs and pairs correctly, not that the numbers are
//! decisive.

use std::collections::BTreeSet;
use std::path::Path;

use aud::benchmark::load_benchmark_manifest;
use aud::metrics::{RunIndex, mining_blackouts, validate_charged_costs};
use aud::runner::{ExperimentPlan, run_experiment};
use aud::schemas::{ExperimentConfig, Policy as PolicyName};
use aud::stats::{
    BootstrapConfig, ConfidenceInterval, Contrast, best_learned_policy_by_cost, bootstrap_rng,
    cumulative_charged_cost_contrast, initial_shift_cost_contrast, mcnemar_summary,
    regime_charged_cost_contrast, solve_rate_bands, solve_rate_difference_ci,
};
use aud::taskgen::Regime;

fn main() {
    let mut arguments = std::env::args().skip(1);
    let tasks: usize = arguments
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(400);
    let streams: usize = arguments
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(3);

    let config_text = std::fs::read_to_string("configs/pilot.json").expect("configs/pilot.json");
    let config = ExperimentConfig::from_json(&config_text).expect("valid pilot config");
    let manifest =
        load_benchmark_manifest(Path::new("benchmarks/manifest/benchmark_manifest.json"))
            .expect("frozen benchmark manifest");

    let plan = ExperimentPlan {
        config: &config,
        manifest: &manifest,
        run_id: "stats-probe".to_owned(),
        resource_ceiling: None,
        stream_limit: Some(streams),
        task_limit: Some(tasks),
    };

    println!(
        "running {streams} stream(s) x {tasks} tasks x {} policies",
        config.policies.len()
    );
    let outcomes = run_experiment(&plan, None).expect("the pilot plan runs");
    validate_charged_costs(&outcomes, config.budget).expect("every C* obeys §12.1");
    let index = RunIndex::new(&outcomes, config.budget).expect("conditions are pairable");

    // Fewer draws than the 10_000 default keeps a demonstration run snappy; a
    // real analysis would use the default.
    let boot = BootstrapConfig::new(2_000, 0.95).expect("valid bootstrap config");
    let mut rng = bootstrap_rng(config.random_seed);

    let present: BTreeSet<PolicyName> = index.policies();
    let regimes = present_regimes(&index);
    let has = |policy: PolicyName| present.contains(&policy);

    // -- §5.3 first: any silently lost replicate, before any contrast. --------
    println!("\n=== Silent mining blackouts (§5.3) ===");
    let blackouts = mining_blackouts(&outcomes);
    if blackouts.is_empty() {
        println!("  none — every learner activated a library on at least one checkpoint");
    } else {
        for participation in &blackouts {
            println!(
                "  {} stream {} — empty all {} checkpoints, {} tasks solved (exact zero to every contrast)",
                participation.policy.name(),
                participation.stream_id,
                participation.checkpoints,
                participation.solved_tasks,
            );
        }
    }

    // -- §13.2 primary contrasts (each guarded by what the run contains). -----
    println!("\n=== Primary contrasts (§13.2) ===");

    if has(PolicyName::HistoryC) && has(PolicyName::AppendC) {
        print_contrast(
            "1. HISTORY-C vs APPEND-C, cumulative charged cost",
            &cumulative_charged_cost_contrast(
                &index,
                PolicyName::HistoryC,
                PolicyName::AppendC,
                &boot,
                &mut rng,
            )
            .expect("contrast"),
        );
    }

    if has(PolicyName::ReplayC) && has(PolicyName::WindowC) {
        if regimes.contains(&Regime::PReturn) {
            print_contrast(
                "2. REPLAY-C vs WINDOW-C, charged cost in P'",
                &regime_charged_cost_contrast(
                    &index,
                    PolicyName::ReplayC,
                    PolicyName::WindowC,
                    Regime::PReturn,
                    &boot,
                    &mut rng,
                )
                .expect("contrast"),
            );
        } else {
            println!("2. REPLAY-C vs WINDOW-C in P': skipped — P' needs > 300 tasks");
        }
    }

    if has(PolicyName::AppendC) {
        for regime in [Regime::S, Regime::T] {
            if regimes.contains(&regime) {
                print_contrast(
                    &format!(
                        "3. APPEND-C vs FLAT, initial 10-task penalty after {}",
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
                    .expect("contrast"),
                );
            }
        }
    }

    // 4. Best learned policy vs FLAT: solve rate and cumulative cost.
    match best_learned_policy_by_cost(&index).expect("selection") {
        Some(best) => {
            println!("4. Best learned policy by cumulative cost: {}", best.name());
            let solve = solve_rate_difference_ci(&index, best, &boot, &mut rng).expect("ci");
            print_interval("     solve-rate difference vs FLAT", &solve);
            print_contrast(
                &format!("     {} vs FLAT, cumulative charged cost", best.name()),
                &cumulative_charged_cost_contrast(&index, best, PolicyName::Flat, &boot, &mut rng)
                    .expect("contrast"),
            );

            // Secondary: McNemar summary and a few regime-by-bin bands.
            let mcnemar = mcnemar_summary(&index, best).expect("mcnemar");
            println!(
                "     McNemar vs FLAT: policy_only {}, flat_only {}, discordant {}, chi^2(cc) {}",
                mcnemar.policy_only,
                mcnemar.flat_only,
                mcnemar.discordant(),
                mcnemar
                    .chi_square_continuity()
                    .map_or("n/a".to_owned(), |value| format!("{value:.2}")),
            );

            println!(
                "\n=== Regime-by-bin solve-rate bands for {} (§25.3) ===",
                best.name()
            );
            let bands = solve_rate_bands(&index, best, &boot, &mut rng).expect("bands");
            for band in &bands {
                println!(
                    "  {:>4} bin {}: {:.3}  [{:.3}, {:.3}]",
                    band.regime.label(),
                    band.complexity_bin,
                    band.interval.point,
                    band.interval.lower,
                    band.interval.upper,
                );
            }
        }
        None => println!("4. Best learned policy: none present in this run"),
    }

    // 5. §12.7 Spearman is defined but its forward-leverage input is Stage 5
    //    wiring; the machinery (`stats::spearman_stream_bootstrap`) is unit
    //    tested and takes typed `LeverageObservation`s once leverage is measured.
    println!(
        "\n5. Spearman(compression, next-block leverage): deferred — leverage measurement is Stage 5 (§27)."
    );
}

/// The regimes that actually appear in the run, read off FLAT's task sequence.
fn present_regimes(index: &RunIndex<'_>) -> BTreeSet<Regime> {
    let mut regimes = BTreeSet::new();
    if let Some(stream_id) = index.stream_ids().into_iter().next()
        && let Ok(flat) = index.condition(PolicyName::Flat, stream_id)
    {
        for task in &flat.task_metrics {
            regimes.insert(task.regime);
        }
    }
    regimes
}

fn print_contrast(label: &str, contrast: &Contrast) {
    print_interval(label, &contrast.interval);
}

fn print_interval(label: &str, interval: &ConfidenceInterval) {
    let flag = if interval.excludes_zero() {
        "  (excludes 0)"
    } else {
        ""
    };
    println!(
        "{label}: {:.2}  [{:.2}, {:.2}]  ({}% over {} streams){flag}",
        interval.point,
        interval.lower,
        interval.upper,
        (interval.level * 100.0).round() as i64,
        interval.resamples,
    );
}
