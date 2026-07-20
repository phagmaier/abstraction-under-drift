//! Exact, persistent base-DSL complexity tables (implementation checklist §8).
//!
//! This module runs the canonical reference enumerator with *only* the three
//! base primitives until every four-input Boolean function has a retained first
//! representative.  It deliberately does not introduce an optimized enumeration
//! path: the reference enumerator remains the executable definition of exact
//! base complexity.
//!
//! The saved JSON document is canonical and content-addressed.  It is written
//! atomically and then made read-only, so later benchmark and policy runs can
//! load rather than regenerate or mutate the baseline.
//!
//! # Audit histogram
//!
//! The Python implementation rendered the minimal-cost histogram with
//! matplotlib.  Pulling a plotting stack into this crate for one audit-only
//! figure is not worth it, so [`write_base_complexity_artifacts`] emits the same
//! chart as a hand-written SVG ([`HISTOGRAM_FILENAME`]).  It is a companion
//! artifact either way: nothing reads it back, and it is not part of
//! [`BaseComplexityTables::content_hash`].

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::ast::{Library, evaluate_truth_table, parse, to_text};
use crate::enumerator::{
    EnumerationResult, EnumeratorInputs, StopStatus, TOTAL_TARGET_SEMANTICS, enumerate_core,
    enumerate_programs,
};
use crate::errors::MincostError;
use crate::operators::PRIMITIVE_OPERATORS;
use crate::pricing::peak_memory_bytes;
use crate::schemas::{
    ConfigValue, DSL_VERSION, ENUMERATION_ORDER_VERSION, canonical_compact_json,
    compact_content_hash, git_commit_hash, parse_json,
};
use crate::semantics::TruthTable;

/// Schema for the immutable exact-base-complexity artifact.
pub const BASE_COMPLEXITY_SCHEMA_VERSION: &str = "1.0.0";

/// Default location of the generated baseline, relative to the repository root.
pub const DEFAULT_ARTIFACT_DIRECTORY: &str = "benchmarks/base_complexity";
pub const ARTIFACT_FILENAME: &str = "base_complexity.json";
pub const HISTOGRAM_FILENAME: &str = "base_mincost_histogram.svg";
pub const AUDIT_REPORT_FILENAME: &str = "base_complexity_audit.json";

/// Permission bits applied to a written artifact: read-only for everyone.
#[cfg(unix)]
const READ_ONLY_MODE: u32 = 0o444;

// ---------------------------------------------------------------------------
// 8.1  Tables
// ---------------------------------------------------------------------------

/// All exact base-language tables, indexed directly by truth table 0..65535.
#[derive(Debug, Clone, PartialEq)]
pub struct BaseComplexityTables {
    pub mincost: Vec<u32>,
    pub discovery_rank: Vec<u32>,
    pub representative: Vec<String>,
    pub logical_candidate_count: u64,
    pub max_language_cost: u32,
    pub enumeration_hash: String,
    pub wall_clock_seconds: f64,
    pub peak_memory_bytes: Option<u64>,
}

impl BaseComplexityTables {
    /// Hash only the three required tables and their enumeration identity.
    ///
    /// Timing and memory are excluded by construction: two runs of the same code
    /// on different machines must agree on this hash.
    pub fn content_hash(&self) -> String {
        compact_content_hash(&self.content())
    }

    /// The hashed, persisted subset of the tables, as canonical JSON values.
    pub fn content(&self) -> ConfigValue {
        ConfigValue::map([
            (
                "base_discovery_rank",
                ConfigValue::ints(self.discovery_rank.iter().map(|&r| i64::from(r))),
            ),
            (
                "base_mincost",
                ConfigValue::ints(self.mincost.iter().map(|&c| i64::from(c))),
            ),
            (
                "base_representative",
                ConfigValue::List(
                    self.representative
                        .iter()
                        .map(ConfigValue::str)
                        .collect::<Vec<_>>(),
                ),
            ),
            ("enumeration_hash", ConfigValue::str(&self.enumeration_hash)),
            (
                "logical_candidate_count",
                ConfigValue::Int(self.logical_candidate_count as i64),
            ),
            (
                "max_language_cost",
                ConfigValue::Int(i64::from(self.max_language_cost)),
            ),
        ])
    }

