//! Frozen benchmark manifests and the matched RANDOM control (§8.3–§8.6).
//!
//! A task pool is intentionally richer than the file a solver consumes: it
//! contains generator-only programs so that a human can audit planted motif
//! structure.  This module makes the boundary explicit.  [`TaskRecord`] holds
//! only a truth table and derived metadata; its `hidden_program_hash` proves
//! which audit program produced it without making that program available to a
//! runner.  The corresponding text is emitted only in [`BenchmarkAudit`].
//!
//! Manifest generation is deterministic at two distinct levels.  Each regime
//! block uses one exact base-cost plan shared by every regime, and a named task
//! sampling stream chooses pool members for each replicate.  RANDOM is sampled
//! directly from semantic truth tables with the same *realized* cost histogram
//! as its structured stream.  It is therefore unstructured by construction in
//! the sampling sense only; it makes no claim that a random Boolean function is
//! incompressible.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::errors::BenchmarkError;
use crate::mincost::BaseComplexityTables;
use crate::pool::{PoolAudit, PoolEntry, TaskPool};
use crate::rng::{Rng, stream_seed};
use crate::schemas::{
    ConfigValue, canonical_config_serialization, compact_content_hash,
    compute_benchmark_manifest_hash, parse_json,
};
use crate::semantics::{TruthTable, deserialize_truth_table, serialize_truth_table};
use crate::taskgen::{ComplexityBins, Regime, TargetFilter};

/// Schema version for the public manifest and the separate hidden-program audit.
pub const BENCHMARK_SCHEMA_VERSION: &str = "1.0.0";
/// File consumed by the runner; it deliberately has no hidden-program text.
pub const MANIFEST_FILENAME: &str = "benchmark_manifest.json";
/// Audit-only companion file.  The runner must never open this file.
pub const AUDIT_FILENAME: &str = "benchmark_hidden_program_audit.json";
/// Primary curriculum block size (§8.5).
pub const TASKS_PER_REGIME: usize = 100;
/// Primary checkpoint interval (§8.5).
pub const CHECKPOINT_SIZE: usize = 25;
/// Smallest legal count of independent main-order streams (§8.5).
pub const MIN_MAIN_STREAMS: usize = 12;
/// The required interpretation attached to every persisted RANDOM control.
pub const RANDOM_CONSTRUCTION_NOTE: &str = "Unstructured by construction only: targets are sampled semantically rather than from a recurring motif grammar; this does not prove a random Boolean function is incompressible.";

/// Generation settings frozen into the manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BenchmarkConfig {
    /// Independent streams.  A stream, not a task, is the replication unit.
    pub stream_count: usize,
    /// Tasks in every structured regime block; the primary design fixes this at 100.
    pub tasks_per_regime: usize,
    /// Attempted-task checkpoint interval; the primary design fixes this at 25.
    pub checkpoint_size: usize,
    /// Order the regime blocks are laid out in each stream (§30.3).  The default
    /// is the curriculum order [`Regime::ALL`].  This reorders *only* the block
    /// layout — the pool is still generated in curriculum order (so its
    /// per-regime target sets, and `P'`'s disjointness from `P`, are unchanged),
    /// and each regime's tasks are drawn by an identity-keyed RNG, so an
    /// alternative order relocates the *same* blocks rather than resampling them.
    /// A non-curriculum order is a preregistered robustness arm, reported
    /// separately and never merged into the main estimate.
    pub regime_order: [Regime; 5],
}

impl Default for BenchmarkConfig {
    fn default() -> Self {
        Self {
            stream_count: MIN_MAIN_STREAMS,
            tasks_per_regime: TASKS_PER_REGIME,
            checkpoint_size: CHECKPOINT_SIZE,
            regime_order: Regime::ALL,
        }
    }
}

impl BenchmarkConfig {
    fn validate(self) -> Result<(), BenchmarkError> {
        if self.stream_count < MIN_MAIN_STREAMS {
            return Err(BenchmarkError::InvalidConfig {
                message: format!("stream_count must be at least {MIN_MAIN_STREAMS}"),
            });
        }
        if self.tasks_per_regime != TASKS_PER_REGIME {
            return Err(BenchmarkError::InvalidConfig {
                message: format!("tasks_per_regime is frozen at {TASKS_PER_REGIME}"),
            });
        }
        if self.checkpoint_size != CHECKPOINT_SIZE {
            return Err(BenchmarkError::InvalidConfig {
                message: format!("checkpoint_size is frozen at {CHECKPOINT_SIZE}"),
            });
        }
        // The order must be a permutation of the five regimes, and `P` must
        // precede `P'` — `PReturn` is *the return of* `P`, so a layout that put
        // the return first would make its "unseen after a gap" meaning false.
        let mut seen = BTreeSet::new();
        for regime in self.regime_order {
            if !seen.insert(regime) {
                return Err(BenchmarkError::InvalidConfig {
                    message: format!("regime_order repeats {}", regime.label()),
                });
            }
        }
        if seen.len() != Regime::ALL.len() {
            return Err(BenchmarkError::InvalidConfig {
                message: "regime_order must contain every regime exactly once".to_owned(),
            });
        }
        let position = |target: Regime| {
            self.regime_order
                .iter()
                .position(|&r| r == target)
                .expect("permutation contains every regime")
        };
        if position(Regime::P) >= position(Regime::PReturn) {
            return Err(BenchmarkError::InvalidConfig {
                message: "regime_order must place P before its return P'".to_owned(),
            });
        }
        Ok(())
    }

    fn to_config_value(self) -> ConfigValue {
        let mut fields = vec![
            (
                "checkpoint_size".to_owned(),
                ConfigValue::Int(self.checkpoint_size as i64),
            ),
            (
                "stream_count".to_owned(),
                ConfigValue::Int(self.stream_count as i64),
            ),
            (
                "tasks_per_regime".to_owned(),
                ConfigValue::Int(self.tasks_per_regime as i64),
            ),
        ];
        // Omitted for the curriculum order so that every pre-§30.3 manifest — the
        // frozen core manifest included — hashes exactly as before; present only
        // for an alternative-order arm, which is what makes its hash distinct.
        if self.regime_order != Regime::ALL {
            fields.push((
                "regime_order".to_owned(),
                ConfigValue::List(
                    self.regime_order
                        .iter()
                        .map(|regime| ConfigValue::str(regime.label()))
                        .collect(),
                ),
            ));
        }
        ConfigValue::map(fields)
    }
}

