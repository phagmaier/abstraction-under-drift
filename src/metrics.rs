//! §12 metrics: turning recorded rows into the numbers the experiment claims.
//!
//! Everything here is a *pure function of a finished run*.  The module reads
//! [`StreamOutcome`]s and never touches an enumerator, a policy, or a manifest,
//! which is what lets the same code compute a pilot table and a core-run table
//! without a mode flag.  It is also why every metric below is reproducible from
//! the committed `runs/<run_id>/` artifacts alone: if a number cannot be
//! recomputed from those rows, it does not belong in this file.
//!
//! # Charged cost is work consumed, not work estimated
//!
//! [`charged_cost`] is the single definition of `C*` (§12.1): the discovery rank
//! when the library solved the target inside `B`, and exactly `B` when it did
//! not.  The second case is deliberately *not* an estimate of how expensive the
//! target really was — an unsolved task's true rank is unknown and unbounded,
//! and substituting a guess for it would quietly invent the very effect the
//! experiment measures.  [`validate_charged_costs`] re-derives every recorded
//! cost from this rule rather than trusting the runner.
//!
//! # FLAT is the baseline, and pairing is checked
//!
//! Transfer gain (§12.3) and regret (§12.4) are both differences against `FLAT`
//! on *the same task of the same stream*.  [`RunIndex`] therefore refuses to
//! pair conditions whose task sequences disagree, rather than lining up rows by
//! position and producing a comparison of two different benchmarks.
//!
//! # Censoring stays visible
//!
//! A budget-censored task contributes `log(B + 1)` to both sides of a gain, so
//! a policy that fails a task exactly as `FLAT` does scores `G = 0` — not a
//! missing value.  That is the honest accounting of a fixed-budget procedure,
//! but it also compresses real differences, so every gain summary is reported
//! twice: over all paired tasks, and over the subset both conditions solved.
//! [`GainReport`] holds both, and neither is derivable from the other.
//!
//! # What is offline
//!
//! `steady_state_offline` in [`RegimeAdaptation`] is computed from the *last*
//! tasks of a regime and is therefore an analysis measure only.  The policy
//! never has access to it, and the field name carries that warning to every
//! call site rather than leaving it in a comment here.

use std::collections::{BTreeMap, BTreeSet};

use crate::errors::MetricsError;
use crate::runner::{AbstractionRecord, LibraryFailureKind, StreamOutcome, TaskMetric};
use crate::schemas::{ConfigValue, Policy as PolicyName};
use crate::taskgen::Regime;

/// The baseline every learned condition is measured against (§12.3, §12.4).
pub const BASELINE_POLICY: PolicyName = PolicyName::Flat;

/// Tasks after a regime boundary that make up the initial shift penalty (§12.5).
pub const INITIAL_SHIFT_TASKS: usize = 10;
/// Tasks at the end of a regime that define its steady state (§12.5).
pub const STEADY_STATE_TASKS: usize = 25;
/// Width of the rolling median used for recovery time (§12.5).
pub const RECOVERY_WINDOW_TASKS: usize = 20;
/// How close, in log-cost units, a rolling median must come to steady state.
pub const RECOVERY_TOLERANCE_LOG_UNITS: f64 = 0.1;
/// Consecutive in-tolerance windows required before recovery is declared.
pub const RECOVERY_CONSECUTIVE_WINDOWS: usize = 2;

// ---------------------------------------------------------------------------
// 12.1  Charged cost
// ---------------------------------------------------------------------------

/// `C*` — the logical search work a fixed-budget attempt actually consumed.
///
/// `discovery_rank` is `Some` exactly when the library solved the target within
/// `budget`.  An unsolved target is charged the full budget: the procedure did
/// spend it, and nothing here pretends to know what the target would have cost
/// with more.
pub fn charged_cost(discovery_rank: Option<u64>, budget: u64) -> u64 {
    match discovery_rank {
        Some(rank) => rank.min(budget),
        None => budget,
    }
}

/// Re-derive every recorded charged cost from §12.1 and report the first row
/// that disagrees.
///
/// Worth running before any table is produced: a charged cost that drifted from
/// the rule would bias every gain and every regret downstream in the same
/// direction, which is exactly the kind of error a plot does not reveal.
pub fn validate_charged_costs(streams: &[StreamOutcome], budget: u64) -> Result<(), MetricsError> {
    for stream in streams {
        for task in &stream.task_metrics {
            let expected = charged_cost(task.discovery_rank, budget);
            let consistent =
                task.charged_cost == expected && task.solved == task.discovery_rank.is_some();
            if !consistent {
                return Err(MetricsError::ChargedCostViolation {
                    stream_id: task.stream_id,
                    task_index: task.task_index,
                    policy: task.policy.name(),
                    charged: task.charged_cost,
                    budget,
                });
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Indexing a finished run
// ---------------------------------------------------------------------------

/// A finished run, indexed by `(policy, stream)` and checked for pairability.
///
/// Construction is where the comparison guarantees are established, so that no
/// downstream metric has to re-check them: each condition appears once per
/// stream, and every condition sees the same task sequence as `FLAT` on that
/// stream.
#[derive(Debug, Clone)]
pub struct RunIndex<'a> {
    budget: u64,
    conditions: BTreeMap<(PolicyName, u32), &'a StreamOutcome>,
}

impl<'a> RunIndex<'a> {
    /// Index a run, rejecting duplicated conditions and unpaired streams.
    pub fn new(streams: &'a [StreamOutcome], budget: u64) -> Result<Self, MetricsError> {
        let mut conditions = BTreeMap::new();
        for stream in streams {
            let key = (stream.policy, stream.stream_id);
            if conditions.insert(key, stream).is_some() {
                return Err(MetricsError::DuplicateCondition {
                    policy: stream.policy.name(),
                    stream_id: stream.stream_id,
                });
            }
        }
        let index = Self { budget, conditions };
        index.check_pairing()?;
        Ok(index)
    }

    /// Every stream id present, in ascending order.
    pub fn stream_ids(&self) -> BTreeSet<u32> {
        self.conditions.keys().map(|(_, stream)| *stream).collect()
    }

    /// Every policy present, in the spec's order.
    pub fn policies(&self) -> BTreeSet<PolicyName> {
        self.conditions.keys().map(|(policy, _)| *policy).collect()
    }

    /// The budget `B` these rows were charged against.
    pub fn budget(&self) -> u64 {
        self.budget
    }

    /// One condition's rows, or [`MetricsError::MissingCondition`].
    pub fn condition(
        &self,
        policy: PolicyName,
        stream_id: u32,
    ) -> Result<&'a StreamOutcome, MetricsError> {
        self.conditions
            .get(&(policy, stream_id))
            .copied()
            .ok_or(MetricsError::MissingCondition {
                policy: policy.name(),
                stream_id,
            })
    }

    /// One condition's task rows paired with `FLAT`'s, in task order.
    ///
    /// The pairing was validated at construction, so the returned slices are
    /// index-aligned and describe the same targets.
    pub fn paired(
        &self,
        policy: PolicyName,
        stream_id: u32,
    ) -> Result<Vec<PairedTask<'a>>, MetricsError> {
        let condition = self.condition(policy, stream_id)?;
        let baseline = self.condition(BASELINE_POLICY, stream_id)?;
        Ok(condition
            .task_metrics
            .iter()
            .zip(baseline.task_metrics.iter())
            .map(|(policy_task, flat_task)| PairedTask {
                policy: policy_task,
                flat: flat_task,
            })
            .collect())
    }

    /// Every condition sees the same stream `FLAT` saw, task for task.
    fn check_pairing(&self) -> Result<(), MetricsError> {
        for stream_id in self.stream_ids() {
            let baseline = self.condition(BASELINE_POLICY, stream_id)?;
            for policy in self.policies() {
                let condition = self.condition(policy, stream_id)?;
                if condition.task_metrics.len() != baseline.task_metrics.len() {
                    return Err(MetricsError::UnpairedStream {
                        stream_id,
                        policy: policy.name(),
                        policy_tasks: condition.task_metrics.len(),
                        flat_tasks: baseline.task_metrics.len(),
                    });
                }
                for (task, flat) in condition
                    .task_metrics
                    .iter()
                    .zip(baseline.task_metrics.iter())
                {
                    let field = if task.task_index != flat.task_index {
                        Some("task_index")
                    } else if task.target_truth_table != flat.target_truth_table {
                        Some("target_truth_table")
                    } else if task.regime != flat.regime {
                        Some("regime")
                    } else if task.complexity_bin != flat.complexity_bin {
                        Some("complexity_bin")
                    } else {
                        None
                    };
                    if let Some(field) = field {
                        return Err(MetricsError::TaskMismatch {
                            stream_id,
                            task_index: task.task_index,
                            policy: policy.name(),
                            field,
                        });
                    }
                }
            }
        }
        Ok(())
    }
}

/// One task as attempted by a condition and by `FLAT`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PairedTask<'a> {
    pub policy: &'a TaskMetric,
    pub flat: &'a TaskMetric,
}

