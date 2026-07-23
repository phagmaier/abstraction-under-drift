//! Reload a saved run and print what the §18 figures will see.
//!
//! The failure this catches is a loader that drops or reorders a field: the
//! figures would still draw, and would still look reasonable.  Printing the
//! per-condition charged cost and regret against `docs/core_run_report.md` is
//! the cheapest way to confirm the reloaded rows are the same rows.  It writes
//! nothing.
//!
//! ```text
//! cargo run --release --example load_probe
//! cargo run --release --example load_probe -- runs/phase5-full-12s
//! ```

use std::path::PathBuf;

use aud::analysis::load_run;
use aud::metrics::{RunIndex, cumulative_regret, run_meta_cost};

fn main() {
    let root = PathBuf::from(
        std::env::args()
            .nth(1)
            .unwrap_or_else(|| "runs/stage3-core-12s".to_owned()),
    );
    let run = load_run(&root).expect("the run reloads");
    println!(
        "run {}  commit {}  {} conditions  B = {}  K = {}",
        run.provenance.run_id,
        run.provenance.code_commit,
        run.streams.len(),
        run.config.budget,
        run.checkpoint_size()
    );
    println!("streams {:?}", run.stream_ids());

    let index = RunIndex::new(&run.streams, run.config.budget).expect("conditions are pairable");
    let meta = run_meta_cost(&run.streams, f64::NAN);

    println!(
        "\n{:>10}  {:>16}  {:>16}  {:>12}",
        "condition", "charged cost", "regret vs FLAT", "selection s"
    );
    for policy in index.policies() {
        let charged: i128 = index
            .stream_ids()
            .into_iter()
            .map(|stream_id| {
                index
                    .condition(policy, stream_id)
                    .expect("indexed condition")
                    .task_metrics
                    .iter()
                    .map(|task| i128::from(task.charged_cost))
                    .sum::<i128>()
            })
            .sum();
        let regret: i64 = cumulative_regret(&index, policy)
            .expect("paired against FLAT")
            .iter()
            .map(|series| series.total())
            .sum();
        let selection = meta
            .by_policy
            .get(&policy)
            .map_or(0.0, |cost| cost.selection_seconds);
        println!(
            "{:>10}  {charged:>16}  {regret:>16}  {selection:>12.2}",
            policy.name()
        );
    }
}
