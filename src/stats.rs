//! §13 statistical design: turning §12 per-task metrics into stream-level
//! estimates with honest uncertainty.
//!
//! # The stream is the unit of replication
//!
//! §13.1 is the load-bearing rule of this module: a run of twelve streams is a
//! sample of size *twelve*, not of six thousand tasks.  Every estimator here
//! therefore aggregates *within a stream first* — a single scalar per stream —
//! and only then resamples those scalars.  The [`PairedDifference`] type is that
//! scalar made explicit, and the paired contrasts in §13.2 are built by reducing
//! each stream to one number and bootstrapping the collection.  Nothing in this
//! file ever forms a confidence interval by treating tasks as independent draws.
//!
//! # Two bootstraps, for two shapes of question
//!
//! [`bootstrap_statistic`] (and its [`paired_difference_ci`] specialization)
//! answers *"how uncertain is this stream-level aggregate?"* by resampling the
//! per-stream values with replacement.  Because each stream has already been
//! collapsed to one paired difference, resampling a stream automatically carries
//! both policies' contributions together — the pairing §13.3 demands is a
//! property of the reduction, not a step that can be forgotten.
//!
//! [`hierarchical_ci`] answers the regime-by-bin question, where collapsing to
//! one number per stream would throw away the very structure being plotted.
//! There the *stream* is still the resampled unit, but a selected stream is
//! retained with its **complete task sequence**, and the cell statistic pools
//! tasks across the resampled multiset of streams.  This preserves within-stream
//! temporal dependence exactly as §13.3 requires.
//!
//! # Rank correlation and multiplicity
//!
//! [`spearman`] is the §12.7 compression-versus-leverage statistic, with tied
//! values resolved to average ranks so a corpus of repeated promotion scores is
//! handled correctly.  [`spearman_stream_bootstrap`] wraps it in the same
//! stream-level resampling, because promotions are grouped by stream (§27.5).
//! [`holm_correction`] is available for the rare case where a formal test is
//! reported across the primary contrasts — but the module's own docstrings, like
//! the spec, keep effect sizes and intervals primary and p-values secondary.
//!
//! # Determinism
//!
//! Every bootstrap draws from the `bootstrap` RNG stream (§13.4) and nothing
//! else, so an analysis is byte-reproducible from a persisted master seed.  Use
//! [`bootstrap_rng`] to obtain that generator; passing any other `Rng` still
//! works but forfeits the seed-provenance guarantee the run manifest records.
//! The quantile convention is [`crate::metrics::percentile`], shared with the
//! §12 tables so a figure and its interval never disagree about what "median"
//! means.

use std::collections::BTreeMap;

use crate::errors::StatsError;
use crate::metrics::{self, RunIndex, paired_solve_outcomes};
use crate::rng::{Rng, Stream};
use crate::runner::{StreamOutcome, TaskMetric};
use crate::schemas::{ConfigValue, Policy as PolicyName};
use crate::taskgen::Regime;

/// Bootstrap resamples used when none is specified (§25.2, "enough for stable
/// intervals").
pub const DEFAULT_BOOTSTRAP_DRAWS: usize = 10_000;

/// The default two-sided confidence level.
pub const DEFAULT_CONFIDENCE_LEVEL: f64 = 0.95;

/// The learned continual policies, in spec order.
///
/// `FLAT` (the baseline) and `ORACLE` (a diagnostic, not a learner) are
/// deliberately excluded: "best learned policy" in §13.2 ranges over exactly
/// this set.  Kept in sync with [`PolicyName::is_learner`] by a test.
pub const LEARNED_POLICIES: [PolicyName; 5] = [
    PolicyName::FrozenC,
    PolicyName::AppendC,
    PolicyName::HistoryC,
    PolicyName::WindowC,
    PolicyName::ReplayC,
];

/// The generator for a run's analysis bootstrap (§13.4).
///
/// All statistical resampling in a run must originate here so that the interval
/// widths are a deterministic function of the persisted master seed alone.
pub fn bootstrap_rng(master_seed: u64) -> Rng {
    Rng::for_stream(master_seed, Stream::Bootstrap)
}

// ---------------------------------------------------------------------------
// Configuration and results
// ---------------------------------------------------------------------------

/// How a percentile bootstrap is run: how many resamples, and to what level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BootstrapConfig {
    draws: usize,
    confidence_level: f64,
}

impl BootstrapConfig {
    /// A validated configuration, or [`StatsError`] for a nonsensical one.
    pub fn new(draws: usize, confidence_level: f64) -> Result<Self, StatsError> {
        if draws == 0 {
            return Err(StatsError::ZeroBootstrapDraws);
        }
        if !(confidence_level > 0.0 && confidence_level < 1.0) {
            return Err(StatsError::InvalidConfidenceLevel {
                level: confidence_level,
            });
        }
        Ok(Self {
            draws,
            confidence_level,
        })
    }

    /// The number of bootstrap resamples.
    pub fn draws(&self) -> usize {
        self.draws
    }

    /// The two-sided confidence level.
    pub fn confidence_level(&self) -> f64 {
        self.confidence_level
    }

    /// The lower and upper quantile fractions for the interval's tails.
    fn tails(&self) -> (f64, f64) {
        let alpha = 1.0 - self.confidence_level;
        (alpha / 2.0, 1.0 - alpha / 2.0)
    }
}

impl Default for BootstrapConfig {
    fn default() -> Self {
        Self {
            draws: DEFAULT_BOOTSTRAP_DRAWS,
            confidence_level: DEFAULT_CONFIDENCE_LEVEL,
        }
    }
}

/// A point estimate and its percentile bootstrap confidence interval.
///
/// `point` is computed on the *original* sample; `lower`/`upper` are quantiles
/// of the bootstrap distribution.  `resamples` records how many units (streams)
/// were resampled, so a suspiciously tight interval built from too few streams
/// is visible rather than convincing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConfidenceInterval {
    pub point: f64,
    pub lower: f64,
    pub upper: f64,
    pub level: f64,
    pub draws: usize,
    pub resamples: usize,
}

impl ConfidenceInterval {
    /// `upper − lower`.
    pub fn width(&self) -> f64 {
        self.upper - self.lower
    }

    /// Whether the interval covers `value`.
    pub fn contains(&self, value: f64) -> bool {
        self.lower <= value && value <= self.upper
    }

    /// Whether the interval lies wholly on one side of zero — the usual reading
    /// of "the effect is distinguishable from none at this level".
    pub fn excludes_zero(&self) -> bool {
        self.lower > 0.0 || self.upper < 0.0
    }

    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            ("draws", ConfigValue::Int(self.draws as i64)),
            ("level", ConfigValue::Float(self.level)),
            ("lower", ConfigValue::Float(self.lower)),
            ("point", ConfigValue::Float(self.point)),
            ("resamples", ConfigValue::Int(self.resamples as i64)),
            ("upper", ConfigValue::Float(self.upper)),
        ])
    }
}

// ---------------------------------------------------------------------------
// Point statistics
// ---------------------------------------------------------------------------

/// Arithmetic mean, or `None` for an empty sample.
pub fn mean(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| mean_slice(values))
}

/// Linear-interpolated median, or `None` for an empty sample.
pub fn median(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    Some(median_slice(values))
}