impl PairedTask<'_> {
    /// `G = log(C*_FLAT + 1) − log(C*_p + 1)` (§12.3).
    ///
    /// Positive means the learned library helped; negative is abstraction debt.
    pub fn transfer_gain(&self) -> f64 {
        log1p(self.flat.charged_cost) - log1p(self.policy.charged_cost)
    }

    /// The task's contribution to cumulative regret (§12.4).
    pub fn regret(&self) -> i64 {
        self.policy.charged_cost as i64 - self.flat.charged_cost as i64
    }

    /// Whether both conditions solved this task inside the budget.
    pub fn both_solved(&self) -> bool {
        self.policy.solved && self.flat.solved
    }
}

fn log1p(cost: u64) -> f64 {
    ((cost as f64) + 1.0).ln()
}

// ---------------------------------------------------------------------------
// 12.2  Solve rate
// ---------------------------------------------------------------------------

/// The cell a solve rate is reported in: policy × stream × regime × exact bin.
///
/// The stream is part of the key because §13.1 makes it the replication unit —
/// aggregating across streams before computing an interval would treat 6,000
/// tasks as 6,000 independent samples, which this key makes awkward to do by
/// accident.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SolveCell {
    pub policy: PolicyName,
    pub stream_id: u32,
    pub regime: Regime,
    pub complexity_bin: usize,
}

/// Attempts and successes in one [`SolveCell`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SolveCount {
    pub attempted: usize,
    pub solved: usize,
}

impl SolveCount {
    /// Solved fraction, or `None` for a cell with no attempts.
    pub fn rate(&self) -> Option<f64> {
        (self.attempted > 0).then(|| self.solved as f64 / self.attempted as f64)
    }

    fn observe(&mut self, solved: bool) {
        self.attempted += 1;
        self.solved += usize::from(solved);
    }
}

/// Solve rate by policy × stream × regime × exact base-complexity bin (§12.2).
pub fn solve_rates(index: &RunIndex<'_>) -> BTreeMap<SolveCell, SolveCount> {
    let mut cells: BTreeMap<SolveCell, SolveCount> = BTreeMap::new();
    for stream in index.conditions.values() {
        for task in &stream.task_metrics {
            cells
                .entry(SolveCell {
                    policy: task.policy,
                    stream_id: task.stream_id,
                    regime: task.regime,
                    complexity_bin: task.complexity_bin,
                })
                .or_default()
                .observe(task.solved);
        }
    }
    cells
}

/// Paired solve outcomes against `FLAT` on one stream (§12.2).
///
/// The two discordant counts are what a McNemar-style summary consumes; §13.3
/// keeps the stream-level interval primary, so this type deliberately stops at
/// the counts and computes no test statistic.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PairedSolveOutcomes {
    pub stream_id: u32,
    pub both_solved: usize,
    pub policy_only: usize,
    pub flat_only: usize,
    pub neither: usize,
}

impl PairedSolveOutcomes {
    /// Tasks compared.
    pub fn total(&self) -> usize {
        self.both_solved + self.policy_only + self.flat_only + self.neither
    }

    /// Solve-rate difference, policy minus `FLAT`, over this stream.
    pub fn solve_rate_difference(&self) -> Option<f64> {
        let total = self.total();
        (total > 0).then(|| (self.policy_only as f64 - self.flat_only as f64) / total as f64)
    }

    /// Tasks the two conditions disagreed about — McNemar's `b + c`.
    pub fn discordant(&self) -> usize {
        self.policy_only + self.flat_only
    }
}

/// Paired solve outcomes for one policy, one entry per stream (§12.2).
pub fn paired_solve_outcomes(
    index: &RunIndex<'_>,
    policy: PolicyName,
) -> Result<Vec<PairedSolveOutcomes>, MetricsError> {
    let mut rows = Vec::new();
    for stream_id in index.stream_ids() {
        let mut outcomes = PairedSolveOutcomes {
            stream_id,
            ..PairedSolveOutcomes::default()
        };
        for pair in index.paired(policy, stream_id)? {
            match (pair.policy.solved, pair.flat.solved) {
                (true, true) => outcomes.both_solved += 1,
                (true, false) => outcomes.policy_only += 1,
                (false, true) => outcomes.flat_only += 1,
                (false, false) => outcomes.neither += 1,
            }
        }
        rows.push(outcomes);
    }
    Ok(rows)
}

// ---------------------------------------------------------------------------
// 12.3  Transfer gain and debt
// ---------------------------------------------------------------------------

/// Median and interquartile range of a set of gains.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GainSummary {
    pub count: usize,
    pub median: f64,
    pub q1: f64,
    pub q3: f64,
}

impl GainSummary {
    /// Summarize gains, or `None` when there are none to summarize.
    pub fn of(values: &[f64]) -> Option<Self> {
        if values.is_empty() {
            return None;
        }
        let mut sorted = values.to_vec();
        sorted.sort_by(f64::total_cmp);
        Some(Self {
            count: sorted.len(),
            median: percentile(&sorted, 0.5),
            q1: percentile(&sorted, 0.25),
            q3: percentile(&sorted, 0.75),
        })
    }

    /// `q3 − q1`.
    pub fn interquartile_range(&self) -> f64 {
        self.q3 - self.q1
    }
}

/// Linear-interpolated percentile of an already-sorted slice.
///
/// Shared with the bootstrap in `stats`, so both report the same quantile
/// convention; a run's tables and its confidence intervals disagreeing about
/// what "median" means would be a subtle and permanent inconsistency.
pub fn percentile(sorted: &[f64], fraction: f64) -> f64 {
    assert!(!sorted.is_empty(), "percentile of an empty sample");
    let clamped = fraction.clamp(0.0, 1.0);
    let position = clamped * (sorted.len() - 1) as f64;
    let lower = position.floor() as usize;
    let upper = position.ceil() as usize;
    if lower == upper {
        return sorted[lower];
    }
    let weight = position - lower as f64;
    sorted[lower] * (1.0 - weight) + sorted[upper] * weight
}

/// Transfer gain over one stream, all tasks and the both-solved subset (§12.3).
///
/// Both summaries are reported because neither substitutes for the other: the
/// all-tasks figure is the honest fixed-budget outcome, and the both-solved
/// figure is the one that is not flattened by censoring.  A large gap between
/// them *is* the finding — it says the conditions differ mostly in what they
/// failed to solve at all.
#[derive(Debug, Clone, PartialEq)]
pub struct GainReport {
    pub policy: PolicyName,
    pub stream_id: u32,
    /// Every paired task, censored ones included.
    pub all_tasks: Option<GainSummary>,
    /// Only tasks both the policy and `FLAT` solved inside `B`.
    pub both_solved: Option<GainSummary>,
    /// Paired tasks where exactly one condition solved the target.
    pub censored_tasks: usize,
    /// Per-regime summaries over every paired task in that regime.
    pub by_regime: BTreeMap<Regime, GainSummary>,
}

/// Per-stream transfer-gain reports for one policy (§12.3).
pub fn transfer_gains(
    index: &RunIndex<'_>,
    policy: PolicyName,
) -> Result<Vec<GainReport>, MetricsError> {
    let mut reports = Vec::new();
    for stream_id in index.stream_ids() {
        let pairs = index.paired(policy, stream_id)?;
        let mut all: Vec<f64> = Vec::with_capacity(pairs.len());
        let mut both: Vec<f64> = Vec::new();
        let mut per_regime: BTreeMap<Regime, Vec<f64>> = BTreeMap::new();
        let mut censored = 0;
        for pair in &pairs {
            let gain = pair.transfer_gain();
            all.push(gain);
            per_regime.entry(pair.policy.regime).or_default().push(gain);
            if pair.both_solved() {
                both.push(gain);
            } else if pair.policy.solved != pair.flat.solved {
                censored += 1;
            }
        }
        reports.push(GainReport {
            policy,
            stream_id,
            all_tasks: GainSummary::of(&all),
            both_solved: GainSummary::of(&both),
            censored_tasks: censored,
            by_regime: per_regime
                .into_iter()
                .filter_map(|(regime, gains)| {
                    GainSummary::of(&gains).map(|summary| (regime, summary))
                })
                .collect(),
        });
    }
    Ok(reports)
}

// ---------------------------------------------------------------------------
// 12.4  Cumulative regret
// ---------------------------------------------------------------------------

/// Cumulative charged-cost regret against `FLAT` over one stream (§12.4).
///
/// Negative means the policy searched *less* than `FLAT` did.  The full
/// `cumulative` series is retained rather than only its total because the shape
/// is the point: a policy can end a stream level with `FLAT` having paid a
/// large early debt and recovered it, and only the curve shows that.
#[derive(Debug, Clone, PartialEq)]
pub struct RegretSeries {
    pub policy: PolicyName,
    pub stream_id: u32,
    /// Running total of `C*_p − C*_FLAT`, one entry per attempted task.
    pub cumulative: Vec<i64>,
    /// Regret accumulated within each regime.
    pub by_regime: BTreeMap<Regime, i64>,
}

impl RegretSeries {
    /// `R_p(T)` at the end of the stream.
    pub fn total(&self) -> i64 {
        self.cumulative.last().copied().unwrap_or(0)
    }
}

