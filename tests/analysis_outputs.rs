//! End-to-end for §18: write a run, read it back, and regenerate every output.
//!
//! The point of these tests is the round trip, not the plotting.  §18.5 requires
//! that every reported figure regenerate from the saved result tables alone, so
//! the failure they exist to catch is a loader that silently loses a field —
//! which would still produce a perfectly plausible-looking chart.  A synthetic
//! run is used rather than a real one because the property under test is
//! "artifacts in, identical structures out", and that does not need an
//! enumeration to be meaningful.

use std::collections::BTreeMap;
use std::path::Path;

use aud::analysis::{
    LEVERAGE_FILENAME, LeverageMeasurements, load_run, measure_concept_leverage, recursive_reuse,
};
use aud::ast::{Abstraction, Library, operator_truth_table, parse};
use aud::enumerator::CostModel;
use aud::figures::{
    compression_leverage, policy_comparison, primary_figure, recursive_reuse_figure,
    recursive_reuse_table, write_all,
};
use aud::metrics::RunIndex;
use aud::operators::compute_concept_id;
use aud::pricing::PricingCacheStats;
use aud::runner::{
    AbstractionRecord, CheckpointCost, LibraryEvent, LibraryFailureKind, LibraryOutcome,
    PricedLibrarySummary, RunArtifacts, StreamOutcome, TaskMetric, write_run_artifacts,
};
use aud::schemas::{ConfigValue, ExperimentConfig, Policy as PolicyName, RunRecord};
use aud::semantics::TruthTable;
use aud::taskgen::Regime;

const STREAMS: u32 = 3;
const TASKS: usize = 50;
const CHECKPOINT_SIZE: usize = 25;
const BUDGET: u64 = 3_000;

const BASE_LIBRARY_HASH: &str = "aa00000000000000000000000000000000000000000000000000000000000000";
const LEARNED_LIBRARY_HASH: &str =
    "bb00000000000000000000000000000000000000000000000000000000000000";
const XOR_DEFINITION: &str = "AND(OR(#0, #1), NOT(AND(#0, #1)))";

fn test_config() -> ExperimentConfig {
    ExperimentConfig {
        name: "analysis-outputs".to_owned(),
        description: "synthetic run for the §18 round trip".to_owned(),
        budget: BUDGET,
        checkpoint_size: CHECKPOINT_SIZE as u32,
        num_tasks: TASKS as u32,
        num_streams: STREAMS,
        ..ExperimentConfig::default()
    }
}

fn run_record(config: &ExperimentConfig) -> RunRecord {
    RunRecord::at(
        "analysis-outputs",
        "2026-07-23T00:00:00Z",
        "0000000000000000000000000000000000000000",
        config.config_hash(),
        "cc00000000000000000000000000000000000000000000000000000000000000",
        BTreeMap::from([("aud".to_owned(), "0.1.0".to_owned())]),
        BTreeMap::from([("experiment/bootstrap".to_owned(), 0x1234_5678_9abc_def0)]),
    )
    .expect("valid run record")
}

/// The XOR concept, keyed exactly as `mine.rs` would key it.
fn xor_concept() -> (String, u32) {
    let body = parse(XOR_DEFINITION).expect("parses");
    let provisional = Abstraction::new("provisional", 2, body);
    let truth_table = operator_truth_table(&provisional, &Library::new()).expect("pure body");
    (compute_concept_id(2, truth_table).expect("valid arity"), 2)
}

/// A target whose search cost differs enough between conditions to be visible.
fn target(stream_id: u32, task_index: usize) -> TruthTable {
    // Deterministic, spread across the universe, never a constant.
    let raw = 0x1234u32
        .wrapping_mul(stream_id + 1)
        .wrapping_add(task_index as u32 * 977)
        | 0x0102;
    (raw & 0xFFFF) as TruthTable
}

fn regime_of(task_index: usize) -> Regime {
    if task_index < CHECKPOINT_SIZE {
        Regime::P
    } else {
        Regime::S
    }
}

