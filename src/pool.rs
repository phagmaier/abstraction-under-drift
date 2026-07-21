//! Task-pool generation and the pool audit (§8.2, checklist §9.8–9.9).
//!
//! [`crate::taskgen`] draws one target at a time.  This module turns that into
//! the artifact the experiment actually consumes: an oversized, deduplicated,
//! bin-balanced pool per regime, plus the audit report a human signs off on
//! before any policy runs.
//!
//! # Oversizing
//!
//! §8.2 requires at least **ten times** as many targets per bin as one stream
//! needs.  The reason is that streams are the replication unit (≥12 of them) and
//! each draws its tasks from the pool; a pool sized to one stream would force
//! every stream to see nearly the same targets, and the between-stream variance
//! the analysis rests on would be an artifact of pool scarcity.
//! [`MIN_OVERSAMPLE_FACTOR`] is enforced, not advisory.
//!
//! # Deduplication is global
//!
//! Targets are deduplicated across the *whole* pool, not per regime.  A truth
//! table appearing in both the `S` and `T` blocks would mean one task counted as
//! two regimes, and — worse — a policy could have solved it once already when it
//! reappears, making the "unseen task" claim false.  The claimed set is threaded
//! through the per-regime generators in order, so this holds by construction and
//! `P′`'s disjointness from `P` (§9.5) is a special case of it rather than a
//! separate mechanism.
//!
//! # The audit, and what it deliberately cannot do
//!
//! [`PoolAudit`] reports per-regime and per-bin counts, acceptance rates and
//! rejection reasons, a motif-recurrence check, and a deterministic sample for
//! manual inspection.  §8.2 says to inspect a sample **but never hand-pick
//! evaluation targets**, so:
//!
//! * the sample is a fixed stride over the pool in draw order — not random, not
//!   the first `n`, and not chosen by anyone;
//! * [`TaskPool`] exposes no API to remove, replace, or reorder a target.  The
//!   only way to change a pool is to regenerate it from a different seed, which
//!   changes its content hash and is therefore visible;
//! * an [`InspectionRecord`] attests *that* an inspection happened and binds it
//!   to a specific [`TaskPool::content_hash`].  It carries no selection power,
//!   and a record cannot be carried over to an edited pool because the hash
//!   would no longer match.

use std::collections::{BTreeMap, BTreeSet};

use crate::errors::PoolError;
use crate::rng::Rng;
use crate::schemas::{ConfigValue, compact_content_hash, utc_now_rfc3339};
use crate::semantics::{TruthTable, serialize_truth_table};
use crate::taskgen::{
    ComplexityBins, ComplexityGate, GeneratedTarget, Generator, GrammarParams, Motif, Regime,
    RejectionTally, TargetFilter, essential_inputs,
};

/// Smallest legal pool oversampling factor (§8.2).
pub const MIN_OVERSAMPLE_FACTOR: usize = 10;

/// The selected easy / middle / hard base-complexity bins (§8.4, checklist §10.1).
///
/// Chosen 2026-07-20 from the frozen `benchmarks/base_complexity/` distribution
/// and the per-regime reachable counts printed by `examples/bin_survey.rs` — not
/// before, which §8.4 forbids.  The weakest `(regime, bin)` cell is `T`'s hard
/// bin at 4,173 reachable targets, twelve times the 340 a default pool needs:
///
/// ```text
///          easy(12,13)  middle(14,15)  hard(16,17)
/// P               4425           5437         5452
/// S               4644           7160         7993
/// T               4588           5678         4173  <- weakest
/// P'              4425           5437         5452
/// MIX             4644           7232         9070
/// ```
///
/// Equal width keeps the three bins comparable; wider windows scored no better
/// on the weakest cell.  The difficulty span is deliberately modest because the
/// threshold regime has no hard tail — `T` reaches nothing above cost 22, since
/// majority is cheap in the base language — so a harder bin would starve `T`
/// rather than make the benchmark harder.
///
/// Recorded again in the benchmark manifest when §8.6 builds one, and copied
/// into `docs/preregistration.md` at §22.5.  **Changing this after inspecting
/// policy results violates rule 7.**
pub const SELECTED_COMPLEXITY_BINS: [(u32, u32); 3] = [(12, 13), (14, 15), (16, 17)];

/// [`SELECTED_COMPLEXITY_BINS`] as a validated [`ComplexityBins`].
///
/// # Panics
///
/// Never: the constant is checked by this module's tests.
pub fn selected_bins() -> ComplexityBins {
    ComplexityBins::new(SELECTED_COMPLEXITY_BINS).expect("selected bins are valid")
}

/// Schema version of the pool artifact and its audit report.
pub const POOL_SCHEMA_VERSION: &str = "1.0.0";

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

/// How large a pool to build, and how hard to try (§8.2, §9.9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolConfig {
    /// Targets per complexity bin that a single stream's regime block needs.
    ///
    /// With the §8.5 curriculum (100 tasks per block) and three bins, this is
    /// about 34.
    pub per_bin_per_stream: usize,
    /// Multiplier over `per_bin_per_stream`; at least [`MIN_OVERSAMPLE_FACTOR`].
    pub oversample_factor: usize,
    /// Total draws (accepted plus rejected) allowed per regime before giving up.
    ///
    /// Without this a regime whose grammar simply cannot reach one of the bins
    /// would keep drawing acceptable targets for the *other* bins forever, and
    /// the failure would look like a hang instead of a result.
    pub max_draws_per_regime: u64,
    /// How many targets per regime the audit puts in front of a human.
    pub inspection_sample_size: usize,
}

impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            per_bin_per_stream: 34,
            oversample_factor: MIN_OVERSAMPLE_FACTOR,
            max_draws_per_regime: 2_000_000,
            inspection_sample_size: 10,
        }
    }
}

impl PoolConfig {
    /// Targets required in every (regime, bin) cell.
    pub fn required_per_bin(&self) -> usize {
        self.per_bin_per_stream * self.oversample_factor
    }