    /// Materialize direct-index tables from a complete reference result.
    pub fn from_enumeration(
        result: &EnumerationResult,
        wall_clock_seconds: f64,
        peak_memory_bytes: Option<u64>,
    ) -> Result<Self, MincostError> {
        require_complete_base_result(result)?;
        let mut mincost = Vec::with_capacity(TOTAL_TARGET_SEMANTICS);
        let mut discovery_rank = Vec::with_capacity(TOTAL_TARGET_SEMANTICS);
        let mut representative = Vec::with_capacity(TOTAL_TARGET_SEMANTICS);
        for tt in 0..TOTAL_TARGET_SEMANTICS {
            let tt = tt as TruthTable;
            // `require_complete_base_result` has already established that every
            // one of the 65,536 semantics was retained, so these cannot miss.
            let rep = result
                .representatives
                .get(&tt)
                .ok_or(MincostError::MissingEntry {
                    truth_table: u32::from(tt),
                })?;
            mincost.push(rep.language_cost);
            discovery_rank.push(rep.discovery_rank);
            representative.push(to_text(&rep.ast));
        }
        let max_language_cost = mincost.iter().copied().max().unwrap_or(0);
        Ok(Self {
            mincost,
            discovery_rank,
            representative,
            logical_candidate_count: result.logical_candidate_rank,
            max_language_cost,
            enumeration_hash: result.discovery_table_hash.clone(),
            wall_clock_seconds,
            peak_memory_bytes,
        })
    }
}

// ---------------------------------------------------------------------------
// 8.2  Audit
// ---------------------------------------------------------------------------

/// One inspected representative, recorded per selected cost level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepresentativeSample {
    pub truth_table: String,
    pub discovery_rank: u32,
    pub program: String,
}

/// Non-binding inspection data for selecting later difficulty bins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseComplexityAudit {
    pub functions_by_cost: BTreeMap<u32, usize>,
    pub sparse_costs: Vec<u32>,
    pub dense_costs: Vec<u32>,
    pub provisional_contiguous_ranges: BTreeMap<String, (u32, u32)>,
    pub representative_samples: BTreeMap<u32, RepresentativeSample>,
    pub all_entries_populated: bool,
    pub representatives_semantically_valid: bool,
    pub recomputed_sample_truth_tables: Vec<TruthTable>,
}

/// Locations of immutable base tables and their audit histogram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseComplexityArtifactPaths {
    pub table_path: PathBuf,
    pub histogram_path: PathBuf,
}

// ---------------------------------------------------------------------------
// 8.3  Generation
// ---------------------------------------------------------------------------

/// Enumerate the complete base DSL and audit the resulting exact tables.
///
/// The budget is [`u64::MAX`] and is intentionally unrelated to any later task
/// budget: the reference enumerator exits only when all 65,536 target semantics
/// are found.
pub fn compute_base_complexity(
    recompute_sample_size: usize,
) -> Result<(BaseComplexityTables, BaseComplexityAudit), MincostError> {
    let start = Instant::now();
    let result = enumerate_core(PRIMITIVE_OPERATORS.to_vec(), u64::MAX)?;
    let elapsed = start.elapsed().as_secs_f64();
    let tables = BaseComplexityTables::from_enumeration(&result, elapsed, peak_memory_bytes())?;
    let audit = audit_base_complexity(&tables, recompute_sample_size)?;
    Ok((tables, audit))
}

/// Validate all representatives and describe, but do not freeze, cost ranges.
pub fn audit_base_complexity(
    tables: &BaseComplexityTables,
    recompute_sample_size: usize,
) -> Result<BaseComplexityAudit, MincostError> {
    verify_base_complexity_tables(tables)?;

    let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
    for &cost in &tables.mincost {
        *counts.entry(cost).or_default() += 1;
    }
    let minimum = counts.values().copied().min().unwrap_or(0);
    let maximum = counts.values().copied().max().unwrap_or(0);
    let costs: Vec<u32> = counts.keys().copied().collect();

    Ok(BaseComplexityAudit {
        sparse_costs: counts
            .iter()
            .filter(|&(_, &count)| count == minimum)
            .map(|(&cost, _)| cost)
            .collect(),
        dense_costs: counts
            .iter()
            .filter(|&(_, &count)| count == maximum)
            .map(|(&cost, _)| cost)
            .collect(),
        provisional_contiguous_ranges: provisional_ranges(&costs),
        representative_samples: representative_samples(tables, &counts),
        functions_by_cost: counts,
        all_entries_populated: true,
        representatives_semantically_valid: true,
        recomputed_sample_truth_tables: recompute_sample(tables, recompute_sample_size)?,
    })
}

/// Fail if a table is incomplete, malformed, or has a wrong representative.
pub fn verify_base_complexity_tables(tables: &BaseComplexityTables) -> Result<(), MincostError> {
    let expected = TOTAL_TARGET_SEMANTICS;
    if tables.mincost.len() != expected
        || tables.discovery_rank.len() != expected
        || tables.representative.len() != expected
    {
        return Err(MincostError::TableLengthMismatch { expected });
    }
    if tables.logical_candidate_count < expected as u64 {
        return Err(MincostError::LogicalCandidateCountTooLow);
    }
    if Some(tables.max_language_cost) != tables.mincost.iter().copied().max() {
        return Err(MincostError::MaxLanguageCostMismatch);
    }

    let empty = Library::new();
    for tt in 0..expected {
        let cost = tables.mincost[tt];
        let rank = tables.discovery_rank[tt];
        let text = &tables.representative[tt];
        if cost < 1 || rank < 1 || text.is_empty() {
            return Err(MincostError::MissingEntry {
                truth_table: tt as u32,
            });
        }
        if evaluate_truth_table(&parse(text)?, &empty, &[])? != tt as TruthTable {
            return Err(MincostError::RepresentativeMismatch {
                truth_table: tt as u32,
            });
        }
    }
    Ok(())
}