/// A solver-visible row.  It contains no hidden generator AST or source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRecord {
    pub stream_id: u32,
    pub task_index: usize,
    pub target_truth_table: TruthTable,
    pub regime: Regime,
    pub base_mincost: u32,
    /// Zero-based index into the manifest's three frozen complexity ranges.
    pub complexity_bin: usize,
    /// Seed of the pool generator that produced the hidden program.
    pub generator_seed: u64,
    /// SHA-256 of the canonical hidden-program text in the audit companion.
    pub hidden_program_hash: String,
}

impl TaskRecord {
    fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "base_mincost",
                ConfigValue::Int(i64::from(self.base_mincost)),
            ),
            (
                "complexity_bin",
                ConfigValue::Int(self.complexity_bin as i64),
            ),
            ("generator_seed", seed_to_config(self.generator_seed)),
            (
                "hidden_program_hash",
                ConfigValue::str(&self.hidden_program_hash),
            ),
            ("regime", ConfigValue::str(self.regime.label())),
            ("stream_id", ConfigValue::Int(i64::from(self.stream_id))),
            (
                "target_truth_table",
                ConfigValue::str(serialize_truth_table(self.target_truth_table)),
            ),
            ("task_index", ConfigValue::Int(self.task_index as i64)),
        ])
    }
}

/// One structured curriculum replicate, in attempted-task order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamManifest {
    pub stream_id: u32,
    pub tasks: Vec<TaskRecord>,
}

impl StreamManifest {
    fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            ("stream_id", ConfigValue::Int(i64::from(self.stream_id))),
            (
                "tasks",
                ConfigValue::List(self.tasks.iter().map(TaskRecord::to_config_value).collect()),
            ),
        ])
    }
}

/// One RANDOM control row.  There is no hidden-program field because RANDOM is
/// sampled semantically, not generated from a program grammar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RandomTaskRecord {
    pub stream_id: u32,
    pub task_index: usize,
    pub target_truth_table: TruthTable,
    pub base_mincost: u32,
    pub generator_seed: u64,
}

impl RandomTaskRecord {
    fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "base_mincost",
                ConfigValue::Int(i64::from(self.base_mincost)),
            ),
            ("generator_seed", seed_to_config(self.generator_seed)),
            ("stream_id", ConfigValue::Int(i64::from(self.stream_id))),
            (
                "target_truth_table",
                ConfigValue::str(serialize_truth_table(self.target_truth_table)),
            ),
            ("task_index", ConfigValue::Int(self.task_index as i64)),
        ])
    }
}

/// The cost-matched RANDOM control for one structured stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RandomControl {
    pub stream_id: u32,
    pub construction_note: String,
    pub tasks: Vec<RandomTaskRecord>,
}

impl RandomControl {
    fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "construction_note",
                ConfigValue::str(&self.construction_note),
            ),
            ("stream_id", ConfigValue::Int(i64::from(self.stream_id))),
            (
                "tasks",
                ConfigValue::List(
                    self.tasks
                        .iter()
                        .map(RandomTaskRecord::to_config_value)
                        .collect(),
                ),
            ),
        ])
    }
}

/// The runner-visible frozen input.  Its type has no field capable of carrying
/// a hidden program.  Hidden-program text lives in [`BenchmarkAudit`] only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchmarkManifest {
    pub master_seed: u64,
    pub base_complexity_hash: String,
    pub pool_content_hash: String,
    pub bins: ComplexityBins,
    pub config: BenchmarkConfig,
    pub streams: Vec<StreamManifest>,
    pub random_controls: Vec<RandomControl>,
}

impl BenchmarkManifest {
    /// Number of attempted tasks in each structured stream.
    pub fn tasks_per_stream(&self) -> usize {
        Regime::ALL.len() * self.config.tasks_per_regime
    }

    /// Number of library checkpoints in each structured stream.
    pub fn checkpoint_count(&self) -> usize {
        self.tasks_per_stream() / self.config.checkpoint_size
    }

    /// Every seed used to construct this frozen benchmark, keyed by the exact
    /// RNG purpose string that produced it.
    ///
    /// The public manifest already stores the master seed and repeats pool and
    /// RANDOM generator seeds on task rows. This expanded map is copied into a
    /// run record so §13.4 can be audited without reverse-engineering the
    /// benchmark generator's purpose names.
    pub fn seed_manifest(&self) -> BTreeMap<String, u64> {
        let mut seeds = BTreeMap::from([("benchmark/master".to_owned(), self.master_seed)]);

        for regime in Regime::ALL {
            let purpose = format!("benchmark_generation/pool/{}", regime.label());
            seeds.insert(purpose.clone(), stream_seed(self.master_seed, &purpose));
        }

        for stream in &self.streams {
            for regime in Regime::ALL {
                let costs: BTreeSet<u32> = stream
                    .tasks
                    .iter()
                    .filter(|task| task.regime == regime)
                    .map(|task| task.base_mincost)
                    .collect();
                for cost in costs {
                    let purpose = format!(
                        "task_sampling/{}/{}/cost/{cost}",
                        stream.stream_id,
                        regime.label()
                    );
                    seeds.insert(purpose.clone(), stream_seed(self.master_seed, &purpose));
                }
                let purpose = format!(
                    "task_sampling/{}/{}/order",
                    stream.stream_id,
                    regime.label()
                );
                seeds.insert(purpose.clone(), stream_seed(self.master_seed, &purpose));
            }
        }

        for control in &self.random_controls {
            let root = format!("random_control/{}", control.stream_id);
            seeds.insert(root.clone(), stream_seed(self.master_seed, &root));
            let costs: BTreeSet<u32> = control.tasks.iter().map(|task| task.base_mincost).collect();
            for cost in costs {
                let purpose = format!("random_control/{}/cost/{cost}", control.stream_id);
                seeds.insert(purpose.clone(), stream_seed(self.master_seed, &purpose));
            }
            let purpose = format!("random_control/{}/order", control.stream_id);
            seeds.insert(purpose.clone(), stream_seed(self.master_seed, &purpose));
        }

        seeds
    }