/// Mean of a slice known to be non-empty.
fn mean_slice(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

/// Median of a slice known to be non-empty (sorts a copy).
fn median_slice(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    metrics::percentile(&sorted, 0.5)
}

// ---------------------------------------------------------------------------
// The percentile bootstrap over a stream-level sample
// ---------------------------------------------------------------------------

/// Percentile bootstrap of an arbitrary statistic over a per-stream sample.
///
/// `sample` holds one already-aggregated value per stream (§13.1); this function
/// resamples those values with replacement `config.draws` times and forms a
/// percentile interval of `statistic` over the resamples.  For the common cases
/// use [`bootstrap_mean`] or [`bootstrap_median`].
pub fn bootstrap_statistic(
    sample: &[f64],
    statistic: impl Fn(&[f64]) -> f64,
    config: &BootstrapConfig,
    rng: &mut Rng,
) -> Result<ConfidenceInterval, StatsError> {
    if sample.is_empty() {
        return Err(StatsError::EmptySample);
    }
    let point = statistic(sample);
    let distribution = resample_statistic(sample, &statistic, config.draws, rng);
    Ok(interval_from(point, distribution, config, sample.len()))
}

/// Percentile bootstrap of the mean of a per-stream sample.
pub fn bootstrap_mean(
    sample: &[f64],
    config: &BootstrapConfig,
    rng: &mut Rng,
) -> Result<ConfidenceInterval, StatsError> {
    bootstrap_statistic(sample, mean_slice, config, rng)
}

/// Percentile bootstrap of the median of a per-stream sample.
pub fn bootstrap_median(
    sample: &[f64],
    config: &BootstrapConfig,
    rng: &mut Rng,
) -> Result<ConfidenceInterval, StatsError> {
    bootstrap_statistic(sample, median_slice, config, rng)
}

/// The bootstrap distribution of `statistic` over resamples of `sample`.
fn resample_statistic(
    sample: &[f64],
    statistic: &impl Fn(&[f64]) -> f64,
    draws: usize,
    rng: &mut Rng,
) -> Vec<f64> {
    let n = sample.len();
    let mut buffer = vec![0.0f64; n];
    (0..draws)
        .map(|_| {
            for slot in &mut buffer {
                *slot = sample[rng.next_below(n as u64) as usize];
            }
            statistic(&buffer)
        })
        .collect()
}

/// Assemble a [`ConfidenceInterval`] from a point estimate and a bootstrap
/// distribution.  An empty distribution (possible only for a cell that never
/// appeared in any resample) degenerates to a point interval rather than
/// panicking on an empty quantile.
fn interval_from(
    point: f64,
    mut distribution: Vec<f64>,
    config: &BootstrapConfig,
    resamples: usize,
) -> ConfidenceInterval {
    let (lower, upper) = if distribution.is_empty() {
        (point, point)
    } else {
        distribution.sort_by(f64::total_cmp);
        let (lower_q, upper_q) = config.tails();
        (
            metrics::percentile(&distribution, lower_q),
            metrics::percentile(&distribution, upper_q),
        )
    };
    ConfidenceInterval {
        point,
        lower,
        upper,
        level: config.confidence_level,
        draws: config.draws,
        resamples,
    }
}

// ---------------------------------------------------------------------------
// 13.2  Paired stream differences
// ---------------------------------------------------------------------------

/// One stream's paired difference between two conditions.
///
/// The difference is `A − B` for whatever per-stream aggregate the contrast
/// defines; keeping the stream id lets a downstream table point at an outlier.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PairedDifference {
    pub stream_id: u32,
    pub value: f64,
}

impl PairedDifference {
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            ("stream_id", ConfigValue::Int(i64::from(self.stream_id))),
            ("value", ConfigValue::Float(self.value)),
        ])
    }
}

/// Percentile bootstrap of the mean paired difference (§13.3).
///
/// The mean is the headline estimand because the mean of per-stream differences
/// *is* the difference of per-stream means — "on average, per stream, A pays
/// this much more than B".  When a heavy tail makes the median the fairer
/// summary, extract the values and call [`bootstrap_median`].
pub fn paired_difference_ci(
    differences: &[PairedDifference],
    config: &BootstrapConfig,
    rng: &mut Rng,
) -> Result<ConfidenceInterval, StatsError> {
    let values: Vec<f64> = differences.iter().map(|diff| diff.value).collect();
    bootstrap_mean(&values, config, rng)
}

/// A named paired contrast between two conditions, with its bootstrap interval.
#[derive(Debug, Clone, PartialEq)]
pub struct Contrast {
    pub label: String,
    pub policy_a: PolicyName,
    pub policy_b: PolicyName,
    pub differences: Vec<PairedDifference>,
    pub interval: ConfidenceInterval,
}

impl Contrast {
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "differences",
                ConfigValue::List(
                    self.differences
                        .iter()
                        .map(PairedDifference::to_config_value)
                        .collect(),
                ),
            ),
            ("interval", self.interval.to_config_value()),
            ("label", ConfigValue::str(self.label.clone())),
            ("policy_a", ConfigValue::str(self.policy_a.name())),
            ("policy_b", ConfigValue::str(self.policy_b.name())),
        ])
    }
}

/// Total charged cost `A` paid over one stream, restricted by `keep`.
fn stream_charged_cost(outcome: &StreamOutcome, keep: impl Fn(&TaskMetric) -> bool) -> u64 {
    outcome
        .task_metrics
        .iter()
        .filter(|task| keep(task))
        .map(|task| task.charged_cost)
        .sum()
}

/// A paired charged-cost contrast, one difference per stream (§13.2).
fn charged_cost_contrast(
    index: &RunIndex<'_>,
    policy_a: PolicyName,
    policy_b: PolicyName,
    label: String,
    keep: impl Fn(&TaskMetric) -> bool,
    config: &BootstrapConfig,
    rng: &mut Rng,
) -> Result<Contrast, StatsError> {
    let mut differences = Vec::new();
    for stream_id in index.stream_ids() {
        let cost_a = stream_charged_cost(index.condition(policy_a, stream_id)?, &keep) as f64;
        let cost_b = stream_charged_cost(index.condition(policy_b, stream_id)?, &keep) as f64;
        differences.push(PairedDifference {
            stream_id,
            value: cost_a - cost_b,
        });
    }
    let interval = paired_difference_ci(&differences, config, rng)?;
    Ok(Contrast {
        label,
        policy_a,
        policy_b,
        differences,
        interval,
    })
}

/// §13.2 contrast 1: cumulative charged cost over the whole stream, `A − B`.
///
/// Freeze the pair before examining results.  HISTORY-C vs APPEND-C is the
/// canonical use.
pub fn cumulative_charged_cost_contrast(
    index: &RunIndex<'_>,
    policy_a: PolicyName,
    policy_b: PolicyName,
    config: &BootstrapConfig,
    rng: &mut Rng,
) -> Result<Contrast, StatsError> {
    charged_cost_contrast(
        index,
        policy_a,
        policy_b,
        format!(
            "{} − {}: cumulative charged cost",
            policy_a.name(),
            policy_b.name()
        ),
        |_| true,
        config,
        rng,
    )
}