/// Cumulative regret for one policy, one series per stream (§12.4).
pub fn cumulative_regret(
    index: &RunIndex<'_>,
    policy: PolicyName,
) -> Result<Vec<RegretSeries>, MetricsError> {
    let mut series = Vec::new();
    for stream_id in index.stream_ids() {
        let pairs = index.paired(policy, stream_id)?;
        let mut cumulative = Vec::with_capacity(pairs.len());
        let mut by_regime: BTreeMap<Regime, i64> = BTreeMap::new();
        let mut running = 0i64;
        for pair in &pairs {
            let regret = pair.regret();
            running += regret;
            cumulative.push(running);
            *by_regime.entry(pair.policy.regime).or_default() += regret;
        }
        series.push(RegretSeries {
            policy,
            stream_id,
            cumulative,
            by_regime,
        });
    }
    Ok(series)
}

// ---------------------------------------------------------------------------
// 12.5  Adaptation
// ---------------------------------------------------------------------------

/// How one policy handled the arrival of one regime (§12.5).
///
/// The regime spans are read from the recorded task sequence, not assumed to be
/// 100 tasks each: a pilot with a short curriculum has to produce the same
/// metric, and a boundary that moved would otherwise go unnoticed.
#[derive(Debug, Clone, PartialEq)]
pub struct RegimeAdaptation {
    pub policy: PolicyName,
    pub stream_id: u32,
    pub regime: Regime,
    /// Task index of the regime's first task within the stream.
    pub first_task_index: usize,
    pub tasks: usize,
    /// Median `G` over the first [`INITIAL_SHIFT_TASKS`] tasks after the shift.
    pub initial_shift_penalty: Option<f64>,
    /// Median `G` over the final [`STEADY_STATE_TASKS`] tasks of the regime.
    ///
    /// **Offline only.**  It is computed from observations that postdate the
    /// tasks it is used to interpret, so it is an analysis summary and never a
    /// signal a policy could have acted on.
    pub steady_state_offline: Option<f64>,
    /// Offset within the regime at which a [`RECOVERY_WINDOW_TASKS`]-task
    /// rolling median first came within [`RECOVERY_TOLERANCE_LOG_UNITS`] of
    /// `steady_state_offline` and stayed there for
    /// [`RECOVERY_CONSECUTIVE_WINDOWS`] windows.
    ///
    /// `None` means the regime never satisfied that, or was too short to try.
    pub recovery_time: Option<usize>,
    /// Cumulative regret accumulated inside this regime.
    pub adaptation_cost: i64,
}

/// Adaptation metrics at every regime boundary, per stream (§12.5).
pub fn adaptation(
    index: &RunIndex<'_>,
    policy: PolicyName,
) -> Result<Vec<RegimeAdaptation>, MetricsError> {
    let mut rows = Vec::new();
    for stream_id in index.stream_ids() {
        let pairs = index.paired(policy, stream_id)?;
        for span in regime_spans(&pairs) {
            let window = &pairs[span.start..span.end];
            let gains: Vec<f64> = window.iter().map(PairedTask::transfer_gain).collect();
            let steady = trailing_median(&gains, STEADY_STATE_TASKS);
            rows.push(RegimeAdaptation {
                policy,
                stream_id,
                regime: span.regime,
                first_task_index: window[0].policy.task_index,
                tasks: window.len(),
                initial_shift_penalty: leading_median(&gains, INITIAL_SHIFT_TASKS),
                steady_state_offline: steady,
                recovery_time: steady.and_then(|target| recovery_time(&gains, target)),
                adaptation_cost: window.iter().map(PairedTask::regret).sum(),
            });
        }
    }
    Ok(rows)
}

/// A contiguous run of tasks sharing one regime.
struct RegimeSpan {
    regime: Regime,
    start: usize,
    end: usize,
}