    /// Canonical, hashable public content.  It intentionally excludes audit text.
    pub fn content(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "base_complexity_hash",
                ConfigValue::str(&self.base_complexity_hash),
            ),
            (
                "bins",
                ConfigValue::List(
                    self.bins
                        .ranges()
                        .iter()
                        .map(|&(low, high)| ConfigValue::ints([i64::from(low), i64::from(high)]))
                        .collect(),
                ),
            ),
            ("config", self.config.to_config_value()),
            (
                "pool_content_hash",
                ConfigValue::str(&self.pool_content_hash),
            ),
            (
                "random_controls",
                ConfigValue::List(
                    self.random_controls
                        .iter()
                        .map(RandomControl::to_config_value)
                        .collect(),
                ),
            ),
            ("master_seed", seed_to_config(self.master_seed)),
            ("schema_version", ConfigValue::str(BENCHMARK_SCHEMA_VERSION)),
            (
                "streams",
                ConfigValue::List(
                    self.streams
                        .iter()
                        .map(StreamManifest::to_config_value)
                        .collect(),
                ),
            ),
        ])
    }

    /// SHA-256 over canonical public manifest content.
    pub fn manifest_hash(&self) -> String {
        compute_benchmark_manifest_hash(&self.content())
    }

    /// Persisted form, including (but not hashing) its own verification hash.
    pub fn to_config_value(&self) -> ConfigValue {
        let mut content = self.content();
        let ConfigValue::Map(ref mut entries) = content else {
            unreachable!("manifest content is always a map");
        };
        entries.insert(
            "manifest_hash".to_owned(),
            ConfigValue::str(self.manifest_hash()),
        );
        content
    }

    /// Validate structural, ordering, bin, and exact-matching invariants.
    pub fn validate(&self) -> Result<(), BenchmarkError> {
        self.config.validate()?;
        if self.streams.len() != self.config.stream_count
            || self.random_controls.len() != self.config.stream_count
        {
            return Err(invalid(
                "stream and RANDOM-control counts must equal stream_count",
            ));
        }
        let expected_tasks = self.tasks_per_stream();
        let mut stream_ids = BTreeSet::new();
        for stream in &self.streams {
            if !stream_ids.insert(stream.stream_id) || stream.tasks.len() != expected_tasks {
                return Err(invalid(
                    "duplicate stream id or wrong structured task count",
                ));
            }
            let mut targets = BTreeSet::new();
            let mut block_histograms = Vec::new();
            for (block, regime) in self.config.regime_order.into_iter().enumerate() {
                let start = block * self.config.tasks_per_regime;
                let rows = &stream.tasks[start..start + self.config.tasks_per_regime];
                let mut histogram = BTreeMap::new();
                for (offset, task) in rows.iter().enumerate() {
                    if task.stream_id != stream.stream_id
                        || task.task_index != start + offset
                        || task.regime != regime
                        || self.bins.bin_of(task.base_mincost) != Some(task.complexity_bin)
                        || !targets.insert(task.target_truth_table)
                    {
                        return Err(invalid(
                            "task ordering, bin, or within-stream uniqueness failed",
                        ));
                    }
                    *histogram.entry(task.base_mincost).or_insert(0usize) += 1;
                }
                block_histograms.push(histogram);
            }
            if block_histograms.windows(2).any(|pair| pair[0] != pair[1]) {
                return Err(invalid(
                    "regime blocks are not exactly matched by base cost",
                ));
            }
        }
        for control in &self.random_controls {
            let stream = self
                .streams
                .iter()
                .find(|stream| stream.stream_id == control.stream_id)
                .ok_or_else(|| invalid("RANDOM control refers to an unknown stream"))?;
            if control.construction_note != RANDOM_CONSTRUCTION_NOTE
                || control.tasks.len() != stream.tasks.len()
            {
                return Err(invalid("RANDOM control note or task count is wrong"));
            }
            let structured: BTreeSet<TruthTable> = stream
                .tasks
                .iter()
                .map(|task| task.target_truth_table)
                .collect();
            let mut random = BTreeSet::new();
            let mut structured_histogram = BTreeMap::new();
            let mut random_histogram = BTreeMap::new();
            for task in &stream.tasks {
                *structured_histogram
                    .entry(task.base_mincost)
                    .or_insert(0usize) += 1;
            }
            for (index, task) in control.tasks.iter().enumerate() {
                if task.stream_id != control.stream_id
                    || task.task_index != index
                    || structured.contains(&task.target_truth_table)
                    || !random.insert(task.target_truth_table)
                {
                    return Err(invalid(
                        "RANDOM control contains a duplicate or structured target",
                    ));
                }
                *random_histogram.entry(task.base_mincost).or_insert(0usize) += 1;
            }
            if structured_histogram != random_histogram {
                return Err(invalid("RANDOM control base-cost histogram does not match"));
            }
        }
        Ok(())
    }
}

/// An audit-only hidden-program row.  This is deliberately not convertible to
/// [`TaskRecord`]: the public manifest retains the hash, never the source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiddenProgramAuditRecord {
    pub stream_id: u32,
    pub task_index: usize,
    pub target_truth_table: TruthTable,
    pub hidden_program_hash: String,
    pub hidden_program: String,
}

impl HiddenProgramAuditRecord {
    fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            ("hidden_program", ConfigValue::str(&self.hidden_program)),
            (
                "hidden_program_hash",
                ConfigValue::str(&self.hidden_program_hash),
            ),
            ("stream_id", ConfigValue::Int(i64::from(self.stream_id))),
            (
                "target_truth_table",
                ConfigValue::str(serialize_truth_table(self.target_truth_table)),
            ),
            ("task_index", ConfigValue::Int(self.task_index as i64)),
        ])
    }
}

/// Companion audit file.  It is intentionally a sibling artifact rather than a
/// field of [`BenchmarkManifest`], so a runner cannot obtain hidden programs by
/// deserializing its input type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchmarkAudit {
    pub manifest_hash: String,
    pub pool_content_hash: String,
    pub hidden_programs: Vec<HiddenProgramAuditRecord>,
}