/// Freshly re-enumerate a deterministic sample and compare exact entries.
///
/// Each target-specific run starts from an empty enumerator.  This is purposely
/// expensive and is an audit, not a shortcut that reuses stored state.
pub fn recompute_sample(
    tables: &BaseComplexityTables,
    sample_size: usize,
) -> Result<Vec<TruthTable>, MincostError> {
    if sample_size == 0 {
        return Ok(Vec::new());
    }
    let sample_size = sample_size.min(TOTAL_TARGET_SEMANTICS);

    // Keep a fresh-generation audit fast enough to run routinely: evenly spaced
    // entries from the first 10,000 logical candidates exercise multiple cost
    // levels without requiring a second near-complete enumeration per target.
    let mut early: Vec<usize> = (0..TOTAL_TARGET_SEMANTICS).collect();
    early.sort_by_key(|&tt| tables.discovery_rank[tt]);
    early.truncate(10_000);

    let denominator = (sample_size - 1).max(1);
    let mut targets: Vec<TruthTable> = (0..sample_size)
        .map(|index| early[(index * (early.len() - 1)) / denominator] as TruthTable)
        .collect();
    targets.sort_unstable();
    targets.dedup();

    for &tt in &targets {
        let inputs = EnumeratorInputs::new(PRIMITIVE_OPERATORS.to_vec(), u64::MAX)
            .with_target_truth_table(tt);
        let result = enumerate_programs(inputs)?;
        if result.status != StopStatus::TargetFound {
            return Err(MincostError::AuditTargetNotFound {
                truth_table: u32::from(tt),
            });
        }
        let rep = result
            .representatives
            .get(&tt)
            .ok_or(MincostError::AuditTargetNotFound {
                truth_table: u32::from(tt),
            })?;
        let index = tt as usize;
        if rep.language_cost != tables.mincost[index]
            || rep.discovery_rank != tables.discovery_rank[index]
            || to_text(&rep.ast) != tables.representative[index]
        {
            return Err(MincostError::AuditDisagreement {
                truth_table: u32::from(tt),
            });
        }
    }
    Ok(targets)
}

/// Run the full computation twice and return its shared table-content hash.
pub fn verify_repeated_generation(recompute_sample_size: usize) -> Result<String, MincostError> {
    let (first, _) = compute_base_complexity(recompute_sample_size)?;
    let (second, _) = compute_base_complexity(recompute_sample_size)?;
    if first.content_hash() != second.content_hash() {
        return Err(MincostError::RepeatedGenerationMismatch);
    }
    Ok(first.content_hash())
}

// ---------------------------------------------------------------------------
// 8.4  Persistence
// ---------------------------------------------------------------------------

/// Persist hash-checked tables and audit plot, then make both files read-only.
///
/// Existing artifacts are never overwritten: callers must explicitly inspect and
/// compare them rather than silently changing the experimental baseline.
pub fn write_base_complexity_artifacts(
    tables: &BaseComplexityTables,
    audit: &BaseComplexityAudit,
    output_directory: &Path,
) -> Result<BaseComplexityArtifactPaths, MincostError> {
    verify_base_complexity_tables(tables)?;
    fs::create_dir_all(output_directory)?;
    let table_path = output_directory.join(ARTIFACT_FILENAME);
    let histogram_path = output_directory.join(HISTOGRAM_FILENAME);
    if table_path.exists() || histogram_path.exists() {
        return Err(MincostError::ArtifactExists {
            path: output_directory.display().to_string(),
        });
    }

    let payload = ConfigValue::map([
        (
            "artifact_schema_version",
            ConfigValue::str(BASE_COMPLEXITY_SCHEMA_VERSION),
        ),
        ("audit", audit_to_config(audit)),
        ("base_dsl_version", ConfigValue::str(DSL_VERSION)),
        ("content_hash", ConfigValue::str(tables.content_hash())),
        (
            "enumeration_order_version",
            ConfigValue::str(ENUMERATION_ORDER_VERSION),
        ),
        (
            "generating_commit_hash",
            ConfigValue::str(git_commit_hash()),
        ),
        (
            "measurement",
            ConfigValue::map([
                (
                    "logical_candidate_count",
                    ConfigValue::Int(tables.logical_candidate_count as i64),
                ),
                (
                    "max_language_cost",
                    ConfigValue::Int(i64::from(tables.max_language_cost)),
                ),
                (
                    "peak_memory_bytes",
                    match tables.peak_memory_bytes {
                        Some(bytes) => ConfigValue::Int(bytes as i64),
                        None => ConfigValue::Null,
                    },
                ),
                (
                    "wall_clock_seconds",
                    ConfigValue::Float(tables.wall_clock_seconds),
                ),
            ]),
        ),
        ("tables", tables.content()),
    ]);

    let write = || -> Result<(), MincostError> {
        write_atomic(&table_path, &payload)?;
        write_histogram(&audit.functions_by_cost, &histogram_path)?;
        set_read_only(&table_path)?;
        set_read_only(&histogram_path)?;
        Ok(())
    };
    if let Err(error) = write() {
        // A half-written pair is worse than none: leave the directory clean.
        let _ = fs::remove_file(temporary_path(&table_path));
        let _ = fs::remove_file(&table_path);
        let _ = fs::remove_file(&histogram_path);
        return Err(error);
    }
    Ok(BaseComplexityArtifactPaths {
        table_path,
        histogram_path,
    })
}