/// §13.2 contrast 2: charged cost within one regime, `A − B`.
///
/// REPLAY-C vs WINDOW-C in `P′` is the canonical use.
pub fn regime_charged_cost_contrast(
    index: &RunIndex<'_>,
    policy_a: PolicyName,
    policy_b: PolicyName,
    regime: Regime,
    config: &BootstrapConfig,
    rng: &mut Rng,
) -> Result<Contrast, StatsError> {
    charged_cost_contrast(
        index,
        policy_a,
        policy_b,
        format!(
            "{} − {}: charged cost in {}",
            policy_a.name(),
            policy_b.name(),
            regime.label()
        ),
        move |task| task.regime == regime,
        config,
        rng,
    )
}

/// §13.2 contrast 3: the initial-shift penalty of `policy` against `baseline`.
///
/// The per-stream aggregate is the charged cost summed over the first `window`
/// tasks of `regime` — the tasks immediately after the distribution shift, where
/// an append-only library pays for carrying stale abstractions.  A positive mean
/// difference is the penalty.  Applied to APPEND-C vs FLAT after the `S` and `T`
/// shifts.
pub fn initial_shift_cost_contrast(
    index: &RunIndex<'_>,
    policy: PolicyName,
    baseline: PolicyName,
    regime: Regime,
    window: usize,
    config: &BootstrapConfig,
    rng: &mut Rng,
) -> Result<Contrast, StatsError> {
    let mut differences = Vec::new();
    for stream_id in index.stream_ids() {
        let cost_p = initial_regime_cost(index.condition(policy, stream_id)?, regime, window);
        let cost_b = initial_regime_cost(index.condition(baseline, stream_id)?, regime, window);
        differences.push(PairedDifference {
            stream_id,
            value: cost_p as f64 - cost_b as f64,
        });
    }
    let interval = paired_difference_ci(&differences, config, rng)?;
    Ok(Contrast {
        label: format!(
            "{} − {}: first {} tasks of {}",
            policy.name(),
            baseline.name(),
            window,
            regime.label()
        ),
        policy_a: policy,
        policy_b: baseline,
        differences,
        interval,
    })
}

/// Charged cost over the first `window` tasks of `regime`, in task order.
fn initial_regime_cost(outcome: &StreamOutcome, regime: Regime, window: usize) -> u64 {
    outcome
        .task_metrics
        .iter()
        .filter(|task| task.regime == regime)
        .take(window)
        .map(|task| task.charged_cost)
        .sum()
}

/// The learned policy with the lowest mean cumulative charged cost (§13.2.4).
///
/// This is a *rule*, not a post-hoc pick: "best learned policy by cumulative
/// charged cost" is itself the pre-registered selection, so it may be applied to
/// final results.  Ties break toward the earlier policy in spec order.  Returns
/// `None` when the run contains no learned condition.
pub fn best_learned_policy_by_cost(index: &RunIndex<'_>) -> Result<Option<PolicyName>, StatsError> {
    let mut best: Option<(PolicyName, f64)> = None;
    for policy in index.policies() {
        if !LEARNED_POLICIES.contains(&policy) {
            continue;
        }
        let mut totals = Vec::new();
        for stream_id in index.stream_ids() {
            totals.push(stream_charged_cost(index.condition(policy, stream_id)?, |_| true) as f64);
        }
        let Some(mean_cost) = mean(&totals) else {
            continue;
        };
        let improves = best.is_none_or(|(_, best_cost)| mean_cost < best_cost);
        if improves {
            best = Some((policy, mean_cost));
        }
    }
    Ok(best.map(|(policy, _)| policy))
}

// ---------------------------------------------------------------------------
// 13.2 / 25.4  Paired solve-rate differences and McNemar summaries
// ---------------------------------------------------------------------------

/// Percentile bootstrap of the mean per-stream solve-rate difference against
/// `FLAT` (§13.2.4).
///
/// Each stream contributes its own solve-rate difference (§12.2), keeping the
/// stream-level interval primary as §25.4 requires.
pub fn solve_rate_difference_ci(
    index: &RunIndex<'_>,
    policy: PolicyName,
    config: &BootstrapConfig,
    rng: &mut Rng,
) -> Result<ConfidenceInterval, StatsError> {
    let outcomes = paired_solve_outcomes(index, policy)?;
    let differences: Vec<PairedDifference> = outcomes
        .iter()
        .filter_map(|outcome| {
            outcome
                .solve_rate_difference()
                .map(|value| PairedDifference {
                    stream_id: outcome.stream_id,
                    value,
                })
        })
        .collect();
    paired_difference_ci(&differences, config, rng)
}

/// A run-wide McNemar-style summary of a policy against `FLAT` (§25.4).
///
/// Deliberately a *descriptive secondary*: the discordant counts are pooled
/// across streams so the paired disagreement is visible, but the stream-level
/// interval from [`solve_rate_difference_ci`] remains the primary inference. The
/// pooled statistic here does not treat tasks as independent replications for
/// interval purposes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McNemarSummary {
    pub policy: PolicyName,
    pub streams: usize,
    pub both_solved: usize,
    pub policy_only: usize,
    pub flat_only: usize,
    pub neither: usize,
}

impl McNemarSummary {
    /// Tasks compared across every stream.
    pub fn total(&self) -> usize {
        self.both_solved + self.policy_only + self.flat_only + self.neither
    }

    /// Tasks the two conditions disagreed about — McNemar's `b + c`.
    pub fn discordant(&self) -> usize {
        self.policy_only + self.flat_only
    }

    /// Pooled solve-rate difference, policy minus `FLAT`.
    pub fn solve_rate_difference(&self) -> Option<f64> {
        let total = self.total();
        (total > 0).then(|| (self.policy_only as f64 - self.flat_only as f64) / total as f64)
    }

    /// Continuity-corrected McNemar statistic `(|b − c| − 1)² / (b + c)`, or
    /// `None` when the two conditions never disagreed.
    ///
    /// Reported only as a secondary summary; the interval is the inference.
    pub fn chi_square_continuity(&self) -> Option<f64> {
        let discordant = self.discordant();
        (discordant > 0).then(|| {
            let diff = (self.policy_only as f64 - self.flat_only as f64).abs();
            (diff - 1.0).max(0.0).powi(2) / discordant as f64
        })
    }

    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            ("both_solved", ConfigValue::Int(self.both_solved as i64)),
            (
                "chi_square_continuity",
                optional_float(self.chi_square_continuity()),
            ),
            ("discordant", ConfigValue::Int(self.discordant() as i64)),
            ("flat_only", ConfigValue::Int(self.flat_only as i64)),
            ("neither", ConfigValue::Int(self.neither as i64)),
            ("policy", ConfigValue::str(self.policy.name())),
            ("policy_only", ConfigValue::Int(self.policy_only as i64)),
            (
                "solve_rate_difference",
                optional_float(self.solve_rate_difference()),
            ),
            ("streams", ConfigValue::Int(self.streams as i64)),
            ("total", ConfigValue::Int(self.total() as i64)),
        ])
    }
}

/// Pool paired solve outcomes across every stream into one McNemar summary.
pub fn mcnemar_summary(
    index: &RunIndex<'_>,
    policy: PolicyName,
) -> Result<McNemarSummary, StatsError> {
    let outcomes = paired_solve_outcomes(index, policy)?;
    let mut summary = McNemarSummary {
        policy,
        streams: outcomes.len(),
        both_solved: 0,
        policy_only: 0,
        flat_only: 0,
        neither: 0,
    };
    for outcome in &outcomes {
        summary.both_solved += outcome.both_solved;
        summary.policy_only += outcome.policy_only;
        summary.flat_only += outcome.flat_only;
        summary.neither += outcome.neither;
    }
    Ok(summary)
}

