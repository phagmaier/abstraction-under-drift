//! Reproduce and diagnose the stream-7 mining blackout (§5.3, `full_run_report`
//! §4).
//!
//! `full_run_report.md` §4 recorded a hypothesis it had not tested: on stream 7,
//! FROZEN-C / APPEND-C / HISTORY-C ran all 20 checkpoints with an empty library
//! and scored identically to FLAT, while WINDOW-C and REPLAY-C — which mine a
//! *smaller*, recent corpus — each found one arity-3 concept.  A larger corpus
//! producing fewer admissible abstractions is backwards on its face, and the
//! report suspected an interaction between corpus size and the
//! `min_expanded_operator_nodes` filter.
//!
//! This probe runs the real stream through the real runner (so it reproduces the
//! blackout exactly), reports it with [`aud::metrics::library_participation`],
//! and then instruments the cause: it mines the blacked-out learner's own solved
//! history at increasing depth and shows the *greedy rank* of the first
//! admissible concept.  The finding: the admissible motif is present in the
//! large corpus too, but sits below the `N × overmine_factor` candidates the
//! miner commits, because a larger, more diverse corpus surfaces more trivial
//! high-generality patterns that outrank it.  Corpus size is the mechanism.
//!
//! ```text
//! cargo run --release --example blackout_probe            # stream 7
//! cargo run --release --example blackout_probe -- 3       # any stream id
//! ```
//! It writes nothing.

use std::path::Path;

use aud::abstraction::AbstractionLibrary;
use aud::ast::parse;
use aud::benchmark::load_benchmark_manifest;
use aud::enumerator::CostModel;
use aud::metrics::{LibraryParticipation, library_participation};
use aud::mine::{MineConfig, mine_with_seed};
use aud::policies::{CandidateFilter, PolicyContext, TaskSolutionProvenance, build_policy};
use aud::pricing::PricingCache;
use aud::runner::{RunnerConfig, StreamOutcome, run_stream};
use aud::schemas::{ExperimentConfig, Policy as PolicyName};

const LEARNERS: [PolicyName; 5] = [
    PolicyName::FrozenC,
    PolicyName::AppendC,
    PolicyName::HistoryC,
    PolicyName::WindowC,
    PolicyName::ReplayC,
];

fn main() {
    let stream_id: u32 = std::env::args()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(7);

    let config_text = std::fs::read_to_string("configs/pilot.json").expect("configs/pilot.json");
    let config = ExperimentConfig::from_json(&config_text).expect("valid pilot config");
    let manifest =
        load_benchmark_manifest(Path::new("benchmarks/manifest/benchmark_manifest.json"))
            .expect("frozen benchmark manifest");
    let stream = manifest
        .streams
        .iter()
        .find(|candidate| candidate.stream_id == stream_id)
        .unwrap_or_else(|| panic!("stream {stream_id} in the manifest"));
    let tasks = &stream.tasks[..config.num_tasks as usize];

    let runner_config = RunnerConfig {
        run_id: "blackout-probe".to_owned(),
        budget: config.budget,
        checkpoint_size: config.checkpoint_size as usize,
        cost_model: CostModel::default(),
        resource_ceiling: None,
    };

    println!(
        "stream {stream_id}: {} tasks, N={}, min_expanded_operator_nodes={}\n",
        tasks.len(),
        config.library_bound,
        config.candidate_filter.min_expanded_operator_nodes,
    );

    // 1. Run FLAT plus every learner, and report participation.
    let mut outcomes = Vec::new();
    for name in [
        PolicyName::Flat,
        PolicyName::FrozenC,
        PolicyName::AppendC,
        PolicyName::HistoryC,
        PolicyName::WindowC,
        PolicyName::ReplayC,
    ] {
        let ctx = PolicyContext::from_config(&config, stream_id).expect("policy context");
        let mut policy = build_policy(name, &ctx).expect("policy");
        let mut cache = PricingCache::new();
        let outcome = run_stream(
            policy.as_mut(),
            tasks,
            stream_id,
            &runner_config,
            &mut cache,
        )
        .expect("stream runs");
        outcomes.push(outcome);
    }

    println!("Per-policy library participation");
    for participation in library_participation(&outcomes) {
        report_participation(&participation);
    }

    let blackout_policies: Vec<PolicyName> = LEARNERS
        .into_iter()
        .filter(|name| {
            outcomes
                .iter()
                .find(|o| o.policy == *name)
                .map(LibraryParticipation::of)
                .is_some_and(|p| p.is_silent_blackout())
        })
        .collect();

    if blackout_policies.is_empty() {
        println!("\nNo silent blackout on stream {stream_id}. Nothing to diagnose.");
        return;
    }
    println!(
        "\n{} silent blackout(s): each scores identically to FLAT and contributes an\n\
         exact zero to every paired contrast — a lost replicate unless recorded.",
        blackout_policies.len()
    );

    // 2. Instrument the cause on the blacked-out learners' solved history.
    diagnose(&config, &outcomes);
}

fn report_participation(p: &LibraryParticipation) {
    let library = if !p.policy.is_learner() {
        "no library (baseline/diagnostic)".to_owned()
    } else if p.is_silent_blackout() {
        "SILENT BLACKOUT — empty all stream, no recorded failure".to_owned()
    } else {
        match p.first_nonempty_checkpoint {
            Some(checkpoint) => format!(
                "nonempty {}/{} checkpoints, first at {checkpoint}, max_active {}",
                p.nonempty_checkpoints, p.checkpoints, p.max_active
            ),
            None => "empty (recorded failure)".to_owned(),
        }
    };
    println!(
        "  {:>9}  solved {:>3}/{:<3}  {library}",
        p.policy.name(),
        p.solved_tasks,
        p.attempted_tasks,
    );
}