/// Persist a separately rerunnable read-only audit linked to table content.
pub fn write_base_complexity_audit_report(
    tables: &BaseComplexityTables,
    audit: &BaseComplexityAudit,
    output_directory: &Path,
) -> Result<PathBuf, MincostError> {
    let report_path = output_directory.join(AUDIT_REPORT_FILENAME);
    if report_path.exists() {
        return Err(MincostError::ArtifactExists {
            path: report_path.display().to_string(),
        });
    }
    let payload = ConfigValue::map([
        (
            "artifact_schema_version",
            ConfigValue::str(BASE_COMPLEXITY_SCHEMA_VERSION),
        ),
        ("audit", audit_to_config(audit)),
        ("base_dsl_version", ConfigValue::str(DSL_VERSION)),
        (
            "base_table_content_hash",
            ConfigValue::str(tables.content_hash()),
        ),
        (
            "enumeration_order_version",
            ConfigValue::str(ENUMERATION_ORDER_VERSION),
        ),
    ]);

    let write = || -> Result<(), MincostError> {
        write_atomic(&report_path, &payload)?;
        set_read_only(&report_path)
    };
    if let Err(error) = write() {
        let _ = fs::remove_file(temporary_path(&report_path));
        let _ = fs::remove_file(&report_path);
        return Err(error);
    }
    Ok(report_path)
}

/// Load and validate a persisted exact-base artifact without mutating it.
pub fn load_base_complexity_artifact(path: &Path) -> Result<BaseComplexityTables, MincostError> {
    let payload = parse_json(&fs::read_to_string(path)?)?;
    let payload = payload.as_map().ok_or(MincostError::MissingTables)?;

    if payload
        .get("artifact_schema_version")
        .and_then(|v| v.as_str())
        != Some(BASE_COMPLEXITY_SCHEMA_VERSION)
    {
        return Err(MincostError::UnsupportedSchema);
    }
    if payload.get("base_dsl_version").and_then(|v| v.as_str()) != Some(DSL_VERSION) {
        return Err(MincostError::DslVersionMismatch);
    }
    if payload
        .get("enumeration_order_version")
        .and_then(|v| v.as_str())
        != Some(ENUMERATION_ORDER_VERSION)
    {
        return Err(MincostError::OrderVersionMismatch);
    }

    let content = payload.get("tables").ok_or(MincostError::MissingTables)?;
    if content.as_map().is_none() {
        return Err(MincostError::MissingTables);
    }
    // Re-serializing the parsed document reproduces the exact bytes that were
    // hashed at write time, because `parse_json` sorts keys and preserves
    // integers as integers.
    if payload.get("content_hash").and_then(|v| v.as_str()) != Some(&compact_content_hash(content))
    {
        return Err(MincostError::ContentHashMismatch);
    }

    let measurement = payload.get("measurement").and_then(|v| v.as_map()).ok_or(
        MincostError::MalformedField {
            field: "measurement",
        },
    )?;
    let tables = BaseComplexityTables {
        mincost: u32_list(content, "base_mincost")?,
        discovery_rank: u32_list(content, "base_discovery_rank")?,
        representative: string_list(content, "base_representative")?,
        logical_candidate_count: int_field(content, "logical_candidate_count")? as u64,
        max_language_cost: int_field(content, "max_language_cost")? as u32,
        enumeration_hash: content
            .as_map()
            .and_then(|m| m.get("enumeration_hash"))
            .and_then(|v| v.as_str())
            .ok_or(MincostError::MalformedField {
                field: "enumeration_hash",
            })?
            .to_owned(),
        wall_clock_seconds: measurement
            .get("wall_clock_seconds")
            .and_then(|v| v.as_f64())
            .ok_or(MincostError::MalformedField {
                field: "wall_clock_seconds",
            })?,
        peak_memory_bytes: match measurement.get("peak_memory_bytes") {
            Some(ConfigValue::Null) | None => None,
            Some(value) => Some(value.as_int().ok_or(MincostError::MalformedField {
                field: "peak_memory_bytes",
            })? as u64),
        },
    };
    verify_base_complexity_tables(&tables)?;
    Ok(tables)
}

