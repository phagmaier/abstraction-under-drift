//! Run a short experiment in-process and print the §12 tables it produces.
//!
//! This is the metrics counterpart of `pool_probe`: it exercises
//! [`aud::metrics`] against *real* runner output rather than fixtures, which is
//! the only way to catch a metric that is individually correct but reads a
//! field the runner never populates.  It writes nothing.
//!
//! ```text
//! cargo run --release --example metrics_probe
//! cargo run --release --example metrics_probe -- 300 2
//! ```

use std::path::Path;
use std::time::Instant;

use aud::benchmark::load_benchmark_manifest;
use aud::metrics::{
    BASELINE_POLICY, MetaCost, RunIndex, adaptation, cumulative_regret, library_dynamics,
    paired_solve_outcomes, run_meta_cost, solve_rates, transfer_gains, validate_charged_costs,
};
use aud::runner::{ExperimentPlan, run_experiment};
use aud::schemas::ExperimentConfig;

fn main() {
    let mut arguments = std::env::args().skip(1);
    let tasks: usize = arguments
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(200);
    let streams: usize = arguments
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(1);

    let config_text = std::fs::read_to_string("configs/pilot.json").expect("configs/pilot.json");
    let config = ExperimentConfig::from_json(&config_text).expect("valid pilot config");
    let manifest =
        load_benchmark_manifest(Path::new("benchmarks/manifest/benchmark_manifest.json"))
            .expect("frozen benchmark manifest");

    let plan = ExperimentPlan {
        config: &config,
        manifest: &manifest,
        run_id: "metrics-probe".to_owned(),
        resource_ceiling: None,
        stream_limit: Some(streams),
        task_limit: Some(tasks),
    };

    println!(
        "running {streams} stream(s) x {tasks} tasks x {} policies",
        config.policies.len()
    );
    let started = Instant::now();
    let outcomes = run_experiment(&plan, None).expect("the pilot plan runs");
    let runtime = started.elapsed().as_secs_f64();
    println!("run finished in {runtime:.1}s\n");

    validate_charged_costs(&outcomes, config.budget).expect("every C* obeys §12.1");
    let index = RunIndex::new(&outcomes, config.budget).expect("conditions are pairable");

    // §12.2 — solve rate, pooled per policy for legibility.  The per-cell table
    // is what the real analysis uses; this collapses it to fit a terminal.
    println!("§12.2 solve rate by policy");
    let rates = solve_rates(&index);
    for policy in index.policies() {
        let (solved, attempted) = rates
            .iter()
            .filter(|(cell, _)| cell.policy == policy)
            .fold((0, 0), |(solved, attempted), (_, count)| {
                (solved + count.solved, attempted + count.attempted)
            });
        let cells = rates
            .iter()
            .filter(|(cell, _)| cell.policy == policy)
            .count();
        println!(
            "  {:<10} {solved:>4}/{attempted:<4}  {:>5.1}%  ({cells} regime x bin cells)",
            policy.name(),
            100.0 * solved as f64 / attempted.max(1) as f64,
        );
    }

    // §12.3 / §12.4 — everything below is a difference against FLAT.
    println!("\n§12.3 transfer gain and §12.4 regret, per stream, vs FLAT");
    println!(
        "  {:<10} {:>6} {:>10} {:>12} {:>9} {:>12}",
        "policy", "stream", "median G", "G (both)", "censored", "regret"
    );
    for policy in index
        .policies()
        .into_iter()
        .filter(|p| *p != BASELINE_POLICY)
    {
        let gains = transfer_gains(&index, policy).expect("paired");
        let regrets = cumulative_regret(&index, policy).expect("paired");
        for (gain, regret) in gains.iter().zip(regrets.iter()) {
            println!(
                "  {:<10} {:>6} {:>10} {:>12} {:>9} {:>12}",
                policy.name(),
                gain.stream_id,
                gain.all_tasks
                    .map_or("-".to_owned(), |summary| format!("{:+.3}", summary.median)),
                gain.both_solved.map_or("-".to_owned(), |summary| format!(
                    "{:+.3} (n={})",
                    summary.median, summary.count
                )),
                gain.censored_tasks,
                regret.total(),
            );
        }
    }

    // §12.2 — paired outcomes, which a pooled solve rate cannot show.
    println!("\n§12.2 paired solve outcomes vs FLAT (stream 0)");
    for policy in index
        .policies()
        .into_iter()
        .filter(|p| *p != BASELINE_POLICY)
    {
        let outcomes = paired_solve_outcomes(&index, policy).expect("paired");
        let first = outcomes[0];
        println!(
            "  {:<10} both {:>4}  policy-only {:>3}  flat-only {:>3}  neither {:>4}  delta {:+.3}",
            policy.name(),
            first.both_solved,
            first.policy_only,
            first.flat_only,
            first.neither,
            first.solve_rate_difference().unwrap_or(0.0),
        );
    }

    // §12.5 — the boundaries are read off the recorded regime sequence.
    println!("\n§12.5 adaptation at each regime boundary (stream 0)");
    println!(
        "  {:<10} {:<5} {:>8} {:>10} {:>14} {:>9} {:>12}",
        "policy", "regime", "tasks", "shift G", "steady (offline)", "recovery", "regret"
    );
    for policy in index
        .policies()
        .into_iter()
        .filter(|p| *p != BASELINE_POLICY)
    {
        for row in adaptation(&index, policy).expect("paired") {
            if row.stream_id != 0 {
                continue;
            }
            println!(
                "  {:<10} {:<5} {:>8} {:>10} {:>14} {:>9} {:>12}",
                policy.name(),
                row.regime.label(),
                row.tasks,
                row.initial_shift_penalty
                    .map_or("-".to_owned(), |value| format!("{value:+.3}")),
                row.steady_state_offline
                    .map_or("-".to_owned(), |value| format!("{value:+.3}")),
                row.recovery_time
                    .map_or("-".to_owned(), |offset| offset.to_string()),
                row.adaptation_cost,
            );
        }
    }

    // §12.6 — library dynamics, per condition.
    println!("\n§12.6 library dynamics (stream 0)");
    for stream in outcomes.iter().filter(|stream| stream.stream_id == 0) {
        let dynamics = library_dynamics(stream);
        if dynamics.concepts.is_empty() {
            println!("  {:<10} no learned concepts", stream.policy.name());
            continue;
        }
        let turnover: Vec<f64> = dynamics
            .checkpoints
            .iter()
            .filter_map(|checkpoint| checkpoint.jaccard_turnover)
            .collect();
        let mean_turnover = turnover.iter().sum::<f64>() / turnover.len().max(1) as f64;
        println!(
            "  {:<10} {} concepts, mean turnover {mean_turnover:.3}",
            stream.policy.name(),
            dynamics.concepts.len(),
        );
        for concept in &dynamics.concepts {
            println!(
                "      {:<20} arity {} depth {} weight {} born {:>2} died {:<4} uses {:>4} \
                 (after {:>4}) promo {}",
                &concept.concept_id[..concept.concept_id.len().min(20)],
                concept.arity,
                concept.dependency_depth,
                concept.search_weight,
                concept.created,
                concept
                    .died
                    .map_or("-".to_owned(), |checkpoint| checkpoint.to_string()),
                concept.use_count,
                concept.use_count_after_creation,
                concept
                    .promotion_net_utility
                    .map_or("-".to_owned(), |net| net.to_string()),
            );
        }
    }

    // §12.9 — the overhead any "searched less" claim has to be read against.
    println!("\n§12.9 meta-cost");
    let meta = run_meta_cost(&outcomes, runtime);
    println!(
        "  {:<10} {:>9} {:>9} {:>8} {:>10} {:>9} {:>8}",
        "policy", "select s", "price s", "priced", "proposed", "short", "scored"
    );
    let render = |name: &str, cost: &MetaCost| {
        println!(
            "  {name:<10} {:>9.3} {:>9.3} {:>8} {:>10} {:>9} {:>8}",
            cost.selection_seconds,
            cost.pricing_seconds,
            cost.pricing_calls,
            cost.candidates_proposed,
            cost.candidates_shortlisted,
            cost.candidates_exactly_scored,
        );
    };
    for (policy, cost) in &meta.by_policy {
        render(policy.name(), cost);
    }
    render("TOTAL", &meta.total);
    println!(
        "  total runtime {:.1}s; peak RSS {}",
        meta.total_runtime_seconds,
        meta.total
            .peak_memory_bytes
            .map_or("unmeasured".to_owned(), |bytes| format!(
                "{:.1} MiB",
                bytes as f64 / (1024.0 * 1024.0)
            )),
    );
}