impl BenchmarkAudit {
    pub fn to_config_value(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "hidden_programs",
                ConfigValue::List(
                    self.hidden_programs
                        .iter()
                        .map(HiddenProgramAuditRecord::to_config_value)
                        .collect(),
                ),
            ),
            ("manifest_hash", ConfigValue::str(&self.manifest_hash)),
            (
                "pool_content_hash",
                ConfigValue::str(&self.pool_content_hash),
            ),
            ("schema_version", ConfigValue::str(BENCHMARK_SCHEMA_VERSION)),
        ])
    }
}

/// A generated public manifest plus its separately persisted audit companion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchmarkBundle {
    pub manifest: BenchmarkManifest,
    pub audit: BenchmarkAudit,
}

impl BenchmarkBundle {
    /// Draw all independent streams from an inspected, verified pool.
    ///
    /// `tables` is deliberately required even though every pool entry stores a
    /// cost: it makes bin validation read the frozen full-universe distribution,
    /// rather than trusting a generator-derived subset when freezing §8.4.
    pub fn generate(
        master_seed: u64,
        pool: &TaskPool,
        pool_audit: &PoolAudit,
        tables: &BaseComplexityTables,
        config: BenchmarkConfig,
    ) -> Result<Self, BenchmarkError> {
        config.validate()?;
        if pool_audit.pool_content_hash != pool.content_hash() {
            return Err(BenchmarkError::AuditMismatch {
                message: "audit pool_content_hash does not match the supplied pool".to_owned(),
            });
        }
        pool_audit.verify()?;
        pool_audit.require_inspection()?;
        validate_bins_against_tables(pool.bins(), tables)?;
        validate_pool_against_tables(pool, tables)?;

        let plan = exact_cost_plan(pool, config.tasks_per_regime)?;
        let mut streams = Vec::with_capacity(config.stream_count);
        let mut hidden_programs =
            Vec::with_capacity(config.stream_count * Regime::ALL.len() * config.tasks_per_regime);
        for stream_id in 0..config.stream_count as u32 {
            let (stream, mut audit) =
                sample_stream(master_seed, pool, stream_id, &plan, &config.regime_order)?;
            hidden_programs.append(&mut audit);
            streams.push(stream);
        }
        let random_controls = streams
            .iter()
            .map(|stream| sample_random_control(master_seed, stream, tables))
            .collect::<Result<Vec<_>, _>>()?;
        let manifest = BenchmarkManifest {
            master_seed,
            base_complexity_hash: tables.content_hash(),
            pool_content_hash: pool.content_hash(),
            bins: pool.bins().clone(),
            config,
            streams,
            random_controls,
        };
        manifest.validate()?;
        let audit = BenchmarkAudit {
            manifest_hash: manifest.manifest_hash(),
            pool_content_hash: pool.content_hash(),
            hidden_programs,
        };
        Ok(Self { manifest, audit })
    }
}

/// Paths written by [`write_benchmark_artifacts`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchmarkArtifactPaths {
    pub manifest_path: PathBuf,
    pub audit_path: PathBuf,
}

/// Freeze the public manifest and its hidden-program audit as a read-only pair.
/// Existing files are never overwritten: changing a manifest after policy work
/// starts must be an explicit, visible experiment invalidation.
pub fn write_benchmark_artifacts(
    bundle: &BenchmarkBundle,
    output_directory: &Path,
) -> Result<BenchmarkArtifactPaths, BenchmarkError> {
    bundle.manifest.validate()?;
    if bundle.audit.manifest_hash != bundle.manifest.manifest_hash()
        || bundle.audit.pool_content_hash != bundle.manifest.pool_content_hash
    {
        return Err(BenchmarkError::AuditMismatch {
            message: "audit does not bind to this manifest and pool".to_owned(),
        });
    }
    verify_hidden_program_audit(&bundle.manifest, &bundle.audit)?;
    fs::create_dir_all(output_directory)?;
    let manifest_path = output_directory.join(MANIFEST_FILENAME);
    let audit_path = output_directory.join(AUDIT_FILENAME);
    if manifest_path.exists() || audit_path.exists() {
        return Err(BenchmarkError::ArtifactExists {
            path: output_directory.display().to_string(),
        });
    }
    write_atomic(&manifest_path, &bundle.manifest.to_config_value())?;
    if let Err(error) = write_atomic(&audit_path, &bundle.audit.to_config_value())
        .and_then(|()| set_read_only(&manifest_path))
        .and_then(|()| set_read_only(&audit_path))
    {
        let _ = fs::remove_file(manifest_path.with_extension("json.tmp"));
        let _ = fs::remove_file(audit_path.with_extension("json.tmp"));
        let _ = fs::remove_file(&manifest_path);
        let _ = fs::remove_file(&audit_path);
        return Err(error);
    }
    Ok(BenchmarkArtifactPaths {
        manifest_path,
        audit_path,
    })
}

/// Load and validate only the runner-visible manifest.  There is deliberately
/// no audit-path argument: opening the hidden-program companion is a separate
/// audit operation, not part of the runner's input API.
pub fn load_benchmark_manifest(path: &Path) -> Result<BenchmarkManifest, BenchmarkError> {
    let payload = parse_json(&fs::read_to_string(path)?)?;
    let entries = payload
        .as_map()
        .ok_or(BenchmarkError::MalformedField { field: "manifest" })?;
    if entries.get("schema_version").and_then(ConfigValue::as_str) != Some(BENCHMARK_SCHEMA_VERSION)
    {
        return Err(BenchmarkError::UnsupportedSchema);
    }
    let stored_hash = string(entries, "manifest_hash")?;
    let mut content = entries.clone();
    content.remove("manifest_hash");
    if compute_benchmark_manifest_hash(&ConfigValue::Map(content)) != stored_hash {
        return Err(BenchmarkError::ManifestHashMismatch);
    }
    let manifest = manifest_from_content(entries)?;
    if manifest.manifest_hash() != stored_hash {
        return Err(BenchmarkError::ManifestHashMismatch);
    }
    manifest.validate()?;
    Ok(manifest)
}