/// One condition's rows: `FLAT` is the baseline, learners improve after block 0.
fn synthetic_stream(stream_id: u32, policy: PolicyName, concept_id: &str) -> StreamOutcome {
    let learns = policy.is_learner() || policy == PolicyName::Oracle;

    let mut task_metrics = Vec::with_capacity(TASKS);
    for task_index in 0..TASKS {
        let checkpoint = task_index / CHECKPOINT_SIZE;
        let active = learns && checkpoint > 0;
        // A rank that is always well inside the budget, so no row is censored
        // except the deliberate one below.
        let base_rank = 400 + (task_index as u64 * 7) % 300;
        let rank = if active { base_rank / 2 } else { base_rank };
        let solved = !(task_index == 7 && policy == PolicyName::AppendC);
        task_metrics.push(TaskMetric {
            stream_id,
            policy,
            checkpoint,
            task_index,
            target_truth_table: target(stream_id, task_index),
            regime: regime_of(task_index),
            complexity_bin: task_index % 3,
            base_mincost: 14,
            solved,
            discovery_rank: solved.then_some(rank),
            charged_cost: if solved { rank } else { BUDGET },
            language_cost: solved.then_some(12),
            library_hash: if active {
                LEARNED_LIBRARY_HASH.to_owned()
            } else {
                BASE_LIBRARY_HASH.to_owned()
            },
            active_abstractions: usize::from(active),
            abstractions_used: if active && task_index % 3 == 0 {
                vec![concept_id.to_owned()]
            } else {
                Vec::new()
            },
            representative: solved.then(|| "AND(x0, x1)".to_owned()),
        });
    }

    let mut library_events = Vec::new();
    let mut abstractions = Vec::new();
    let mut checkpoint_costs = Vec::new();
    for checkpoint in 0..TASKS / CHECKPOINT_SIZE {
        let active = learns && checkpoint > 0;
        // One recorded failure, so the loader has to rebuild `Preserved` too.
        let outcome = if policy == PolicyName::HistoryC && checkpoint == 1 {
            LibraryOutcome::Preserved {
                kind: LibraryFailureKind::PolicyUpdate,
                message: "synthetic candidate rejection".to_owned(),
            }
        } else if checkpoint == 0 {
            LibraryOutcome::Activated
        } else {
            LibraryOutcome::Unchanged
        };
        library_events.push(LibraryEvent {
            stream_id,
            policy,
            checkpoint,
            library_hash: if active {
                LEARNED_LIBRARY_HASH.to_owned()
            } else {
                BASE_LIBRARY_HASH.to_owned()
            },
            active_concept_ids: if active {
                vec![concept_id.to_owned()]
            } else {
                Vec::new()
            },
            outcome,
            pricing_runtime_seconds: 0.25,
            logical_candidate_count: 1_000,
            retained_count: 40,
        });
        if active {
            abstractions.push(AbstractionRecord {
                stream_id,
                policy,
                checkpoint,
                concept_id: concept_id.to_owned(),
                realization_id: "r2_synthetic".to_owned(),
                arity: 2,
                definition: XOR_DEFINITION.to_owned(),
                expanded_operator_nodes: 4,
                dependency_depth: 0,
                descendants: Vec::new(),
                search_weight: 1,
                // ORACLE is handcrafted and carries no mining utility, exactly
                // as the real runner records it.
                promotion_net_utility: (policy != PolicyName::Oracle).then_some(17),
                promotion_corpus_uses: (policy != PolicyName::Oracle).then_some(4),
            });
        }
        checkpoint_costs.push(CheckpointCost {
            stream_id,
            policy,
            checkpoint,
            selection_seconds: 0.01 * (checkpoint as f64 + 1.0),
            pricing_seconds: 0.2,
            priced: true,
            pricing_cache_hit: checkpoint > 0,
            peak_memory_bytes: Some(1_024 * 1_024),
            candidates_proposed: learns.then_some(120),
            candidates_shortlisted: learns.then_some(30),
            candidates_exactly_scored: learns.then_some(11),
        });
    }

    StreamOutcome {
        stream_id,
        policy,
        task_metrics,
        library_events,
        abstractions,
        // Exactly the vocabularies this condition asked to price — a condition
        // that never learns never sees the learned one.
        priced_libraries: if learns {
            vec![
                priced_summary(BASE_LIBRARY_HASH),
                priced_summary(LEARNED_LIBRARY_HASH),
            ]
        } else {
            vec![priced_summary(BASE_LIBRARY_HASH)]
        },
        checkpoint_costs,
        cache_stats: PricingCacheStats::default(),
    }
}

fn priced_summary(hash: &str) -> PricedLibrarySummary {
    PricedLibrarySummary {
        library_hash: hash.to_owned(),
        budget: BUDGET,
        cost_model_id: CostModel::default().model_id().to_owned(),
        operator_signature: "synthetic".to_owned(),
        discovery_table_hash: hash.to_owned(),
        status: "complete".to_owned(),
        failed: false,
        logical_candidate_count: 1_000,
        retained_count: 40,
        runtime_seconds: 0.25,
        peak_memory_bytes: Some(1_024 * 1_024),
    }
}