// ---------------------------------------------------------------------------
// 25.3  Hierarchical bootstrap for regime-by-bin bands
// ---------------------------------------------------------------------------

/// Hierarchical bootstrap of a per-cell statistic (§25.3).
///
/// `streams` holds, per stream, that stream's complete sequence of
/// `(cell key, per-task value)` observations.  The **stream** is the resampled
/// unit — a draw selects streams with replacement and pools every one of a
/// selected stream's tasks — so within-stream temporal dependence is preserved
/// while the cell statistic still sees the full task detail a regime-by-bin plot
/// needs.  The point estimate for each cell is `reducer` over that cell's tasks
/// pooled across all streams once.
///
/// A cell absent from a particular resample simply contributes nothing to its
/// own distribution for that draw; its interval is formed from the draws in
/// which it appeared.
pub fn hierarchical_ci<K>(
    streams: &[Vec<(K, f64)>],
    reducer: impl Fn(&[f64]) -> f64,
    config: &BootstrapConfig,
    rng: &mut Rng,
) -> Result<BTreeMap<K, ConfidenceInterval>, StatsError>
where
    K: Ord + Clone,
{
    if streams.is_empty() {
        return Err(StatsError::NoStreams);
    }

    // Point estimates: pool each cell across every stream exactly once.
    let mut pooled: BTreeMap<K, Vec<f64>> = BTreeMap::new();
    for stream in streams {
        for (key, value) in stream {
            pooled.entry(key.clone()).or_default().push(*value);
        }
    }
    let points: BTreeMap<K, f64> = pooled
        .iter()
        .map(|(key, values)| (key.clone(), reducer(values)))
        .collect();

    // Bootstrap: resample streams, re-pool, and reduce each present cell.
    let n = streams.len();
    let mut distributions: BTreeMap<K, Vec<f64>> = points
        .keys()
        .map(|key| (key.clone(), Vec::with_capacity(config.draws)))
        .collect();
    let mut resampled: BTreeMap<K, Vec<f64>> = BTreeMap::new();
    for _ in 0..config.draws {
        for values in resampled.values_mut() {
            values.clear();
        }
        for _ in 0..n {
            let stream = &streams[rng.next_below(n as u64) as usize];
            for (key, value) in stream {
                resampled.entry(key.clone()).or_default().push(*value);
            }
        }
        for (key, values) in &resampled {
            if values.is_empty() {
                continue;
            }
            if let Some(distribution) = distributions.get_mut(key) {
                distribution.push(reducer(values));
            }
        }
    }

    Ok(points
        .into_iter()
        .map(|(key, point)| {
            let distribution = distributions.remove(&key).unwrap_or_default();
            let interval = interval_from(point, distribution, config, n);
            (key, interval)
        })
        .collect())
}

/// A regime-by-bin uncertainty band (§25.3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellBand {
    pub regime: Regime,
    pub complexity_bin: usize,
    pub interval: ConfidenceInterval,
}

impl CellBand {
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "complexity_bin",
                ConfigValue::Int(self.complexity_bin as i64),
            ),
            ("interval", self.interval.to_config_value()),
            ("regime", ConfigValue::str(self.regime.label())),
        ])
    }
}

/// One stream's `(regime, bin) → value` task observations for a regime-by-bin
/// hierarchical bootstrap.
type StreamCells = Vec<((Regime, usize), f64)>;

/// Per-stream `(regime, bin) → value` observations for one policy.
fn per_stream_cells(
    index: &RunIndex<'_>,
    policy: PolicyName,
    value_of: impl Fn(&TaskMetric) -> f64,
) -> Result<Vec<StreamCells>, StatsError> {
    let mut streams = Vec::new();
    for stream_id in index.stream_ids() {
        let outcome = index.condition(policy, stream_id)?;
        let cells = outcome
            .task_metrics
            .iter()
            .map(|task| ((task.regime, task.complexity_bin), value_of(task)))
            .collect();
        streams.push(cells);
    }
    Ok(streams)
}

/// Convert the generic hierarchical map into ordered [`CellBand`]s.
fn to_cell_bands(map: BTreeMap<(Regime, usize), ConfidenceInterval>) -> Vec<CellBand> {
    map.into_iter()
        .map(|((regime, complexity_bin), interval)| CellBand {
            regime,
            complexity_bin,
            interval,
        })
        .collect()
}

/// Regime-by-bin solve-rate bands for one policy, with hierarchical intervals.
pub fn solve_rate_bands(
    index: &RunIndex<'_>,
    policy: PolicyName,
    config: &BootstrapConfig,
    rng: &mut Rng,
) -> Result<Vec<CellBand>, StatsError> {
    let streams = per_stream_cells(index, policy, |task| f64::from(u8::from(task.solved)))?;
    Ok(to_cell_bands(hierarchical_ci(
        &streams, mean_slice, config, rng,
    )?))
}

/// Regime-by-bin charged-cost bands for one policy, with hierarchical intervals.
///
/// The cell statistic is the median charged cost, robust to the budget-censored
/// tasks that pin an unsolved attempt at exactly `B`.
pub fn charged_cost_bands(
    index: &RunIndex<'_>,
    policy: PolicyName,
    config: &BootstrapConfig,
    rng: &mut Rng,
) -> Result<Vec<CellBand>, StatsError> {
    let streams = per_stream_cells(index, policy, |task| task.charged_cost as f64)?;
    Ok(to_cell_bands(hierarchical_ci(
        &streams,
        median_slice,
        config,
        rng,
    )?))
}

// ---------------------------------------------------------------------------
// 12.7 / 27.5  Spearman rank correlation
// ---------------------------------------------------------------------------

/// Spearman rank correlation of paired observations, tie-corrected (§12.7).
///
/// Ties are resolved to average ranks and the coefficient is the Pearson
/// correlation of those ranks, which is the standard tie-corrected Spearman.
/// Returns `None` when there are fewer than two pairs or when either variable is
/// constant (a correlation with a degenerate denominator is undefined, not
/// zero).
pub fn spearman(pairs: &[(f64, f64)]) -> Option<f64> {
    if pairs.len() < 2 {
        return None;
    }
    let xs: Vec<f64> = pairs.iter().map(|(x, _)| *x).collect();
    let ys: Vec<f64> = pairs.iter().map(|(_, y)| *y).collect();
    pearson(&average_ranks(&xs), &average_ranks(&ys))
}

/// Pearson correlation, or `None` when either input has zero variance.
fn pearson(xs: &[f64], ys: &[f64]) -> Option<f64> {
    let n = xs.len() as f64;
    let mean_x = xs.iter().sum::<f64>() / n;
    let mean_y = ys.iter().sum::<f64>() / n;
    let mut covariance = 0.0;
    let mut variance_x = 0.0;
    let mut variance_y = 0.0;
    for (x, y) in xs.iter().zip(ys) {
        let dx = x - mean_x;
        let dy = y - mean_y;
        covariance += dx * dy;
        variance_x += dx * dx;
        variance_y += dy * dy;
    }
    if variance_x <= 0.0 || variance_y <= 0.0 {
        return None;
    }
    Some(covariance / (variance_x.sqrt() * variance_y.sqrt()))
}