fn validate_bins_against_tables(
    bins: &ComplexityBins,
    tables: &BaseComplexityTables,
) -> Result<(), BenchmarkError> {
    if bins.ranges().len() != 3 {
        return Err(invalid(
            "the frozen benchmark requires exactly three complexity bins",
        ));
    }
    if tables.mincost.len() != (u16::MAX as usize + 1) {
        return Err(invalid(
            "base_mincost table does not cover the 16-bit universe",
        ));
    }
    for (index, &(low, high)) in bins.ranges().iter().enumerate() {
        if index > 0 && low != bins.ranges()[index - 1].1 + 1 {
            return Err(invalid("complexity bins must be contiguous"));
        }
        if !tables
            .mincost
            .iter()
            .any(|&cost| low <= cost && cost <= high)
        {
            return Err(invalid(
                "a complexity bin has no functions in base_complexity.json",
            ));
        }
    }
    Ok(())
}

fn validate_pool_against_tables(
    pool: &TaskPool,
    tables: &BaseComplexityTables,
) -> Result<(), BenchmarkError> {
    for entry in pool.entries() {
        if tables.mincost[entry.target.truth_table as usize] != entry.base_mincost
            || pool.bins().bin_of(entry.base_mincost) != Some(entry.bin)
        {
            return Err(invalid("pool entry disagrees with frozen base complexity"));
        }
    }
    Ok(())
}

/// Build one exact cost histogram that every regime block can satisfy.  Bin
/// quotas differ by at most one (34/33/33 for a 100-task block), then allocation
/// cycles through the exact costs in each contiguous bin.  The minimum capacity
/// across the five regimes is the limiting resource, which makes the resulting
/// plan enforceable rather than merely aspirational.
fn exact_cost_plan(pool: &TaskPool, tasks: usize) -> Result<BTreeMap<u32, usize>, BenchmarkError> {
    let bin_count = pool.bins().ranges().len();
    let mut capacities: BTreeMap<u32, usize> = BTreeMap::new();
    for regime in Regime::ALL {
        let entries = pool
            .regime(regime)
            .ok_or_else(|| invalid("pool lacks a curriculum regime"))?;
        let mut counts = BTreeMap::new();
        for entry in &entries.entries {
            *counts.entry(entry.base_mincost).or_insert(0usize) += 1;
        }
        if capacities.is_empty() {
            capacities = counts;
        } else {
            for (cost, capacity) in &mut capacities {
                *capacity = (*capacity).min(counts.get(cost).copied().unwrap_or(0));
            }
        }
    }
    let mut plan = BTreeMap::new();
    let base = tasks / bin_count;
    let remainder = tasks % bin_count;
    for bin in 0..bin_count {
        let quota = base + usize::from(bin < remainder);
        let (low, high) = pool.bins().ranges()[bin];
        let costs: Vec<u32> = capacities
            .iter()
            .filter_map(|(&cost, &available)| {
                (low <= cost && cost <= high && available > 0).then_some(cost)
            })
            .collect();
        if costs.is_empty() {
            return Err(invalid("a selected bin has no cost shared by every regime"));
        }
        for selected in 0..quota {
            let cost = costs[selected % costs.len()];
            let count = plan.entry(cost).or_insert(0usize);
            *count += 1;
            let available = capacities[&cost];
            if *count > available {
                return Err(BenchmarkError::InsufficientMatchedCost {
                    cost,
                    needed: *count,
                    available,
                });
            }
        }
    }
    Ok(plan)
}

fn sample_stream(
    master_seed: u64,
    pool: &TaskPool,
    stream_id: u32,
    plan: &BTreeMap<u32, usize>,
    order: &[Regime],
) -> Result<(StreamManifest, Vec<HiddenProgramAuditRecord>), BenchmarkError> {
    let mut tasks = Vec::with_capacity(plan.values().sum::<usize>() * order.len());
    let mut audit = Vec::with_capacity(tasks.capacity());
    // The block layout follows `order`; each regime's tasks are drawn by an
    // identity-keyed RNG below, so a swapped order relocates identical blocks.
    for &regime in order {
        let regime_pool = pool
            .regime(regime)
            .ok_or_else(|| invalid("pool lacks a curriculum regime"))?;
        let generator_seed = pool_generator_seed(pool.master_seed(), regime);
        let mut selected = Vec::new();
        for (&cost, &wanted) in plan {
            let mut entries: Vec<&PoolEntry> = regime_pool
                .entries
                .iter()
                .filter(|entry| entry.base_mincost == cost)
                .collect();
            let mut rng = Rng::from_purpose(
                master_seed,
                &format!("task_sampling/{stream_id}/{}/cost/{cost}", regime.label()),
            );
            rng.shuffle(&mut entries);
            if entries.len() < wanted {
                return Err(BenchmarkError::InsufficientMatchedCost {
                    cost,
                    needed: wanted,
                    available: entries.len(),
                });
            }
            selected.extend(entries.into_iter().take(wanted));
        }
        Rng::from_purpose(
            master_seed,
            &format!("task_sampling/{stream_id}/{}/order", regime.label()),
        )
        .shuffle(&mut selected);
        for entry in selected {
            let hidden_program = entry.target.program.to_text();
            let hidden_program_hash = hidden_program_hash(&hidden_program);
            let task_index = tasks.len();
            tasks.push(TaskRecord {
                stream_id,
                task_index,
                target_truth_table: entry.target.truth_table,
                regime,
                base_mincost: entry.base_mincost,
                complexity_bin: entry.bin,
                generator_seed,
                hidden_program_hash: hidden_program_hash.clone(),
            });
            audit.push(HiddenProgramAuditRecord {
                stream_id,
                task_index,
                target_truth_table: entry.target.truth_table,
                hidden_program_hash,
                hidden_program,
            });
        }
    }
    Ok((StreamManifest { stream_id, tasks }, audit))
}