/// Write a whole synthetic run under a fresh directory and return its root.
fn write_synthetic_run(label: &str) -> (std::path::PathBuf, Vec<StreamOutcome>, ExperimentConfig) {
    let (concept_id, _) = xor_concept();
    let config = test_config();
    let run = run_record(&config);
    let mut streams = Vec::new();
    for stream_id in 0..STREAMS {
        for policy in PolicyName::ALL {
            streams.push(synthetic_stream(stream_id, policy, &concept_id));
        }
    }

    let root = std::env::temp_dir().join(format!("aud-analysis-{}-{label}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp root");

    let manifest = ConfigValue::map([("synthetic", ConfigValue::Bool(true))]);
    let artifacts = RunArtifacts {
        run: &run,
        config: &config,
        manifest: &manifest,
        streams: &streams,
    };
    write_run_artifacts(&artifacts, &root).expect("artifacts write");
    (root.join(&run.run_id), streams, config)
}

#[test]
fn a_written_run_reloads_field_for_field() {
    let (root, written, config) = write_synthetic_run("roundtrip");
    let loaded = load_run(&root).expect("the run reloads");

    assert_eq!(loaded.provenance.run_id, "analysis-outputs");
    assert_eq!(loaded.config.budget, config.budget);
    assert_eq!(loaded.config.checkpoint_size, config.checkpoint_size);
    assert_eq!(loaded.streams.len(), written.len());
    assert_eq!(
        loaded.provenance.seed("experiment/bootstrap"),
        Some(0x1234_5678_9abc_def0)
    );

    for original in &written {
        let reloaded = loaded
            .streams
            .iter()
            .find(|stream| {
                stream.stream_id == original.stream_id && stream.policy == original.policy
            })
            .expect("every condition survives the round trip");
        assert_eq!(reloaded.task_metrics, original.task_metrics);
        assert_eq!(reloaded.library_events, original.library_events);
        assert_eq!(reloaded.abstractions, original.abstractions);
        assert_eq!(reloaded.checkpoint_costs, original.checkpoint_costs);
        // `priced_libraries` is rebuilt by identity from the deduplicated index,
        // so the set is what must match, not the write order.
        let mut reloaded_hashes: Vec<&str> = reloaded
            .priced_libraries
            .iter()
            .map(|summary| summary.library_hash.as_str())
            .collect();
        let mut original_hashes: Vec<&str> = original
            .priced_libraries
            .iter()
            .map(|summary| summary.library_hash.as_str())
            .collect();
        reloaded_hashes.sort_unstable();
        original_hashes.sort_unstable();
        assert_eq!(reloaded_hashes, original_hashes);
    }

    // The reloaded rows must satisfy the same pairing guarantee the live run did.
    RunIndex::new(&loaded.streams, loaded.config.budget).expect("reloaded conditions are pairable");
    let _ = std::fs::remove_dir_all(root.parent().expect("temp parent"));
}

#[test]
fn a_run_missing_an_artifact_is_refused_rather_than_partially_analysed() {
    let (root, _, _) = write_synthetic_run("missing");
    std::fs::remove_file(root.join("task_metrics.jsonl")).expect("remove");
    let error = load_run(&root).expect_err("an incomplete run cannot be analysed");
    assert!(
        error.to_string().contains("task_metrics.jsonl"),
        "error names the missing artifact: {error}"
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("temp parent"));
}

#[test]
fn every_required_output_regenerates_from_the_saved_rows() {
    let (root, _, _) = write_synthetic_run("outputs");
    let loaded = load_run(&root).expect("the run reloads");
    let cost_model = CostModel::default();

    let leverage = measure_concept_leverage(&loaded, &cost_model, &mut |_, _, _| {})
        .expect("individual concept pricing");
    assert!(
        leverage.concepts_priced >= 1,
        "at least the planted concept is priced"
    );
    assert!(
        leverage
            .rows
            .iter()
            .all(|row| row.policy != PolicyName::Oracle),
        "handcrafted ORACLE concepts have no compression score and are excluded"
    );
    leverage
        .check(&loaded.config, &cost_model)
        .expect("measured under this run's own budget and cost model");

    let report = recursive_reuse(&loaded, &leverage).expect("§12.8 scoring");
    assert_eq!(report.raw_promotions, leverage.rows.len());

    let figure = primary_figure(&loaded).expect("§18.1");
    assert!(figure.starts_with("<svg"), "primary figure is an SVG");
    assert!(figure.ends_with("</svg>\n"));
    assert!(
        figure.contains("ORACLE (diagnostic)"),
        "ORACLE is labelled a diagnostic in the figure legend"
    );

    let comparison = policy_comparison(&loaded).expect("§18.2");
    for policy in PolicyName::ALL {
        assert!(
            comparison.markdown.contains(policy.name()),
            "{} appears in the §18.2 table",
            policy.name()
        );
    }
    assert!(comparison.markdown.contains("ORACLE (diagnostic)"));
    assert!(comparison.json.as_map().is_some());

    let scatter = compression_leverage(&loaded, &leverage).expect("§18.3");
    assert!(scatter.svg.starts_with("<svg"));
    assert!(
        scatter.next_block_correlation.is_some(),
        "the preregistered contrast 5 estimate is produced"
    );

    let dag = recursive_reuse_figure(&report, &loaded);
    assert!(dag.starts_with("<svg"));
    assert!(recursive_reuse_table(&report).contains("Raw promotions"));

    let directory = root.join("analysis");
    let written = write_all(&loaded, &leverage, &report, &directory).expect("write §18 outputs");
    assert_eq!(written.len(), 6);
    for path in &written {
        assert!(path.exists(), "{} was written", path.display());
    }
    let _ = std::fs::remove_dir_all(root.parent().expect("temp parent"));
}

#[test]
fn zero_validated_events_are_reported_as_zero() {
    let (root, _, _) = write_synthetic_run("zero");
    let loaded = load_run(&root).expect("the run reloads");
    let cost_model = CostModel::default();
    let mut leverage = measure_concept_leverage(&loaded, &cost_model, &mut |_, _, _| {})
        .expect("individual concept pricing");

    // Strip every measured gain: the concepts stay promoted and stay nested,
    // but nothing has held-out utility any more.  §12.8 must then count zero
    // rather than fall back on the dependency structure.
    for row in &mut leverage.rows {
        row.next_block_leverage = Some(-1.0);
        row.holdout_leverage = Some(-1.0);
        row.later_regime_leverage.clear();
    }

    let report = recursive_reuse(&loaded, &leverage).expect("§12.8 scoring");
    assert!(report.raw_promotions > 0, "promotions still exist");
    assert!(report.validated().is_empty());
    assert!(report.most_useful().is_none());

    let table = recursive_reuse_table(&report);
    assert!(table.contains("**Zero validated events.**"));
    assert!(!table.contains("## Validated events"));

    let figure = recursive_reuse_figure(&report, &loaded);
    assert!(figure.contains("Zero validated recursive-abstraction events"));
    assert!(
        !figure.contains("Most useful validated lineage"),
        "no DAG is substituted for a zero result"
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("temp parent"));
}

#[test]
fn cached_leverage_from_a_different_budget_is_refused() {
    let (root, _, _) = write_synthetic_run("provenance");
    let loaded = load_run(&root).expect("the run reloads");
    let cost_model = CostModel::default();
    let mut leverage = measure_concept_leverage(&loaded, &cost_model, &mut |_, _, _| {})
        .expect("individual concept pricing");

    let path = root.join("analysis").join(LEVERAGE_FILENAME);
    leverage.save(&path).expect("save");
    let reloaded = LeverageMeasurements::load(&path).expect("load");
    assert_eq!(reloaded, leverage);
    reloaded
        .check(&loaded.config, &cost_model)
        .expect("matching provenance");

    leverage.budget = BUDGET * 2;
    let error = leverage
        .check(&loaded.config, &cost_model)
        .expect_err("a leverage measure priced at another B is not comparable");
    assert!(error.to_string().contains("budget"));
    let _ = std::fs::remove_dir_all(root.parent().expect("temp parent"));
}

#[test]
fn the_committed_core_run_still_regenerates_every_output() {
    // The repository's `runs/` is gitignored, so this is a no-op wherever the
    // validated core artifacts are absent.  Where they are present it is the
    // real §18.5 check: the shipped figures come from the shipped rows.
    let root = Path::new("runs/stage3-core-12s");
    if !root.join("task_metrics.jsonl").exists() {
        return;
    }
    let loaded = load_run(root).expect("the core run reloads");
    assert_eq!(loaded.provenance.run_id, "stage3-core-12s");
    assert_eq!(loaded.streams.len(), 7 * 12);
    RunIndex::new(&loaded.streams, loaded.config.budget).expect("core conditions are pairable");
    primary_figure(&loaded).expect("§18.1 regenerates");
    policy_comparison(&loaded).expect("§18.2 regenerates");
}