fn regime_spans(pairs: &[PairedTask<'_>]) -> Vec<RegimeSpan> {
    let mut spans: Vec<RegimeSpan> = Vec::new();
    for (position, pair) in pairs.iter().enumerate() {
        match spans.last_mut() {
            Some(span) if span.regime == pair.policy.regime => span.end = position + 1,
            _ => spans.push(RegimeSpan {
                regime: pair.policy.regime,
                start: position,
                end: position + 1,
            }),
        }
    }
    spans
}

/// Median of the first `count` values, or of all of them when there are fewer.
fn leading_median(values: &[f64], count: usize) -> Option<f64> {
    let take = count.min(values.len());
    GainSummary::of(&values[..take]).map(|summary| summary.median)
}

/// Median of the last `count` values, or of all of them when there are fewer.
fn trailing_median(values: &[f64], count: usize) -> Option<f64> {
    let skip = values.len().saturating_sub(count);
    GainSummary::of(&values[skip..]).map(|summary| summary.median)
}

/// Earliest offset whose trailing rolling median is within tolerance of
/// `target` for [`RECOVERY_CONSECUTIVE_WINDOWS`] consecutive offsets.
///
/// The window is trailing — the median at offset `t` covers the tasks ending at
/// `t` — so the reported offset is the first task by which recovery had already
/// happened, never one it is still being predicted from.
fn recovery_time(gains: &[f64], target: f64) -> Option<usize> {
    if gains.len() < RECOVERY_WINDOW_TASKS {
        return None;
    }
    let mut consecutive = 0usize;
    for end in RECOVERY_WINDOW_TASKS..=gains.len() {
        let window = &gains[end - RECOVERY_WINDOW_TASKS..end];
        let median = GainSummary::of(window)?.median;
        if (median - target).abs() <= RECOVERY_TOLERANCE_LOG_UNITS {
            consecutive += 1;
            if consecutive == RECOVERY_CONSECUTIVE_WINDOWS {
                // `end` is one past the window's last task; the first window of
                // the qualifying run ended `RECOVERY_CONSECUTIVE_WINDOWS - 1`
                // offsets earlier.
                return Some(end - RECOVERY_CONSECUTIVE_WINDOWS);
            }
        } else {
            consecutive = 0;
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 12.6  Library dynamics
// ---------------------------------------------------------------------------

/// The active library at one checkpoint, and how much of it is new (§12.6).
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointLibrary {
    pub checkpoint: usize,
    pub active_count: usize,
    pub concept_ids: Vec<String>,
    pub realization_ids: Vec<String>,
    /// `1 − |A ∩ B| / |A ∪ B|` against the previous checkpoint's concept set.
    ///
    /// `None` at the first checkpoint, and `0.0` when both libraries are empty
    /// — two empty vocabularies have turned over nothing.
    pub jaccard_turnover: Option<f64>,
}

/// One concept's whole life in one stream (§12.6).
///
/// Death and reappearance are recorded rather than collapsed into a lifetime,
/// because a concept that dies and returns is evidence about the policy's
/// stability, and a mean lifetime hides it completely.
#[derive(Debug, Clone, PartialEq)]
pub struct ConceptLifecycle {
    pub concept_id: String,
    /// Realization ids observed for this concept, in first-seen order.  More
    /// than one means the same semantics were re-derived by a different route.
    pub realization_ids: Vec<String>,
    pub arity: u32,
    pub expanded_operator_nodes: u32,
    pub dependency_depth: u32,
    pub descendants: Vec<String>,
    pub search_weight: u32,
    /// Exact MDL net utility at promotion, when the run recorded one.
    pub promotion_net_utility: Option<i64>,
    /// Occurrences in the mining corpus at promotion.
    pub promotion_corpus_uses: Option<u64>,
    pub created: usize,
    /// Checkpoints at which the concept was active, in order.
    pub active_checkpoints: Vec<usize>,
    /// First checkpoint after `created` at which the concept was gone.
    pub died: Option<usize>,
    /// Checkpoints at which it came back after a death.
    pub reappeared: Vec<usize>,
    /// Checkpoints alive, counting only checkpoints it was actually active for.
    pub lifetime_checkpoints: usize,
    /// Checkpoints between promotion and first death.
    pub age_at_death: Option<usize>,
    /// Times the concept appears in a solution across the whole stream.
    pub use_count: usize,
    /// Uses on tasks in blocks strictly after the one it was promoted for.
    pub use_count_after_creation: usize,
}

/// Library dynamics for one condition on one stream (§12.6).
#[derive(Debug, Clone, PartialEq)]
pub struct LibraryDynamics {
    pub policy: PolicyName,
    pub stream_id: u32,
    pub checkpoints: Vec<CheckpointLibrary>,
    pub concepts: Vec<ConceptLifecycle>,
}

/// Per-checkpoint library composition and per-concept lifecycles (§12.6).
///
/// Checkpoints are taken from the recorded library events, not from the
/// abstraction rows: a block that ran with no valid library records no
/// abstractions at all, and reading only the abstraction rows would silently
/// erase that checkpoint instead of treating it as the extinction event it is.
pub fn library_dynamics(stream: &StreamOutcome) -> LibraryDynamics {
    let mut by_checkpoint: BTreeMap<usize, Vec<&AbstractionRecord>> = BTreeMap::new();
    for record in &stream.abstractions {
        by_checkpoint
            .entry(record.checkpoint)
            .or_default()
            .push(record);
    }
    let observed: Vec<usize> = stream
        .library_events
        .iter()
        .map(|event| event.checkpoint)
        .collect();

    let mut checkpoints = Vec::with_capacity(observed.len());
    let mut previous: Option<BTreeSet<&str>> = None;
    for checkpoint in &observed {
        let records = by_checkpoint.get(checkpoint).cloned().unwrap_or_default();
        let active: BTreeSet<&str> = records
            .iter()
            .map(|record| record.concept_id.as_str())
            .collect();
        checkpoints.push(CheckpointLibrary {
            checkpoint: *checkpoint,
            active_count: active.len(),
            concept_ids: active.iter().map(|id| (*id).to_owned()).collect(),
            realization_ids: records
                .iter()
                .map(|record| record.realization_id.clone())
                .collect(),
            jaccard_turnover: previous
                .as_ref()
                .map(|before| jaccard_turnover(before, &active)),
        });
        previous = Some(active);
    }

    LibraryDynamics {
        policy: stream.policy,
        stream_id: stream.stream_id,
        concepts: concept_lifecycles(stream, &by_checkpoint, &observed),
        checkpoints,
    }
}

fn jaccard_turnover(before: &BTreeSet<&str>, after: &BTreeSet<&str>) -> f64 {
    let union = before.union(after).count();
    if union == 0 {
        return 0.0;
    }
    let intersection = before.intersection(after).count();
    1.0 - intersection as f64 / union as f64
}

fn concept_lifecycles(
    stream: &StreamOutcome,
    by_checkpoint: &BTreeMap<usize, Vec<&AbstractionRecord>>,
    observed: &[usize],
) -> Vec<ConceptLifecycle> {
    // Uses are counted from the solutions themselves, so a concept that was
    // active but never called is distinguishable from one that carried tasks.
    let mut uses: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for task in &stream.task_metrics {
        for concept_id in &task.abstractions_used {
            uses.entry(concept_id.as_str())
                .or_default()
                .push(task.checkpoint);
        }
    }

    // Every checkpoint each concept was active at, plus the first record seen
    // for it (its structural facts) and its promotion score wherever recorded.
    let mut appearances: BTreeMap<&str, Vec<(usize, &AbstractionRecord)>> = BTreeMap::new();
    for checkpoint in observed {
        for record in by_checkpoint.get(checkpoint).into_iter().flatten() {
            appearances
                .entry(record.concept_id.as_str())
                .or_default()
                .push((*checkpoint, record));
        }
    }

    appearances
        .into_iter()
        .map(|(concept_id, records)| {
            let (created, first) = records[0];
            let active: Vec<usize> = records.iter().map(|(checkpoint, _)| *checkpoint).collect();
            let alive: BTreeSet<usize> = active.iter().copied().collect();

            // Absence at an observed checkpoint after promotion is a death; a
            // later appearance after any absence is a reappearance.  Reading
            // this off `observed` rather than off the gaps between appearances
            // keeps a run that ended early from looking like an extinction.
            let mut died = None;
            let mut reappeared = Vec::new();
            let mut was_absent = false;
            for checkpoint in observed.iter().filter(|checkpoint| **checkpoint > created) {
                if alive.contains(checkpoint) {
                    if was_absent {
                        reappeared.push(*checkpoint);
                        was_absent = false;
                    }
                } else {
                    was_absent = true;
                    if died.is_none() {
                        died = Some(*checkpoint);
                    }
                }
            }

            let mut realization_ids: Vec<String> = Vec::new();
            let mut promotion_net_utility = None;
            let mut promotion_corpus_uses = None;
            for (_, record) in &records {
                if !realization_ids.contains(&record.realization_id) {
                    realization_ids.push(record.realization_id.clone());
                }
                // A promotion score is recorded only at the checkpoint that
                // mined the concept; later checkpoints carry it without one.
                if promotion_net_utility.is_none() {
                    promotion_net_utility = record.promotion_net_utility;
                    promotion_corpus_uses = record.promotion_corpus_uses;
                }
            }

            let observed_uses = uses.get(concept_id);
            ConceptLifecycle {
                concept_id: concept_id.to_owned(),
                realization_ids,
                arity: first.arity,
                expanded_operator_nodes: first.expanded_operator_nodes,
                dependency_depth: first.dependency_depth,
                descendants: first.descendants.clone(),
                search_weight: first.search_weight,
                promotion_net_utility,
                promotion_corpus_uses,
                created,
                lifetime_checkpoints: active.len(),
                age_at_death: died.map(|death| death - created),
                died,
                reappeared,
                active_checkpoints: active,
                use_count: observed_uses.map_or(0, Vec::len),
                use_count_after_creation: observed_uses.map_or(0, |checkpoints| {
                    checkpoints
                        .iter()
                        .filter(|checkpoint| **checkpoint > created)
                        .count()
                }),
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// 12.6  Library participation and the silent mining blackout (§5.3)
// ---------------------------------------------------------------------------

/// How much of a stream a condition actually spent with a learned library.
///
/// This exists to make one specific failure *a recorded condition rather than
/// an ordinary result*: a learner that mines nothing survivable for an entire
/// stream runs every block on the base DSL, so it scores identically to `FLAT`
/// — regret exactly zero, transfer gain zero, no censoring — and is otherwise
/// indistinguishable from a policy that legitimately stayed flat.  Left
/// unflagged it is a silently lost replicate, worth 8% of the evidence at
/// `n = 12` (§5.3, the stream-7 blackout).  [`is_silent_blackout`] names it; the
/// surrounding counts are what tell a *pathological* empty library (many tasks
/// solved, nothing learned) apart from a *benign* one (nothing solved to learn
/// from) and apart from a *recorded* §11/§17 failure.
///
/// [`is_silent_blackout`]: LibraryParticipation::is_silent_blackout
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryParticipation {
    pub policy: PolicyName,
    pub stream_id: u32,
    /// Library-selection checkpoints the stream ran.
    pub checkpoints: usize,
    /// Checkpoints whose active library held at least one concept.
    pub nonempty_checkpoints: usize,
    /// The first checkpoint with a non-empty library, if any — the number of
    /// wasted early checkpoints for a learner that eventually caught on.
    pub first_nonempty_checkpoint: Option<usize>,
    /// The largest active library the condition ever held.
    pub max_active: usize,
    /// Checkpoints whose library update was a recorded §11/§17 failure.
    pub library_failures: usize,
    pub solved_tasks: usize,
    pub attempted_tasks: usize,
}

impl LibraryParticipation {
    /// Read one condition's participation off its recorded rows.
    pub fn of(stream: &StreamOutcome) -> Self {
        let mut nonempty_checkpoints = 0;
        let mut first_nonempty_checkpoint = None;
        let mut max_active = 0;
        let mut library_failures = 0;
        for event in &stream.library_events {
            let active = event.active_concept_ids.len();
            max_active = max_active.max(active);
            if active > 0 {
                nonempty_checkpoints += 1;
                first_nonempty_checkpoint.get_or_insert(event.checkpoint);
            }
            if event.outcome.failure().is_some() {
                library_failures += 1;
            }
        }
        let solved_tasks = stream
            .task_metrics
            .iter()
            .filter(|task| task.solved)
            .count();
        Self {
            policy: stream.policy,
            stream_id: stream.stream_id,
            checkpoints: stream.library_events.len(),
            nonempty_checkpoints,
            first_nonempty_checkpoint,
            max_active,
            library_failures,
            solved_tasks,
            attempted_tasks: stream.task_metrics.len(),
        }
    }

    /// A learner that ran a whole stream with an empty library and recorded no
    /// failure to explain it — the silent blackout of §5.3.
    ///
    /// A recorded §11/§17 failure is deliberately *not* a silent blackout: that
    /// case is already visible in [`MetaCost::library_failures`].  This predicate
    /// catches only the case the runner has no other word for — the miner simply
    /// proposed nothing that survived §9.3, block after block.
    pub fn is_silent_blackout(&self) -> bool {
        self.policy.is_learner()
            && self.checkpoints > 0
            && self.nonempty_checkpoints == 0
            && self.library_failures == 0
    }

    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "attempted_tasks",
                ConfigValue::Int(self.attempted_tasks as i64),
            ),
            ("checkpoints", ConfigValue::Int(self.checkpoints as i64)),
            (
                "first_nonempty_checkpoint",
                optional_index(self.first_nonempty_checkpoint),
            ),
            (
                "is_silent_blackout",
                ConfigValue::Bool(self.is_silent_blackout()),
            ),
            (
                "library_failures",
                ConfigValue::Int(self.library_failures as i64),
            ),
            ("max_active", ConfigValue::Int(self.max_active as i64)),
            (
                "nonempty_checkpoints",
                ConfigValue::Int(self.nonempty_checkpoints as i64),
            ),
            ("policy", ConfigValue::str(self.policy.name())),
            ("solved_tasks", ConfigValue::Int(self.solved_tasks as i64)),
            ("stream_id", ConfigValue::Int(i64::from(self.stream_id))),
        ])
    }
}

/// Library participation for every condition in a run (§12.6, §5.3).
pub fn library_participation(streams: &[StreamOutcome]) -> Vec<LibraryParticipation> {
    streams.iter().map(LibraryParticipation::of).collect()
}

/// Just the silent mining blackouts — the learned conditions that ran a whole
/// stream flat with no recorded reason (§5.3).
///
/// Report these *before* any contrast: each contributes an exact zero to every
/// paired difference against `FLAT`, so a table that omits them is quietly
/// averaging in lost replicates.
pub fn mining_blackouts(streams: &[StreamOutcome]) -> Vec<LibraryParticipation> {
    library_participation(streams)
        .into_iter()
        .filter(LibraryParticipation::is_silent_blackout)
        .collect()
}

// ---------------------------------------------------------------------------
// 12.9  Meta-cost
// ---------------------------------------------------------------------------

/// What one condition spent *choosing* a representation (§12.9).
///
/// This exists so that "policy X searched less" can never be reported without
/// the cost of getting policy X's library.  A condition that needs an enormous
/// meta-search is not computationally superior; it has moved the work, and
/// these fields are where that shows.
///
/// One caveat belongs with any table built from this: `pricing_seconds` is
/// charged to whichever condition first enumerated a given vocabulary, so a
/// policy that happened to select a library an earlier policy had already
/// priced looks free.  `pricing_cache_hits` is reported alongside it precisely
/// so that a suspiciously cheap condition is identifiable rather than
/// convincing.  `selection_seconds` and the candidate counts have no such
/// sharing: they are the policy's own work every time.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MetaCost {
    pub checkpoints: usize,
    /// Wall-clock seconds inside policy selection, mining included.
    pub selection_seconds: f64,
    /// The single most expensive checkpoint's selection time.
    pub max_checkpoint_selection_seconds: f64,
    /// Wall-clock seconds spent pricing libraries, cache hits included.
    pub pricing_seconds: f64,
    pub pricing_calls: usize,
    pub pricing_cache_hits: usize,
    /// Largest peak RSS observed at any checkpoint, where measurable.
    pub peak_memory_bytes: Option<u64>,
    pub candidates_proposed: u64,
    pub candidates_shortlisted: u64,
    pub candidates_exactly_scored: u64,
    /// Distinct libraries priced by enumeration, from the pricing index.
    pub libraries_priced: usize,
    /// Logical candidates the production enumerator applied while pricing.
    pub logical_candidates_priced: u64,
    /// Checkpoints whose library update failed for any reason (§11).
    ///
    /// Counted here rather than left in the event log because a policy whose
    /// meta-search is cheap only because it kept failing is not a cheap policy.
    pub library_failures: usize,
    /// Failures that were specifically §17 resource-ceiling breaches.
    pub resource_ceiling_failures: usize,
}

impl MetaCost {
    /// Meta-cost for one condition on one stream (§12.9).
    pub fn of(stream: &StreamOutcome) -> Self {
        let mut cost = Self {
            checkpoints: stream.checkpoint_costs.len(),
            libraries_priced: stream.priced_libraries.len(),
            logical_candidates_priced: stream
                .priced_libraries
                .iter()
                .map(|library| library.logical_candidate_count)
                .sum(),
            ..Self::default()
        };
        for event in &stream.library_events {
            if let Some((kind, _)) = event.outcome.failure() {
                cost.library_failures += 1;
                if kind == LibraryFailureKind::ResourceCeiling {
                    cost.resource_ceiling_failures += 1;
                }
            }
        }
        for checkpoint in &stream.checkpoint_costs {
            cost.selection_seconds += checkpoint.selection_seconds;
            cost.max_checkpoint_selection_seconds = cost
                .max_checkpoint_selection_seconds
                .max(checkpoint.selection_seconds);
            cost.pricing_seconds += checkpoint.pricing_seconds;
            cost.pricing_calls += usize::from(checkpoint.priced);
            cost.pricing_cache_hits += usize::from(checkpoint.pricing_cache_hit);
            cost.peak_memory_bytes = match (cost.peak_memory_bytes, checkpoint.peak_memory_bytes) {
                (Some(seen), Some(now)) => Some(seen.max(now)),
                (seen, now) => seen.or(now),
            };
            cost.candidates_proposed += checkpoint.candidates_proposed.unwrap_or(0);
            cost.candidates_shortlisted += checkpoint.candidates_shortlisted.unwrap_or(0);
            cost.candidates_exactly_scored += checkpoint.candidates_exactly_scored.unwrap_or(0);
        }
        cost
    }

    /// Fold another condition's meta-cost into this one.
    pub fn merge(&mut self, other: &Self) {
        self.checkpoints += other.checkpoints;
        self.selection_seconds += other.selection_seconds;
        self.max_checkpoint_selection_seconds = self
            .max_checkpoint_selection_seconds
            .max(other.max_checkpoint_selection_seconds);
        self.pricing_seconds += other.pricing_seconds;
        self.pricing_calls += other.pricing_calls;
        self.pricing_cache_hits += other.pricing_cache_hits;
        self.peak_memory_bytes = match (self.peak_memory_bytes, other.peak_memory_bytes) {
            (Some(seen), Some(now)) => Some(seen.max(now)),
            (seen, now) => seen.or(now),
        };
        self.candidates_proposed += other.candidates_proposed;
        self.candidates_shortlisted += other.candidates_shortlisted;
        self.candidates_exactly_scored += other.candidates_exactly_scored;
        self.libraries_priced += other.libraries_priced;
        self.logical_candidates_priced += other.logical_candidates_priced;
        self.library_failures += other.library_failures;
        self.resource_ceiling_failures += other.resource_ceiling_failures;
    }
}

/// Meta-cost per policy, plus the run's total wall clock (§12.9).
///
/// `total_runtime_seconds` is supplied by the caller because it covers work no
/// row can see — loading the manifest, writing the artifacts — and is the
/// figure any claim about a policy's overhead has to be read against.
#[derive(Debug, Clone, PartialEq)]
pub struct RunMetaCost {
    pub by_policy: BTreeMap<PolicyName, MetaCost>,
    pub total: MetaCost,
    pub total_runtime_seconds: f64,
}

/// Aggregate meta-cost across every condition in a run (§12.9).
pub fn run_meta_cost(streams: &[StreamOutcome], total_runtime_seconds: f64) -> RunMetaCost {
    let mut by_policy: BTreeMap<PolicyName, MetaCost> = BTreeMap::new();
    let mut total = MetaCost::default();
    for stream in streams {
        let cost = MetaCost::of(stream);
        total.merge(&cost);
        by_policy.entry(stream.policy).or_default().merge(&cost);
    }
    RunMetaCost {
        by_policy,
        total,
        total_runtime_seconds,
    }
}

// ---------------------------------------------------------------------------
// Serialization
// ---------------------------------------------------------------------------

fn optional_float(value: Option<f64>) -> ConfigValue {
    value.map_or(ConfigValue::Null, ConfigValue::Float)
}

fn optional_index(value: Option<usize>) -> ConfigValue {
    value.map_or(ConfigValue::Null, |index| ConfigValue::Int(index as i64))
}

impl GainSummary {
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            ("count", ConfigValue::Int(self.count as i64)),
            ("iqr", ConfigValue::Float(self.interquartile_range())),
            ("median", ConfigValue::Float(self.median)),
            ("q1", ConfigValue::Float(self.q1)),
            ("q3", ConfigValue::Float(self.q3)),
        ])
    }
}