    /// # Errors
    ///
    /// [`PoolError::InvalidConfig`] for a zero quota, an oversample factor below
    /// [`MIN_OVERSAMPLE_FACTOR`], or a zero draw budget.
    pub fn validate(&self) -> Result<(), PoolError> {
        if self.per_bin_per_stream == 0 {
            return Err(PoolError::InvalidConfig {
                message: "per_bin_per_stream must be positive".to_owned(),
            });
        }
        if self.oversample_factor < MIN_OVERSAMPLE_FACTOR {
            return Err(PoolError::InvalidConfig {
                message: format!(
                    "oversample_factor {} is below the required minimum {MIN_OVERSAMPLE_FACTOR} (§8.2)",
                    self.oversample_factor
                ),
            });
        }
        if self.max_draws_per_regime == 0 {
            return Err(PoolError::InvalidConfig {
                message: "max_draws_per_regime must be positive".to_owned(),
            });
        }
        Ok(())
    }

    fn to_config_value(self) -> ConfigValue {
        ConfigValue::map([
            (
                "inspection_sample_size",
                ConfigValue::Int(self.inspection_sample_size as i64),
            ),
            (
                "max_draws_per_regime",
                ConfigValue::Int(self.max_draws_per_regime as i64),
            ),
            (
                "oversample_factor",
                ConfigValue::Int(self.oversample_factor as i64),
            ),
            (
                "per_bin_per_stream",
                ConfigValue::Int(self.per_bin_per_stream as i64),
            ),
            (
                "required_per_bin",
                ConfigValue::Int(self.required_per_bin() as i64),
            ),
        ])
    }
}

// ---------------------------------------------------------------------------
// The pool
// ---------------------------------------------------------------------------

/// One pool member: the drawn target plus everything the audit and the manifest
/// need, computed once at draw time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolEntry {
    /// The target and its hidden program (audit only — rule 2).
    pub target: GeneratedTarget,
    /// Exact base minimal cost, from the `base_mincost` table.
    pub base_mincost: u32,
    /// Index into [`ComplexityBins::ranges`].
    pub bin: usize,
    /// Essential-input mask (§9.7).
    pub essential_inputs: u8,
}

impl PoolEntry {
    fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "base_mincost",
                ConfigValue::Int(i64::from(self.base_mincost)),
            ),
            ("bin", ConfigValue::Int(self.bin as i64)),
            (
                "essential_inputs",
                ConfigValue::Int(i64::from(self.essential_inputs)),
            ),
            (
                "hidden_program",
                ConfigValue::str(self.target.program.to_text()),
            ),
            (
                "target_truth_table",
                ConfigValue::str(serialize_truth_table(self.target.truth_table)),
            ),
        ])
    }
}

/// Every target drawn for one regime, in draw order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegimePool {
    /// The regime; `P′` stays distinct from `P` (§9.5).
    pub regime: Regime,
    /// Accepted targets, in draw order.  Order is part of the artifact: it is
    /// what makes the inspection sample reproducible.
    pub entries: Vec<PoolEntry>,
    /// Accepted and rejected draw counts by reason (§9.8, §9.9).
    pub tally: RejectionTally,
}

impl RegimePool {
    /// Number of targets in bin `bin`.
    pub fn bin_count(&self, bin: usize) -> usize {
        self.entries.iter().filter(|entry| entry.bin == bin).count()
    }

    /// Counts for every bin, parallel to [`ComplexityBins::ranges`].
    pub fn bin_counts(&self, bins: &ComplexityBins) -> Vec<usize> {
        (0..bins.ranges().len())
            .map(|bin| self.bin_count(bin))
            .collect()
    }
}

/// A generated, deduplicated, bin-balanced task pool for every regime (§8.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskPool {
    master_seed: u64,
    bins: ComplexityBins,
    config: PoolConfig,
    regimes: Vec<RegimePool>,
}

impl TaskPool {
    /// Generate a pool for every regime in [`Regime::ALL`].
    ///
    /// Regimes are generated in curriculum order, each seeded from its own named
    /// sub-stream of `master_seed` and each excluding every target claimed so
    /// far — so the pool is globally deduplicated by construction and
    /// reproducible from `(master_seed, bins, config)`.
    ///
    /// # Errors
    ///
    /// [`PoolError::InvalidConfig`] for a bad config; [`PoolError::QuotaNotMet`]
    /// if a regime exhausts its draw budget with a bin still short;
    /// [`PoolError::Generation`] if a generator cannot produce anything
    /// acceptable at all.
    pub fn generate(
        master_seed: u64,
        bins: &ComplexityBins,
        mincost: &[u32],
        config: PoolConfig,
    ) -> Result<Self, PoolError> {
        Self::generate_excluding(master_seed, bins, mincost, config, BTreeSet::new())
    }

