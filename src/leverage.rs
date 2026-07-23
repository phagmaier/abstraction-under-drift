//! Reproducible manual representational-leverage gate (§16–§17).
//!
//! This module is deliberately upstream of policies and mining.  It first
//! calibrates a search budget on a separately generated pilot pool, then prices
//! a fixed set of hand-authored vocabularies exactly once and evaluates only a
//! disjoint held-out pool.  The useful operators are generator motifs expressed
//! as legal learned abstractions; the pollution controls are ordinary Boolean
//! gates (NAND, implication, one-hot, compound inhibit gates, ...), not
//! constants or malformed noise.  Thus a failed gate is evidence about the
//! search machine, rather than a failure hidden by later learning machinery.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use crate::abstraction::{AbstractionLibrary, SearchLibrary};
use crate::ast::{
    Abstraction, Library, Node, learned_operator_lambda, operator_truth_table, parse,
};
use crate::enumerator::core_cost_model;
use crate::errors::{AstError, MineError, OperatorError, ParseError, PoolError, PricingError};
use crate::mincost::BaseComplexityTables;
use crate::mine::{MineConfig, mine};
use crate::operators::compute_concept_id;
use crate::pool::{PoolConfig, TaskPool, selected_bins};
use crate::pricing::{PricedLibrary, price_library};
use crate::rng::Rng;
use crate::semantics::TruthTable;
use crate::taskgen::{Regime, TargetFilter};

/// Fixed pilot and held-out pool seeds.  They are intentionally unrelated to
/// final-manifest seeds: this gate must not consume or inspect a frozen manifest.
pub const PILOT_POOL_SEED: u64 = 0x16_0001;
pub const HELD_OUT_POOL_SEED: u64 = 0x16_0002;
/// Number of held-out targets for every `(regime, exact base cost)` cell.
pub const HELD_OUT_PER_EXACT_COST: usize = 8;
/// Calibration target, centered in the preregistered 60–85% interval.
pub const TARGET_MIDDLE_SOLVE_RATE: f64 = 0.725;
/// Precommitted practical effects used by the positive-transfer and debt gates.
pub const MATERIAL_SOLVE_RATE_DELTA: f64 = 0.10;
pub const MATERIAL_MEDIAN_COST_FRACTION: f64 = 0.10;
/// Repetitions for a median release-pricing measurement.
pub const PRICING_TIMING_REPETITIONS: usize = 3;
/// Frozen after the §17 release measurements; a later runner must record a
/// library that exceeds either limit as a policy failure, never drop it.
pub const HARD_PRICING_TIME_CEILING_SECONDS: f64 = 1.0;
pub const HARD_PRICING_MEMORY_CEILING_BYTES: u64 = 128 * 1024 * 1024;