impl GainReport {
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "all_tasks",
                self.all_tasks
                    .as_ref()
                    .map_or(ConfigValue::Null, GainSummary::to_config_value),
            ),
            (
                "both_solved",
                self.both_solved
                    .as_ref()
                    .map_or(ConfigValue::Null, GainSummary::to_config_value),
            ),
            (
                "by_regime",
                ConfigValue::map(
                    self.by_regime
                        .iter()
                        .map(|(regime, summary)| (regime.label(), summary.to_config_value())),
                ),
            ),
            (
                "censored_tasks",
                ConfigValue::Int(self.censored_tasks as i64),
            ),
            ("policy", ConfigValue::str(self.policy.name())),
            ("stream_id", ConfigValue::Int(i64::from(self.stream_id))),
        ])
    }
}

impl RegretSeries {
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "by_regime",
                ConfigValue::map(
                    self.by_regime
                        .iter()
                        .map(|(regime, regret)| (regime.label(), ConfigValue::Int(*regret))),
                ),
            ),
            (
                "cumulative",
                ConfigValue::ints(self.cumulative.iter().copied()),
            ),
            ("policy", ConfigValue::str(self.policy.name())),
            ("stream_id", ConfigValue::Int(i64::from(self.stream_id))),
            ("total", ConfigValue::Int(self.total())),
        ])
    }
}

impl RegimeAdaptation {
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            ("adaptation_cost", ConfigValue::Int(self.adaptation_cost)),
            (
                "first_task_index",
                ConfigValue::Int(self.first_task_index as i64),
            ),
            (
                "initial_shift_penalty",
                optional_float(self.initial_shift_penalty),
            ),
            ("policy", ConfigValue::str(self.policy.name())),
            ("recovery_time", optional_index(self.recovery_time)),
            ("regime", ConfigValue::str(self.regime.label())),
            // Named for what it is: an offline summary using future tasks.
            (
                "steady_state_offline",
                optional_float(self.steady_state_offline),
            ),
            ("stream_id", ConfigValue::Int(i64::from(self.stream_id))),
            ("tasks", ConfigValue::Int(self.tasks as i64)),
        ])
    }
}