/// Average (fractional) ranks, resolving ties to the mean of their positions.
fn average_ranks(values: &[f64]) -> Vec<f64> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by(|&a, &b| values[a].total_cmp(&values[b]));
    let mut ranks = vec![0.0f64; values.len()];
    let mut i = 0;
    while i < order.len() {
        let mut j = i + 1;
        while j < order.len()
            && values[order[j]].total_cmp(&values[order[i]]) == std::cmp::Ordering::Equal
        {
            j += 1;
        }
        // Positions i..j (0-based) are tied; their 1-based ranks are
        // (i+1)..=j, whose average is ((i + 1) + j) / 2.
        let average = ((i + 1 + j) as f64) / 2.0;
        for &original in &order[i..j] {
            ranks[original] = average;
        }
        i = j;
    }
    ranks
}

/// One promotion's compression score paired with its realized leverage (§12.7).
///
/// `compression` is the miner's net MDL utility at promotion; `leverage` is the
/// forward search-cost reduction attributed to the concept.  The grouping id is
/// the stream, because promotions within a stream share its evolving library and
/// are not independent (§27.5).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LeverageObservation {
    pub stream_id: u32,
    pub compression: f64,
    pub leverage: f64,
}

/// A rank correlation with its stream-level bootstrap interval (§27.5).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CorrelationEstimate {
    /// The point Spearman coefficient, `None` when undefined.
    pub coefficient: Option<f64>,
    /// Bootstrap interval, `None` exactly when `coefficient` is.
    pub interval: Option<ConfidenceInterval>,
    pub pairs: usize,
    pub streams: usize,
}

impl CorrelationEstimate {
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            ("coefficient", optional_float(self.coefficient)),
            (
                "interval",
                self.interval
                    .as_ref()
                    .map_or(ConfigValue::Null, ConfidenceInterval::to_config_value),
            ),
            ("pairs", ConfigValue::Int(self.pairs as i64)),
            ("streams", ConfigValue::Int(self.streams as i64)),
        ])
    }
}

/// Spearman correlation of compression against leverage, with a stream-grouped
/// bootstrap interval (§12.7, §27.5).
///
/// Promotions are grouped by stream; a bootstrap draw resamples whole streams
/// and pools their promotions before recomputing the coefficient, so the
/// interval reflects between-stream variation rather than pretending every
/// promotion is independent.
pub fn spearman_stream_bootstrap(
    observations: &[LeverageObservation],
    config: &BootstrapConfig,
    rng: &mut Rng,
) -> Result<CorrelationEstimate, StatsError> {
    if observations.is_empty() {
        return Err(StatsError::EmptySample);
    }
    let mut by_stream: BTreeMap<u32, Vec<(f64, f64)>> = BTreeMap::new();
    for observation in observations {
        by_stream
            .entry(observation.stream_id)
            .or_default()
            .push((observation.compression, observation.leverage));
    }
    let groups: Vec<Vec<(f64, f64)>> = by_stream.into_values().collect();
    let pooled: Vec<(f64, f64)> = groups.iter().flatten().copied().collect();

    let coefficient = spearman(&pooled);
    let interval = coefficient.map(|point| {
        let n = groups.len();
        let mut buffer: Vec<(f64, f64)> = Vec::with_capacity(pooled.len());
        let mut distribution = Vec::with_capacity(config.draws);
        for _ in 0..config.draws {
            buffer.clear();
            for _ in 0..n {
                buffer.extend_from_slice(&groups[rng.next_below(n as u64) as usize]);
            }
            if let Some(rho) = spearman(&buffer) {
                distribution.push(rho);
            }
        }
        interval_from(point, distribution, config, n)
    });

    Ok(CorrelationEstimate {
        coefficient,
        interval,
        pairs: pooled.len(),
        streams: groups.len(),
    })
}

// ---------------------------------------------------------------------------
// 25.5  Holm correction
// ---------------------------------------------------------------------------

/// A named formal test and its raw p-value, the input to [`holm_correction`].
#[derive(Debug, Clone, PartialEq)]
pub struct FormalTest {
    pub label: String,
    pub p_value: f64,
}

/// One test after Holm adjustment.
#[derive(Debug, Clone, PartialEq)]
pub struct HolmResult {
    pub label: String,
    pub p_value: f64,
    pub adjusted_p_value: f64,
    pub rejected: bool,
}

impl HolmResult {
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "adjusted_p_value",
                ConfigValue::Float(self.adjusted_p_value),
            ),
            ("label", ConfigValue::str(self.label.clone())),
            ("p_value", ConfigValue::Float(self.p_value)),
            ("rejected", ConfigValue::Bool(self.rejected)),
        ])
    }
}

/// Holm step-down correction across a family of tests (§25.5).
///
/// Applied only to the pre-registered primary contrasts, and only when a formal
/// test is reported at all — the spec keeps effect sizes and intervals primary.
/// Results are returned in input order; the adjusted p-values are monotone under
/// the step-down ordering, so the rejected set is exactly the prefix whose
/// adjusted value does not exceed `alpha`.
pub fn holm_correction(tests: &[FormalTest], alpha: f64) -> Result<Vec<HolmResult>, StatsError> {
    if !(alpha > 0.0 && alpha < 1.0) {
        return Err(StatsError::InvalidAlpha { alpha });
    }
    for test in tests {
        if !(test.p_value >= 0.0 && test.p_value <= 1.0) {
            return Err(StatsError::InvalidPValue {
                value: test.p_value,
            });
        }
    }

    let m = tests.len();
    let mut order: Vec<usize> = (0..m).collect();
    order.sort_by(|&a, &b| tests[a].p_value.total_cmp(&tests[b].p_value));

    let mut adjusted = vec![0.0f64; m];
    let mut running = 0.0f64;
    for (rank, &index) in order.iter().enumerate() {
        let factor = (m - rank) as f64;
        let value = (factor * tests[index].p_value).min(1.0);
        running = running.max(value);
        adjusted[index] = running;
    }

    Ok(tests
        .iter()
        .enumerate()
        .map(|(index, test)| HolmResult {
            label: test.label.clone(),
            p_value: test.p_value,
            adjusted_p_value: adjusted[index],
            rejected: adjusted[index] <= alpha,
        })
        .collect())
}

// ---------------------------------------------------------------------------
// Serialization helpers
// ---------------------------------------------------------------------------