// ---------------------------------------------------------------------------
// 8.5  Command line
// ---------------------------------------------------------------------------

/// Parsed arguments for [`run_cli`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliOptions {
    pub output_directory: PathBuf,
    pub sample_size: usize,
    /// Run the full generation twice before persisting anything.
    pub verify_repeat: bool,
}

impl Default for CliOptions {
    fn default() -> Self {
        Self {
            output_directory: PathBuf::from(DEFAULT_ARTIFACT_DIRECTORY),
            sample_size: 3,
            verify_repeat: false,
        }
    }
}

impl CliOptions {
    /// Parse `--output-directory`, `--sample-size`, and `--verify-repeat`.
    ///
    /// `arguments` excludes the program name.  An unrecognized flag or a
    /// malformed value returns the usage string as an `Err`.
    pub fn parse<I: IntoIterator<Item = String>>(arguments: I) -> Result<Self, String> {
        let mut options = Self::default();
        let mut arguments = arguments.into_iter();
        while let Some(argument) = arguments.next() {
            let mut value = || {
                arguments
                    .next()
                    .ok_or_else(|| format!("{argument} requires a value"))
            };
            match argument.as_str() {
                "--output-directory" => options.output_directory = PathBuf::from(value()?),
                "--sample-size" => {
                    options.sample_size = value()?
                        .parse()
                        .map_err(|_| "--sample-size must be a non-negative integer".to_owned())?;
                }
                "--verify-repeat" => options.verify_repeat = true,
                other => return Err(format!("unrecognized argument: {other}\n{USAGE}")),
            }
        }
        Ok(options)
    }
}

/// Usage text for the base-complexity generator.
pub const USAGE: &str = "\
usage: mincost [--output-directory DIR] [--sample-size N] [--verify-repeat]

Generate the immutable exact base-complexity tables.";

/// Generate immutable base tables from the command line.
///
/// Progress lines go to stdout, matching the Python entry point.
pub fn run_cli(options: &CliOptions) -> Result<BaseComplexityArtifactPaths, MincostError> {
    if options.verify_repeat {
        println!(
            "Repeated-generation content hash: {}",
            verify_repeated_generation(0)?
        );
    }
    let (tables, audit) = compute_base_complexity(options.sample_size)?;
    let paths = write_base_complexity_artifacts(&tables, &audit, &options.output_directory)?;
    let audit_path =
        write_base_complexity_audit_report(&tables, &audit, &options.output_directory)?;
    println!(
        "Wrote read-only exact base tables: {}",
        paths.table_path.display()
    );
    println!(
        "Wrote read-only base-complexity audit: {}",
        audit_path.display()
    );
    println!(
        "Wrote minimal-cost histogram: {}",
        paths.histogram_path.display()
    );
    println!("Content hash: {}", tables.content_hash());
    println!("Logical candidates: {}", tables.logical_candidate_count);
    println!("Maximum language cost: {}", tables.max_language_cost);
    println!("Wall-clock seconds: {:.3}", tables.wall_clock_seconds);
    match tables.peak_memory_bytes {
        Some(bytes) => println!("Peak memory bytes: {bytes}"),
        None => println!("Peak memory bytes: None"),
    }
    Ok(paths)
}

// ---------------------------------------------------------------------------
// 8.6  Internal helpers
// ---------------------------------------------------------------------------

fn require_complete_base_result(result: &EnumerationResult) -> Result<(), MincostError> {
    if result.status != StopStatus::FullSemanticCoverage {
        return Err(MincostError::IncompleteCoverage {
            status: result.status.to_string(),
        });
    }
    if result.retained_count() != TOTAL_TARGET_SEMANTICS {
        return Err(MincostError::RetainedCountMismatch {
            retained: result.retained_count(),
            expected: TOTAL_TARGET_SEMANTICS,
        });
    }
    if result.enumeration_order_version != ENUMERATION_ORDER_VERSION {
        return Err(MincostError::EnumerationOrderVersionMismatch {
            expected: ENUMERATION_ORDER_VERSION.to_owned(),
            got: result.enumeration_order_version.clone(),
        });
    }
    Ok(())
}

/// Divide observed contiguous costs into exploratory thirds; this freezes no bins.
fn provisional_ranges(costs: &[u32]) -> BTreeMap<String, (u32, u32)> {
    let mut ranges = BTreeMap::new();
    if costs.is_empty() {
        return ranges;
    }
    for (index, name) in ["easy", "middle", "hard"].into_iter().enumerate() {
        let start = (index * costs.len()) / 3;
        let end = ((index + 1) * costs.len()) / 3;
        // Python indexed `costs[end - 1]`, which wraps to the last element when
        // `end` is 0 — reachable only with fewer than three distinct costs.
        let last = if end == 0 { costs.len() - 1 } else { end - 1 };
        ranges.insert(name.to_owned(), (costs[start], costs[last]));
    }
    ranges
}