impl MetaCost {
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "candidates_exactly_scored",
                ConfigValue::Int(self.candidates_exactly_scored as i64),
            ),
            (
                "candidates_proposed",
                ConfigValue::Int(self.candidates_proposed as i64),
            ),
            (
                "candidates_shortlisted",
                ConfigValue::Int(self.candidates_shortlisted as i64),
            ),
            ("checkpoints", ConfigValue::Int(self.checkpoints as i64)),
            (
                "libraries_priced",
                ConfigValue::Int(self.libraries_priced as i64),
            ),
            (
                "library_failures",
                ConfigValue::Int(self.library_failures as i64),
            ),
            (
                "logical_candidates_priced",
                ConfigValue::Int(self.logical_candidates_priced as i64),
            ),
            (
                "max_checkpoint_selection_seconds",
                ConfigValue::Float(self.max_checkpoint_selection_seconds),
            ),
            (
                "peak_memory_bytes",
                self.peak_memory_bytes
                    .map_or(ConfigValue::Null, |bytes| ConfigValue::Int(bytes as i64)),
            ),
            (
                "pricing_cache_hits",
                ConfigValue::Int(self.pricing_cache_hits as i64),
            ),
            ("pricing_calls", ConfigValue::Int(self.pricing_calls as i64)),
            ("pricing_seconds", ConfigValue::Float(self.pricing_seconds)),
            (
                "resource_ceiling_failures",
                ConfigValue::Int(self.resource_ceiling_failures as i64),
            ),
            (
                "selection_seconds",
                ConfigValue::Float(self.selection_seconds),
            ),
        ])
    }
}