    /// Generate a pool while excluding targets already used by an earlier,
    /// independent pool.  The exclusion set is copied into this pool's claimed
    /// state before the first draw, making pilot and held-out gate pools
    /// provably disjoint rather than merely differently seeded.
    pub fn generate_excluding(
        master_seed: u64,
        bins: &ComplexityBins,
        mincost: &[u32],
        config: PoolConfig,
        excluded: BTreeSet<TruthTable>,
    ) -> Result<Self, PoolError> {
        config.validate()?;
        let gate = ComplexityGate::new(mincost, bins)?;
        let filter = TargetFilter::with_complexity(gate);
        let required = config.required_per_bin();
        let bin_count = bins.ranges().len();

        let mut claimed = excluded;
        let mut regimes = Vec::with_capacity(Regime::ALL.len());

        for regime in Regime::ALL {
            let rng = Rng::from_purpose(master_seed, &pool_stream_name(regime));
            let mut generator =
                Generator::excluding(regime, rng, GrammarParams::default(), claimed.clone());

            let mut entries: Vec<PoolEntry> = Vec::new();
            let mut counts = vec![0usize; bin_count];
            while let Some(short_bin) = counts.iter().position(|&count| count < required) {
                let used = generator.rejections().accepted() + generator.rejections().rejected();
                let remaining = config.max_draws_per_regime.saturating_sub(used);
                if remaining == 0 {
                    return Err(PoolError::QuotaNotMet {
                        regime: regime.label(),
                        bin: short_bin,
                        required,
                        got: counts[short_bin],
                        draws: used,
                    });
                }
                let attempts = remaining.min(u64::from(u32::MAX)) as u32;
                let target = generator.draw_accepted_within(&filter, attempts)?;
                let base_mincost = gate.base_mincost(target.truth_table);
                // The filter already rejected every out-of-bin target, so a
                // missing bin here would mean the gate and the pool disagree.
                let bin =
                    bins.bin_of(base_mincost)
                        .ok_or(PoolError::AcceptedTargetOutsideBins {
                            regime: regime.label(),
                            truth_table: target.truth_table,
                            base_mincost,
                        })?;
                counts[bin] += 1;
                entries.push(PoolEntry {
                    essential_inputs: essential_inputs(target.truth_table),
                    base_mincost,
                    bin,
                    target,
                });
            }

            claimed.extend(entries.iter().map(|entry| entry.target.truth_table));
            regimes.push(RegimePool {
                regime,
                entries,
                tally: generator.rejections().clone(),
            });
        }

        Ok(Self {
            master_seed,
            bins: bins.clone(),
            config,
            regimes,
        })
    }

    /// The master seed this pool was generated from.
    pub fn master_seed(&self) -> u64 {
        self.master_seed
    }

    /// The complexity bins it was generated against.
    pub fn bins(&self) -> &ComplexityBins {
        &self.bins
    }

    /// The configuration it was generated with.
    pub fn config(&self) -> PoolConfig {
        self.config
    }

    /// Per-regime pools, in curriculum order.
    pub fn regimes(&self) -> &[RegimePool] {
        &self.regimes
    }

    /// The pool for one regime.
    pub fn regime(&self, regime: Regime) -> Option<&RegimePool> {
        self.regimes.iter().find(|pool| pool.regime == regime)
    }

    /// Total targets across every regime.
    pub fn total_targets(&self) -> usize {
        self.regimes.iter().map(|pool| pool.entries.len()).sum()
    }

    /// Every target in the pool, in draw order.
    pub fn entries(&self) -> impl Iterator<Item = &PoolEntry> {
        self.regimes.iter().flat_map(|pool| pool.entries.iter())
    }

    /// The hashed content of the pool: seeds, bins, config, and every target
    /// with its hidden program.
    ///
    /// Timing and rejection tallies are excluded — they are diagnostics, and two
    /// runs of the same code must agree on this hash.
    pub fn content(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "bins",
                ConfigValue::List(
                    self.bins
                        .ranges()
                        .iter()
                        .map(|&(low, high)| ConfigValue::ints([i64::from(low), i64::from(high)]))
                        .collect::<Vec<_>>(),
                ),
            ),
            ("config", self.config.to_config_value()),
            ("master_seed", ConfigValue::Int(self.master_seed as i64)),
            (
                "regimes",
                ConfigValue::List(
                    self.regimes
                        .iter()
                        .map(|pool| {
                            ConfigValue::map([
                                (
                                    "entries",
                                    ConfigValue::List(
                                        pool.entries
                                            .iter()
                                            .map(PoolEntry::to_config_value)
                                            .collect::<Vec<_>>(),
                                    ),
                                ),
                                ("regime", ConfigValue::str(pool.regime.label())),
                            ])
                        })
                        .collect::<Vec<_>>(),
                ),
            ),
            ("schema_version", ConfigValue::str(POOL_SCHEMA_VERSION)),
        ])
    }

    /// Canonical content hash — the identity an [`InspectionRecord`] binds to.
    pub fn content_hash(&self) -> String {
        compact_content_hash(&self.content())
    }

    /// Build the audit report (§9.8, §9.9).
    pub fn audit(&self) -> PoolAudit {
        let regimes = self
            .regimes
            .iter()
            .map(|pool| RegimeAudit {
                regime: pool.regime,
                total: pool.entries.len(),
                bin_counts: pool.bin_counts(&self.bins),
                accepted: pool.tally.accepted(),
                rejected: pool.tally.rejected(),
                acceptance_rate: pool.tally.acceptance_rate(),
                rejection_counts: pool
                    .tally
                    .counts()
                    .iter()
                    .map(|(&label, &count)| (label.to_owned(), count))
                    .collect(),
                motifs: MotifRecurrence::of(pool),
                all_four_inputs: pool
                    .entries
                    .iter()
                    .filter(|entry| entry.essential_inputs.count_ones() == 4)
                    .count(),
            })
            .collect();

        PoolAudit {
            pool_content_hash: self.content_hash(),
            master_seed: self.master_seed,
            bins: self.bins.clone(),
            required_per_bin: self.config.required_per_bin(),
            regimes,
            sample: self.inspection_sample(),
            inspection: None,
        }
    }

    /// A deterministic, evenly spaced sample of each regime's pool.
    ///
    /// A fixed stride rather than a random or leading slice: the sample must be
    /// reproducible from the artifact alone, and nobody — including this code —
    /// gets to influence which targets a human sees (§8.2).
    fn inspection_sample(&self) -> Vec<SampleEntry> {
        let wanted = self.config.inspection_sample_size;
        let mut sample = Vec::new();
        for pool in &self.regimes {
            if pool.entries.is_empty() || wanted == 0 {
                continue;
            }
            let stride = (pool.entries.len() / wanted).max(1);
            for (position, entry) in pool.entries.iter().step_by(stride).take(wanted).enumerate() {
                sample.push(SampleEntry {
                    regime: pool.regime,
                    position: position * stride,
                    truth_table: entry.target.truth_table,
                    base_mincost: entry.base_mincost,
                    bin: entry.bin,
                    essential_inputs: entry.essential_inputs,
                    hidden_program: entry.target.program.to_text(),
                    lowered_program: crate::ast::to_text(&entry.target.lowered_program()),
                });
            }
        }
        sample
    }
}