fn representative_samples(
    tables: &BaseComplexityTables,
    counts: &BTreeMap<u32, usize>,
) -> BTreeMap<u32, RepresentativeSample> {
    let costs: Vec<u32> = counts.keys().copied().collect();
    let mut samples = BTreeMap::new();
    if costs.is_empty() {
        return samples;
    }
    // Cheapest, median, and most expensive observed cost; a `BTreeMap` collapses
    // the duplicates the Python `set` did.
    let selected = [costs[0], costs[costs.len() / 2], costs[costs.len() - 1]];
    for cost in selected {
        let Some(tt) = tables.mincost.iter().position(|&actual| actual == cost) else {
            continue;
        };
        samples.insert(
            cost,
            RepresentativeSample {
                truth_table: format!("0x{tt:04X}"),
                discovery_rank: tables.discovery_rank[tt],
                program: tables.representative[tt].clone(),
            },
        );
    }
    samples
}

fn audit_to_config(audit: &BaseComplexityAudit) -> ConfigValue {
    ConfigValue::map([
        (
            "all_entries_populated",
            ConfigValue::Bool(audit.all_entries_populated),
        ),
        (
            "dense_costs",
            ConfigValue::ints(audit.dense_costs.iter().map(|&c| i64::from(c))),
        ),
        (
            "functions_by_cost",
            ConfigValue::map(
                audit
                    .functions_by_cost
                    .iter()
                    .map(|(cost, &count)| (cost.to_string(), ConfigValue::Int(count as i64))),
            ),
        ),
        (
            "provisional_contiguous_ranges",
            ConfigValue::map(audit.provisional_contiguous_ranges.iter().map(
                |(name, &(low, high))| {
                    (
                        name.clone(),
                        ConfigValue::ints([i64::from(low), i64::from(high)]),
                    )
                },
            )),
        ),
        (
            "recomputed_sample_truth_tables",
            ConfigValue::List(
                audit
                    .recomputed_sample_truth_tables
                    .iter()
                    .map(|tt| ConfigValue::Str(format!("0x{tt:04X}")))
                    .collect(),
            ),
        ),
        (
            "representative_samples",
            ConfigValue::map(audit.representative_samples.iter().map(|(cost, sample)| {
                (
                    cost.to_string(),
                    ConfigValue::map([
                        (
                            "discovery_rank",
                            ConfigValue::Int(i64::from(sample.discovery_rank)),
                        ),
                        ("program", ConfigValue::str(&sample.program)),
                        ("truth_table", ConfigValue::str(&sample.truth_table)),
                    ]),
                )
            })),
        ),
        (
            "representatives_semantically_valid",
            ConfigValue::Bool(audit.representatives_semantically_valid),
        ),
        (
            "sparse_costs",
            ConfigValue::ints(audit.sparse_costs.iter().map(|&c| i64::from(c))),
        ),
    ])
}

fn temporary_path(path: &Path) -> PathBuf {
    path.with_extension("json.tmp")
}

fn write_atomic(path: &Path, payload: &ConfigValue) -> Result<(), MincostError> {
    let temporary = temporary_path(path);
    fs::write(&temporary, canonical_compact_json(payload) + "\n")?;
    fs::rename(&temporary, path)?;
    Ok(())
}

fn set_read_only(path: &Path) -> Result<(), MincostError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(READ_ONLY_MODE))?;
    }
    #[cfg(not(unix))]
    {
        let mut permissions = fs::metadata(path)?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(path, permissions)?;
    }
    Ok(())
}