fn sample_random_control(
    master_seed: u64,
    stream: &StreamManifest,
    tables: &BaseComplexityTables,
) -> Result<RandomControl, BenchmarkError> {
    let generator_seed = stream_seed(master_seed, &format!("random_control/{}", stream.stream_id));
    let structured: BTreeSet<TruthTable> = stream
        .tasks
        .iter()
        .map(|task| task.target_truth_table)
        .collect();
    let filter = TargetFilter::semantic();
    let mut wanted = BTreeMap::new();
    for task in &stream.tasks {
        *wanted.entry(task.base_mincost).or_insert(0usize) += 1;
    }
    let mut tasks = Vec::with_capacity(stream.tasks.len());
    for (&cost, &count) in &wanted {
        let mut candidates: Vec<TruthTable> = (0..=u16::MAX)
            .filter(|&truth_table| {
                tables.mincost[truth_table as usize] == cost
                    && !structured.contains(&truth_table)
                    && filter.check_target(truth_table).is_ok()
            })
            .collect();
        Rng::from_purpose(
            master_seed,
            &format!("random_control/{}/cost/{cost}", stream.stream_id),
        )
        .shuffle(&mut candidates);
        if candidates.len() < count {
            return Err(BenchmarkError::InsufficientRandomTargets {
                cost,
                needed: count,
                available: candidates.len(),
            });
        }
        tasks.extend(
            candidates
                .into_iter()
                .take(count)
                .map(|target_truth_table| RandomTaskRecord {
                    stream_id: stream.stream_id,
                    task_index: 0,
                    target_truth_table,
                    base_mincost: cost,
                    generator_seed,
                }),
        );
    }
    Rng::from_purpose(
        master_seed,
        &format!("random_control/{}/order", stream.stream_id),
    )
    .shuffle(&mut tasks);
    for (index, task) in tasks.iter_mut().enumerate() {
        task.task_index = index;
    }
    Ok(RandomControl {
        stream_id: stream.stream_id,
        construction_note: RANDOM_CONSTRUCTION_NOTE.to_owned(),
        tasks,
    })
}

fn pool_generator_seed(pool_seed: u64, regime: Regime) -> u64 {
    stream_seed(
        pool_seed,
        &format!("benchmark_generation/pool/{}", regime.label()),
    )
}

fn hidden_program_hash(hidden_program: &str) -> String {
    compact_content_hash(&ConfigValue::str(hidden_program))
}

fn verify_hidden_program_audit(
    manifest: &BenchmarkManifest,
    audit: &BenchmarkAudit,
) -> Result<(), BenchmarkError> {
    let public: BTreeMap<(u32, usize), &TaskRecord> = manifest
        .streams
        .iter()
        .flat_map(|stream| stream.tasks.iter())
        .map(|task| ((task.stream_id, task.task_index), task))
        .collect();
    if audit.hidden_programs.len() != public.len() {
        return Err(BenchmarkError::AuditMismatch {
            message: "audit does not have exactly one hidden program per structured task"
                .to_owned(),
        });
    }
    let mut audited = BTreeSet::new();
    for row in &audit.hidden_programs {
        let task = public
            .get(&(row.stream_id, row.task_index))
            .ok_or_else(|| BenchmarkError::AuditMismatch {
                message: "audit names a task absent from the public manifest".to_owned(),
            })?;
        if !audited.insert((row.stream_id, row.task_index))
            || row.target_truth_table != task.target_truth_table
            || row.hidden_program_hash != task.hidden_program_hash
            || hidden_program_hash(&row.hidden_program) != row.hidden_program_hash
        {
            return Err(BenchmarkError::AuditMismatch {
                message: "audit program text, hash, or task binding is inconsistent".to_owned(),
            });
        }
    }
    Ok(())
}

fn write_atomic(path: &Path, payload: &ConfigValue) -> Result<(), BenchmarkError> {
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, canonical_config_serialization(payload) + "\n")?;
    fs::rename(temporary, path)?;
    Ok(())
}

fn set_read_only(path: &Path) -> Result<(), BenchmarkError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o444))?;
    }
    #[cfg(not(unix))]
    {
        let mut permissions = fs::metadata(path)?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(path, permissions)?;
    }
    Ok(())
}

fn manifest_from_content(
    entries: &BTreeMap<String, ConfigValue>,
) -> Result<BenchmarkManifest, BenchmarkError> {
    let config = config_from_value(
        entries
            .get("config")
            .ok_or(BenchmarkError::MalformedField { field: "config" })?,
    )?;
    let bins = bins_from_value(
        entries
            .get("bins")
            .ok_or(BenchmarkError::MalformedField { field: "bins" })?,
    )?;
    let streams = list(entries, "streams")?
        .iter()
        .map(stream_from_value)
        .collect::<Result<Vec<_>, _>>()?;
    let random_controls = list(entries, "random_controls")?
        .iter()
        .map(random_control_from_value)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(BenchmarkManifest {
        master_seed: seed(entries, "master_seed")?,
        base_complexity_hash: string(entries, "base_complexity_hash")?.to_owned(),
        pool_content_hash: string(entries, "pool_content_hash")?.to_owned(),
        bins,
        config,
        streams,
        random_controls,
    })
}

fn config_from_value(value: &ConfigValue) -> Result<BenchmarkConfig, BenchmarkError> {
    let map = value
        .as_map()
        .ok_or(BenchmarkError::MalformedField { field: "config" })?;
    // Absent means curriculum order: every pre-§30.3 manifest omits the field, so
    // it must round-trip to `Regime::ALL` and re-hash to its stored value.
    let regime_order = match map.get("regime_order") {
        None => Regime::ALL,
        Some(value) => parse_regime_order(value)?,
    };
    Ok(BenchmarkConfig {
        stream_count: natural(map, "stream_count")?,
        tasks_per_regime: natural(map, "tasks_per_regime")?,
        checkpoint_size: natural(map, "checkpoint_size")?,
        regime_order,
    })
}