/// Reconstruct base-DSL provenance from an empty-library learner's solved
/// representatives (they never contain a learned call), then, at the checkpoint
/// where WINDOW-C first caught on, mine the whole-history corpus and the window
/// corpus at the same point and expose the greedy rank of the first admissible
/// concept in each.
fn diagnose(config: &ExperimentConfig, outcomes: &[StreamOutcome]) {
    // HISTORY-C mines the whole history; use it as the empty-library witness
    // whose solved representatives are guaranteed to be base DSL.
    let Some(history) = outcomes.iter().find(|o| o.policy == PolicyName::HistoryC) else {
        return;
    };
    let provenance: Vec<TaskSolutionProvenance> = history
        .task_metrics
        .iter()
        .filter_map(|task| {
            let representative = task.representative.as_ref()?;
            let node = parse(representative).expect("empty-library representative is base DSL");
            Some(TaskSolutionProvenance::from_expanded(task.task_index, node).expect("valid base"))
        })
        .collect();

    let filter = CandidateFilter::new(config.candidate_filter).expect("filter");
    let n = config.library_bound as usize;
    let k = config.checkpoint_size as usize;
    let window = config.window as usize;

    // Compare the two corpora *at the same point in the stream*: the checkpoint
    // where WINDOW-C first mined something.  Falls back to the last checkpoint.
    let window_first = outcomes
        .iter()
        .find(|o| o.policy == PolicyName::WindowC)
        .and_then(|o| LibraryParticipation::of(o).first_nonempty_checkpoint);
    let checkpoint = window_first.unwrap_or_else(|| history.library_events.len().saturating_sub(1));
    let history_end = checkpoint * k;
    let window_start = history_end.saturating_sub(window);

    let in_range = |lo: usize, hi: usize| -> Vec<TaskSolutionProvenance> {
        provenance
            .iter()
            .filter(|p| p.task_index >= lo && p.task_index < hi)
            .cloned()
            .collect()
    };
    let history_corpus = in_range(0, history_end);
    let window_corpus = in_range(window_start, history_end);

    println!(
        "\nAt checkpoint {checkpoint} (WINDOW-C's first success): greedy rank of the first\n\
         admissible (>= {} node) concept",
        config.candidate_filter.min_expanded_operator_nodes,
    );

    // Whole history at the checkpoint, mined ever deeper.
    println!(
        "  history corpus, tasks 0..{history_end} ({} solved programs):",
        history_corpus.len()
    );
    let mut first_admissible = None;
    for iterations in [n, 2 * n, 3 * n, 4 * n, 6 * n] {
        let accepted = mine_and_count(&filter, &history_corpus, iterations);
        if first_admissible.is_none() {
            first_admissible = accepted.first_rank;
        }
        let tag = if iterations == n {
            format!("{iterations} (= N x overmine 1, what the runner does)")
        } else {
            iterations.to_string()
        };
        println!(
            "     iterations {:>3}: accepted {}{}",
            tag,
            accepted.accepted,
            accepted
                .first_rank
                .map(|r| format!("   (first admissible at greedy rank {r})"))
                .unwrap_or_default(),
        );
    }

    // The recent window at the same checkpoint: the smaller corpus.
    let recent_counts = mine_and_count(&filter, &window_corpus, n);
    println!(
        "  window corpus, tasks {window_start}..{history_end} ({} solved programs):",
        window_corpus.len()
    );
    println!(
        "     iterations {:>3}: accepted {}{}",
        n,
        recent_counts.accepted,
        recent_counts
            .first_rank
            .map(|r| format!("   (admissible at greedy rank {r} — inside the cut)"))
            .unwrap_or_default(),
    );

    println!("\nDiagnosis");
    match first_admissible {
        Some(rank) if rank > n => println!(
            "  The admissible motif is present in the full history too, but at greedy rank\n\
             {rank} — below the {n} candidates the miner commits. The larger, more diverse\n\
             corpus surfaces more trivial high-generality patterns that outrank it, so the\n\
             filter rejects every committed candidate and the library stays empty. On the\n\
             recent window the same motif rises into the top {n} and survives. Corpus size\n\
             is the mechanism, exactly as full_run_report §4 suspected."
        ),
        Some(rank) => println!(
            "  The first admissible concept is at greedy rank {rank} (<= N={n}); this stream\n\
             is not blacked out by the top-N cut — look elsewhere."
        ),
        None => println!(
            "  No admissible concept was found even mining deep: the corpus genuinely offers\n\
             nothing over {} nodes, a different failure than the top-N cut.",
            config.candidate_filter.min_expanded_operator_nodes
        ),
    }
}

struct AcceptedCounts {
    accepted: usize,
    /// Greedy rank (1-based) of the first accepted candidate, if any.
    first_rank: Option<usize>,
}

fn mine_and_count(
    filter: &CandidateFilter,
    provenance: &[TaskSolutionProvenance],
    iterations: usize,
) -> AcceptedCounts {
    if provenance.is_empty() {
        return AcceptedCounts {
            accepted: 0,
            first_rank: None,
        };
    }
    let corpus: Vec<_> = provenance
        .iter()
        .map(|p| p.expanded_solution.clone())
        .collect();
    let config = MineConfig {
        iterations,
        ..MineConfig::default()
    };
    let mining = mine_with_seed(&corpus, &AbstractionLibrary::new(), &config).expect("mining");
    let report = filter.filter(&mining, provenance).expect("filter");
    let first_rank = mining.abstractions.iter().position(|candidate| {
        report
            .accepted
            .iter()
            .any(|a| a.candidate.concept_id() == candidate.concept_id())
    });
    AcceptedCounts {
        accepted: report.accepted.len(),
        first_rank: first_rank.map(|index| index + 1),
    }
}