/// The named RNG sub-stream a regime's pool is drawn from.
///
/// Frozen: renaming one changes that regime's pool for every master seed.  `P`
/// and `P′` differ here, which is what makes `P′` "fresh draws" (§9.5) rather
/// than a replay of the same sequence.
fn pool_stream_name(regime: Regime) -> String {
    format!("benchmark_generation/pool/{}", regime.label())
}

// ---------------------------------------------------------------------------
// Audit
// ---------------------------------------------------------------------------

/// How often each motif family occurs in a regime's hidden programs (§9.8).
///
/// The pool is the thing being audited, not the grammar: this recounts on the
/// generated artifact so a drifted grammar shows up in the report rather than
/// only in `taskgen`'s own tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotifRecurrence {
    /// Programs containing each family, by motif name.
    pub containing: BTreeMap<&'static str, usize>,
    /// Programs in which one motif is nested inside another's argument.
    pub nested: usize,
    /// Total programs considered.
    pub total: usize,
}

impl MotifRecurrence {
    fn of(pool: &RegimePool) -> Self {
        let mut containing: BTreeMap<&'static str, usize> = BTreeMap::new();
        let mut nested = 0;
        for entry in &pool.entries {
            for motif in entry.target.program.motif_families() {
                *containing.entry(motif.display_name()).or_insert(0) += 1;
            }
            if entry.target.program.has_nested_motifs() {
                nested += 1;
            }
        }
        Self {
            containing,
            nested,
            total: pool.entries.len(),
        }
    }

    /// Programs containing `motif`.
    pub fn count(&self, motif: Motif) -> usize {
        self.containing
            .get(motif.display_name())
            .copied()
            .unwrap_or(0)
    }
}

/// Audit figures for one regime.
#[derive(Debug, Clone, PartialEq)]
pub struct RegimeAudit {
    pub regime: Regime,
    pub total: usize,
    pub bin_counts: Vec<usize>,
    pub accepted: u64,
    pub rejected: u64,
    pub acceptance_rate: Option<f64>,
    pub rejection_counts: BTreeMap<String, u64>,
    pub motifs: MotifRecurrence,
    /// Targets depending essentially on all four inputs (§8.2 "prefer all four").
    pub all_four_inputs: usize,
}

/// An attestation that a human looked at the sample (§8.2).
///
/// Deliberately inert: it records *that* an inspection happened and against
/// which pool.  It grants no ability to change the pool, because none exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectionRecord {
    /// The pool this inspection is about.
    pub pool_content_hash: String,
    /// Who inspected it.
    pub inspected_by: String,
    /// RFC3339 UTC timestamp.
    pub inspected_at: String,
    /// How many sampled targets were shown.
    pub sample_size: usize,
    /// Free-text findings.
    pub note: String,
}

impl InspectionRecord {
    fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            ("inspected_at", ConfigValue::str(&self.inspected_at)),
            ("inspected_by", ConfigValue::str(&self.inspected_by)),
            ("note", ConfigValue::str(&self.note)),
            (
                "pool_content_hash",
                ConfigValue::str(&self.pool_content_hash),
            ),
            ("sample_size", ConfigValue::Int(self.sample_size as i64)),
        ])
    }
}

/// One sampled target, rendered for human inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SampleEntry {
    pub regime: Regime,
    /// Index into the regime's draw-ordered pool.
    pub position: usize,
    pub truth_table: TruthTable,
    pub base_mincost: u32,
    pub bin: usize,
    pub essential_inputs: u8,
    /// The hidden program, motifs intact.
    pub hidden_program: String,
    /// The same program in the base DSL — what the solver's answer competes with.
    pub lowered_program: String,
}

/// The pool audit report (§9.8, §9.9).
#[derive(Debug, Clone, PartialEq)]
pub struct PoolAudit {
    pub pool_content_hash: String,
    pub master_seed: u64,
    pub bins: ComplexityBins,
    pub required_per_bin: usize,
    pub regimes: Vec<RegimeAudit>,
    pub sample: Vec<SampleEntry>,
    inspection: Option<InspectionRecord>,
}

impl PoolAudit {
    /// Re-check every pool-level invariant on the generated artifact.
    ///
    /// This is not a restatement of the generator's own guarantees: it is a
    /// second, independent pass over the finished pool, so a future change to
    /// the grammars or the filters that quietly violates §8.2 fails here rather
    /// than silently producing a subtly wrong benchmark.
    ///
    /// # Errors
    ///
    /// [`PoolError::QuotaNotMet`] for a short bin; [`PoolError::MotifRecurrence`]
    /// if a regime's programs do not carry the motif structure its regime claims.
    pub fn verify(&self) -> Result<(), PoolError> {
        for regime in &self.regimes {
            for (bin, &count) in regime.bin_counts.iter().enumerate() {
                if count < self.required_per_bin {
                    return Err(PoolError::QuotaNotMet {
                        regime: regime.regime.label(),
                        bin,
                        required: self.required_per_bin,
                        got: count,
                        draws: regime.accepted + regime.rejected,
                    });
                }
            }
            verify_motif_recurrence(regime)?;
        }
        Ok(())
    }

    /// Record an optional inspection, then render the report describing the
    /// resulting state.
    ///
    /// [`render_report`](Self::render_report) prints whether this pool has been
    /// inspected, so rendering *before* recording produces console output that
    /// contradicts the artifact the same run goes on to freeze — a reader is
    /// told "NOT YET INSPECTED" by the very command that just wrote an inspected
    /// manifest. Doing both steps here makes that ordering unexpressible at the
    /// call site, which is where it was got wrong once already.
    pub fn record_and_render(&mut self, inspection: Option<(&str, &str)>) -> String {
        if let Some((inspected_by, note)) = inspection {
            self.record_inspection(inspected_by, note);
        }
        self.render_report()
    }

