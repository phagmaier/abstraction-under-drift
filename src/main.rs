//! The single command-line entry point for reproducible AUD workflows.
//!
//! Keeping the dispatcher here, rather than introducing one binary per stage,
//! gives later commands one stable place to apply run provenance and exit-code
//! conventions.  It deliberately remains hand-rolled: every subcommand owns
//! its small option parser, so the crate needs no command-line dependency.

use std::collections::BTreeMap;
use std::process::ExitCode;

use std::path::{Path, PathBuf};

use aud::analysis::{
    LEVERAGE_FILENAME, LeverageMeasurements, load_run, measure_concept_leverage, recursive_reuse,
};
use aud::benchmark::{BenchmarkBundle, BenchmarkConfig, load_benchmark_manifest};
use aud::enumerator::CostModel;
use aud::figures::{bootstrap_provenance, write_all};
use aud::leverage::{render_report, run_stage_one};
use aud::mincost::{
    self, ARTIFACT_FILENAME, CliOptions, DEFAULT_ARTIFACT_DIRECTORY, load_base_complexity_artifact,
};
use aud::policies::reservoir_seed;
use aud::pool::{PoolConfig, SELECTED_COMPLEXITY_BINS, TaskPool};
use aud::rng::{Stream, stream_seed};
use aud::runner::{ExperimentPlan, RunArtifacts, run_experiment, write_run_artifacts};
use aud::schemas::{ExperimentConfig, RunRecord, dependency_versions, git_commit_hash};
use aud::taskgen::ComplexityBins;

const USAGE: &str = "\
usage: aud <subcommand> [options]

Subcommands:
  mincost        Generate immutable exact base-complexity tables
  leverage-gate  Run the manual leverage/debt stop-go gate
  manifest       Generate a task pool and freeze a benchmark manifest
  run            Run a continual-learning experiment
  five-input     Run the separately versioned §30.6 sparse-ledger extension
  taskgen        Generate structured task streams (not yet implemented)
  price          Price tasks under a search library (not yet implemented)
  mine           Mine abstractions from solved programs (not yet implemented)
  analyze        Regenerate the §18 figures and tables from a saved run";

const FUTURE_SUBCOMMANDS: [&str; 3] = ["taskgen", "price", "mine"];

const ANALYZE_USAGE: &str = "\
usage: aud analyze --run DIR [options]

Regenerates every §18 required output into <run>/analysis/ from the saved rows.
Nothing is re-synthesized: no task is re-attempted and no policy is re-run.

Options:
  --run DIR       A finished run directory, e.g. runs/stage3-core-12s (required)
  --output DIR    Where to write the outputs (default <run>/analysis)
  --remeasure     Re-price base vs base + concept for every promoted concept
                  (§12.7), overwriting the cached analysis/leverage.json
  --no-leverage   Refuse to price; fail if no cached measurement exists

The §12.7 individual-concept pricing pass is the one expensive step. It runs
once, caches to analysis/leverage.json, and every figure afterwards regenerates
from that file.";

const MANIFEST_USAGE: &str = "\
usage: aud manifest [options]

Generates a task pool, prints its audit report, and — only once a human has
inspected that report — freezes a benchmark manifest (§8.6).