/// Errors surfaced by the manual gate.  A failure never substitutes a different
/// library, pool, or budget: that would turn an experimental failure into an
/// unrecorded design change.
#[derive(Debug, thiserror::Error)]
pub enum LeverageError {
    #[error("manual library invariant failed: {0}")]
    Invariant(String),
    #[error("pilot pool contains no middle-bin targets")]
    EmptyPilotMiddle,
    #[error("held-out pool lacks {needed} targets for {regime} at base cost {cost}")]
    HeldOutQuota {
        regime: &'static str,
        cost: u32,
        needed: usize,
    },
    #[error(transparent)]
    Ast(#[from] AstError),
    #[error(transparent)]
    Operator(#[from] OperatorError),
    #[error(transparent)]
    Pool(#[from] PoolError),
    #[error(transparent)]
    Pricing(#[from] PricingError),
    #[error(transparent)]
    Mine(#[from] MineError),
    #[error(transparent)]
    Parse(#[from] ParseError),
}

/// A named, validated hand-authored library.
#[derive(Debug, Clone)]
pub struct ManualLibrary {
    pub name: &'static str,
    pub library: SearchLibrary,
    pub learned_count: usize,
}

/// The immutable useful and realistic-control libraries required by §16.
pub fn manual_libraries() -> Result<Vec<ManualLibrary>, LeverageError> {
    let xor = named_abstraction("XOR", 2, xor_body())?;
    let mux = named_abstraction("MUX", 3, mux_body())?;
    let maj = named_abstraction("MAJ", 3, maj_body())?;
    verify_operator_semantics("XOR", &xor, 0b0110)?;
    verify_operator_semantics("MUX", &mux, 0b1100_1010)?;
    verify_operator_semantics("MAJ", &maj, 0b1110_1000)?;
    let irrelevant = irrelevant_abstractions()?;
    if irrelevant.len() != 17 {
        return Err(LeverageError::Invariant(format!(
            "expected 17 realistic controls, got {}",
            irrelevant.len()
        )));
    }

    let libraries = vec![
        make_library("FLAT", &[])?,
        make_library("XOR", std::slice::from_ref(&xor))?,
        make_library("MUX", std::slice::from_ref(&mux))?,
        make_library("MAJ", std::slice::from_ref(&maj))?,
        make_library("IRRELEVANT-8", &irrelevant[..8])?,
        make_library("IRRELEVANT-16", &irrelevant[..16])?,
        make_library(
            "PROFILE-20",
            &[&irrelevant[..17], &[xor.clone(), mux.clone(), maj.clone()]].concat(),
        )?,
    ];
    Ok(libraries)
}

fn make_library(
    name: &'static str,
    abstractions: &[Abstraction],
) -> Result<ManualLibrary, LeverageError> {
    let mut definitions = AbstractionLibrary::new();
    for abstraction in abstractions {
        if definitions
            .insert(abstraction.concept_id.clone(), abstraction.clone())
            .is_some()
        {
            return Err(LeverageError::Invariant(format!(
                "{name} contains duplicate concept {}",
                abstraction.concept_id
            )));
        }
    }
    // Stage 1's manual leverage gate is the frozen `lambda = 0` cost model
    // (`w_A = 1`); routing it through the same helper keeps every priced learned
    // operator in the crate on one code path, with no numeric change here.
    let operators = definitions
        .values()
        .map(|abstraction| learned_operator_lambda(abstraction, &definitions, 0.0))
        .collect::<Result<Vec<_>, _>>()?;
    let mut all_operators = SearchLibrary::base().operators().to_vec();
    all_operators.extend(operators);
    let library = SearchLibrary::new(all_operators).with_abstractions(definitions);
    library.validate()?;
    Ok(ManualLibrary {
        name,
        learned_count: abstractions.len(),
        library,
    })
}

fn named_abstraction(
    display_name: &str,
    arity: u32,
    body: Node,
) -> Result<Abstraction, LeverageError> {
    let provisional = Abstraction::new("provisional", arity, body.clone());
    let truth_table = operator_truth_table(&provisional, &Library::new())?;
    let concept_id = compute_concept_id(arity, truth_table)?;
    let abstraction = Abstraction::new(concept_id, arity, body);
    let actual = operator_truth_table(&abstraction, &Library::new())?;
    if actual != truth_table {
        return Err(LeverageError::Invariant(format!(
            "{display_name} changed semantics while assigning its concept id"
        )));
    }
    Ok(abstraction)
}

fn verify_operator_semantics(
    name: &str,
    abstraction: &Abstraction,
    expected: u8,
) -> Result<(), LeverageError> {
    let actual = operator_truth_table(abstraction, &Library::new())?;
    if actual == expected {
        Ok(())
    } else {
        Err(LeverageError::Invariant(format!(
            "{name} has truth table {actual:#010b}, expected {expected:#010b}"
        )))
    }
}

fn p(index: u32) -> Node {
    Node::parameter(index)
}
fn not(node: Node) -> Node {
    Node::primitive(crate::operators::PrimitiveOperator::Not, vec![node])
}
fn and(left: Node, right: Node) -> Node {
    Node::primitive(crate::operators::PrimitiveOperator::And, vec![left, right])
}
fn or(left: Node, right: Node) -> Node {
    Node::primitive(crate::operators::PrimitiveOperator::Or, vec![left, right])
}
fn and3(a: Node, b: Node, c: Node) -> Node {
    and(and(a, b), c)
}
fn or3(a: Node, b: Node, c: Node) -> Node {
    or(or(a, b), c)
}

fn xor_body() -> Node {
    or(and(p(0), not(p(1))), and(not(p(0)), p(1)))
}
fn mux_body() -> Node {
    or(and(p(0), p(1)), and(not(p(0)), p(2)))
}
fn maj_body() -> Node {
    or(or(and(p(0), p(1)), and(p(0), p(2))), and(p(1), p(2)))
}

/// Plausible reusable gates, frozen before pricing.  They exclude the planted
/// XOR/MUX/MAJ semantics as well as the base primitives; concept-id uniqueness
/// also rules out argument-permuted duplicates.
fn irrelevant_abstractions() -> Result<Vec<Abstraction>, LeverageError> {
    let candidates = [
        ("NAND2", 2, not(and(p(0), p(1)))),
        ("NOR2", 2, not(or(p(0), p(1)))),
        ("XNOR2", 2, or(and(p(0), p(1)), and(not(p(0)), not(p(1))))),
        ("IMPLIES2", 2, or(not(p(0)), p(1))),
        ("INHIBIT2", 2, and(p(0), not(p(1)))),
        ("NAND3", 3, not(and3(p(0), p(1), p(2)))),
        ("NOR3", 3, not(or3(p(0), p(1), p(2)))),
        (
            "EXACTLY1",
            3,
            or3(
                and3(p(0), not(p(1)), not(p(2))),
                and3(not(p(0)), p(1), not(p(2))),
                and3(not(p(0)), not(p(1)), p(2)),
            ),
        ),
        (
            "EXACTLY2",
            3,
            or3(
                and3(p(0), p(1), not(p(2))),
                and3(p(0), not(p(1)), p(2)),
                and3(not(p(0)), p(1), p(2)),
            ),
        ),
        (
            "ALL_EQUAL",
            3,
            or(
                and3(p(0), p(1), p(2)),
                and3(not(p(0)), not(p(1)), not(p(2))),
            ),
        ),
        ("AND_OR", 3, or(and(p(0), p(1)), p(2))),
        ("GATED_OR", 3, and(p(0), or(p(1), p(2)))),
        ("INHIBIT_OR", 3, and(p(0), or(p(1), not(p(2))))),
        ("OR_INHIBIT", 3, or(p(0), and(p(1), not(p(2))))),
        ("GATED_NAND", 3, and(p(0), or(not(p(1)), not(p(2))))),
        ("OR_NOR", 3, or(p(0), and(not(p(1)), not(p(2))))),
        ("AND_OR_NOT", 3, or(and(p(0), p(1)), not(p(2)))),
    ];
    let mut seen = BTreeSet::new();
    let mut result = Vec::with_capacity(candidates.len());
    for (name, arity, body) in candidates {
        let abstraction = named_abstraction(name, arity, body)?;
        if !seen.insert(abstraction.concept_id.clone()) {
            return Err(LeverageError::Invariant(format!(
                "realistic controls contain a semantic duplicate at {name}"
            )));
        }
        result.push(abstraction);
    }
    Ok(result)
}

/// One target exposed to a manual-library price lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GateTask {
    pub target: TruthTable,
    pub base_mincost: u32,
}

/// Disjoint structured and RANDOM held-out targets, exactly matched by base cost.
#[derive(Debug, Clone)]
pub struct GatePools {
    pub groups: BTreeMap<&'static str, Vec<GateTask>>,
    pub pilot_targets: BTreeSet<TruthTable>,
    pub held_out_targets: BTreeSet<TruthTable>,
}

/// Generate separate pilot and held-out pools.  The pilot pool participates only
/// in budget calibration; its targets are passed as exclusions to held-out pool
/// generation, so no final gate score can reuse a calibration target.
pub fn generate_gate_pools(tables: &BaseComplexityTables) -> Result<GatePools, LeverageError> {
    let bins = selected_bins();
    let config = PoolConfig {
        per_bin_per_stream: 10,
        oversample_factor: crate::pool::MIN_OVERSAMPLE_FACTOR,
        max_draws_per_regime: 2_000_000,
        inspection_sample_size: 0,
    };
    let pilot = TaskPool::generate(PILOT_POOL_SEED, &bins, &tables.mincost, config)?;
    let pilot_targets: BTreeSet<TruthTable> = pilot
        .entries()
        .map(|entry| entry.target.truth_table)
        .collect();
    let held_out = TaskPool::generate_excluding(
        HELD_OUT_POOL_SEED,
        &bins,
        &tables.mincost,
        config,
        pilot_targets.clone(),
    )?;

    let mut groups = BTreeMap::new();
    let regimes = [
        ("P", Regime::P),
        ("S", Regime::S),
        ("T", Regime::T),
        ("MIX", Regime::Mix),
    ];
    for (name, regime) in regimes {
        let pool = held_out.regime(regime).ok_or_else(|| {
            LeverageError::Invariant(format!("held-out pool lacks regime {name}"))
        })?;
        let mut tasks = Vec::new();
        for cost in bins.ranges().iter().flat_map(|&(low, high)| low..=high) {
            let mut entries = pool
                .entries
                .iter()
                .filter(|entry| entry.base_mincost == cost)
                .collect::<Vec<_>>();
            Rng::from_purpose(HELD_OUT_POOL_SEED, &format!("manual_gate/{name}/{cost}"))
                .shuffle(&mut entries);
            if entries.len() < HELD_OUT_PER_EXACT_COST {
                return Err(LeverageError::HeldOutQuota {
                    regime: name,
                    cost,
                    needed: HELD_OUT_PER_EXACT_COST,
                });
            }
            tasks.extend(
                entries
                    .into_iter()
                    .take(HELD_OUT_PER_EXACT_COST)
                    .map(|entry| GateTask {
                        target: entry.target.truth_table,
                        base_mincost: entry.base_mincost,
                    }),
            );
        }
        groups.insert(name, tasks);
    }

    let structured = groups
        .values()
        .flatten()
        .map(|task| task.target)
        .collect::<BTreeSet<_>>();
    let mut wanted = BTreeMap::new();
    for task in groups.values().flatten() {
        *wanted.entry(task.base_mincost).or_insert(0usize) += 1;
    }
    let filter = TargetFilter::semantic();
    let mut random_tasks = Vec::new();
    for (&cost, &count) in &wanted {
        let mut candidates = (0..=u16::MAX)
            .filter(|&target| {
                tables.mincost[target as usize] == cost
                    && !structured.contains(&target)
                    && !pilot_targets.contains(&target)
                    && filter.check_target(target).is_ok()
            })
            .collect::<Vec<_>>();
        Rng::from_purpose(HELD_OUT_POOL_SEED, &format!("manual_gate/RANDOM/{cost}"))
            .shuffle(&mut candidates);
        if candidates.len() < count {
            return Err(LeverageError::HeldOutQuota {
                regime: "RANDOM",
                cost,
                needed: count,
            });
        }
        random_tasks.extend(candidates.into_iter().take(count).map(|target| GateTask {
            target,
            base_mincost: cost,
        }));
    }
    groups.insert("RANDOM", random_tasks);
    let held_out_targets = groups.values().flatten().map(|task| task.target).collect();
    if !pilot_targets.is_disjoint(&held_out_targets) {
        return Err(LeverageError::Invariant(
            "pilot and held-out pools overlap".to_owned(),
        ));
    }
    Ok(GatePools {
        groups,
        pilot_targets,
        held_out_targets,
    })
}

/// Exact calibration result.  The full base discovery table makes sensitivity
/// calculations exact without repeatedly pricing the same base vocabulary.
#[derive(Debug, Clone)]
pub struct BudgetCalibration {
    pub budget: u64,
    pub middle_targets: usize,
    pub solve_rate: f64,
    pub lower_sensitivity_rate: f64,
    pub upper_sensitivity_rate: f64,
}

pub fn calibrate_budget(
    tables: &BaseComplexityTables,
    pools: &GatePools,
) -> Result<BudgetCalibration, LeverageError> {
    let pilot_middle: Vec<u64> = pools
        .pilot_targets
        .iter()
        .filter(|&&target| (14..=15).contains(&tables.mincost[target as usize]))
        .map(|&target| u64::from(tables.discovery_rank[target as usize]))
        .collect();
    if pilot_middle.is_empty() {
        return Err(LeverageError::EmptyPilotMiddle);
    }
    let mut ranks = pilot_middle;
    ranks.sort_unstable();
    let index = ((ranks.len() - 1) as f64 * TARGET_MIDDLE_SOLVE_RATE).round() as usize;
    let budget = ranks[index];
    let rate = |limit: u64| {
        ranks.iter().filter(|&&rank| rank <= limit).count() as f64 / ranks.len() as f64
    };
    Ok(BudgetCalibration {
        budget,
        middle_targets: ranks.len(),
        solve_rate: rate(budget),
        lower_sensitivity_rate: rate((budget as f64 * 0.9) as u64),
        upper_sensitivity_rate: rate((budget as f64 * 1.1) as u64),
    })
}

/// Aggregate of one exact-cost held-out cell.
#[derive(Debug, Clone)]
pub struct CellSummary {
    pub group: &'static str,
    pub base_mincost: u32,
    pub task_count: usize,
    pub solve_rate: f64,
    pub median_charged_cost: u64,
    pub median_transfer_gain: f64,
}

/// Results of pricing one vocabulary once and looking up every held-out target.
#[derive(Debug, Clone)]
pub struct LibraryEvaluation {
    pub name: &'static str,
    pub learned_count: usize,
    pub pricing_seconds: f64,
    pub logical_candidates: u64,
    pub candidates_by_operator: BTreeMap<String, u64>,
    pub cells: Vec<CellSummary>,
}

fn median(values: &mut [u64]) -> u64 {
    values.sort_unstable();
    values[(values.len() - 1) / 2]
}

fn evaluate_library(
    manual: &ManualLibrary,
    priced: &PricedLibrary,
    flat: &PricedLibrary,
    pools: &GatePools,
) -> Result<LibraryEvaluation, LeverageError> {
    let mut cells = Vec::new();
    for (&group, tasks) in &pools.groups {
        let mut by_cost: BTreeMap<u32, Vec<GateTask>> = BTreeMap::new();
        for &task in tasks {
            by_cost.entry(task.base_mincost).or_default().push(task);
        }
        for (base_mincost, tasks) in by_cost {
            let mut charged = Vec::with_capacity(tasks.len());
            let mut gains = Vec::with_capacity(tasks.len());
            let mut solved = 0usize;
            for task in tasks {
                let price = priced.lookup(task.target)?;
                let flat_price = flat.lookup(task.target)?;
                solved += usize::from(price.solved);
                charged.push(price.charged_cost);
                gains.push(
                    (flat_price.charged_cost as f64 + 1.0).ln()
                        - (price.charged_cost as f64 + 1.0).ln(),
                );
            }
            gains.sort_by(|left, right| left.total_cmp(right));
            cells.push(CellSummary {
                group,
                base_mincost,
                task_count: charged.len(),
                solve_rate: solved as f64 / charged.len() as f64,
                median_charged_cost: median(&mut charged),
                median_transfer_gain: gains[(gains.len() - 1) / 2],
            });
        }
    }
    let candidates_by_operator = priced
        .candidate_counts
        .by_operator
        .iter()
        .map(|(operator, count)| (operator.clone(), count.considered))
        .collect();
    Ok(LibraryEvaluation {
        name: manual.name,
        learned_count: manual.learned_count,
        pricing_seconds: priced.runtime_seconds,
        logical_candidates: priced.logical_candidate_count,
        candidates_by_operator,
        cells,
    })
}

/// Median timing and resource observations for one learned-library size.
#[derive(Debug, Clone)]
pub struct PricingTiming {
    pub learned_count: usize,
    pub median_seconds: f64,
    pub peak_memory_bytes: Option<u64>,
}

/// A complete manual gate result.  The report is intentionally informative even
/// when the decision is `Stop`: a negative result is the point of this stage.
#[derive(Debug, Clone)]
pub struct StageOneReport {
    pub calibration: BudgetCalibration,
    pub evaluations: Vec<LibraryEvaluation>,
    pub timings: Vec<PricingTiming>,
    pub mining_seconds: f64,
    pub projected_core_seconds: f64,
    pub resource_ceiling_seconds: f64,
    pub resource_ceiling_bytes: Option<u64>,
    pub positive_transfer_passed: bool,
    pub debt_passed: bool,
}

/// Execute the stage-one gate.  All pricings use the calibrated fixed budget;
/// no policy, regime label, or future task enters any vocabulary construction.
pub fn run_stage_one(tables: &BaseComplexityTables) -> Result<StageOneReport, LeverageError> {
    let pools = generate_gate_pools(tables)?;
    let calibration = calibrate_budget(tables, &pools)?;
    if !(0.60..=0.85).contains(&calibration.solve_rate) {
        return Err(LeverageError::Invariant(format!(
            "calibrated middle-bin solve rate {:.3} falls outside 60–85%",
            calibration.solve_rate
        )));
    }
    let libraries = manual_libraries()?;
    let flat_manual = libraries
        .iter()
        .find(|library| library.name == "FLAT")
        .expect("manual libraries include FLAT");
    let flat = price_library(&flat_manual.library, calibration.budget, &core_cost_model())?;
    let mut evaluations = vec![evaluate_library(flat_manual, &flat, &flat, &pools)?];
    for manual in libraries
        .iter()
        .filter(|library| library.name != "FLAT" && library.name != "PROFILE-20")
    {
        let priced = price_library(&manual.library, calibration.budget, &core_cost_model())?;
        evaluations.push(evaluate_library(manual, &priced, &flat, &pools)?);
    }

    let timing_libraries = [
        libraries
            .iter()
            .find(|library| library.name == "FLAT")
            .unwrap(),
        libraries
            .iter()
            .find(|library| library.name == "IRRELEVANT-8")
            .unwrap(),
        libraries
            .iter()
            .find(|library| library.name == "IRRELEVANT-16")
            .unwrap(),
        libraries
            .iter()
            .find(|library| library.name == "PROFILE-20")
            .unwrap(),
    ];
    let mut timings = Vec::new();
    for manual in timing_libraries {
        let mut seconds = Vec::with_capacity(PRICING_TIMING_REPETITIONS);
        let mut peak = None;
        for _ in 0..PRICING_TIMING_REPETITIONS {
            let priced = price_library(&manual.library, calibration.budget, &core_cost_model())?;
            seconds.push(priced.runtime_seconds);
            peak = peak.max(priced.peak_memory_bytes);
        }
        seconds.sort_by(|left, right| left.total_cmp(right));
        timings.push(PricingTiming {
            learned_count: manual.learned_count,
            median_seconds: seconds[seconds.len() / 2],
            peak_memory_bytes: peak,
        });
    }

    let mining_seconds = measure_pilot_mining(tables, &pools, calibration.budget)?;
    let slowest_pricing = timings
        .iter()
        .map(|timing| timing.median_seconds)
        .fold(0.0, f64::max);
    // Conservative §17 projection: 12 streams, seven conditions, and twenty
    // checkpoints each.  Five conditions mine at every checkpoint.
    let projected_core_seconds =
        12.0 * 7.0 * 20.0 * slowest_pricing + 12.0 * 5.0 * 20.0 * mining_seconds;
    let observed_peak_memory = timings
        .iter()
        .filter_map(|timing| timing.peak_memory_bytes)
        .max();
    if slowest_pricing > HARD_PRICING_TIME_CEILING_SECONDS
        || observed_peak_memory.is_some_and(|bytes| bytes > HARD_PRICING_MEMORY_CEILING_BYTES)
    {
        return Err(LeverageError::Invariant(format!(
            "release pricing exceeded frozen resource ceiling: {:.3}s / {:?} bytes",
            slowest_pricing, observed_peak_memory
        )));
    }
    let resource_ceiling_seconds = HARD_PRICING_TIME_CEILING_SECONDS;
    let resource_ceiling_bytes = Some(HARD_PRICING_MEMORY_CEILING_BYTES);
    let positive_transfer_passed = positive_transfer(&evaluations);
    let debt_passed = abstraction_debt(&evaluations);
    Ok(StageOneReport {
        calibration,
        evaluations,
        timings,
        mining_seconds,
        projected_core_seconds,
        resource_ceiling_seconds,
        resource_ceiling_bytes,
        positive_transfer_passed,
        debt_passed,
    })
}

fn measure_pilot_mining(
    tables: &BaseComplexityTables,
    pools: &GatePools,
    budget: u64,
) -> Result<f64, LeverageError> {
    let corpus = pools
        .pilot_targets
        .iter()
        .filter(|&&target| {
            (14..=15).contains(&tables.mincost[target as usize])
                && u64::from(tables.discovery_rank[target as usize]) <= budget
        })
        .map(|&target| parse(&tables.representative[target as usize]))
        .collect::<Result<Vec<_>, _>>()?;
    if corpus.is_empty() {
        return Err(LeverageError::EmptyPilotMiddle);
    }
    let start = Instant::now();
    let _ = mine(&corpus, &MineConfig::default())?;
    Ok(start.elapsed().as_secs_f64())
}

fn materially_better(candidate: &CellSummary, flat: &CellSummary) -> bool {
    candidate.task_count >= HELD_OUT_PER_EXACT_COST
        && ((candidate.solve_rate - flat.solve_rate) >= MATERIAL_SOLVE_RATE_DELTA
            || candidate.median_charged_cost as f64
                <= flat.median_charged_cost as f64 * (1.0 - MATERIAL_MEDIAN_COST_FRACTION))
}

fn materially_worse(candidate: &CellSummary, flat: &CellSummary) -> bool {
    candidate.task_count >= HELD_OUT_PER_EXACT_COST
        && ((flat.solve_rate - candidate.solve_rate) >= MATERIAL_SOLVE_RATE_DELTA
            || candidate.median_charged_cost as f64
                >= flat.median_charged_cost as f64 * (1.0 + MATERIAL_MEDIAN_COST_FRACTION))
}

fn positive_transfer(evaluations: &[LibraryEvaluation]) -> bool {
    let flat = evaluations
        .iter()
        .find(|evaluation| evaluation.name == "FLAT")
        .expect("FLAT evaluation exists");
    [("XOR", "P"), ("MUX", "S"), ("MAJ", "T")]
        .into_iter()
        .all(|(library, group)| {
            let candidate = evaluations
                .iter()
                .find(|evaluation| evaluation.name == library)
                .expect("diagnostic evaluation exists");
            candidate
                .cells
                .iter()
                .filter(|cell| cell.group == group)
                .any(|cell| {
                    flat.cells
                        .iter()
                        .find(|flat_cell| {
                            flat_cell.group == group && flat_cell.base_mincost == cell.base_mincost
                        })
                        .is_some_and(|flat_cell| materially_better(cell, flat_cell))
                })
        })
}

fn abstraction_debt(evaluations: &[LibraryEvaluation]) -> bool {
    let flat = evaluations
        .iter()
        .find(|evaluation| evaluation.name == "FLAT")
        .expect("FLAT evaluation exists");
    evaluations
        .iter()
        .filter(|evaluation| matches!(evaluation.name, "IRRELEVANT-8" | "IRRELEVANT-16"))
        .any(|candidate| {
            candidate.cells.iter().any(|cell| {
                flat.cells
                    .iter()
                    .find(|flat_cell| {
                        flat_cell.group == cell.group && flat_cell.base_mincost == cell.base_mincost
                    })
                    .is_some_and(|flat_cell| materially_worse(cell, flat_cell))
            })
        })
}

/// Render the complete stop/go record as stable, human-readable text suitable
/// for committing beside the configuration freeze. It reports every exact-cost
/// cell rather than concealing a failed gate behind a pooled average.
pub fn render_report(report: &StageOneReport) -> String {
    use std::fmt::Write as _;

    let mut output = String::from("# Stage 1 manual leverage gate (§16)\n\n");
    let _ = writeln!(
        output,
        "Pilot seed `{PILOT_POOL_SEED}`, held-out seed `{HELD_OUT_POOL_SEED}`; the held-out pool excludes every pilot target. Useful libraries are XOR/MUX/MAJ; the 17 frozen realistic controls are NAND/NOR/XNOR, implication, inhibit, NAND3/NOR3, exactly-one/exactly-two, all-equal, and compound AND/OR/inhibit gates.\n"
    );
    let _ = writeln!(
        output,
        "Budget calibration: B={} from {} pilot middle-bin targets; FLAT solve rate {:.1}% (±10% budget: {:.1}% / {:.1}%). A practical effect is a ≥{:.0}% solve-rate change or ≥{:.0}% median-charge change in a nontrivial exact-cost cell (n≥{}).",
        report.calibration.budget,
        report.calibration.middle_targets,
        report.calibration.solve_rate * 100.0,
        report.calibration.lower_sensitivity_rate * 100.0,
        report.calibration.upper_sensitivity_rate * 100.0,
        MATERIAL_SOLVE_RATE_DELTA * 100.0,
        MATERIAL_MEDIAN_COST_FRACTION * 100.0,
        HELD_OUT_PER_EXACT_COST,
    );
    let _ = writeln!(
        output,
        "\n| library | learned | group | base cost | n | solve % | median charge | median gain |\n|---|---:|---|---:|---:|---:|---:|---:|"
    );
    for evaluation in &report.evaluations {
        for cell in &evaluation.cells {
            let _ = writeln!(
                output,
                "| {} | {} | {} | {} | {} | {:.1} | {} | {:.3} |",
                evaluation.name,
                evaluation.learned_count,
                cell.group,
                cell.base_mincost,
                cell.task_count,
                cell.solve_rate * 100.0,
                cell.median_charged_cost,
                cell.median_transfer_gain,
            );
        }
    }
    let _ = writeln!(output, "\n## Candidate-generation counts\n");
    let _ = writeln!(
        output,
        "| library | logical candidates | considered by operator |\n|---|---:|---|"
    );
    for evaluation in &report.evaluations {
        let operators = evaluation
            .candidates_by_operator
            .iter()
            .map(|(operator, count)| format!("{operator}: {count}"))
            .collect::<Vec<_>>()
            .join("; ");
        let _ = writeln!(
            output,
            "| {} | {} | {} |",
            evaluation.name, evaluation.logical_candidates, operators
        );
    }
    let _ = writeln!(output, "\n## Release pricing projection (§17)\n");
    let _ = writeln!(
        output,
        "| learned operators | median seconds | peak RSS |\n|---:|---:|---:|"
    );
    for timing in &report.timings {
        let memory = timing
            .peak_memory_bytes
            .map_or_else(|| "unavailable".to_owned(), |bytes| bytes.to_string());
        let _ = writeln!(
            output,
            "| {} | {:.3} | {} |",
            timing.learned_count, timing.median_seconds, memory
        );
    }
    let resource_memory = report
        .resource_ceiling_bytes
        .map_or_else(String::new, |bytes| format!(", {bytes} bytes"));
    let _ = writeln!(
        output,
        "\nPilot mining time: {:.3}s. Conservative 12-stream projection (7 policies × 20 pricing states; 5 mining policies × 20 checkpoints): {:.2}h. Hard per-library ceiling: {:.3}s{}.\n",
        report.mining_seconds,
        report.projected_core_seconds / 3600.0,
        report.resource_ceiling_seconds,
        resource_memory,
    );
    let _ = writeln!(
        output,
        "Positive-transfer gate: **{}**. Debt gate: **{}**.",
        if report.positive_transfer_passed {
            "PASS"
        } else {
            "FAIL / STOP"
        },
        if report.debt_passed {
            "PASS"
        } else {
            "FAIL / narrow claim or change one factor"
        },
    );
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_libraries_have_required_sizes_and_semantics() {
        let libraries = manual_libraries().unwrap();
        let sizes = libraries
            .iter()
            .map(|library| (library.name, library.learned_count))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(sizes["FLAT"], 0);
        assert_eq!(sizes["XOR"], 1);
        assert_eq!(sizes["MUX"], 1);
        assert_eq!(sizes["MAJ"], 1);
        assert_eq!(sizes["IRRELEVANT-8"], 8);
        assert_eq!(sizes["IRRELEVANT-16"], 16);
        assert_eq!(sizes["PROFILE-20"], 20);
        let concepts = irrelevant_abstractions()
            .unwrap()
            .into_iter()
            .map(|abstraction| abstraction.concept_id)
            .collect::<BTreeSet<_>>();
        assert_eq!(concepts.len(), 17);
    }

    #[test]
    fn practical_effect_thresholds_require_nontrivial_cells() {
        let flat = CellSummary {
            group: "P",
            base_mincost: 14,
            task_count: HELD_OUT_PER_EXACT_COST,
            solve_rate: 0.5,
            median_charged_cost: 100,
            median_transfer_gain: 0.0,
        };
        let improved = CellSummary {
            solve_rate: 0.625,
            median_charged_cost: 100,
            ..flat.clone()
        };
        assert!(materially_better(&improved, &flat));
        let too_small = CellSummary {
            task_count: HELD_OUT_PER_EXACT_COST - 1,
            ..improved
        };
        assert!(!materially_better(&too_small, &flat));
    }
}