fn optional_float(value: Option<f64>) -> ConfigValue {
    value.map_or(ConfigValue::Null, ConfigValue::Float)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pricing::PricingCacheStats;
    use crate::runner::{LibraryEvent, LibraryOutcome};
    use crate::semantics::TruthTable;

    const BUDGET: u64 = 1_000;
    const SEED: u64 = 20_260_722;

    fn config(draws: usize) -> BootstrapConfig {
        BootstrapConfig::new(draws, 0.95).unwrap()
    }

    fn rng() -> Rng {
        bootstrap_rng(SEED)
    }

    // -- fixtures -----------------------------------------------------------

    fn task(
        stream_id: u32,
        policy: PolicyName,
        task_index: usize,
        regime: Regime,
        bin: usize,
        rank: Option<u64>,
    ) -> TaskMetric {
        TaskMetric {
            stream_id,
            policy,
            checkpoint: task_index / 5,
            task_index,
            target_truth_table: task_index as TruthTable,
            regime,
            complexity_bin: bin,
            base_mincost: 14,
            solved: rank.is_some(),
            discovery_rank: rank,
            charged_cost: metrics::charged_cost(rank, BUDGET),
            language_cost: rank.map(|_| 9),
            library_hash: "hash".to_owned(),
            active_abstractions: 0,
            abstractions_used: Vec::new(),
            representative: rank.map(|_| "x0".to_owned()),
        }
    }

    fn stream(stream_id: u32, policy: PolicyName, tasks: Vec<TaskMetric>) -> StreamOutcome {
        StreamOutcome {
            stream_id,
            policy,
            task_metrics: tasks,
            library_events: vec![LibraryEvent {
                stream_id,
                policy,
                checkpoint: 0,
                library_hash: "hash".to_owned(),
                active_concept_ids: Vec::new(),
                outcome: LibraryOutcome::Activated,
                pricing_runtime_seconds: 0.0,
                logical_candidate_count: 0,
                retained_count: 0,
            }],
            abstractions: Vec::new(),
            priced_libraries: Vec::new(),
            checkpoint_costs: Vec::new(),
            cache_stats: PricingCacheStats::default(),
        }
    }

    /// One stream: `FLAT` and `policy`, four tasks over two regimes (P then S),
    /// with the given per-task ranks.
    fn two_policy_stream(
        stream_id: u32,
        policy: PolicyName,
        flat_ranks: [Option<u64>; 4],
        policy_ranks: [Option<u64>; 4],
    ) -> Vec<StreamOutcome> {
        let regime = |index: usize| if index < 2 { Regime::P } else { Regime::S };
        let build = |name: PolicyName, ranks: [Option<u64>; 4]| {
            let tasks = ranks
                .iter()
                .enumerate()
                .map(|(index, rank)| task(stream_id, name, index, regime(index), 1, *rank))
                .collect();
            stream(stream_id, name, tasks)
        };
        vec![
            build(PolicyName::Flat, flat_ranks),
            build(policy, policy_ranks),
        ]
    }

    // -- point statistics ---------------------------------------------------

    #[test]
    fn learned_policies_match_the_is_learner_predicate() {
        let derived: Vec<PolicyName> = PolicyName::ALL
            .into_iter()
            .filter(|policy| policy.is_learner())
            .collect();
        assert_eq!(derived, LEARNED_POLICIES.to_vec());
    }

    #[test]
    fn mean_and_median_reject_the_empty_sample() {
        assert_eq!(mean(&[]), None);
        assert_eq!(median(&[]), None);
        assert_eq!(mean(&[2.0, 4.0, 6.0]), Some(4.0));
        assert_eq!(median(&[1.0, 100.0, 2.0]), Some(2.0));
    }

    // -- bootstrap ----------------------------------------------------------

    #[test]
    fn a_constant_sample_bootstraps_to_a_point_interval() {
        let interval = bootstrap_mean(&[5.0, 5.0, 5.0], &config(500), &mut rng()).unwrap();
        assert_eq!(interval.point, 5.0);
        assert_eq!(interval.lower, 5.0);
        assert_eq!(interval.upper, 5.0);
        assert_eq!(interval.width(), 0.0);
    }

    #[test]
    fn an_empty_sample_is_a_refusal_not_a_zero() {
        assert_eq!(
            bootstrap_mean(&[], &config(10), &mut rng()),
            Err(StatsError::EmptySample)
        );
    }

    #[test]
    fn the_bootstrap_interval_brackets_the_point_and_orders_its_ends() {
        let sample: Vec<f64> = (0..30).map(|value| value as f64).collect();
        let interval = bootstrap_mean(&sample, &config(4_000), &mut rng()).unwrap();
        assert!((interval.point - 14.5).abs() < 1e-9);
        assert!(interval.lower <= interval.point);
        assert!(interval.point <= interval.upper);
        // A symmetric sample around its mean must bracket it comfortably.
        assert!(interval.contains(14.5));
        assert_eq!(interval.resamples, 30);
    }

    #[test]
    fn the_same_seed_reproduces_the_interval_and_a_different_seed_moves_it() {
        let sample: Vec<f64> = (0..25).map(|value| f64::from(value) * 1.3).collect();
        let first = bootstrap_median(&sample, &config(2_000), &mut bootstrap_rng(1)).unwrap();
        let again = bootstrap_median(&sample, &config(2_000), &mut bootstrap_rng(1)).unwrap();
        let other = bootstrap_median(&sample, &config(2_000), &mut bootstrap_rng(2)).unwrap();
        assert_eq!(first, again);
        assert_ne!(first, other);
    }

    #[test]
    fn config_rejects_impossible_settings() {
        assert_eq!(
            BootstrapConfig::new(0, 0.95),
            Err(StatsError::ZeroBootstrapDraws)
        );
        assert!(matches!(
            BootstrapConfig::new(100, 1.0),
            Err(StatsError::InvalidConfidenceLevel { .. })
        ));
        assert!(matches!(
            BootstrapConfig::new(100, 0.0),
            Err(StatsError::InvalidConfidenceLevel { .. })
        ));
    }

    // -- paired differences -------------------------------------------------

    #[test]
    fn a_clearly_positive_paired_difference_excludes_zero() {
        let differences: Vec<PairedDifference> = (0..12)
            .map(|stream_id| PairedDifference {
                stream_id,
                value: 10.0 + f64::from(stream_id),
            })
            .collect();
        let interval = paired_difference_ci(&differences, &config(3_000), &mut rng()).unwrap();
        assert!(interval.excludes_zero());
        assert!(interval.lower > 0.0);
    }

    #[test]
    fn a_difference_straddling_zero_covers_it() {
        let differences: Vec<PairedDifference> = (0..12)
            .map(|stream_id| PairedDifference {
                stream_id,
                value: if stream_id % 2 == 0 { 1.0 } else { -1.0 },
            })
            .collect();
        let interval = paired_difference_ci(&differences, &config(3_000), &mut rng()).unwrap();
        assert!(interval.contains(0.0));
    }

    // -- charged-cost contrasts --------------------------------------------

    /// A two-stream run where `policy` beats `FLAT` by a fixed margin each task.
    fn cheaper_policy_run(policy: PolicyName) -> Vec<StreamOutcome> {
        let mut streams = Vec::new();
        for stream_id in 0..2 {
            streams.extend(two_policy_stream(
                stream_id,
                policy,
                [Some(50), Some(60), Some(70), Some(80)],
                [Some(20), Some(30), Some(40), Some(50)],
            ));
        }
        streams
    }

    #[test]
    fn a_cumulative_cost_contrast_is_the_signed_per_stream_difference() {
        let run = cheaper_policy_run(PolicyName::AppendC);
        let index = RunIndex::new(&run, BUDGET).unwrap();
        let contrast = cumulative_charged_cost_contrast(
            &index,
            PolicyName::AppendC,
            PolicyName::Flat,
            &config(1_000),
            &mut rng(),
        )
        .unwrap();
        // Each stream: APPEND 20+30+40+50=140, FLAT 50+60+70+80=260, diff -120.
        assert_eq!(contrast.differences.len(), 2);
        assert!(contrast.differences.iter().all(|d| d.value == -120.0));
        assert_eq!(contrast.interval.point, -120.0);
        assert!(contrast.interval.excludes_zero());
    }

    #[test]
    fn a_regime_contrast_only_counts_that_regime() {
        let run = cheaper_policy_run(PolicyName::ReplayC);
        let index = RunIndex::new(&run, BUDGET).unwrap();
        let contrast = regime_charged_cost_contrast(
            &index,
            PolicyName::ReplayC,
            PolicyName::Flat,
            Regime::S,
            &config(1_000),
            &mut rng(),
        )
        .unwrap();
        // S is tasks 2,3: REPLAY 40+50=90, FLAT 70+80=150, diff -60.
        assert!(contrast.differences.iter().all(|d| d.value == -60.0));
        assert!(contrast.label.contains("in S"));
    }

    #[test]
    fn the_initial_shift_window_sums_the_first_tasks_of_the_regime() {
        let run = cheaper_policy_run(PolicyName::AppendC);
        let index = RunIndex::new(&run, BUDGET).unwrap();
        let contrast = initial_shift_cost_contrast(
            &index,
            PolicyName::AppendC,
            PolicyName::Flat,
            Regime::S,
            1,
            &config(500),
            &mut rng(),
        )
        .unwrap();
        // First S task only: APPEND 40, FLAT 70, diff -30.
        assert!(contrast.differences.iter().all(|d| d.value == -30.0));
    }

    // -- best learned policy -----------------------------------------------

    #[test]
    fn the_best_learned_policy_minimizes_mean_cumulative_cost() {
        let mut run = Vec::new();
        for stream_id in 0..2 {
            // FLAT baseline.
            run.push(stream(
                stream_id,
                PolicyName::Flat,
                (0..4)
                    .map(|index| task(stream_id, PolicyName::Flat, index, Regime::P, 1, Some(90)))
                    .collect(),
            ));
            // APPEND-C: cheap.  WINDOW-C: cheapest.
            run.push(stream(
                stream_id,
                PolicyName::AppendC,
                (0..4)
                    .map(|i| task(stream_id, PolicyName::AppendC, i, Regime::P, 1, Some(40)))
                    .collect(),
            ));
            run.push(stream(
                stream_id,
                PolicyName::WindowC,
                (0..4)
                    .map(|i| task(stream_id, PolicyName::WindowC, i, Regime::P, 1, Some(20)))
                    .collect(),
            ));
        }
        let index = RunIndex::new(&run, BUDGET).unwrap();
        assert_eq!(
            best_learned_policy_by_cost(&index).unwrap(),
            Some(PolicyName::WindowC)
        );
    }

    // -- solve rate & McNemar ----------------------------------------------

    /// A run where `policy` solves everything and `FLAT` solves nothing.
    fn dominating_solve_run(policy: PolicyName) -> Vec<StreamOutcome> {
        let mut streams = Vec::new();
        for stream_id in 0..12 {
            streams.extend(two_policy_stream(
                stream_id,
                policy,
                [None, None, None, None],
                [Some(10), Some(10), Some(10), Some(10)],
            ));
        }
        streams
    }

    #[test]
    fn a_dominating_solve_rate_difference_excludes_zero() {
        let run = dominating_solve_run(PolicyName::HistoryC);
        let index = RunIndex::new(&run, BUDGET).unwrap();
        let interval =
            solve_rate_difference_ci(&index, PolicyName::HistoryC, &config(2_000), &mut rng())
                .unwrap();
        assert!((interval.point - 1.0).abs() < 1e-9);
        assert!(interval.excludes_zero());
    }

    #[test]
    fn mcnemar_pools_the_discordant_counts() {
        let run = dominating_solve_run(PolicyName::HistoryC);
        let index = RunIndex::new(&run, BUDGET).unwrap();
        let summary = mcnemar_summary(&index, PolicyName::HistoryC).unwrap();
        assert_eq!(summary.streams, 12);
        assert_eq!(summary.policy_only, 48); // 12 streams × 4 tasks
        assert_eq!(summary.flat_only, 0);
        assert_eq!(summary.both_solved, 0);
        assert_eq!(summary.discordant(), 48);
        assert_eq!(summary.solve_rate_difference(), Some(1.0));
        // b - c = 48, continuity: (48 - 1)^2 / 48.
        let expected = 47.0_f64.powi(2) / 48.0;
        assert!((summary.chi_square_continuity().unwrap() - expected).abs() < 1e-9);
    }

    #[test]
    fn mcnemar_reports_no_statistic_without_disagreement() {
        // Both solve everything: no discordant pairs.
        let mut run = Vec::new();
        for stream_id in 0..3 {
            run.extend(two_policy_stream(
                stream_id,
                PolicyName::AppendC,
                [Some(10), Some(10), Some(10), Some(10)],
                [Some(10), Some(10), Some(10), Some(10)],
            ));
        }
        let index = RunIndex::new(&run, BUDGET).unwrap();
        let summary = mcnemar_summary(&index, PolicyName::AppendC).unwrap();
        assert_eq!(summary.discordant(), 0);
        assert_eq!(summary.chi_square_continuity(), None);
        assert_eq!(summary.solve_rate_difference(), Some(0.0));
    }

    // -- hierarchical bootstrap --------------------------------------------

    #[test]
    fn the_hierarchical_point_is_the_pooled_cell_statistic() {
        // Two streams, one cell, values 0/1 → pooled solve rate 0.5.
        let streams = vec![
            vec![((Regime::P, 1usize), 0.0), ((Regime::P, 1usize), 1.0)],
            vec![((Regime::P, 1usize), 1.0), ((Regime::P, 1usize), 0.0)],
        ];
        let bands = hierarchical_ci(&streams, mean_slice, &config(1_000), &mut rng()).unwrap();
        let interval = bands[&(Regime::P, 1)];
        assert!((interval.point - 0.5).abs() < 1e-9);
        assert_eq!(interval.resamples, 2);
    }

    #[test]
    fn hierarchical_resampling_stays_at_the_stream_level() {
        // Each stream is internally constant; between-stream values are 0 and 10.
        // Resampling streams (not tasks) can only ever produce cell means in
        // {0, 5, 10}, so the interval must lie within [0, 10].
        let streams = vec![
            vec![((Regime::P, 1usize), 0.0), ((Regime::P, 1usize), 0.0)],
            vec![((Regime::P, 1usize), 10.0), ((Regime::P, 1usize), 10.0)],
        ];
        let bands = hierarchical_ci(&streams, mean_slice, &config(2_000), &mut rng()).unwrap();
        let interval = bands[&(Regime::P, 1)];
        assert!(interval.lower >= 0.0 && interval.upper <= 10.0);
        assert!((interval.point - 5.0).abs() < 1e-9);
    }

    #[test]
    fn hierarchical_bootstrap_refuses_zero_streams() {
        let empty: Vec<Vec<((Regime, usize), f64)>> = Vec::new();
        assert_eq!(
            hierarchical_ci(&empty, mean_slice, &config(10), &mut rng()),
            Err(StatsError::NoStreams)
        );
    }

    #[test]
    fn solve_rate_bands_report_a_cell_per_regime_and_bin() {
        let run = dominating_solve_run(PolicyName::WindowC);
        let index = RunIndex::new(&run, BUDGET).unwrap();
        let bands =
            solve_rate_bands(&index, PolicyName::WindowC, &config(500), &mut rng()).unwrap();
        // Two regimes (P, S), one bin → two cells, both solved everywhere.
        assert_eq!(bands.len(), 2);
        assert!(
            bands
                .iter()
                .all(|band| (band.interval.point - 1.0).abs() < 1e-9)
        );
    }

    // -- spearman -----------------------------------------------------------

    #[test]
    fn spearman_is_one_for_a_monotone_relationship() {
        let pairs: Vec<(f64, f64)> = (0..10)
            .map(|i| (f64::from(i), f64::from(i) * 2.0))
            .collect();
        assert!((spearman(&pairs).unwrap() - 1.0).abs() < 1e-12);
    }

    #[test]
    fn spearman_is_minus_one_when_reversed() {
        let pairs: Vec<(f64, f64)> = (0..10).map(|i| (f64::from(i), -f64::from(i))).collect();
        assert!((spearman(&pairs).unwrap() + 1.0).abs() < 1e-12);
    }

    #[test]
    fn spearman_matches_the_rank_difference_formula_without_ties() {
        // X = 1..5, Y = 1,3,2,4,5: Σd² = 2, ρ = 1 − 6·2/(5·24) = 0.9.
        let pairs = [(1.0, 1.0), (2.0, 3.0), (3.0, 2.0), (4.0, 4.0), (5.0, 5.0)];
        assert!((spearman(&pairs).unwrap() - 0.9).abs() < 1e-12);
    }

    #[test]
    fn spearman_uses_average_ranks_for_ties() {
        // X = [1,1,2,3], Y = [1,2,2,3]; average-rank Pearson gives 0.8333…
        let pairs = [(1.0, 1.0), (1.0, 2.0), (2.0, 2.0), (3.0, 3.0)];
        assert!((spearman(&pairs).unwrap() - 0.833_333_333_333).abs() < 1e-9);
    }

    #[test]
    fn spearman_is_undefined_for_degenerate_input() {
        assert_eq!(spearman(&[(1.0, 2.0)]), None);
        assert_eq!(spearman(&[(3.0, 1.0), (3.0, 9.0)]), None); // constant X
    }

    #[test]
    fn spearman_stream_bootstrap_reports_a_grouped_interval() {
        // Perfect within-run monotone relationship across three streams.
        let mut observations = Vec::new();
        for stream_id in 0..3 {
            for step in 0..5 {
                observations.push(LeverageObservation {
                    stream_id,
                    compression: f64::from(step),
                    leverage: f64::from(step) * 3.0,
                });
            }
        }
        let estimate =
            spearman_stream_bootstrap(&observations, &config(1_000), &mut rng()).unwrap();
        assert_eq!(estimate.streams, 3);
        assert_eq!(estimate.pairs, 15);
        assert!((estimate.coefficient.unwrap() - 1.0).abs() < 1e-12);
        let interval = estimate.interval.unwrap();
        assert!(interval.contains(1.0));
    }

    #[test]
    fn spearman_stream_bootstrap_rejects_no_data() {
        assert_eq!(
            spearman_stream_bootstrap(&[], &config(10), &mut rng()),
            Err(StatsError::EmptySample)
        );
    }

    // -- holm ---------------------------------------------------------------

    #[test]
    fn holm_adjusts_and_rejects_the_expected_prefix() {
        let tests = vec![
            FormalTest {
                label: "a".to_owned(),
                p_value: 0.01,
            },
            FormalTest {
                label: "b".to_owned(),
                p_value: 0.04,
            },
            FormalTest {
                label: "c".to_owned(),
                p_value: 0.03,
            },
        ];
        let results = holm_correction(&tests, 0.05).unwrap();
        // Sorted p: 0.01, 0.03, 0.04 → adjusted 0.03, 0.06, 0.06 (monotone).
        assert!((results[0].adjusted_p_value - 0.03).abs() < 1e-12);
        assert!((results[1].adjusted_p_value - 0.06).abs() < 1e-12); // label b
        assert!((results[2].adjusted_p_value - 0.06).abs() < 1e-12); // label c
        assert!(results[0].rejected);
        assert!(!results[1].rejected);
        assert!(!results[2].rejected);
    }

    #[test]
    fn holm_adjusted_values_never_decrease_under_the_ordering() {
        let tests: Vec<FormalTest> = [0.02, 0.005, 0.2, 0.049, 0.5]
            .into_iter()
            .enumerate()
            .map(|(i, p)| FormalTest {
                label: i.to_string(),
                p_value: p,
            })
            .collect();
        let results = holm_correction(&tests, 0.05).unwrap();
        let mut ordered: Vec<(f64, f64)> = results
            .iter()
            .map(|r| (r.p_value, r.adjusted_p_value))
            .collect();
        ordered.sort_by(|a, b| a.0.total_cmp(&b.0));
        for pair in ordered.windows(2) {
            assert!(pair[1].1 >= pair[0].1 - 1e-12);
        }
        // Every rejected test's adjusted value is within alpha.
        assert!(
            results
                .iter()
                .filter(|r| r.rejected)
                .all(|r| r.adjusted_p_value <= 0.05)
        );
    }

    #[test]
    fn holm_validates_alpha_and_p_values() {
        let ok = vec![FormalTest {
            label: "a".to_owned(),
            p_value: 0.5,
        }];
        assert!(matches!(
            holm_correction(&ok, 1.5),
            Err(StatsError::InvalidAlpha { .. })
        ));
        let bad = vec![FormalTest {
            label: "a".to_owned(),
            p_value: 1.5,
        }];
        assert!(matches!(
            holm_correction(&bad, 0.05),
            Err(StatsError::InvalidPValue { .. })
        ));
    }

    // -- error composition --------------------------------------------------

    #[test]
    fn a_missing_baseline_surfaces_as_a_metrics_error() {
        // A run with a learned policy but no FLAT cannot be paired.
        let run = vec![stream(
            0,
            PolicyName::AppendC,
            vec![task(0, PolicyName::AppendC, 0, Regime::P, 1, Some(10))],
        )];
        // RunIndex construction already refuses an unpaired run.
        let error = RunIndex::new(&run, BUDGET).unwrap_err();
        let wrapped: StatsError = error.into();
        assert!(matches!(wrapped, StatsError::Metrics(_)));
    }

    // -- serialization ------------------------------------------------------

    #[test]
    fn a_contrast_serializes_every_field() {
        let run = cheaper_policy_run(PolicyName::AppendC);
        let index = RunIndex::new(&run, BUDGET).unwrap();
        let contrast = cumulative_charged_cost_contrast(
            &index,
            PolicyName::AppendC,
            PolicyName::Flat,
            &config(200),
            &mut rng(),
        )
        .unwrap();
        let value = contrast.to_config_value();
        let map = value.as_map().unwrap();
        assert!(map.contains_key("interval"));
        assert!(map.contains_key("differences"));
        assert_eq!(map["policy_a"].as_str(), Some("APPEND-C"));
        assert_eq!(map["policy_b"].as_str(), Some("FLAT"));
    }

    #[test]
    fn an_undefined_correlation_serializes_as_null() {
        let estimate = CorrelationEstimate {
            coefficient: None,
            interval: None,
            pairs: 1,
            streams: 1,
        };
        let value = estimate.to_config_value();
        let map = value.as_map().unwrap();
        assert!(matches!(map["coefficient"], ConfigValue::Null));
        assert!(matches!(map["interval"], ConfigValue::Null));
    }
}