/// Write the audit-only minimal-cost histogram after a successful table write.
fn write_histogram(counts: &BTreeMap<u32, usize>, path: &Path) -> Result<(), MincostError> {
    const WIDTH: f64 = 800.0;
    const HEIGHT: f64 = 450.0;
    const PAD_LEFT: f64 = 70.0;
    const PAD_BOTTOM: f64 = 50.0;
    const PAD_TOP: f64 = 40.0;
    const PAD_RIGHT: f64 = 20.0;
    const BAR_COLOR: &str = "#4C78A8";

    let plot_width = WIDTH - PAD_LEFT - PAD_RIGHT;
    let plot_height = HEIGHT - PAD_TOP - PAD_BOTTOM;
    let tallest = counts.values().copied().max().unwrap_or(1).max(1) as f64;
    let slot = if counts.is_empty() {
        plot_width
    } else {
        plot_width / counts.len() as f64
    };

    let mut svg = String::new();
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{HEIGHT}" \
viewBox="0 0 {WIDTH} {HEIGHT}" font-family="sans-serif" font-size="12">"#
    );
    svg.push_str(r#"<rect width="100%" height="100%" fill="white"/>"#);
    let _ = write!(
        svg,
        r#"<text x="{}" y="24" text-anchor="middle" font-size="15">Four-input Boolean functions by exact base minimal cost</text>"#,
        WIDTH / 2.0
    );

    for (index, (&cost, &count)) in counts.iter().enumerate() {
        let height = (count as f64 / tallest) * plot_height;
        let x = PAD_LEFT + index as f64 * slot + slot * 0.1;
        let width = slot * 0.8;
        let y = PAD_TOP + plot_height - height;
        let _ = write!(
            svg,
            r#"<rect x="{x:.2}" y="{y:.2}" width="{width:.2}" height="{height:.2}" fill="{BAR_COLOR}"/>"#
        );
        let _ = write!(
            svg,
            r#"<text x="{:.2}" y="{:.2}" text-anchor="middle">{cost}</text>"#,
            x + width / 2.0,
            HEIGHT - PAD_BOTTOM + 16.0
        );
    }

    // Axes plus the single y tick that gives the bars a scale.
    let _ = write!(
        svg,
        r#"<line x1="{PAD_LEFT}" y1="{0}" x2="{1}" y2="{0}" stroke="black"/>"#,
        PAD_TOP + plot_height,
        WIDTH - PAD_RIGHT
    );
    let _ = write!(
        svg,
        r#"<line x1="{PAD_LEFT}" y1="{PAD_TOP}" x2="{PAD_LEFT}" y2="{0}" stroke="black"/>"#,
        PAD_TOP + plot_height
    );
    let _ = write!(
        svg,
        r#"<text x="{:.2}" y="{PAD_TOP}" text-anchor="end">{}</text>"#,
        PAD_LEFT - 6.0,
        tallest as u64
    );
    let _ = write!(
        svg,
        r#"<text x="{:.2}" y="{:.2}" text-anchor="middle">Exact base-language cost</text>"#,
        WIDTH / 2.0,
        HEIGHT - 12.0
    );
    let _ = write!(
        svg,
        r#"<text x="16" y="{:.2}" text-anchor="middle" transform="rotate(-90 16 {:.2})">Number of truth tables</text>"#,
        HEIGHT / 2.0,
        HEIGHT / 2.0
    );
    svg.push_str("</svg>\n");

    fs::write(path, svg)?;
    Ok(())
}

fn table_field<'a>(
    content: &'a ConfigValue,
    field: &'static str,
) -> Result<&'a ConfigValue, MincostError> {
    content
        .as_map()
        .and_then(|map| map.get(field))
        .ok_or(MincostError::MalformedField { field })
}

fn int_field(content: &ConfigValue, field: &'static str) -> Result<i64, MincostError> {
    table_field(content, field)?
        .as_int()
        .ok_or(MincostError::MalformedField { field })
}

fn u32_list(content: &ConfigValue, field: &'static str) -> Result<Vec<u32>, MincostError> {
    table_field(content, field)?
        .as_list()
        .ok_or(MincostError::MalformedField { field })?
        .iter()
        .map(|value| {
            value
                .as_int()
                .and_then(|i| u32::try_from(i).ok())
                .ok_or(MincostError::MalformedField { field })
        })
        .collect()
}