/// Parse a `regime_order` list of labels into a fixed-size array of regimes.
fn parse_regime_order(value: &ConfigValue) -> Result<[Regime; 5], BenchmarkError> {
    let labels = value.as_list().ok_or(BenchmarkError::MalformedField {
        field: "regime_order",
    })?;
    let regimes = labels
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .and_then(Regime::from_label)
                .ok_or(BenchmarkError::MalformedField {
                    field: "regime_order",
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    regimes
        .try_into()
        .map_err(|_| BenchmarkError::MalformedField {
            field: "regime_order",
        })
}

fn bins_from_value(value: &ConfigValue) -> Result<ComplexityBins, BenchmarkError> {
    let rows = value
        .as_list()
        .ok_or(BenchmarkError::MalformedField { field: "bins" })?;
    let mut ranges = Vec::with_capacity(rows.len());
    for row in rows {
        let pair = row
            .as_list()
            .ok_or(BenchmarkError::MalformedField { field: "bins" })?;
        if pair.len() != 2 {
            return Err(BenchmarkError::MalformedField { field: "bins" });
        }
        let low = pair[0].as_int().and_then(|n| u32::try_from(n).ok());
        let high = pair[1].as_int().and_then(|n| u32::try_from(n).ok());
        ranges.push(
            low.zip(high)
                .ok_or(BenchmarkError::MalformedField { field: "bins" })?,
        );
    }
    ComplexityBins::new(ranges).map_err(BenchmarkError::from)
}

fn stream_from_value(value: &ConfigValue) -> Result<StreamManifest, BenchmarkError> {
    let map = value
        .as_map()
        .ok_or(BenchmarkError::MalformedField { field: "stream" })?;
    Ok(StreamManifest {
        stream_id: natural(map, "stream_id")? as u32,
        tasks: list(map, "tasks")?
            .iter()
            .map(task_from_value)
            .collect::<Result<Vec<_>, _>>()?,
    })
}

fn task_from_value(value: &ConfigValue) -> Result<TaskRecord, BenchmarkError> {
    let map = value
        .as_map()
        .ok_or(BenchmarkError::MalformedField { field: "task" })?;
    let truth_table =
        deserialize_truth_table(string(map, "target_truth_table")?).map_err(|_| {
            BenchmarkError::MalformedField {
                field: "target_truth_table",
            }
        })?;
    let regime = Regime::from_label(string(map, "regime")?)
        .ok_or(BenchmarkError::MalformedField { field: "regime" })?;
    Ok(TaskRecord {
        stream_id: natural(map, "stream_id")? as u32,
        task_index: natural(map, "task_index")?,
        target_truth_table: truth_table,
        regime,
        base_mincost: natural(map, "base_mincost")? as u32,
        complexity_bin: natural(map, "complexity_bin")?,
        generator_seed: seed(map, "generator_seed")?,
        hidden_program_hash: string(map, "hidden_program_hash")?.to_owned(),
    })
}

fn random_control_from_value(value: &ConfigValue) -> Result<RandomControl, BenchmarkError> {
    let map = value.as_map().ok_or(BenchmarkError::MalformedField {
        field: "random_control",
    })?;
    Ok(RandomControl {
        stream_id: natural(map, "stream_id")? as u32,
        construction_note: string(map, "construction_note")?.to_owned(),
        tasks: list(map, "tasks")?
            .iter()
            .map(random_task_from_value)
            .collect::<Result<Vec<_>, _>>()?,
    })
}

fn random_task_from_value(value: &ConfigValue) -> Result<RandomTaskRecord, BenchmarkError> {
    let map = value.as_map().ok_or(BenchmarkError::MalformedField {
        field: "random_task",
    })?;
    Ok(RandomTaskRecord {
        stream_id: natural(map, "stream_id")? as u32,
        task_index: natural(map, "task_index")?,
        target_truth_table: deserialize_truth_table(string(map, "target_truth_table")?).map_err(
            |_| BenchmarkError::MalformedField {
                field: "target_truth_table",
            },
        )?,
        base_mincost: natural(map, "base_mincost")? as u32,
        generator_seed: seed(map, "generator_seed")?,
    })
}

fn list<'a>(
    map: &'a BTreeMap<String, ConfigValue>,
    field: &'static str,
) -> Result<&'a [ConfigValue], BenchmarkError> {
    map.get(field)
        .and_then(ConfigValue::as_list)
        .ok_or(BenchmarkError::MalformedField { field })
}

fn string<'a>(
    map: &'a BTreeMap<String, ConfigValue>,
    field: &'static str,
) -> Result<&'a str, BenchmarkError> {
    map.get(field)
        .and_then(ConfigValue::as_str)
        .ok_or(BenchmarkError::MalformedField { field })
}

fn natural(
    map: &BTreeMap<String, ConfigValue>,
    field: &'static str,
) -> Result<usize, BenchmarkError> {
    map.get(field)
        .and_then(ConfigValue::as_int)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or(BenchmarkError::MalformedField { field })
}

/// JSON has only signed integers in [`ConfigValue`]; persist full-width seeds
/// as fixed-width hexadecimal strings so high-bit seeds never wrap negative.
fn seed_to_config(seed: u64) -> ConfigValue {
    ConfigValue::str(format!("{seed:016x}"))
}

fn seed(map: &BTreeMap<String, ConfigValue>, field: &'static str) -> Result<u64, BenchmarkError> {
    u64::from_str_radix(string(map, field)?, 16)
        .map_err(|_| BenchmarkError::MalformedField { field })
}