Options:
  --seed N            Pool/stream master seed (default 20260720)
  --streams N         Streams in the manifest (default 12, the §13.1 minimum)
  --output DIR        Where to write the manifest (default benchmarks/manifest)
  --regime-order LIST Five comma-separated regime labels laying out each stream
                      (default P,S,T,P',MIX). A non-default permutation is the
                      §30.3 arm; P must precede its return P'. Only the block
                      layout changes — the pool is still curriculum-generated.
  --inspected-by WHO  Records who reviewed the audit sample. Required to write.
  --note TEXT         Free-text inspection findings. Required to write.

Without --inspected-by and --note this prints the audit report and writes
nothing: \"not yet inspected\" is a gate, not a warning.";

const RUN_USAGE: &str = "\
usage: aud run --manifest PATH [options]

Executes every (stream, policy) pass of a run and writes runs/<run_id>/.

Options:
  --config PATH   Experiment config JSON (default configs/pilot.json)
  --manifest PATH Benchmark manifest JSON (required)
  --output DIR    Runs root (default runs)
  --run-id ID     Run identifier and output directory name (default: timestamp)
  --streams N     Run only the first N streams
  --tasks N       Attempt only the first N tasks per stream
                  (default: the config's num_tasks)
  --resource-ceiling N  §17 hard per-library logical-candidate ceiling";

fn main() -> ExitCode {
    dispatch(std::env::args().skip(1).collect())
}

fn dispatch(arguments: Vec<String>) -> ExitCode {
    let Some((subcommand, remaining)) = arguments.split_first() else {
        print_usage();
        return ExitCode::from(2);
    };

    match subcommand.as_str() {
        "--help" | "-h" | "help" => {
            print_usage();
            ExitCode::SUCCESS
        }
        "mincost" => run_mincost(remaining),
        "leverage-gate" => run_leverage_gate(remaining),
        "manifest" => run_manifest(remaining),
        "run" => run_experiment_cli(remaining),
        "five-input" => run_five_input(remaining),
        "analyze" => run_analyze(remaining),
        command if FUTURE_SUBCOMMANDS.contains(&command) => {
            eprintln!("aud {command}: not yet implemented");
            ExitCode::FAILURE
        }
        command => {
            eprintln!("aud: unknown subcommand: {command}");
            print_usage_to_stderr();
            ExitCode::from(2)
        }
    }
}

/// `aud five-input` never enters the frozen four-input artifact pipeline.
fn run_five_input(arguments: &[String]) -> ExitCode {
    match aud::five_input::cli(arguments) {
        Ok(message) => {
            println!("{message}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("aud five-input: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run_mincost(arguments: &[String]) -> ExitCode {
    if arguments
        .iter()
        .any(|argument| argument == "--help" || argument == "-h")
    {
        println!("{}", mincost::USAGE);
        return ExitCode::SUCCESS;
    }

    let options = match CliOptions::parse(arguments.iter().cloned()) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("aud mincost: {error}");
            if !error.contains(mincost::USAGE) {
                eprintln!("\n{}", mincost::USAGE);
            }
            return ExitCode::from(2);
        }
    };

    match mincost::run_cli(&options) {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("aud mincost: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run_leverage_gate(arguments: &[String]) -> ExitCode {
    let mut output_path = None;
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--help" | "-h" => {
                println!(
                    "usage: aud leverage-gate [--output PATH]\n\nRuns separate pilot and held-out pools; it never reads or writes benchmark manifests."
                );
                return ExitCode::SUCCESS;
            }
            "--output" => {
                let Some(path) = arguments.get(index + 1) else {
                    eprintln!("aud leverage-gate: --output requires a path");
                    return ExitCode::from(2);
                };
                output_path = Some(path);
                index += 1;
            }
            argument => {
                eprintln!("aud leverage-gate: unknown option {argument}");
                return ExitCode::from(2);
            }
        }
        index += 1;
    }
    let path = std::path::Path::new(DEFAULT_ARTIFACT_DIRECTORY).join(ARTIFACT_FILENAME);
    let tables = match load_base_complexity_artifact(&path) {
        Ok(tables) => tables,
        Err(error) => {
            eprintln!("aud leverage-gate: {error}");
            return ExitCode::FAILURE;
        }
    };
    let report = match run_stage_one(&tables) {
        Ok(report) => report,
        Err(error) => {
            eprintln!("aud leverage-gate: {error}");
            return ExitCode::FAILURE;
        }
    };
    let text = render_report(&report);
    print!("{text}");
    if let Some(path) = output_path
        && let Err(error) = std::fs::write(path, text)
    {
        eprintln!("aud leverage-gate: could not write {}: {error}", path);
        return ExitCode::FAILURE;
    }
    if report.positive_transfer_passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Parse a `--regime-order` argument (e.g. `P,T,S,P',MIX`) into a regime array.
/// Returns `None` for anything that is not five valid labels; whether they form
/// a legal permutation is enforced later by `BenchmarkConfig::validate`.
fn parse_regime_order_arg(value: String) -> Option<[aud::taskgen::Regime; 5]> {
    value
        .split(',')
        .map(|label| aud::taskgen::Regime::from_label(label.trim()))
        .collect::<Option<Vec<_>>>()?
        .try_into()
        .ok()
}

/// `aud manifest` — generate a pool, print its audit, and gate on inspection.
fn run_manifest(arguments: &[String]) -> ExitCode {
    let mut seed: u64 = 20_260_720;
    let mut streams: usize = 12;
    let mut output = PathBuf::from("benchmarks/manifest");
    let mut inspected_by: Option<String> = None;
    let mut note: Option<String> = None;
    let mut regime_order = aud::taskgen::Regime::ALL;

    let mut index = 0;
    while index < arguments.len() {
        let take = |index: usize, what: &str| -> Option<String> {
            arguments.get(index + 1).cloned().or_else(|| {
                eprintln!("aud manifest: {what} requires a value");
                None
            })
        };
        match arguments[index].as_str() {
            "--help" | "-h" => {
                println!("{MANIFEST_USAGE}");
                return ExitCode::SUCCESS;
            }
            "--seed" => match take(index, "--seed").map(|v| v.parse()) {
                Some(Ok(value)) => seed = value,
                _ => return ExitCode::from(2),
            },
            "--streams" => match take(index, "--streams").map(|v| v.parse()) {
                Some(Ok(value)) => streams = value,
                _ => return ExitCode::from(2),
            },
            "--output" => match take(index, "--output") {
                Some(value) => output = PathBuf::from(value),
                None => return ExitCode::from(2),
            },
            "--inspected-by" => match take(index, "--inspected-by") {
                Some(value) => inspected_by = Some(value),
                None => return ExitCode::from(2),
            },
            "--note" => match take(index, "--note") {
                Some(value) => note = Some(value),
                None => return ExitCode::from(2),
            },
            "--regime-order" => match take(index, "--regime-order").map(parse_regime_order_arg) {
                Some(Some(value)) => regime_order = value,
                Some(None) => {
                    eprintln!(
                        "aud manifest: --regime-order must be five comma-separated regime labels \
                         (a permutation of P,S,T,P',MIX)"
                    );
                    return ExitCode::from(2);
                }
                None => return ExitCode::from(2),
            },
            other => {
                eprintln!("aud manifest: unknown option {other}");
                eprintln!("\n{MANIFEST_USAGE}");
                return ExitCode::from(2);
            }
        }
        index += 2;
    }

    let path = Path::new(DEFAULT_ARTIFACT_DIRECTORY).join(ARTIFACT_FILENAME);
    let tables = match load_base_complexity_artifact(&path) {
        Ok(tables) => tables,
        Err(error) => {
            eprintln!("aud manifest: {error}");
            return ExitCode::FAILURE;
        }
    };
    let bins = match ComplexityBins::new(SELECTED_COMPLEXITY_BINS.to_vec()) {
        Ok(bins) => bins,
        Err(error) => {
            eprintln!("aud manifest: {error}");
            return ExitCode::FAILURE;
        }
    };
    let pool = match TaskPool::generate(seed, &bins, &tables.mincost, PoolConfig::default()) {
        Ok(pool) => pool,
        Err(error) => {
            eprintln!("aud manifest: {error}");
            return ExitCode::FAILURE;
        }
    };
    let mut audit = pool.audit();
    if let Err(error) = audit.verify() {
        eprintln!("aud manifest: {error}");
        return ExitCode::FAILURE;
    }

    // One step, so the report cannot describe a state the artifact contradicts.
    let inspection = inspected_by.as_deref().zip(note.as_deref());
    println!("{}", audit.record_and_render(inspection));

    if audit.inspection().is_none() {
        println!(
            "\nNot written: pass --inspected-by and --note once the sample above has been reviewed."
        );
        return ExitCode::SUCCESS;
    }

    let config = BenchmarkConfig {
        stream_count: streams,
        regime_order,
        ..BenchmarkConfig::default()
    };
    let bundle = match BenchmarkBundle::generate(seed, &pool, &audit, &tables, config) {
        Ok(bundle) => bundle,
        Err(error) => {
            eprintln!("aud manifest: {error}");
            return ExitCode::FAILURE;
        }
    };
    match aud::benchmark::write_benchmark_artifacts(&bundle, &output) {
        Ok(paths) => {
            println!("\nmanifest  {}", paths.manifest_path.display());
            println!("audit     {}", paths.audit_path.display());
            println!("hash      {}", bundle.manifest.manifest_hash());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("aud manifest: {error}");
            ExitCode::FAILURE
        }
    }
}

/// `aud run` — execute a continual-learning experiment (§11).
fn run_experiment_cli(arguments: &[String]) -> ExitCode {
    let mut config_path = PathBuf::from("configs/pilot.json");
    let mut manifest_path: Option<PathBuf> = None;
    let mut output = PathBuf::from("runs");
    let mut run_id: Option<String> = None;
    let mut stream_limit: Option<usize> = None;
    let mut task_limit: Option<usize> = None;
    let mut resource_ceiling: Option<u64> = None;

    let mut index = 0;
    while index < arguments.len() {
        let take = |index: usize, what: &str| -> Option<String> {
            arguments.get(index + 1).cloned().or_else(|| {
                eprintln!("aud run: {what} requires a value");
                None
            })
        };
        match arguments[index].as_str() {
            "--help" | "-h" => {
                println!("{RUN_USAGE}");
                return ExitCode::SUCCESS;
            }
            "--config" => match take(index, "--config") {
                Some(value) => config_path = PathBuf::from(value),
                None => return ExitCode::from(2),
            },
            "--manifest" => match take(index, "--manifest") {
                Some(value) => manifest_path = Some(PathBuf::from(value)),
                None => return ExitCode::from(2),
            },
            "--output" => match take(index, "--output") {
                Some(value) => output = PathBuf::from(value),
                None => return ExitCode::from(2),
            },
            "--run-id" => match take(index, "--run-id") {
                Some(value) => run_id = Some(value),
                None => return ExitCode::from(2),
            },
            "--streams" => match take(index, "--streams").map(|v| v.parse()) {
                Some(Ok(value)) => stream_limit = Some(value),
                _ => return ExitCode::from(2),
            },
            "--tasks" => match take(index, "--tasks").map(|v| v.parse()) {
                Some(Ok(value)) => task_limit = Some(value),
                _ => return ExitCode::from(2),
            },
            "--resource-ceiling" => match take(index, "--resource-ceiling").map(|v| v.parse()) {
                Some(Ok(value)) => resource_ceiling = Some(value),
                _ => return ExitCode::from(2),
            },
            other => {
                eprintln!("aud run: unknown option {other}");
                eprintln!("\n{RUN_USAGE}");
                return ExitCode::from(2);
            }
        }
        index += 2;
    }

    let Some(manifest_path) = manifest_path else {
        eprintln!("aud run: --manifest is required\n\n{RUN_USAGE}");
        return ExitCode::from(2);
    };

    let config_text = match std::fs::read_to_string(&config_path) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("aud run: {}: {error}", config_path.display());
            return ExitCode::FAILURE;
        }
    };
    let config = match ExperimentConfig::from_json(&config_text) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("aud run: {}: {error}", config_path.display());
            return ExitCode::FAILURE;
        }
    };
    let manifest = match load_benchmark_manifest(&manifest_path) {
        Ok(manifest) => manifest,
        Err(error) => {
            eprintln!("aud run: {}: {error}", manifest_path.display());
            return ExitCode::FAILURE;
        }
    };

    let run_id = run_id.unwrap_or_else(|| {
        format!(
            "{}-{}",
            config.name,
            aud::schemas::utc_now_rfc3339()
                .replace([':', '-'], "")
                .replace('T', "-")
        )
    });
    let plan = ExperimentPlan {
        config: &config,
        manifest: &manifest,
        run_id: run_id.clone(),
        resource_ceiling,
        // `None` means "use the config's num_tasks", which `run_experiment`
        // resolves and range-checks against the manifest.
        stream_limit,
        task_limit,
    };

    eprintln!(
        "run {run_id}: {} policies x {} streams, budget {}",
        config.policies.len(),
        stream_limit.unwrap_or(manifest.streams.len()),
        config.budget
    );
    let started = std::time::Instant::now();
    let mut report = |outcome: &aud::runner::StreamOutcome, elapsed: std::time::Duration| {
        let solved = outcome.task_metrics.iter().filter(|m| m.solved).count();
        let total = outcome.task_metrics.len();
        let charged: u64 = outcome.task_metrics.iter().map(|m| m.charged_cost).sum();
        let failures = outcome
            .library_events
            .iter()
            .filter(|e| e.outcome.failure().is_some())
            .count();
        eprintln!(
            "  stream {:>2}  {:<9}  solved {:>4}/{:<4}  charged {:>12}  failures {:>2}  {:.1?}",
            outcome.stream_id,
            outcome.policy.name(),
            solved,
            total,
            charged,
            failures,
            elapsed
        );
    };

    let outcomes = match run_experiment(&plan, Some(&mut report)) {
        Ok(outcomes) => outcomes,
        Err(error) => {
            eprintln!("aud run: {error}");
            return ExitCode::FAILURE;
        }
    };
    eprintln!("completed in {:.1?}", started.elapsed());

    let run = match RunRecord::new(
        &run_id,
        git_commit_hash(),
        config.config_hash(),
        manifest.manifest_hash(),
        dependency_versions(),
        run_seed_manifest(&config, &manifest, stream_limit),
    ) {
        Ok(run) => run,
        Err(error) => {
            eprintln!("aud run: {error}");
            return ExitCode::FAILURE;
        }
    };
    let manifest_value = manifest.to_config_value();
    let artifacts = RunArtifacts {
        run: &run,
        config: &config,
        manifest: &manifest_value,
        streams: &outcomes,
    };
    match write_run_artifacts(&artifacts, &output) {
        Ok(paths) => {
            println!("{}", paths.root.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("aud run: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Every RNG seed that can affect a run or its preregistered analysis (§13.4).
///
/// Benchmark construction seeds come from the immutable manifest. The
/// experiment master drives REPLAY-C's per-stream reservoirs and the analysis
/// bootstrap; the miner and enumerator are deterministic and have no seed.
fn run_seed_manifest(
    config: &ExperimentConfig,
    manifest: &aud::benchmark::BenchmarkManifest,
    stream_limit: Option<usize>,
) -> BTreeMap<String, u64> {
    let mut seeds = manifest.seed_manifest();
    seeds.insert("experiment/master".to_owned(), config.random_seed);
    seeds.insert(
        "experiment/reservoir".to_owned(),
        stream_seed(config.random_seed, Stream::Reservoir.name()),
    );
    seeds.insert(
        "experiment/bootstrap".to_owned(),
        stream_seed(config.random_seed, Stream::Bootstrap.name()),
    );

    let count = stream_limit
        .unwrap_or(manifest.streams.len())
        .min(manifest.streams.len());
    for stream in &manifest.streams[..count] {
        seeds.insert(
            format!("experiment/reservoir/{}", stream.stream_id),
            reservoir_seed(config.random_seed, stream.stream_id),
        );
    }
    seeds
}

/// `aud analyze` — regenerate every §18 output from a run already on disk.
///
/// The §12.7 individual-concept pricing pass is deliberately a cached side
/// artifact rather than something recomputed per figure: a figure whose numbers
/// depend on when it was drawn is not reproducible, and re-pricing on every
/// redraw would tempt exactly that.
fn run_analyze(arguments: &[String]) -> ExitCode {
    let mut run_directory: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut remeasure = false;
    let mut allow_pricing = true;

    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--help" | "-h" => {
                println!("{ANALYZE_USAGE}");
                return ExitCode::SUCCESS;
            }
            "--remeasure" => {
                remeasure = true;
                index += 1;
                continue;
            }
            "--no-leverage" => {
                allow_pricing = false;
                index += 1;
                continue;
            }
            option @ ("--run" | "--output") => {
                let Some(value) = arguments.get(index + 1) else {
                    eprintln!("aud analyze: {option} requires a path");
                    return ExitCode::from(2);
                };
                if option == "--run" {
                    run_directory = Some(PathBuf::from(value));
                } else {
                    output = Some(PathBuf::from(value));
                }
                index += 2;
            }
            other => {
                eprintln!("aud analyze: unknown option {other}");
                eprintln!("\n{ANALYZE_USAGE}");
                return ExitCode::from(2);
            }
        }
    }

    let Some(root) = run_directory else {
        eprintln!("aud analyze: --run is required");
        eprintln!("\n{ANALYZE_USAGE}");
        return ExitCode::from(2);
    };

    let run = match load_run(&root) {
        Ok(run) => run,
        Err(error) => {
            eprintln!("aud analyze: {error}");
            return ExitCode::FAILURE;
        }
    };
    println!(
        "run {} — {} conditions, {} streams, B = {}",
        run.provenance.run_id,
        run.streams.len(),
        run.stream_ids().len(),
        run.config.budget
    );
    println!("{}", bootstrap_provenance(&run));

    let cost_model = CostModel::default();
    let directory = output.unwrap_or_else(|| run.analysis_directory());
    let leverage_path = run.analysis_directory().join(LEVERAGE_FILENAME);

    let cached = if remeasure {
        None
    } else {
        match leverage_path.exists() {
            true => match LeverageMeasurements::load(&leverage_path) {
                Ok(measurements) => match measurements.check(&run.config, &cost_model) {
                    Ok(()) => Some(measurements),
                    Err(error) => {
                        eprintln!("aud analyze: {error}");
                        return ExitCode::FAILURE;
                    }
                },
                Err(error) => {
                    eprintln!("aud analyze: {}: {error}", leverage_path.display());
                    return ExitCode::FAILURE;
                }
            },
            false => None,
        }
    };

    let leverage = match cached {
        Some(measurements) => {
            println!(
                "leverage  cached  {} promotions, {} concepts  ({})",
                measurements.rows.len(),
                measurements.concepts_priced,
                leverage_path.display()
            );
            measurements
        }
        None if !allow_pricing => {
            eprintln!(
                "aud analyze: --no-leverage was given but {} does not exist; \
                 §18.3 and §18.4 need the §12.7 measurement",
                leverage_path.display()
            );
            return ExitCode::FAILURE;
        }
        None => {
            println!("leverage  pricing base vs base + concept for every promoted concept (§12.7)");
            let measured =
                match measure_concept_leverage(&run, &cost_model, &mut |done, total, concept| {
                    eprint!("\r          [{done}/{total}] {concept}");
                    if done == total {
                        eprintln!();
                    }
                }) {
                    Ok(measured) => measured,
                    Err(error) => {
                        eprintln!("\naud analyze: {error}");
                        return ExitCode::FAILURE;
                    }
                };
            if let Err(error) = measured.save(&leverage_path) {
                eprintln!("aud analyze: {error}");
                return ExitCode::FAILURE;
            }
            println!(
                "leverage  measured {} promotions, {} concepts in {:.1}s  ({})",
                measured.rows.len(),
                measured.concepts_priced,
                measured.pricing_seconds,
                leverage_path.display()
            );
            measured
        }
    };

    let report = match recursive_reuse(&run, &leverage) {
        Ok(report) => report,
        Err(error) => {
            eprintln!("aud analyze: {error}");
            return ExitCode::FAILURE;
        }
    };
    println!(
        "§12.8    {} raw promotions, {} nested, {} validated events",
        report.raw_promotions,
        report.nested_promotions,
        report.validated().len()
    );

    match write_all(&run, &leverage, &report, &directory) {
        Ok(paths) => {
            for path in paths {
                println!("wrote     {}", path.display());
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("aud analyze: {error}");
            ExitCode::FAILURE
        }
    }
}

fn print_usage() {
    println!("{USAGE}");
}

fn print_usage_to_stderr() {
    eprintln!("{USAGE}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_subcommands_are_usage_errors() {
        assert_eq!(dispatch(vec!["badcmd".to_owned()]), ExitCode::from(2));
    }

    #[test]
    fn reserved_subcommands_are_not_usage_errors() {
        assert_eq!(dispatch(vec!["taskgen".to_owned()]), ExitCode::FAILURE);
    }

    #[test]
    fn implemented_subcommands_have_help() {
        for subcommand in ["manifest", "run"] {
            assert_eq!(
                dispatch(vec![subcommand.to_owned(), "--help".to_owned()]),
                ExitCode::SUCCESS,
                "{subcommand}"
            );
        }
    }

    #[test]
    fn run_requires_a_manifest() {
        assert_eq!(dispatch(vec!["run".to_owned()]), ExitCode::from(2));
    }

    #[test]
    fn mincost_help_succeeds_without_generating_artifacts() {
        assert_eq!(
            dispatch(vec!["mincost".to_owned(), "--help".to_owned()]),
            ExitCode::SUCCESS
        );
    }

    #[test]
    fn run_seed_manifest_names_every_run_seed() {
        let config = ExperimentConfig::from_json(
            &std::fs::read_to_string("configs/core.json").expect("core config"),
        )
        .expect("valid core config");
        let manifest =
            load_benchmark_manifest(Path::new("benchmarks/manifest/benchmark_manifest.json"))
                .expect("frozen manifest");

        let seeds = run_seed_manifest(&config, &manifest, Some(1));
        assert_eq!(seeds["benchmark/master"], manifest.master_seed);
        assert_eq!(seeds["experiment/master"], config.random_seed);
        assert_eq!(
            seeds["experiment/bootstrap"],
            stream_seed(config.random_seed, Stream::Bootstrap.name())
        );
        assert_eq!(
            seeds["experiment/reservoir/0"],
            reservoir_seed(config.random_seed, 0)
        );
        assert!(!seeds.contains_key("experiment/reservoir/1"));

        for task in manifest.streams.iter().flat_map(|stream| &stream.tasks) {
            assert!(
                seeds.values().any(|seed| *seed == task.generator_seed),
                "missing generator seed {:016x}",
                task.generator_seed
            );
        }
    }
}