    /// Record that a human inspected the sample, stamped with the current time
    /// and bound to this pool's content hash.
    pub fn record_inspection(&mut self, inspected_by: impl Into<String>, note: impl Into<String>) {
        self.inspection = Some(InspectionRecord {
            pool_content_hash: self.pool_content_hash.clone(),
            inspected_by: inspected_by.into(),
            inspected_at: utc_now_rfc3339(),
            sample_size: self.sample.len(),
            note: note.into(),
        });
    }

    /// Attach an inspection record produced elsewhere (e.g. loaded from disk).
    ///
    /// # Errors
    ///
    /// [`PoolError::InspectionHashMismatch`] if the record belongs to a
    /// different pool — which is exactly what would happen if someone edited a
    /// pool and kept the old sign-off.
    pub fn attach_inspection(&mut self, record: InspectionRecord) -> Result<(), PoolError> {
        if record.pool_content_hash != self.pool_content_hash {
            return Err(PoolError::InspectionHashMismatch {
                expected: self.pool_content_hash.clone(),
                got: record.pool_content_hash,
            });
        }
        self.inspection = Some(record);
        Ok(())
    }

    /// The recorded inspection, if any.
    pub fn inspection(&self) -> Option<&InspectionRecord> {
        self.inspection.as_ref()
    }

    /// # Errors
    ///
    /// [`PoolError::MissingInspection`] if no inspection has been recorded.
    /// Call before freezing a benchmark manifest (§8.6).
    pub fn require_inspection(&self) -> Result<&InspectionRecord, PoolError> {
        self.inspection
            .as_ref()
            .ok_or_else(|| PoolError::MissingInspection {
                pool_content_hash: self.pool_content_hash.clone(),
            })
    }

    /// The audit as canonical JSON values, for persistence.
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "bins",
                ConfigValue::List(
                    self.bins
                        .ranges()
                        .iter()
                        .map(|&(low, high)| ConfigValue::ints([i64::from(low), i64::from(high)]))
                        .collect::<Vec<_>>(),
                ),
            ),
            (
                "inspection",
                match &self.inspection {
                    Some(record) => record.to_config_value(),
                    None => ConfigValue::Null,
                },
            ),
            ("master_seed", ConfigValue::Int(self.master_seed as i64)),
            (
                "pool_content_hash",
                ConfigValue::str(&self.pool_content_hash),
            ),
            (
                "regimes",
                ConfigValue::List(
                    self.regimes
                        .iter()
                        .map(regime_audit_to_config)
                        .collect::<Vec<_>>(),
                ),
            ),
            (
                "required_per_bin",
                ConfigValue::Int(self.required_per_bin as i64),
            ),
            (
                "sample",
                ConfigValue::List(
                    self.sample
                        .iter()
                        .map(sample_entry_to_config)
                        .collect::<Vec<_>>(),
                ),
            ),
            ("schema_version", ConfigValue::str(POOL_SCHEMA_VERSION)),
        ])
    }

    /// A human-readable report — this is what an inspector actually reads.
    pub fn render_report(&self) -> String {
        let mut lines = vec![
            format!("pool audit  (schema {POOL_SCHEMA_VERSION})"),
            format!("  content hash      {}", self.pool_content_hash),
            format!("  master seed       {}", self.master_seed),
            format!("  bins              {:?}", self.bins.ranges()),
            format!("  required per bin  {}", self.required_per_bin),
            String::new(),
            format!(
                "{:<5} {:>7} {:>18} {:>8} {:>9} {:>7}",
                "regime", "targets", "per bin", "accept", "all-four", "nested"
            ),
        ];
        for regime in &self.regimes {
            let rate = regime
                .acceptance_rate
                .map(|rate| format!("{rate:.3}"))
                .unwrap_or_else(|| "-".to_owned());
            lines.push(format!(
                "{:<5} {:>7} {:>18} {:>8} {:>9} {:>7}",
                regime.regime.label(),
                regime.total,
                format!("{:?}", regime.bin_counts),
                rate,
                regime.all_four_inputs,
                regime.motifs.nested,
            ));
        }
        lines.push(String::new());
        lines.push("motif recurrence (programs containing each family)".to_owned());
        for regime in &self.regimes {
            lines.push(format!(
                "  {:<5} {:?}  of {}",
                regime.regime.label(),
                regime.motifs.containing,
                regime.motifs.total
            ));
        }
        lines.push(String::new());
        lines.push("rejection reasons".to_owned());
        for regime in &self.regimes {
            lines.push(format!(
                "  {:<5} {:?}",
                regime.regime.label(),
                regime.rejection_counts
            ));
        }
        lines.push(String::new());
        lines.push(format!(
            "sample for manual inspection ({} targets, fixed stride — not hand-picked)",
            self.sample.len()
        ));
        for entry in &self.sample {
            lines.push(format!(
                "  {:<5} #{:<5} {}  cost {:>3}  bin {}  inputs {:04b}",
                entry.regime.label(),
                entry.position,
                serialize_truth_table(entry.truth_table),
                entry.base_mincost,
                entry.bin,
                entry.essential_inputs,
            ));
            lines.push(format!("        hidden  {}", entry.hidden_program));
            lines.push(format!("        lowered {}", entry.lowered_program));
        }
        lines.push(String::new());
        lines.push(match &self.inspection {
            Some(record) => format!(
                "inspected by {} at {} — {}",
                record.inspected_by, record.inspected_at, record.note
            ),
            None => "NOT YET INSPECTED — do not freeze a manifest from this pool".to_owned(),
        });
        lines.join("\n")
    }
}