fn invalid(message: impl Into<String>) -> BenchmarkError {
    BenchmarkError::InvalidManifest {
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_manifest() -> BenchmarkManifest {
        let bins = ComplexityBins::new([(12, 13), (14, 15), (16, 17)]).unwrap();
        let mut tasks = Vec::new();
        for (block, regime) in Regime::ALL.into_iter().enumerate() {
            for offset in 0..TASKS_PER_REGIME {
                tasks.push(TaskRecord {
                    stream_id: 0,
                    task_index: block * TASKS_PER_REGIME + offset,
                    target_truth_table: (block * TASKS_PER_REGIME + offset) as u16,
                    regime,
                    base_mincost: 12 + (offset % 2) as u32,
                    complexity_bin: 0,
                    generator_seed: 7,
                    hidden_program_hash: format!("{offset:064x}"),
                });
            }
        }
        let random_tasks = (0..tasks.len())
            .map(|index| RandomTaskRecord {
                stream_id: 0,
                task_index: index,
                target_truth_table: (1000 + index) as u16,
                base_mincost: 12 + (index % TASKS_PER_REGIME % 2) as u32,
                generator_seed: 9,
            })
            .collect();
        let stream = StreamManifest {
            stream_id: 0,
            tasks,
        };
        let random = RandomControl {
            stream_id: 0,
            construction_note: RANDOM_CONSTRUCTION_NOTE.to_owned(),
            tasks: random_tasks,
        };
        BenchmarkManifest {
            master_seed: 1,
            base_complexity_hash: "a".repeat(64),
            pool_content_hash: "b".repeat(64),
            bins,
            config: BenchmarkConfig {
                stream_count: MIN_MAIN_STREAMS,
                ..BenchmarkConfig::default()
            },
            streams: (0..MIN_MAIN_STREAMS as u32)
                .map(|stream_id| {
                    let mut value = stream.clone();
                    value.stream_id = stream_id;
                    for task in &mut value.tasks {
                        task.stream_id = stream_id;
                    }
                    value
                })
                .collect(),
            random_controls: (0..MIN_MAIN_STREAMS as u32)
                .map(|stream_id| {
                    let mut value = random.clone();
                    value.stream_id = stream_id;
                    for task in &mut value.tasks {
                        task.stream_id = stream_id;
                    }
                    value
                })
                .collect(),
        }
    }

    #[test]
    fn regime_order_must_be_a_permutation_with_p_before_its_return() {
        let swap = |order: [Regime; 5]| BenchmarkConfig {
            regime_order: order,
            ..BenchmarkConfig::default()
        };
        // The one preregistered §30.3 arm: S and T swapped.
        swap([
            Regime::P,
            Regime::T,
            Regime::S,
            Regime::PReturn,
            Regime::Mix,
        ])
        .validate()
        .unwrap();
        // A repeat is not a permutation.
        assert!(
            swap([
                Regime::P,
                Regime::P,
                Regime::S,
                Regime::PReturn,
                Regime::Mix
            ])
            .validate()
            .is_err()
        );
        // P' before P makes "the return of P" meaningless.
        assert!(
            swap([
                Regime::PReturn,
                Regime::S,
                Regime::T,
                Regime::P,
                Regime::Mix
            ])
            .validate()
            .is_err()
        );
    }

    #[test]
    fn curriculum_regime_order_is_omitted_but_a_swap_is_recorded() {
        let curriculum = BenchmarkConfig::default();
        let curriculum_json = canonical_config_serialization(&curriculum.to_config_value());
        // Absent for the curriculum, so every pre-§30.3 manifest keeps its hash.
        assert!(
            !curriculum_json.contains("regime_order"),
            "curriculum order must not appear in the hashed config"
        );
        assert_eq!(
            config_from_value(&curriculum.to_config_value()).unwrap(),
            curriculum
        );

        let swap = BenchmarkConfig {
            regime_order: [
                Regime::P,
                Regime::T,
                Regime::S,
                Regime::PReturn,
                Regime::Mix,
            ],
            ..BenchmarkConfig::default()
        };
        let swap_json = canonical_config_serialization(&swap.to_config_value());
        assert!(swap_json.contains("regime_order"));
        assert_ne!(curriculum_json, swap_json);
        assert_eq!(config_from_value(&swap.to_config_value()).unwrap(), swap);
    }

    #[test]
    fn public_manifest_round_trips_without_hidden_programs() {
        let manifest = fixture_manifest();
        manifest.validate().unwrap();
        let payload = manifest.to_config_value();
        let serialized = canonical_config_serialization(&payload);
        assert!(!serialized.contains("hidden_program\""));
        let path = std::env::temp_dir().join(format!("aud-manifest-{}", std::process::id()));
        fs::write(&path, serialized).unwrap();
        assert_eq!(load_benchmark_manifest(&path).unwrap(), manifest);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn manifest_hash_changes_when_a_target_changes() {
        let first = fixture_manifest();
        let mut second = first.clone();
        second.streams[0].tasks[0].target_truth_table ^= 1;
        assert_ne!(first.manifest_hash(), second.manifest_hash());
    }

    #[test]
    fn random_control_must_match_the_exact_structured_histogram() {
        let mut manifest = fixture_manifest();
        manifest.random_controls[0].tasks[0].base_mincost = 17;
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn generation_is_byte_identical_and_cost_matched() {
        use crate::pool::{MIN_OVERSAMPLE_FACTOR, PoolConfig};

        let mincost: Vec<u32> = (0..=u16::MAX).map(|tt| 7 + u32::from(tt % 3)).collect();
        let bins = ComplexityBins::new([(7, 7), (8, 8), (9, 9)]).unwrap();
        let pool = TaskPool::generate(
            42,
            &bins,
            &mincost,
            PoolConfig {
                per_bin_per_stream: 4,
                oversample_factor: MIN_OVERSAMPLE_FACTOR,
                max_draws_per_regime: 500_000,
                inspection_sample_size: 0,
            },
        )
        .unwrap();
        let mut audit = pool.audit();
        audit.record_inspection("test", "synthetic fixture");
        let tables = BaseComplexityTables {
            mincost,
            discovery_rank: Vec::new(),
            representative: Vec::new(),
            logical_candidate_count: 0,
            max_language_cost: 9,
            enumeration_hash: "test".to_owned(),
            wall_clock_seconds: 0.0,
            peak_memory_bytes: None,
        };
        let first =
            BenchmarkBundle::generate(99, &pool, &audit, &tables, BenchmarkConfig::default())
                .unwrap();
        let second =
            BenchmarkBundle::generate(99, &pool, &audit, &tables, BenchmarkConfig::default())
                .unwrap();
        assert_eq!(first, second);
        assert_eq!(first.manifest.checkpoint_count(), 20);
        assert_eq!(first.manifest.tasks_per_stream(), 500);
        assert_eq!(first.manifest.streams[0].tasks.len(), 500);
        assert_eq!(first.manifest.random_controls[0].tasks.len(), 500);

        let directory = std::env::temp_dir().join(format!("aud-benchmark-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        let paths = write_benchmark_artifacts(&first, &directory).unwrap();
        assert_eq!(
            load_benchmark_manifest(&paths.manifest_path).unwrap(),
            first.manifest
        );
        assert!(write_benchmark_artifacts(&first, &directory).is_err());
        let _ = fs::remove_dir_all(directory);
    }
}