impl RunMetaCost {
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "by_policy",
                ConfigValue::map(
                    self.by_policy
                        .iter()
                        .map(|(policy, cost)| (policy.name(), cost.to_config_value())),
                ),
            ),
            ("total", self.total.to_config_value()),
            (
                "total_runtime_seconds",
                ConfigValue::Float(self.total_runtime_seconds),
            ),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pricing::PricingCacheStats;
    use crate::runner::{
        AbstractionRecord, CheckpointCost, LibraryEvent, LibraryFailureKind, LibraryOutcome,
        PricedLibrarySummary,
    };
    use crate::semantics::TruthTable;

    const BUDGET: u64 = 1_000;
    const CHECKPOINT_SIZE: usize = 5;

    /// One attempted task: `rank` of `None` means the budget was consumed.
    fn task(
        stream_id: u32,
        policy: PolicyName,
        task_index: usize,
        regime: Regime,
        bin: usize,
        rank: Option<u64>,
        used: &[&str],
    ) -> TaskMetric {
        TaskMetric {
            stream_id,
            policy,
            checkpoint: task_index / CHECKPOINT_SIZE,
            task_index,
            target_truth_table: task_index as TruthTable,
            regime,
            complexity_bin: bin,
            base_mincost: 14,
            solved: rank.is_some(),
            discovery_rank: rank,
            charged_cost: charged_cost(rank, BUDGET),
            language_cost: rank.map(|_| 9),
            library_hash: "hash".to_owned(),
            active_abstractions: 0,
            abstractions_used: used.iter().map(|id| (*id).to_owned()).collect(),
            representative: rank.map(|_| "x0".to_owned()),
        }
    }

    fn stream(stream_id: u32, policy: PolicyName, tasks: Vec<TaskMetric>) -> StreamOutcome {
        let checkpoints = tasks.len().div_ceil(CHECKPOINT_SIZE);
        StreamOutcome {
            stream_id,
            policy,
            task_metrics: tasks,
            library_events: (0..checkpoints)
                .map(|checkpoint| library_event(stream_id, policy, checkpoint))
                .collect(),
            abstractions: Vec::new(),
            priced_libraries: Vec::new(),
            checkpoint_costs: Vec::new(),
            cache_stats: PricingCacheStats::default(),
        }
    }

    fn library_event(stream_id: u32, policy: PolicyName, checkpoint: usize) -> LibraryEvent {
        LibraryEvent {
            stream_id,
            policy,
            checkpoint,
            library_hash: "hash".to_owned(),
            active_concept_ids: Vec::new(),
            outcome: LibraryOutcome::Activated,
            pricing_runtime_seconds: 0.0,
            logical_candidate_count: 0,
            retained_count: 0,
        }
    }

    fn abstraction(
        stream_id: u32,
        policy: PolicyName,
        checkpoint: usize,
        concept_id: &str,
        promotion: Option<i64>,
    ) -> AbstractionRecord {
        AbstractionRecord {
            stream_id,
            policy,
            checkpoint,
            concept_id: concept_id.to_owned(),
            realization_id: format!("{concept_id}-r0"),
            arity: 2,
            definition: "AND(#0, #1)".to_owned(),
            expanded_operator_nodes: 3,
            dependency_depth: 0,
            descendants: Vec::new(),
            search_weight: 1,
            promotion_net_utility: promotion,
            promotion_corpus_uses: promotion.map(|_| 4),
        }
    }

    /// Two policies over one stream of ten tasks split across two regimes.
    fn paired_run(policy_ranks: &[Option<u64>], flat_ranks: &[Option<u64>]) -> Vec<StreamOutcome> {
        let regime_of = |index: usize| {
            if index < policy_ranks.len() / 2 {
                Regime::P
            } else {
                Regime::S
            }
        };
        let build = |policy: PolicyName, ranks: &[Option<u64>]| {
            let tasks = ranks
                .iter()
                .enumerate()
                .map(|(index, rank)| task(0, policy, index, regime_of(index), 1, *rank, &[]))
                .collect();
            stream(0, policy, tasks)
        };
        vec![
            build(PolicyName::Flat, flat_ranks),
            build(PolicyName::AppendC, policy_ranks),
        ]
    }

    #[test]
    fn charged_cost_is_the_rank_when_solved_and_exactly_the_budget_otherwise() {
        assert_eq!(charged_cost(Some(7), BUDGET), 7);
        assert_eq!(charged_cost(None, BUDGET), BUDGET);
        // A rank at the budget boundary is still work consumed, never more.
        assert_eq!(charged_cost(Some(BUDGET), BUDGET), BUDGET);
        assert_eq!(charged_cost(Some(BUDGET + 5), BUDGET), BUDGET);
    }

    #[test]
    fn a_charged_cost_that_contradicts_the_rule_is_rejected() {
        let mut streams = paired_run(&[Some(4), Some(8)], &[Some(4), Some(8)]);
        validate_charged_costs(&streams, BUDGET).unwrap();

        // An unsolved task charged less than the budget would understate the
        // work the fixed-budget procedure actually spent.
        streams[1].task_metrics[1].solved = false;
        streams[1].task_metrics[1].discovery_rank = None;
        assert_eq!(
            validate_charged_costs(&streams, BUDGET),
            Err(MetricsError::ChargedCostViolation {
                stream_id: 0,
                task_index: 1,
                policy: "APPEND-C",
                charged: 8,
                budget: BUDGET,
            })
        );
    }

    #[test]
    fn indexing_refuses_to_pair_conditions_that_saw_different_tasks() {
        let streams = paired_run(&[Some(4), Some(8)], &[Some(4), Some(8)]);
        RunIndex::new(&streams, BUDGET).unwrap();

        let mut shorter = streams.clone();
        shorter[1].task_metrics.pop();
        assert_eq!(
            RunIndex::new(&shorter, BUDGET).unwrap_err(),
            MetricsError::UnpairedStream {
                stream_id: 0,
                policy: "APPEND-C",
                policy_tasks: 1,
                flat_tasks: 2,
            }
        );

        let mut renamed = streams.clone();
        renamed[1].task_metrics[1].target_truth_table = 0xFFFF;
        assert_eq!(
            RunIndex::new(&renamed, BUDGET).unwrap_err(),
            MetricsError::TaskMismatch {
                stream_id: 0,
                task_index: 1,
                policy: "APPEND-C",
                field: "target_truth_table",
            }
        );

        let mut duplicated = streams.clone();
        duplicated.push(streams[1].clone());
        assert_eq!(
            RunIndex::new(&duplicated, BUDGET).unwrap_err(),
            MetricsError::DuplicateCondition {
                policy: "APPEND-C",
                stream_id: 0,
            }
        );
    }

    #[test]
    fn a_run_without_flat_has_no_baseline_to_measure_against() {
        let streams = paired_run(&[Some(4)], &[Some(4)]);
        let learned_only = vec![streams[1].clone()];
        assert_eq!(
            RunIndex::new(&learned_only, BUDGET).unwrap_err(),
            MetricsError::MissingCondition {
                policy: "FLAT",
                stream_id: 0,
            }
        );
    }

    #[test]
    fn solve_rate_splits_by_regime_and_exact_complexity_bin() {
        let tasks = vec![
            task(0, PolicyName::Flat, 0, Regime::P, 0, Some(3), &[]),
            task(0, PolicyName::Flat, 1, Regime::P, 0, None, &[]),
            task(0, PolicyName::Flat, 2, Regime::P, 2, Some(9), &[]),
            task(0, PolicyName::Flat, 3, Regime::S, 2, None, &[]),
        ];
        let streams = vec![stream(0, PolicyName::Flat, tasks)];
        let index = RunIndex::new(&streams, BUDGET).unwrap();
        let rates = solve_rates(&index);

        let cell = |regime, bin| SolveCell {
            policy: PolicyName::Flat,
            stream_id: 0,
            regime,
            complexity_bin: bin,
        };
        assert_eq!(rates[&cell(Regime::P, 0)].rate(), Some(0.5));
        assert_eq!(rates[&cell(Regime::P, 2)].rate(), Some(1.0));
        assert_eq!(rates[&cell(Regime::S, 2)].rate(), Some(0.0));
        assert_eq!(rates.len(), 3, "cells with no attempts are not invented");
    }

    #[test]
    fn paired_solve_outcomes_keep_the_two_discordant_counts_apart() {
        let streams = paired_run(
            &[Some(4), None, Some(6), None],
            &[Some(9), Some(9), None, None],
        );
        let index = RunIndex::new(&streams, BUDGET).unwrap();
        let outcomes = paired_solve_outcomes(&index, PolicyName::AppendC).unwrap();

        assert_eq!(outcomes.len(), 1);
        let stream = outcomes[0];
        assert_eq!(stream.both_solved, 1);
        assert_eq!(stream.flat_only, 1);
        assert_eq!(stream.policy_only, 1);
        assert_eq!(stream.neither, 1);
        assert_eq!(stream.discordant(), 2);
        assert_eq!(stream.solve_rate_difference(), Some(0.0));
    }

    #[test]
    fn transfer_gain_is_positive_when_the_library_helped_and_negative_as_debt() {
        let streams = paired_run(&[Some(10), Some(400)], &[Some(100), Some(100)]);
        let index = RunIndex::new(&streams, BUDGET).unwrap();
        let pairs = index.paired(PolicyName::AppendC, 0).unwrap();

        assert!(pairs[0].transfer_gain() > 0.0, "cheaper than FLAT");
        assert!(pairs[1].transfer_gain() < 0.0, "abstraction debt");
        let expected = (101f64).ln() - (11f64).ln();
        assert!((pairs[0].transfer_gain() - expected).abs() < 1e-12);
    }

    #[test]
    fn censoring_is_reported_separately_instead_of_flattening_the_gain() {
        // Two tasks: one both conditions solved with a real difference, one
        // neither solved.  The censored task contributes exactly zero, which
        // drags the all-tasks median toward no effect.
        let streams = paired_run(&[Some(10), None], &[Some(100), None]);
        let index = RunIndex::new(&streams, BUDGET).unwrap();
        let report = &transfer_gains(&index, PolicyName::AppendC).unwrap()[0];

        let all = report.all_tasks.unwrap();
        let both = report.both_solved.unwrap();
        assert_eq!(all.count, 2);
        assert_eq!(both.count, 1);
        assert!(both.median > all.median, "{both:?} vs {all:?}");
        assert_eq!(report.censored_tasks, 0, "neither solved is not one-sided");
        assert_eq!(report.by_regime.len(), 2);
    }

    #[test]
    fn one_sided_failures_are_counted_as_censored() {
        let streams = paired_run(&[Some(10), None], &[Some(10), Some(50)]);
        let index = RunIndex::new(&streams, BUDGET).unwrap();
        let report = &transfer_gains(&index, PolicyName::AppendC).unwrap()[0];
        assert_eq!(report.censored_tasks, 1);
    }

    #[test]
    fn cumulative_regret_tracks_the_running_difference_against_flat() {
        let streams = paired_run(&[Some(10), Some(300)], &[Some(100), Some(100)]);
        let index = RunIndex::new(&streams, BUDGET).unwrap();
        let series = &cumulative_regret(&index, PolicyName::AppendC).unwrap()[0];

        assert_eq!(series.cumulative, vec![-90, 110]);
        assert_eq!(series.total(), 110);
        assert_eq!(series.by_regime[&Regime::P], -90);
        assert_eq!(series.by_regime[&Regime::S], 200);
    }

    #[test]
    fn adaptation_reads_regime_boundaries_off_the_recorded_sequence() {
        // 60 tasks: the first 30 are P, the rest S.  The policy pays a penalty
        // for the first ten tasks of S and then settles back to FLAT's cost.
        let mut policy_ranks = Vec::new();
        let mut flat_ranks = Vec::new();
        for index in 0..60 {
            flat_ranks.push(Some(100));
            let penalized = (30..40).contains(&index);
            policy_ranks.push(Some(if penalized { 900 } else { 100 }));
        }
        let streams = paired_run(&policy_ranks, &flat_ranks);
        let index = RunIndex::new(&streams, BUDGET).unwrap();
        let rows = adaptation(&index, PolicyName::AppendC).unwrap();

        assert_eq!(rows.len(), 2);
        let shift = &rows[1];
        assert_eq!(shift.regime, Regime::S);
        assert_eq!(shift.first_task_index, 30);
        assert_eq!(shift.tasks, 30);
        assert!(
            shift.initial_shift_penalty.unwrap() < -2.0,
            "{:?}",
            shift.initial_shift_penalty
        );
        // Cost is back at FLAT's by the end of the regime: no lasting gap.
        assert_eq!(shift.steady_state_offline, Some(0.0));
        assert_eq!(shift.adaptation_cost, 10 * (900 - 100));
        // A trailing 20-task median reaches steady state once fewer than half
        // the window is penalized — first at the window ending on offset 20 —
        // and recovery is declared only after a second window agrees.
        assert_eq!(shift.recovery_time, Some(20));

        let settled = &rows[0];
        assert_eq!(settled.regime, Regime::P);
        assert_eq!(settled.adaptation_cost, 0);
        assert_eq!(settled.initial_shift_penalty, Some(0.0));
    }

    #[test]
    fn a_regime_that_never_settles_reports_no_recovery_time() {
        let policy_ranks: Vec<Option<u64>> = (0..40)
            .map(|index| Some(if index % 2 == 0 { 900 } else { 100 }))
            .collect();
        let flat_ranks = vec![Some(100); 40];
        let streams = paired_run(&policy_ranks, &flat_ranks);
        let index = RunIndex::new(&streams, BUDGET).unwrap();
        let rows = adaptation(&index, PolicyName::AppendC).unwrap();

        // The alternating sequence keeps every rolling median far from a
        // steady state that is itself mid-oscillation.
        assert!(
            rows.iter().all(|row| row.recovery_time.is_none()),
            "{rows:?}"
        );
    }

    #[test]
    fn library_dynamics_track_turnover_death_and_reappearance() {
        let mut outcome = stream(
            0,
            PolicyName::WindowC,
            (0..20)
                .map(|index| {
                    let used: &[&str] = match index / CHECKPOINT_SIZE {
                        0 => &["a"],
                        1 => &["a", "b"],
                        2 => &["b"],
                        _ => &["a"],
                    };
                    task(0, PolicyName::WindowC, index, Regime::P, 1, Some(20), used)
                })
                .collect(),
        );
        // `a` is promoted at checkpoint 0, dropped at checkpoint 2, and comes
        // back at checkpoint 3.  `b` arrives at checkpoint 1 and stays.
        let active: [&[&str]; 4] = [&["a"], &["a", "b"], &["b"], &["a", "b"]];
        for (checkpoint, concepts) in active.iter().enumerate() {
            for concept_id in *concepts {
                let promotion = (*concept_id == "a" && checkpoint == 0).then_some(12);
                outcome.abstractions.push(abstraction(
                    0,
                    PolicyName::WindowC,
                    checkpoint,
                    concept_id,
                    promotion,
                ));
            }
        }

        let dynamics = library_dynamics(&outcome);
        assert_eq!(dynamics.checkpoints.len(), 4);
        assert_eq!(dynamics.checkpoints[0].active_count, 1);
        assert_eq!(dynamics.checkpoints[0].jaccard_turnover, None);
        // {a} → {a, b}: one of two concepts is new.
        assert_eq!(dynamics.checkpoints[1].jaccard_turnover, Some(0.5));
        // {a, b} → {b}: again one of two changed.
        assert_eq!(dynamics.checkpoints[2].jaccard_turnover, Some(0.5));

        let a = dynamics
            .concepts
            .iter()
            .find(|concept| concept.concept_id == "a")
            .unwrap();
        assert_eq!(a.created, 0);
        assert_eq!(a.died, Some(2));
        assert_eq!(a.age_at_death, Some(2));
        assert_eq!(a.reappeared, vec![3]);
        assert_eq!(a.active_checkpoints, vec![0, 1, 3]);
        assert_eq!(a.lifetime_checkpoints, 3);
        assert_eq!(a.promotion_net_utility, Some(12));
        assert_eq!(a.promotion_corpus_uses, Some(4));
        // Ten uses in blocks 0, 1 and 3; five of them after the promoting block.
        assert_eq!(a.use_count, 15);
        assert_eq!(a.use_count_after_creation, 10);

        let b = dynamics
            .concepts
            .iter()
            .find(|concept| concept.concept_id == "b")
            .unwrap();
        assert_eq!(b.created, 1);
        assert_eq!(b.died, None);
        assert_eq!(b.promotion_net_utility, None, "b was never seen promoted");
    }

    #[test]
    fn a_block_with_no_library_is_an_extinction_not_a_missing_checkpoint() {
        let mut outcome = stream(
            0,
            PolicyName::HistoryC,
            (0..10)
                .map(|index| task(0, PolicyName::HistoryC, index, Regime::P, 1, None, &[]))
                .collect(),
        );
        outcome
            .abstractions
            .push(abstraction(0, PolicyName::HistoryC, 0, "a", Some(3)));

        let dynamics = library_dynamics(&outcome);
        assert_eq!(dynamics.checkpoints.len(), 2);
        assert_eq!(dynamics.checkpoints[1].active_count, 0);
        assert_eq!(dynamics.checkpoints[1].jaccard_turnover, Some(1.0));
        assert_eq!(dynamics.concepts[0].died, Some(1));
    }

    fn event_with(
        checkpoint: usize,
        concept_ids: &[&str],
        outcome: LibraryOutcome,
    ) -> LibraryEvent {
        LibraryEvent {
            stream_id: 0,
            policy: PolicyName::HistoryC,
            checkpoint,
            library_hash: "hash".to_owned(),
            active_concept_ids: concept_ids.iter().map(|id| (*id).to_owned()).collect(),
            outcome,
            pricing_runtime_seconds: 0.0,
            logical_candidate_count: 0,
            retained_count: 0,
        }
    }

    #[test]
    fn a_learner_empty_all_stream_with_no_recorded_failure_is_a_silent_blackout() {
        // The stream fixture activates an empty library at every checkpoint —
        // exactly the stream-7 shape.  The learner still solved tasks.
        let tasks = (0..10)
            .map(|index| {
                let rank = (index % 2 == 0).then_some(5);
                task(0, PolicyName::HistoryC, index, Regime::P, 1, rank, &[])
            })
            .collect();
        let outcome = stream(0, PolicyName::HistoryC, tasks);
        let participation = LibraryParticipation::of(&outcome);

        assert!(participation.is_silent_blackout());
        assert_eq!(participation.nonempty_checkpoints, 0);
        assert_eq!(participation.first_nonempty_checkpoint, None);
        assert_eq!(participation.library_failures, 0);
        assert_eq!(participation.solved_tasks, 5);
        assert_eq!(participation.attempted_tasks, 10);

        let blackouts = mining_blackouts(std::slice::from_ref(&outcome));
        assert_eq!(blackouts.len(), 1);
    }

    #[test]
    fn flat_running_empty_is_not_a_blackout() {
        // FLAT holds no library by design; an empty library is not a lost
        // replicate for it.
        let outcome = stream(
            0,
            PolicyName::Flat,
            vec![task(0, PolicyName::Flat, 0, Regime::P, 1, Some(5), &[])],
        );
        assert!(!LibraryParticipation::of(&outcome).is_silent_blackout());
        assert!(mining_blackouts(std::slice::from_ref(&outcome)).is_empty());
    }

    #[test]
    fn a_learner_that_activated_a_library_is_not_a_blackout() {
        let mut outcome = stream(
            0,
            PolicyName::WindowC,
            (0..15)
                .map(|index| task(0, PolicyName::WindowC, index, Regime::P, 1, Some(5), &[]))
                .collect(),
        );
        // Empty for the first two checkpoints, then a concept from checkpoint 2.
        outcome.library_events = vec![
            event_with(0, &[], LibraryOutcome::Activated),
            event_with(1, &[], LibraryOutcome::Activated),
            event_with(2, &["c3_abc"], LibraryOutcome::Activated),
        ];
        let participation = LibraryParticipation::of(&outcome);
        assert!(!participation.is_silent_blackout());
        assert_eq!(participation.first_nonempty_checkpoint, Some(2));
        assert_eq!(participation.nonempty_checkpoints, 1);
        assert_eq!(participation.max_active, 1);
    }

    #[test]
    fn a_recorded_failure_is_not_a_silent_blackout() {
        // An empty library explained by a §11/§17 failure is already recorded
        // in the meta-cost; the silent-blackout predicate must not double-count
        // it as the unexplained kind.
        let mut outcome = stream(
            0,
            PolicyName::HistoryC,
            vec![task(0, PolicyName::HistoryC, 0, Regime::P, 1, None, &[])],
        );
        outcome.library_events = vec![event_with(
            0,
            &[],
            LibraryOutcome::NoLibrary {
                kind: LibraryFailureKind::ResourceCeiling,
                message: "ceiling".to_owned(),
            },
        )];
        let participation = LibraryParticipation::of(&outcome);
        assert_eq!(participation.library_failures, 1);
        assert!(!participation.is_silent_blackout());
        assert!(mining_blackouts(std::slice::from_ref(&outcome)).is_empty());
    }

    #[test]
    fn meta_cost_aggregates_selection_pricing_and_candidate_counts() {
        let mut outcome = stream(
            0,
            PolicyName::HistoryC,
            vec![task(0, PolicyName::HistoryC, 0, Regime::P, 1, Some(5), &[])],
        );
        outcome.checkpoint_costs = vec![
            CheckpointCost {
                stream_id: 0,
                policy: PolicyName::HistoryC,
                checkpoint: 0,
                selection_seconds: 0.25,
                pricing_seconds: 1.5,
                priced: true,
                pricing_cache_hit: false,
                peak_memory_bytes: Some(2048),
                candidates_proposed: Some(400),
                candidates_shortlisted: Some(40),
                candidates_exactly_scored: Some(12),
            },
            CheckpointCost {
                stream_id: 0,
                policy: PolicyName::HistoryC,
                checkpoint: 1,
                selection_seconds: 0.75,
                pricing_seconds: 0.01,
                priced: true,
                pricing_cache_hit: true,
                peak_memory_bytes: Some(1024),
                candidates_proposed: None,
                candidates_shortlisted: None,
                candidates_exactly_scored: None,
            },
        ];
        outcome.priced_libraries = vec![PricedLibrarySummary {
            library_hash: "hash".to_owned(),
            budget: BUDGET,
            cost_model_id: "operator-weights-v1".to_owned(),
            operator_signature: "sig".to_owned(),
            discovery_table_hash: "table".to_owned(),
            status: "budget_exhausted".to_owned(),
            failed: false,
            logical_candidate_count: 5_000,
            retained_count: 100,
            runtime_seconds: 1.5,
            peak_memory_bytes: Some(2048),
        }];

        let cost = MetaCost::of(&outcome);
        assert_eq!(cost.checkpoints, 2);
        assert!((cost.selection_seconds - 1.0).abs() < 1e-12);
        assert!((cost.max_checkpoint_selection_seconds - 0.75).abs() < 1e-12);
        assert_eq!(cost.pricing_calls, 2);
        assert_eq!(cost.pricing_cache_hits, 1);
        assert_eq!(cost.peak_memory_bytes, Some(2048));
        assert_eq!(cost.candidates_proposed, 400);
        assert_eq!(cost.candidates_exactly_scored, 12);
        assert_eq!(cost.logical_candidates_priced, 5_000);

        let run = run_meta_cost(std::slice::from_ref(&outcome), 42.0);
        assert_eq!(run.by_policy[&PolicyName::HistoryC], cost);
        assert_eq!(run.total_runtime_seconds, 42.0);
    }

    #[test]
    fn a_failed_library_update_is_counted_against_the_policys_meta_cost() {
        // A policy whose meta-search looks cheap because its updates kept
        // failing is not a cheap policy, so the failures travel with the cost.
        let mut outcome = stream(
            0,
            PolicyName::HistoryC,
            (0..10)
                .map(|index| task(0, PolicyName::HistoryC, index, Regime::P, 1, None, &[]))
                .collect(),
        );
        outcome.library_events[0].outcome = LibraryOutcome::Preserved {
            kind: LibraryFailureKind::PolicyUpdate,
            message: "mining failed".to_owned(),
        };
        outcome.library_events[1].outcome = LibraryOutcome::NoLibrary {
            kind: LibraryFailureKind::ResourceCeiling,
            message: "ceiling breached".to_owned(),
        };

        let cost = MetaCost::of(&outcome);
        assert_eq!(cost.library_failures, 2);
        assert_eq!(cost.resource_ceiling_failures, 1);
    }

    #[test]
    fn a_policy_that_never_mines_still_reports_its_meta_cost() {
        // FLAT's overhead is the baseline the learned policies are read
        // against, so it is measured rather than assumed to be zero.
        let mut outcome = stream(
            0,
            PolicyName::Flat,
            vec![task(0, PolicyName::Flat, 0, Regime::P, 1, Some(5), &[])],
        );
        outcome.checkpoint_costs = vec![CheckpointCost {
            stream_id: 0,
            policy: PolicyName::Flat,
            checkpoint: 0,
            selection_seconds: 0.0,
            pricing_seconds: 0.5,
            priced: true,
            pricing_cache_hit: false,
            peak_memory_bytes: None,
            candidates_proposed: None,
            candidates_shortlisted: None,
            candidates_exactly_scored: None,
        }];

        let cost = MetaCost::of(&outcome);
        assert_eq!(cost.checkpoints, 1);
        assert_eq!(cost.candidates_proposed, 0);
        assert_eq!(cost.peak_memory_bytes, None);
    }

    #[test]
    fn percentiles_interpolate_and_summaries_carry_the_iqr() {
        let summary = GainSummary::of(&[1.0, 2.0, 3.0, 4.0]).unwrap();
        assert_eq!(summary.count, 4);
        assert!((summary.median - 2.5).abs() < 1e-12);
        assert!((summary.q1 - 1.75).abs() < 1e-12);
        assert!((summary.q3 - 3.25).abs() < 1e-12);
        assert!((summary.interquartile_range() - 1.5).abs() < 1e-12);
        assert_eq!(GainSummary::of(&[]), None);
    }
}