/// The motif structure a regime's programs must carry, re-checked on the pool.
fn verify_motif_recurrence(audit: &RegimeAudit) -> Result<(), PoolError> {
    let fail = |message: String| {
        Err(PoolError::MotifRecurrence {
            regime: audit.regime.label(),
            message,
        })
    };
    let motifs = &audit.motifs;
    let expected = match audit.regime {
        Regime::P | Regime::PReturn => Some(Motif::Xor),
        Regime::S => Some(Motif::Mux),
        Regime::T => Some(Motif::Maj),
        Regime::Mix => None,
    };
    match expected {
        // A single-family regime: every program carries its motif and no other.
        Some(motif) => {
            if motifs.count(motif) != motifs.total {
                return fail(format!(
                    "{} of {} programs contain {}",
                    motifs.count(motif),
                    motifs.total,
                    motif.display_name()
                ));
            }
            for other in Motif::ALL.into_iter().filter(|&m| m != motif) {
                if motifs.count(other) != 0 {
                    return fail(format!(
                        "{} programs contain the foreign motif {}",
                        motifs.count(other),
                        other.display_name()
                    ));
                }
            }
        }
        // MIX: every program composes at least two families, genuinely nested.
        None => {
            if motifs.nested != motifs.total {
                return fail(format!(
                    "{} of {} programs nest one motif inside another",
                    motifs.nested, motifs.total
                ));
            }
            let families = motifs.containing.values().filter(|&&n| n > 0).count();
            if families < 2 {
                return fail(format!("only {families} motif families occur"));
            }
        }
    }
    Ok(())
}

fn regime_audit_to_config(audit: &RegimeAudit) -> ConfigValue {
    ConfigValue::map([
        (
            "acceptance_rate",
            match audit.acceptance_rate {
                Some(rate) => ConfigValue::Float(rate),
                None => ConfigValue::Null,
            },
        ),
        ("accepted", ConfigValue::Int(audit.accepted as i64)),
        (
            "all_four_inputs",
            ConfigValue::Int(audit.all_four_inputs as i64),
        ),
        (
            "bin_counts",
            ConfigValue::ints(audit.bin_counts.iter().map(|&count| count as i64)),
        ),
        (
            "motif_recurrence",
            ConfigValue::map([
                (
                    "containing",
                    ConfigValue::map(
                        audit
                            .motifs
                            .containing
                            .iter()
                            .map(|(&name, &count)| (name, ConfigValue::Int(count as i64))),
                    ),
                ),
                ("nested", ConfigValue::Int(audit.motifs.nested as i64)),
                ("total", ConfigValue::Int(audit.motifs.total as i64)),
            ]),
        ),
        ("regime", ConfigValue::str(audit.regime.label())),
        ("rejected", ConfigValue::Int(audit.rejected as i64)),
        (
            "rejection_counts",
            ConfigValue::map(
                audit
                    .rejection_counts
                    .iter()
                    .map(|(label, &count)| (label.clone(), ConfigValue::Int(count as i64))),
            ),
        ),
        ("total", ConfigValue::Int(audit.total as i64)),
    ])
}