fn string_list(content: &ConfigValue, field: &'static str) -> Result<Vec<String>, MincostError> {
    table_field(content, field)?
        .as_list()
        .ok_or(MincostError::MalformedField { field })?
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or(MincostError::MalformedField { field })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in table with the right shape but a trivial, cheap content.
    ///
    /// Building one from a real enumeration takes minutes; these tests exercise
    /// the validation and persistence layers, which do not care that the
    /// programs are the true minimal ones.
    fn stub_tables() -> BaseComplexityTables {
        let mut mincost = Vec::with_capacity(TOTAL_TARGET_SEMANTICS);
        let mut discovery_rank = Vec::with_capacity(TOTAL_TARGET_SEMANTICS);
        let mut representative = Vec::with_capacity(TOTAL_TARGET_SEMANTICS);
        for tt in 0..TOTAL_TARGET_SEMANTICS {
            mincost.push(1 + (tt % 3) as u32);
            discovery_rank.push(tt as u32 + 1);
            representative.push(constant_program(tt as TruthTable));
        }
        BaseComplexityTables {
            mincost,
            discovery_rank,
            representative,
            logical_candidate_count: TOTAL_TARGET_SEMANTICS as u64,
            max_language_cost: 3,
            enumeration_hash: "0".repeat(64),
            wall_clock_seconds: 1.5,
            peak_memory_bytes: Some(1024),
        }
    }

    /// A program text evaluating to exactly `tt`, built as an OR over the
    /// minterms `tt` sets. `0x0000` has no minterms, so it gets `AND(x0,NOT(x0))`.
    fn constant_program(tt: TruthTable) -> String {
        let minterms: Vec<String> = (0..16)
            .filter(|bit| tt >> bit & 1 == 1)
            .map(|index| {
                let literals: Vec<String> = (0..4)
                    // `x0` is the most significant bit of the assignment index.
                    .map(|v| {
                        if index >> (3 - v) & 1 == 1 {
                            format!("x{v}")
                        } else {
                            format!("NOT(x{v})")
                        }
                    })
                    .collect();
                literals
                    .into_iter()
                    .reduce(|a, b| format!("AND({a},{b})"))
                    .unwrap()
            })
            .collect();
        minterms
            .into_iter()
            .reduce(|a, b| format!("OR({a},{b})"))
            .unwrap_or_else(|| "AND(x0,NOT(x0))".to_owned())
    }

    #[test]
    fn verification_accepts_well_formed_tables() {
        verify_base_complexity_tables(&stub_tables()).unwrap();
    }

    #[test]
    fn verification_rejects_a_short_table() {
        let mut tables = stub_tables();
        tables.mincost.pop();
        assert!(matches!(
            verify_base_complexity_tables(&tables),
            Err(MincostError::TableLengthMismatch { .. })
        ));
    }

    #[test]
    fn verification_rejects_a_representative_with_the_wrong_semantics() {
        let mut tables = stub_tables();
        tables.representative[7] = "x0".to_owned();
        assert!(matches!(
            verify_base_complexity_tables(&tables),
            Err(MincostError::RepresentativeMismatch { truth_table: 7 })
        ));
    }

    #[test]
    fn verification_rejects_a_stale_max_language_cost() {
        let mut tables = stub_tables();
        tables.max_language_cost = 9;
        assert!(matches!(
            verify_base_complexity_tables(&tables),
            Err(MincostError::MaxLanguageCostMismatch)
        ));
    }

    #[test]
    fn content_hash_ignores_timing_and_memory() {
        let tables = stub_tables();
        let mut retimed = tables.clone();
        retimed.wall_clock_seconds = 99.0;
        retimed.peak_memory_bytes = None;
        assert_eq!(tables.content_hash(), retimed.content_hash());

        let mut altered = tables.clone();
        altered.mincost[0] = 2;
        assert_ne!(tables.content_hash(), altered.content_hash());
    }

    #[test]
    fn artifacts_round_trip_and_are_written_read_only() {
        let tables = stub_tables();
        let audit = audit_base_complexity(&tables, 0).unwrap();
        let directory = std::env::temp_dir().join(format!(
            "aud-mincost-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&directory);

        let paths = write_base_complexity_artifacts(&tables, &audit, &directory).unwrap();
        assert!(paths.histogram_path.exists());

        let loaded = load_base_complexity_artifact(&paths.table_path).unwrap();
        assert_eq!(loaded.content_hash(), tables.content_hash());
        assert_eq!(loaded.mincost, tables.mincost);
        assert_eq!(loaded.peak_memory_bytes, tables.peak_memory_bytes);
        assert!(!(loaded.wall_clock_seconds - tables.wall_clock_seconds).is_nan());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&paths.table_path)
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, READ_ONLY_MODE);
        }

        // A second write must refuse rather than replace the baseline.
        assert!(matches!(
            write_base_complexity_artifacts(&tables, &audit, &directory),
            Err(MincostError::ArtifactExists { .. })
        ));

        let report = write_base_complexity_audit_report(&tables, &audit, &directory).unwrap();
        assert!(report.exists());
        assert!(matches!(
            write_base_complexity_audit_report(&tables, &audit, &directory),
            Err(MincostError::ArtifactExists { .. })
        ));

        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_tampered_artifact_fails_its_content_hash() {
        let tables = stub_tables();
        let audit = audit_base_complexity(&tables, 0).unwrap();
        let directory =
            std::env::temp_dir().join(format!("aud-mincost-tamper-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        let paths = write_base_complexity_artifacts(&tables, &audit, &directory).unwrap();

        let text = fs::read_to_string(&paths.table_path).unwrap();
        let tampered = text.replacen(r#""base_mincost":[1"#, r#""base_mincost":[2"#, 1);
        assert_ne!(text, tampered);
        set_writable(&paths.table_path);
        fs::write(&paths.table_path, tampered).unwrap();

        assert!(matches!(
            load_base_complexity_artifact(&paths.table_path),
            Err(MincostError::ContentHashMismatch)
        ));
        let _ = fs::remove_dir_all(&directory);
    }

    fn set_writable(path: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o644));
        }
    }

    #[test]
    fn provisional_ranges_split_costs_into_thirds() {
        let ranges = provisional_ranges(&[1, 2, 3, 4, 5, 6]);
        assert_eq!(ranges["easy"], (1, 2));
        assert_eq!(ranges["middle"], (3, 4));
        assert_eq!(ranges["hard"], (5, 6));
        assert!(provisional_ranges(&[]).is_empty());
    }

    #[test]
    fn audit_summarizes_the_cost_distribution() {
        let tables = stub_tables();
        let audit = audit_base_complexity(&tables, 0).unwrap();

        assert_eq!(
            audit.functions_by_cost.values().sum::<usize>(),
            TOTAL_TARGET_SEMANTICS
        );
        assert!(audit.recomputed_sample_truth_tables.is_empty());
        assert_eq!(audit.representative_samples.len(), 3);
        assert!(audit.all_entries_populated);
    }
}