fn sample_entry_to_config(entry: &SampleEntry) -> ConfigValue {
    ConfigValue::map([
        (
            "base_mincost",
            ConfigValue::Int(i64::from(entry.base_mincost)),
        ),
        ("bin", ConfigValue::Int(entry.bin as i64)),
        (
            "essential_inputs",
            ConfigValue::Int(i64::from(entry.essential_inputs)),
        ),
        ("hidden_program", ConfigValue::str(&entry.hidden_program)),
        ("lowered_program", ConfigValue::str(&entry.lowered_program)),
        ("position", ConfigValue::Int(entry.position as i64)),
        ("regime", ConfigValue::str(entry.regime.label())),
        (
            "target_truth_table",
            ConfigValue::str(serialize_truth_table(entry.truth_table)),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::taskgen::{
        MIN_ESSENTIAL_INPUTS, essential_input_count, is_constant, is_excluded_motif_form,
        is_projection,
    };

    const SEED: u64 = 20_260_720;

    /// Three one-cost-wide bins, with the universe spread evenly across them.
    ///
    /// Synthetic on purpose: the real table needs a full-universe enumeration
    /// (`mincost.rs`), and §8.4 forbids choosing real bins before that
    /// distribution has been inspected anyway.
    fn synthetic_mincost() -> Vec<u32> {
        (0..1u32 << 16).map(|tt| 7 + (tt % 3)).collect()
    }

    fn bins() -> ComplexityBins {
        ComplexityBins::new([(7, 7), (8, 8), (9, 9)]).unwrap()
    }

    /// A small but structurally faithful pool: the oversample factor is the real
    /// one, only the per-stream quota is shrunk so tests stay fast.
    fn test_config() -> PoolConfig {
        PoolConfig {
            per_bin_per_stream: 2,
            oversample_factor: MIN_OVERSAMPLE_FACTOR,
            max_draws_per_regime: 200_000,
            inspection_sample_size: 4,
        }
    }

    fn generate() -> TaskPool {
        TaskPool::generate(SEED, &bins(), &synthetic_mincost(), test_config()).unwrap()
    }

    #[test]
    fn excluded_targets_make_successive_pools_disjoint() {
        let pilot = generate();
        let excluded = pilot
            .entries()
            .map(|entry| entry.target.truth_table)
            .collect::<BTreeSet<_>>();
        let held_out = TaskPool::generate_excluding(
            SEED + 1,
            &bins(),
            &synthetic_mincost(),
            test_config(),
            excluded.clone(),
        )
        .unwrap();
        let targets = held_out
            .entries()
            .map(|entry| entry.target.truth_table)
            .collect::<BTreeSet<_>>();
        assert!(excluded.is_disjoint(&targets));
    }

    #[test]
    fn the_selected_bins_are_valid_and_contiguous() {
        let bins = selected_bins();
        assert_eq!(bins.ranges(), &SELECTED_COMPLEXITY_BINS);
        // Contiguous and equal-width: each bin starts where the last ended.
        for window in SELECTED_COMPLEXITY_BINS.windows(2) {
            assert_eq!(window[1].0, window[0].1 + 1);
            assert_eq!(window[1].1 - window[1].0, window[0].1 - window[0].0);
        }
        // The whole selected window is inside the reachable cost range: every
        // regime reaches costs 5..=31, and nothing reaches 1..=4 or 32..=35.
        assert!(SELECTED_COMPLEXITY_BINS[0].0 >= 5);
        assert!(SELECTED_COMPLEXITY_BINS[2].1 <= 31);
    }

    #[test]
    fn every_bin_meets_the_ten_times_quota() {
        let pool = generate();
        let required = pool.config().required_per_bin();
        assert_eq!(required, 20);
        for regime in pool.regimes() {
            let counts = regime.bin_counts(pool.bins());
            assert_eq!(counts.len(), 3);
            for (bin, count) in counts.iter().enumerate() {
                assert!(
                    *count >= required,
                    "{} bin {bin} has {count}, needs {required}",
                    regime.regime.label()
                );
            }
        }
    }

    #[test]
    fn an_undersized_oversample_factor_is_rejected() {
        let config = PoolConfig {
            oversample_factor: MIN_OVERSAMPLE_FACTOR - 1,
            ..test_config()
        };
        assert!(matches!(
            TaskPool::generate(SEED, &bins(), &synthetic_mincost(), config),
            Err(PoolError::InvalidConfig { .. })
        ));
        // And the boundary is legal.
        assert!(test_config().validate().is_ok());
    }

    #[test]
    fn the_pool_is_deduplicated_across_every_regime() {
        let pool = generate();
        let mut seen = BTreeSet::new();
        for entry in pool.entries() {
            assert!(
                seen.insert(entry.target.truth_table),
                "target {:#06X} appears twice in the pool",
                entry.target.truth_table
            );
        }
        assert_eq!(seen.len(), pool.total_targets());

        // P′ disjointness (§9.5) falls out of the global dedup.
        let p: BTreeSet<TruthTable> = pool
            .regime(Regime::P)
            .unwrap()
            .entries
            .iter()
            .map(|entry| entry.target.truth_table)
            .collect();
        for entry in &pool.regime(Regime::PReturn).unwrap().entries {
            assert!(!p.contains(&entry.target.truth_table));
        }
    }

    #[test]
    fn every_pool_target_satisfies_the_generator_constraints() {
        let pool = generate();
        let bins = bins();
        for entry in pool.entries() {
            let tt = entry.target.truth_table;
            assert!(!entry.target.program.root_is_motif());
            assert!(!is_constant(tt));
            assert!(!is_projection(tt));
            assert!(!is_excluded_motif_form(tt));
            assert!(essential_input_count(tt) >= MIN_ESSENTIAL_INPUTS);
            assert_eq!(entry.essential_inputs, essential_inputs(tt));
            assert_eq!(bins.bin_of(entry.base_mincost), Some(entry.bin));
        }
    }

    #[test]
    fn generation_is_reproducible_and_seed_sensitive() {
        let first = generate();
        let second = generate();
        assert_eq!(first, second);
        assert_eq!(first.content_hash(), second.content_hash());

        let other =
            TaskPool::generate(SEED + 1, &bins(), &synthetic_mincost(), test_config()).unwrap();
        assert_ne!(other.content_hash(), first.content_hash());
    }

    #[test]
    fn the_audit_verifies_and_reports_per_bin_counts() {
        let pool = generate();
        let audit = pool.audit();
        audit.verify().unwrap();

        assert_eq!(audit.regimes.len(), Regime::ALL.len());
        for regime in &audit.regimes {
            assert_eq!(regime.bin_counts.len(), 3);
            assert_eq!(regime.bin_counts.iter().sum::<usize>(), regime.total);
            assert_eq!(regime.accepted, regime.total as u64);
            assert!(regime.acceptance_rate.unwrap() > 0.0);
        }
    }

    #[test]
    fn the_motif_recurrence_check_holds_for_every_regime() {
        let pool = generate();
        let audit = pool.audit();
        for regime in &audit.regimes {
            let motifs = &regime.motifs;
            match regime.regime {
                Regime::P | Regime::PReturn => {
                    assert_eq!(motifs.count(Motif::Xor), motifs.total);
                    assert_eq!(motifs.count(Motif::Maj), 0);
                }
                Regime::S => assert_eq!(motifs.count(Motif::Mux), motifs.total),
                Regime::T => assert_eq!(motifs.count(Motif::Maj), motifs.total),
                Regime::Mix => {
                    assert_eq!(motifs.nested, motifs.total);
                    assert!(motifs.containing.len() >= 2);
                }
            }
        }
    }

    #[test]
    fn the_motif_recurrence_check_catches_a_drifted_pool() {
        let pool = generate();
        let mut audit = pool.audit();
        // Simulate a grammar that stopped emitting its motif: the audit is an
        // independent pass, so it must catch this rather than trust the drawer.
        let parity = audit
            .regimes
            .iter_mut()
            .find(|regime| regime.regime == Regime::P)
            .unwrap();
        parity
            .motifs
            .containing
            .insert("XOR", parity.motifs.total - 1);
        assert!(matches!(
            audit.verify(),
            Err(PoolError::MotifRecurrence { .. })
        ));

        // A foreign motif in a single-family regime is caught too.
        let mut audit = pool.audit();
        let threshold = audit
            .regimes
            .iter_mut()
            .find(|regime| regime.regime == Regime::T)
            .unwrap();
        threshold.motifs.containing.insert("XOR", 1);
        assert!(matches!(
            audit.verify(),
            Err(PoolError::MotifRecurrence { .. })
        ));
    }

    #[test]
    fn the_audit_catches_a_short_bin() {
        let pool = generate();
        let mut audit = pool.audit();
        audit.regimes[1].bin_counts[2] = audit.required_per_bin - 1;
        assert!(matches!(
            audit.verify(),
            Err(PoolError::QuotaNotMet { bin: 2, .. })
        ));
    }

    #[test]
    fn an_unreachable_bin_fails_with_a_quota_error_rather_than_hanging() {
        // Bin 3 covers a cost no target has, so it can never fill; the draw
        // budget must end the loop with a result, not a hang.
        let bins = ComplexityBins::new([(7, 7), (99, 99)]).unwrap();
        let config = PoolConfig {
            max_draws_per_regime: 5_000,
            ..test_config()
        };
        let outcome = TaskPool::generate(SEED, &bins, &synthetic_mincost(), config);
        assert!(
            matches!(
                outcome,
                Err(PoolError::QuotaNotMet { .. }) | Err(PoolError::Generation(_))
            ),
            "expected a quota failure, got {outcome:?}"
        );
    }

    #[test]
    fn the_inspection_sample_is_a_deterministic_stride() {
        let pool = generate();
        let audit = pool.audit();
        let wanted = pool.config().inspection_sample_size;
        assert_eq!(audit.sample.len(), wanted * Regime::ALL.len());

        for regime in Regime::ALL {
            let entries = &pool.regime(regime).unwrap().entries;
            let stride = entries.len() / wanted;
            let sampled: Vec<&SampleEntry> = audit
                .sample
                .iter()
                .filter(|entry| entry.regime == regime)
                .collect();
            for (index, entry) in sampled.iter().enumerate() {
                assert_eq!(entry.position, index * stride);
                assert_eq!(
                    entry.truth_table,
                    entries[index * stride].target.truth_table
                );
            }
        }

        // Same pool, same sample — an inspection is repeatable by anyone.
        assert_eq!(pool.audit().sample, audit.sample);
    }

    #[test]
    fn a_sampled_lowered_program_evaluates_to_its_target() {
        let pool = generate();
        for entry in pool.audit().sample {
            let parsed = crate::ast::parse(&entry.lowered_program).unwrap();
            assert_eq!(
                crate::ast::evaluate_truth_table(&parsed, &crate::ast::Library::new(), &[])
                    .unwrap(),
                entry.truth_table
            );
        }
    }

    #[test]
    fn an_inspection_is_recorded_and_bound_to_the_pool() {
        let pool = generate();
        let mut audit = pool.audit();
        assert!(audit.inspection().is_none());
        assert!(matches!(
            audit.require_inspection(),
            Err(PoolError::MissingInspection { .. })
        ));

        audit.record_inspection("parker", "sampled 20; motifs present, no hand-picking");
        let record = audit.require_inspection().unwrap().clone();
        assert_eq!(record.pool_content_hash, pool.content_hash());
        assert_eq!(record.sample_size, audit.sample.len());
        assert!(record.inspected_at.ends_with('Z'));
    }

    #[test]
    fn an_inspection_cannot_be_carried_over_to_a_different_pool() {
        let pool = generate();
        let mut audit = pool.audit();
        audit.record_inspection("parker", "looks right");
        let record = audit.require_inspection().unwrap().clone();

        let other =
            TaskPool::generate(SEED + 1, &bins(), &synthetic_mincost(), test_config()).unwrap();
        let mut other_audit = other.audit();
        assert!(matches!(
            other_audit.attach_inspection(record.clone()),
            Err(PoolError::InspectionHashMismatch { .. })
        ));
        // Against its own pool it attaches cleanly.
        assert!(audit.attach_inspection(record).is_ok());
    }

    #[test]
    fn the_report_shows_what_an_inspector_needs() {
        let pool = generate();
        let mut audit = pool.audit();
        let uninspected = audit.render_report();
        assert!(uninspected.contains("NOT YET INSPECTED"));
        assert!(uninspected.contains(&pool.content_hash()));
        assert!(uninspected.contains("motif recurrence"));
        assert!(uninspected.contains("not hand-picked"));
        for regime in Regime::ALL {
            assert!(uninspected.contains(regime.label()));
        }

        audit.record_inspection("parker", "checked 20 samples");
        let inspected = audit.render_report();
        assert!(!inspected.contains("NOT YET INSPECTED"));
        assert!(inspected.contains("inspected by parker"));
    }

    #[test]
    fn recording_and_rendering_together_cannot_contradict_each_other() {
        // The one-step form exists because the two-step form was called in the
        // wrong order once: `aud manifest` printed "NOT YET INSPECTED" on the
        // same invocation that froze an inspected manifest.
        let pool = generate();

        let mut uninspected = pool.audit();
        let report = uninspected.record_and_render(None);
        assert!(report.contains("NOT YET INSPECTED"));
        assert!(uninspected.inspection().is_none());

        let mut inspected = pool.audit();
        let report = inspected.record_and_render(Some(("parker", "checked the sample")));
        assert!(!report.contains("NOT YET INSPECTED"));
        assert!(report.contains("inspected by parker"));
        assert!(inspected.inspection().is_some());
    }

    #[test]
    fn the_audit_serializes_with_its_inspection() {
        let pool = generate();
        let mut audit = pool.audit();
        audit.record_inspection("parker", "ok");
        let value = audit.to_config_value();
        let map = value.as_map().unwrap();
        assert_eq!(
            map["pool_content_hash"].as_str().unwrap(),
            pool.content_hash()
        );
        assert_eq!(map["regimes"].as_list().unwrap().len(), Regime::ALL.len());
        assert!(map["inspection"].as_map().is_some());
        // An uninspected audit says so explicitly rather than omitting the key.
        let plain = pool.audit().to_config_value();
        assert_eq!(plain.as_map().unwrap()["inspection"], ConfigValue::Null);
    }
}
