//! The separately versioned five-input sparse-ledger extension (§30.6).
//!
//! The frozen experiment remains a four-input `u16` system. This module does
//! not widen its records, hashes, manifests, or dense price tables. Instead it
//! implements `f: {0,1}^5 -> {0,1}` as a `u32`, creates extension-only
//! artifacts, and prices only the targets requested for a pilot, manifest, or
//! block. The enumerator still retains discovered semantics for deduplication,
//! but it never allocates a `2^32` indexed table and the persisted ledger holds
//! only requested targets.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::abstraction::SearchLibrary;
use crate::ast::{Library, Node, evaluate_truth_table_5, expand, to_text};
use crate::mine::{MineConfig, mine_with_seed_in_domain};
use crate::operators::{Operator, PrimitiveOperator, sort_operators};
use crate::policies::{CandidateFilter, TaskSolutionProvenance, build_library};
use crate::rng::Rng;
use crate::schemas::{
    CandidateFilterConfig, ConfigValue, canonical_config_serialization, compact_content_hash,
    parse_json,
};

pub const PROVENANCE: &str = "five-input-sparse-ledger-v1";
pub const NUM_INPUTS: u32 = 5;
pub const NUM_ASSIGNMENTS: u32 = 32;

/// A five-input Boolean function packed by assignment index in a `u32`.
pub type TruthTable = u32;

/// Exact sparse result for one requested target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetPrice {
    pub target: TruthTable,
    pub solved: bool,
    pub discovery_rank: Option<u64>,
    pub language_cost: Option<u32>,
    pub representative: Option<Node>,
}

/// Exact target-specific prices under one library and rank budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SparseLedger {
    pub budget: u64,
    pub logical_candidate_count: u64,
    pub prices: BTreeMap<TruthTable, TargetPrice>,
}

#[derive(Debug, Clone)]
struct Representative {
    ast: Node,
    discovery_rank: u64,
}

/// Canonical five-input variables. `x0` is the most significant assignment bit;
/// `x4` is the least significant one.
pub fn variable(index: u32) -> Result<TruthTable, String> {
    if index >= NUM_INPUTS {
        return Err(format!("five-input variable x{index} is out of range"));
    }
    let mut table = 0;
    for assignment in 0..NUM_ASSIGNMENTS {
        if (assignment >> (NUM_INPUTS - 1 - index)) & 1 == 1 {
            table |= 1 << assignment;
        }
    }
    Ok(table)
}

pub fn serialize_truth_table(table: TruthTable) -> String {
    format!("0x{table:08X}")
}

fn deserialize_truth_table(value: &str) -> Result<TruthTable, String> {
    let digits = value
        .trim()
        .strip_prefix("0x")
        .or_else(|| value.trim().strip_prefix("0X"))
        .unwrap_or(value.trim());
    u32::from_str_radix(digits, 16).map_err(|_| format!("invalid five-input truth table {value:?}"))
}

/// Price exactly `targets`, retaining no dense universe-shaped ledger.
pub fn price_targets(
    library: &SearchLibrary,
    targets: impl IntoIterator<Item = TruthTable>,
    budget: u64,
) -> Result<SparseLedger, String> {
    library.validate().map_err(|error| error.to_string())?;
    if budget == 0 {
        return Err("five-input sparse ledger budget must be positive".to_owned());
    }
    let requested: BTreeSet<_> = targets.into_iter().collect();
    let mut prices: BTreeMap<_, _> = requested
        .iter()
        .map(|&target| {
            (
                target,
                TargetPrice {
                    target,
                    solved: false,
                    discovery_rank: None,
                    language_cost: None,
                    representative: None,
                },
            )
        })
        .collect();
    if requested.is_empty() {
        return Ok(SparseLedger {
            budget,
            logical_candidate_count: 0,
            prices,
        });
    }

    let mut seen = BTreeMap::<TruthTable, Representative>::new();
    let mut by_cost = BTreeMap::<u32, Vec<TruthTable>>::new();
    let mut rank = 0u64;
    for index in 0..NUM_INPUTS {
        if rank >= budget {
            break;
        }
        let semantics = variable(index)?;
        let rep = Representative {
            ast: Node::variable(index),
            discovery_rank: rank + 1,
        };
        seen.insert(semantics, rep);
        by_cost.entry(1).or_default().push(semantics);
        rank += 1;
        record_target(&mut prices, semantics, rank, 1, &seen);
    }

    let operators = sort_operators(library.operators());
    let max_cost = budget.min(u64::from(u32::MAX)) as u32;
    for cost in 2..=max_cost {
        if prices.values().all(|price| price.solved) || rank >= budget {
            break;
        }
        let mut added_at_cost = Vec::new();
        for operator in &operators {
            if operator.weight() >= cost {
                continue;
            }
            let child_total = cost - operator.weight();
            let partitions = cost_partitions(operator.arity(), child_total);
            for partition in partitions {
                let child_lists: Option<Vec<&Vec<TruthTable>>> = partition
                    .iter()
                    .map(|child_cost| by_cost.get(child_cost))
                    .collect();
                let Some(child_lists) = child_lists else {
                    continue;
                };
                let mut selected = Vec::with_capacity(child_lists.len());
                enumerate_tuples(&child_lists, 0, &mut selected, &mut |children| -> Result<
                    bool,
                    String,
                > {
                    if !is_canonical_tuple(operator, children, &seen) {
                        return Ok(false);
                    }
                    if rank >= budget {
                        return Ok(true);
                    }
                    rank += 1;
                    let semantics = apply_operator(operator, children)?;
                    if !seen.contains_key(&semantics) {
                        let ast_children = children
                            .iter()
                            .map(|value| seen[value].ast.clone())
                            .collect();
                        let ast = if operator.is_primitive() {
                            let primitive = match operator.concept_id() {
                                "NOT" => PrimitiveOperator::Not,
                                "AND" => PrimitiveOperator::And,
                                "OR" => PrimitiveOperator::Or,
                                other => return Err(format!("unknown primitive {other}")),
                            };
                            Node::primitive(primitive, ast_children)
                        } else {
                            Node::abstraction(operator.concept_id(), ast_children)
                        };
                        seen.insert(
                            semantics,
                            Representative {
                                ast,
                                discovery_rank: rank,
                            },
                        );
                        added_at_cost.push(semantics);
                        record_target(&mut prices, semantics, rank, cost, &seen);
                    }
                    Ok(prices.values().all(|price| price.solved) || rank >= budget)
                })?;
                if prices.values().all(|price| price.solved) || rank >= budget {
                    break;
                }
            }
            if prices.values().all(|price| price.solved) || rank >= budget {
                break;
            }
        }
        if !added_at_cost.is_empty() {
            by_cost.insert(cost, added_at_cost);
        }
    }
    Ok(SparseLedger {
        budget,
        logical_candidate_count: rank.min(budget),
        prices,
    })
}

fn record_target(
    prices: &mut BTreeMap<TruthTable, TargetPrice>,
    semantics: TruthTable,
    rank: u64,
    cost: u32,
    seen: &BTreeMap<TruthTable, Representative>,
) {
    let Some(price) = prices.get_mut(&semantics) else {
        return;
    };
    if !price.solved {
        price.solved = true;
        price.discovery_rank = Some(rank);
        price.language_cost = Some(cost);
        price.representative = Some(seen[&semantics].ast.clone());
    }
}

fn cost_partitions(arity: u32, total: u32) -> Vec<Vec<u32>> {
    fn visit(
        remaining_slots: u32,
        remaining: u32,
        current: &mut Vec<u32>,
        out: &mut Vec<Vec<u32>>,
    ) {
        if remaining_slots == 0 {
            if remaining == 0 {
                out.push(current.clone());
            }
            return;
        }
        for value in 1..=remaining.saturating_sub(remaining_slots - 1) {
            current.push(value);
            visit(remaining_slots - 1, remaining - value, current, out);
            current.pop();
        }
    }
    let mut out = Vec::new();
    visit(arity, total, &mut Vec::new(), &mut out);
    out
}

fn enumerate_tuples<F>(
    lists: &[&Vec<TruthTable>],
    index: usize,
    selected: &mut Vec<TruthTable>,
    visit: &mut F,
) -> Result<bool, String>
where
    F: FnMut(&[TruthTable]) -> Result<bool, String>,
{
    if index == lists.len() {
        return visit(selected);
    }
    for &value in lists[index] {
        selected.push(value);
        if enumerate_tuples(lists, index + 1, selected, visit)? {
            selected.pop();
            return Ok(true);
        }
        selected.pop();
    }
    Ok(false)
}

fn is_canonical_tuple(
    operator: &Operator,
    children: &[TruthTable],
    seen: &BTreeMap<TruthTable, Representative>,
) -> bool {
    let original: Vec<_> = children
        .iter()
        .map(|child| seen[child].discovery_rank)
        .collect();
    operator.symmetry_permutations().iter().all(|permutation| {
        let permuted: Vec<_> = permutation
            .iter()
            .map(|&index| original[index as usize])
            .collect();
        original <= permuted
    })
}

fn apply_operator(operator: &Operator, args: &[TruthTable]) -> Result<TruthTable, String> {
    if args.len() as u32 != operator.arity() {
        return Err(format!(
            "{} received wrong argument count",
            operator.concept_id()
        ));
    }
    let mut output = 0;
    for assignment in 0..NUM_ASSIGNMENTS {
        let mut index = 0;
        for (position, argument) in args.iter().enumerate() {
            index |= ((argument >> assignment) & 1) << (operator.arity() - 1 - position as u32);
        }
        if (operator.truth_table() >> index) & 1 == 1 {
            output |= 1 << assignment;
        }
    }
    Ok(output)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExtensionTask {
    stream_id: u32,
    task_index: usize,
    target: TruthTable,
    base_cost: u32,
}

#[derive(Debug, Clone)]
struct ExtensionManifest {
    seed: u64,
    pilot_hash: String,
    budget: u64,
    bins: Vec<(u32, u32)>,
    tasks: Vec<ExtensionTask>,
}

impl ExtensionManifest {
    fn content(&self) -> ConfigValue {
        ConfigValue::map([
            ("extension_provenance", ConfigValue::str(PROVENANCE)),
            ("input_count", ConfigValue::Int(i64::from(NUM_INPUTS))),
            ("ledger_budget", ConfigValue::Int(self.budget as i64)),
            ("pilot_hash", ConfigValue::str(&self.pilot_hash)),
            ("seed", ConfigValue::Int(self.seed as i64)),
            (
                "bins",
                ConfigValue::List(
                    self.bins
                        .iter()
                        .map(|&(low, high)| ConfigValue::ints([i64::from(low), i64::from(high)]))
                        .collect(),
                ),
            ),
            (
                "tasks",
                ConfigValue::List(
                    self.tasks
                        .iter()
                        .map(|task| {
                            ConfigValue::map([
                                (
                                    "base_language_cost",
                                    ConfigValue::Int(i64::from(task.base_cost)),
                                ),
                                ("stream_id", ConfigValue::Int(i64::from(task.stream_id))),
                                (
                                    "target_truth_table",
                                    ConfigValue::str(serialize_truth_table(task.target)),
                                ),
                                ("task_index", ConfigValue::Int(task.task_index as i64)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
    }

    fn hash(&self) -> String {
        compact_content_hash(&self.content())
    }

    fn value(&self) -> ConfigValue {
        let mut content = self.content();
        let ConfigValue::Map(entries) = &mut content else {
            unreachable!()
        };
        entries.insert("manifest_hash".to_owned(), ConfigValue::str(self.hash()));
        content
    }
}

/// Execute `aud five-input`'s deliberately small extension-only CLI.
pub fn cli(arguments: &[String]) -> Result<String, String> {
    let Some((command, arguments)) = arguments.split_first() else {
        return Err(usage().to_owned());
    };
    match command.as_str() {
        "pilot" => pilot_cli(arguments),
        "manifest" => manifest_cli(arguments),
        "run" => run_cli(arguments),
        "--help" | "-h" | "help" => Ok(usage().to_owned()),
        other => Err(format!(
            "five-input: unknown command {other}\n\n{}",
            usage()
        )),
    }
}

pub fn usage() -> &'static str {
    "usage: aud five-input <pilot|manifest|run> [options]\n\n\
pilot:    --output FILE [--seed N --samples N --budget N]\n\
manifest: --pilot FILE --output DIR --inspected-by WHO --note TEXT \\
           [--seed N --streams N --tasks N --bins A-B,C-D,E-F]\n\
run:      --manifest FILE --output FILE [--checkpoint N --window N --library-bound N]"
}

fn pilot_cli(arguments: &[String]) -> Result<String, String> {
    let options = options(arguments)?;
    reject_unknown(&options, &["--output", "--seed", "--samples", "--budget"])?;
    let output = required_path(&options, "--output")?;
    let seed = number(&options, "--seed", 30_060_601)?;
    let samples = number(&options, "--samples", 24)? as usize;
    let budget = number(&options, "--budget", 100_000)?;
    let mut rng = Rng::from_purpose(seed, "five_input/pilot");
    let programs: Vec<_> = (0..samples).map(|_| random_program(&mut rng, 4)).collect();
    let targets: Vec<_> = programs
        .iter()
        .map(|program| {
            evaluate_truth_table_5(program, &Library::new(), &[]).map_err(|error| error.to_string())
        })
        .collect::<Result<_, _>>()?;
    let ledger = price_targets(&SearchLibrary::base(), targets, budget)?;
    let mut histogram = BTreeMap::<u32, u32>::new();
    for price in ledger
        .prices
        .values()
        .filter_map(|price| price.language_cost)
    {
        *histogram.entry(price).or_default() += 1;
    }
    let content = ConfigValue::map([
        ("extension_provenance", ConfigValue::str(PROVENANCE)),
        ("input_count", ConfigValue::Int(i64::from(NUM_INPUTS))),
        ("ledger_budget", ConfigValue::Int(budget as i64)),
        (
            "logical_candidate_count",
            ConfigValue::Int(ledger.logical_candidate_count as i64),
        ),
        ("samples", ConfigValue::Int(samples as i64)),
        ("seed", ConfigValue::Int(seed as i64)),
        (
            "exact_language_cost_histogram",
            ConfigValue::map(
                histogram
                    .into_iter()
                    .map(|(cost, count)| (cost.to_string(), ConfigValue::Int(i64::from(count)))),
            ),
        ),
    ]);
    write_new(&output, &content)?;
    Ok(format!(
        "five-input pilot {}\nhash {}",
        output.display(),
        compact_content_hash(&content)
    ))
}

fn manifest_cli(arguments: &[String]) -> Result<String, String> {
    let options = options(arguments)?;
    reject_unknown(
        &options,
        &[
            "--pilot",
            "--output",
            "--inspected-by",
            "--note",
            "--seed",
            "--streams",
            "--tasks",
            "--bins",
        ],
    )?;
    let pilot_path = required_path(&options, "--pilot")?;
    let output = required_path(&options, "--output")?;
    let inspected_by = required(&options, "--inspected-by")?;
    let note = required(&options, "--note")?;
    let seed = number(&options, "--seed", 30_060_602)?;
    let streams = number(&options, "--streams", 2)? as u32;
    let tasks_per_stream = number(&options, "--tasks", 30)? as usize;
    let bins = parse_bins(
        options
            .get("--bins")
            .map(String::as_str)
            .unwrap_or("7-8,9-10,11-12"),
    )?;
    let pilot = read_value(&pilot_path)?;
    require_extension(&pilot)?;
    validate_bins_against_pilot(&bins, &pilot)?;
    let pilot_hash = compact_content_hash(&pilot);
    let budget = integer(&pilot, "ledger_budget")? as u64;

    let mut tasks = Vec::with_capacity(streams as usize * tasks_per_stream);
    let mut audit = Vec::with_capacity(tasks.capacity());
    for stream_id in 0..streams {
        let mut rng = Rng::from_purpose(seed, &format!("five_input/manifest/{stream_id}"));
        let mut selected = 0usize;
        let mut attempts = 0usize;
        while selected < tasks_per_stream && attempts < 128 {
            let programs: Vec<_> = (0..32).map(|_| random_program(&mut rng, 4)).collect();
            let targets = programs
                .iter()
                .map(|program| {
                    evaluate_truth_table_5(program, &Library::new(), &[])
                        .map_err(|error| error.to_string())
                })
                .collect::<Result<Vec<_>, _>>()?;
            let ledger = price_targets(&SearchLibrary::base(), targets, budget)?;
            for program in programs {
                if selected == tasks_per_stream {
                    break;
                }
                let target = evaluate_truth_table_5(&program, &Library::new(), &[])
                    .map_err(|error| error.to_string())?;
                let Some(cost) = ledger.prices[&target].language_cost else {
                    continue;
                };
                let bin = selected % bins.len();
                if !(bins[bin].0..=bins[bin].1).contains(&cost)
                    || tasks.iter().any(|task: &ExtensionTask| {
                        task.stream_id == stream_id && task.target == target
                    })
                {
                    continue;
                }
                tasks.push(ExtensionTask {
                    stream_id,
                    task_index: selected,
                    target,
                    base_cost: cost,
                });
                audit.push(ConfigValue::map([
                    ("hidden_program", ConfigValue::str(to_text(&program))),
                    ("stream_id", ConfigValue::Int(i64::from(stream_id))),
                    ("task_index", ConfigValue::Int(selected as i64)),
                ]));
                selected += 1;
            }
            attempts += 1;
        }
        if selected != tasks_per_stream {
            return Err(format!(
                "could not fill stream {stream_id}; choose bins shown by the pilot or increase its ledger budget"
            ));
        }
    }
    let manifest = ExtensionManifest {
        seed,
        pilot_hash,
        budget,
        bins,
        tasks,
    };
    fs::create_dir_all(&output).map_err(|error| error.to_string())?;
    let manifest_path = output.join("five_input_manifest.json");
    let audit_path = output.join("five_input_audit.json");
    if manifest_path.exists() || audit_path.exists() {
        return Err(format!(
            "extension artifact already exists in {}",
            output.display()
        ));
    }
    write_new(&manifest_path, &manifest.value())?;
    write_new(
        &audit_path,
        &ConfigValue::map([
            ("extension_provenance", ConfigValue::str(PROVENANCE)),
            ("inspection_note", ConfigValue::str(note)),
            ("inspected_by", ConfigValue::str(inspected_by)),
            ("manifest_hash", ConfigValue::str(manifest.hash())),
            ("hidden_programs", ConfigValue::List(audit)),
        ]),
    )?;
    Ok(format!(
        "five-input manifest {}\nhash {}",
        manifest_path.display(),
        manifest.hash()
    ))
}

fn run_cli(arguments: &[String]) -> Result<String, String> {
    let options = options(arguments)?;
    reject_unknown(
        &options,
        &[
            "--manifest",
            "--output",
            "--checkpoint",
            "--window",
            "--library-bound",
        ],
    )?;
    let manifest_path = required_path(&options, "--manifest")?;
    let output = required_path(&options, "--output")?;
    let checkpoint = number(&options, "--checkpoint", 10)? as usize;
    let window = number(&options, "--window", 30)? as usize;
    let library_bound = number(&options, "--library-bound", 4)? as usize;
    if checkpoint == 0 || window == 0 || library_bound == 0 {
        return Err("checkpoint, window, and library-bound must be positive".to_owned());
    }
    let manifest = load_manifest(&manifest_path)?;
    let mut rows = Vec::new();
    for policy in ["FLAT", "WINDOW-C"] {
        for stream_id in stream_ids(&manifest.tasks) {
            let stream_tasks: Vec<_> = manifest
                .tasks
                .iter()
                .filter(|task| task.stream_id == stream_id)
                .cloned()
                .collect();
            let mut solutions = Vec::new();
            let mut library = SearchLibrary::base();
            for block in stream_tasks.chunks(checkpoint) {
                if policy == "WINDOW-C" && !solutions.is_empty() {
                    library = window_library(&solutions, window, library_bound)?;
                }
                let targets: Vec<_> = block.iter().map(|task| task.target).collect();
                let ledger = price_targets(&library, targets, manifest.budget)?;
                for task in block {
                    let price = &ledger.prices[&task.target];
                    if let Some(program) = &price.representative {
                        // History is base-expanded before the next WINDOW-C
                        // update, so no inactive prior abstraction can leak.
                        solutions.push(
                            expand(program, library.abstractions())
                                .map_err(|error| error.to_string())?,
                        );
                    }
                    rows.push(ConfigValue::map([
                        ("base_language_cost", ConfigValue::Int(i64::from(task.base_cost))),
                        ("charged_cost", ConfigValue::Int(price.discovery_rank.unwrap_or(manifest.budget) as i64)),
                        ("discovery_rank", price.discovery_rank.map_or(ConfigValue::Null, |rank| ConfigValue::Int(rank as i64))),
                        ("policy", ConfigValue::str(policy)),
                        ("solved", ConfigValue::Bool(price.solved)),
                        ("stream_id", ConfigValue::Int(i64::from(stream_id))),
                        ("target_truth_table", ConfigValue::str(serialize_truth_table(task.target))),
                        ("task_index", ConfigValue::Int(task.task_index as i64)),
                    ]));
                }
            }
        }
    }
    let value = ConfigValue::map([
        ("extension_provenance", ConfigValue::str(PROVENANCE)),
        (
            "headline_policies",
            ConfigValue::List(vec![ConfigValue::str("FLAT"), ConfigValue::str("WINDOW-C")]),
        ),
        ("manifest_hash", ConfigValue::str(manifest.hash())),
        ("window", ConfigValue::Int(window as i64)),
        ("checkpoint", ConfigValue::Int(checkpoint as i64)),
        ("library_bound", ConfigValue::Int(library_bound as i64)),
        ("rows", ConfigValue::List(rows)),
    ]);
    write_new(&output, &value)?;
    Ok(format!(
        "five-input run {}\nhash {}",
        output.display(),
        compact_content_hash(&value)
    ))
}

fn window_library(
    solutions: &[Node],
    window: usize,
    bound: usize,
) -> Result<SearchLibrary, String> {
    let corpus: Vec<_> = solutions.iter().rev().take(window).cloned().collect();
    let provenance = corpus
        .iter()
        .enumerate()
        .map(|(task_index, solution)| {
            TaskSolutionProvenance::from_expanded_5(task_index, solution.clone())
                .map_err(|error| error.to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mined = mine_with_seed_in_domain(
        &corpus,
        &Library::new(),
        &MineConfig {
            iterations: bound,
            ..MineConfig::default()
        },
        NUM_INPUTS,
    )
    .map_err(|error| error.to_string())?;
    let filter = CandidateFilter::new(CandidateFilterConfig::default())
        .map_err(|error| error.to_string())?;
    let filtered = filter
        .filter(&mined, &provenance)
        .map_err(|error| error.to_string())?;
    let closure = filter
        .close_dependencies(&mined, &filtered, &provenance, 0.0)
        .map_err(|error| error.to_string())?;
    let definitions = closure
        .abstractions
        .iter()
        .take(bound)
        .map(|candidate| {
            (
                candidate.concept_id().to_owned(),
                candidate.abstraction.clone(),
            )
        })
        .collect();
    build_library(definitions, 0.0).map_err(|error| error.to_string())
}

fn random_program(rng: &mut Rng, depth: u32) -> Node {
    if depth == 0 || rng.next_below(4) == 0 {
        return Node::variable(rng.next_below(u64::from(NUM_INPUTS)) as u32);
    }
    match rng.next_below(3) {
        0 => Node::primitive(PrimitiveOperator::Not, vec![random_program(rng, depth - 1)]),
        1 => Node::primitive(
            PrimitiveOperator::And,
            vec![
                random_program(rng, depth - 1),
                random_program(rng, depth - 1),
            ],
        ),
        _ => Node::primitive(
            PrimitiveOperator::Or,
            vec![
                random_program(rng, depth - 1),
                random_program(rng, depth - 1),
            ],
        ),
    }
}

fn stream_ids(tasks: &[ExtensionTask]) -> BTreeSet<u32> {
    tasks.iter().map(|task| task.stream_id).collect()
}

fn options(arguments: &[String]) -> Result<BTreeMap<String, String>, String> {
    if arguments
        .iter()
        .any(|argument| argument == "--help" || argument == "-h")
    {
        return Err(usage().to_owned());
    }
    if !arguments.len().is_multiple_of(2) {
        return Err("five-input options require values".to_owned());
    }
    let mut values = BTreeMap::new();
    for pair in arguments.chunks_exact(2) {
        if !pair[0].starts_with("--") || values.insert(pair[0].clone(), pair[1].clone()).is_some() {
            return Err(format!("invalid or duplicate option {}", pair[0]));
        }
    }
    Ok(values)
}

fn reject_unknown(options: &BTreeMap<String, String>, allowed: &[&str]) -> Result<(), String> {
    if let Some(name) = options
        .keys()
        .find(|name| !allowed.contains(&name.as_str()))
    {
        return Err(format!("unknown option {name}"));
    }
    Ok(())
}

fn required<'a>(options: &'a BTreeMap<String, String>, name: &str) -> Result<&'a str, String> {
    options
        .get(name)
        .map(String::as_str)
        .ok_or_else(|| format!("{name} is required"))
}

fn required_path(options: &BTreeMap<String, String>, name: &str) -> Result<PathBuf, String> {
    Ok(PathBuf::from(required(options, name)?))
}

fn number(options: &BTreeMap<String, String>, name: &str, default: u64) -> Result<u64, String> {
    options.get(name).map_or(Ok(default), |value| {
        value
            .parse()
            .map_err(|_| format!("{name} must be an integer"))
    })
}

fn parse_bins(value: &str) -> Result<Vec<(u32, u32)>, String> {
    let bins: Vec<_> = value
        .split(',')
        .map(|part| {
            let Some((low, high)) = part.split_once('-') else {
                return Err("bins must be A-B,C-D,E-F".to_owned());
            };
            let low = low
                .parse()
                .map_err(|_| "bins must be integers".to_owned())?;
            let high = high
                .parse()
                .map_err(|_| "bins must be integers".to_owned())?;
            if low > high {
                return Err("bin lower endpoint exceeds upper endpoint".to_owned());
            }
            Ok((low, high))
        })
        .collect::<Result<_, _>>()?;
    if bins.len() != 3 {
        return Err("five-input extension requires exactly three pilot-selected bins".to_owned());
    }
    Ok(bins)
}

fn validate_bins_against_pilot(bins: &[(u32, u32)], pilot: &ConfigValue) -> Result<(), String> {
    let histogram = pilot
        .as_map()
        .and_then(|map| map.get("exact_language_cost_histogram"))
        .and_then(ConfigValue::as_map)
        .ok_or_else(|| "pilot has no exact language-cost histogram".to_owned())?;
    for &(low, high) in bins {
        let represented = histogram.keys().any(|cost| {
            cost.parse::<u32>()
                .is_ok_and(|cost| (low..=high).contains(&cost))
        });
        if !represented {
            return Err(format!(
                "bin {low}-{high} was not observed in the supplied five-input pilot"
            ));
        }
    }
    Ok(())
}

fn write_new(path: &Path, value: &ConfigValue) -> Result<(), String> {
    if path.exists() {
        return Err(format!("artifact already exists: {}", path.display()));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    fs::write(path, canonical_config_serialization(value) + "\n").map_err(|error| error.to_string())
}

fn read_value(path: &Path) -> Result<ConfigValue, String> {
    parse_json(&fs::read_to_string(path).map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())
}

fn require_extension(value: &ConfigValue) -> Result<(), String> {
    let map = value
        .as_map()
        .ok_or_else(|| "extension artifact must be an object".to_owned())?;
    if map
        .get("extension_provenance")
        .and_then(ConfigValue::as_str)
        != Some(PROVENANCE)
        || map.get("input_count").and_then(ConfigValue::as_int) != Some(i64::from(NUM_INPUTS))
    {
        return Err("artifact is not a five-input sparse-ledger extension artifact".to_owned());
    }
    Ok(())
}

fn integer(value: &ConfigValue, name: &str) -> Result<i64, String> {
    value
        .as_map()
        .and_then(|map| map.get(name))
        .and_then(ConfigValue::as_int)
        .ok_or_else(|| format!("missing integer {name}"))
}

fn load_manifest(path: &Path) -> Result<ExtensionManifest, String> {
    let value = read_value(path)?;
    require_extension(&value)?;
    let map = value.as_map().unwrap();
    let stored_hash = map
        .get("manifest_hash")
        .and_then(ConfigValue::as_str)
        .ok_or_else(|| "missing manifest_hash".to_owned())?;
    let mut content = map.clone();
    content.remove("manifest_hash");
    if compact_content_hash(&ConfigValue::Map(content.clone())) != stored_hash {
        return Err("five-input manifest hash mismatch".to_owned());
    }
    let tasks = content
        .get("tasks")
        .and_then(ConfigValue::as_list)
        .ok_or_else(|| "missing tasks".to_owned())?
        .iter()
        .map(|value| {
            let row = value
                .as_map()
                .ok_or_else(|| "invalid task row".to_owned())?;
            Ok(ExtensionTask {
                stream_id: row
                    .get("stream_id")
                    .and_then(ConfigValue::as_int)
                    .ok_or_else(|| "invalid stream_id".to_owned())?
                    as u32,
                task_index: row
                    .get("task_index")
                    .and_then(ConfigValue::as_int)
                    .ok_or_else(|| "invalid task_index".to_owned())?
                    as usize,
                target: deserialize_truth_table(
                    row.get("target_truth_table")
                        .and_then(ConfigValue::as_str)
                        .ok_or_else(|| "invalid target_truth_table".to_owned())?,
                )?,
                base_cost: row
                    .get("base_language_cost")
                    .and_then(ConfigValue::as_int)
                    .ok_or_else(|| "invalid base_language_cost".to_owned())?
                    as u32,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(ExtensionManifest {
        seed: integer(&ConfigValue::Map(content.clone()), "seed")? as u64,
        pilot_hash: content
            .get("pilot_hash")
            .and_then(ConfigValue::as_str)
            .ok_or_else(|| "missing pilot_hash".to_owned())?
            .to_owned(),
        budget: integer(&ConfigValue::Map(content.clone()), "ledger_budget")? as u64,
        bins: content
            .get("bins")
            .and_then(ConfigValue::as_list)
            .ok_or_else(|| "missing bins".to_owned())?
            .iter()
            .map(|bin| {
                let values = bin.as_list().ok_or_else(|| "invalid bin".to_owned())?;
                if values.len() != 2 {
                    return Err("invalid bin".to_owned());
                }
                Ok((
                    values[0].as_int().ok_or_else(|| "invalid bin".to_owned())? as u32,
                    values[1].as_int().ok_or_else(|| "invalid bin".to_owned())? as u32,
                ))
            })
            .collect::<Result<_, String>>()?,
        tasks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_input_variable_order_is_exact() {
        assert_eq!(variable(0).unwrap(), 0xFFFF_0000);
        assert_eq!(variable(4).unwrap(), 0xAAAA_AAAA);
        assert_eq!(serialize_truth_table(variable(0).unwrap()), "0xFFFF0000");
    }

    #[test]
    fn ledger_is_sparse_and_prices_base_targets() {
        let x4 = variable(4).unwrap();
        let target = x4 & !variable(0).unwrap();
        let ledger = price_targets(&SearchLibrary::base(), [x4, target], 10_000).unwrap();
        assert_eq!(ledger.prices.len(), 2);
        assert_eq!(ledger.prices[&x4].discovery_rank, Some(5));
        assert!(ledger.prices[&target].solved);
        assert!(ledger.prices[&target].representative.is_some());
    }

    #[test]
    fn ledger_never_ranks_beyond_its_budget() {
        let x4 = variable(4).unwrap();
        let ledger = price_targets(&SearchLibrary::base(), [x4], 2).unwrap();
        assert_eq!(ledger.logical_candidate_count, 2);
        assert!(!ledger.prices[&x4].solved);
    }

    #[test]
    fn five_input_ast_evaluation_honors_x4() {
        let node = Node::primitive(
            PrimitiveOperator::And,
            vec![Node::variable(0), Node::variable(4)],
        );
        assert_eq!(
            evaluate_truth_table_5(&node, &Library::new(), &[]).unwrap(),
            0xAAAA_0000
        );
    }

    #[test]
    fn five_input_miner_verifies_rewrites_in_the_extension_domain() {
        let program = Node::primitive(
            PrimitiveOperator::And,
            vec![
                Node::primitive(
                    PrimitiveOperator::Or,
                    vec![Node::variable(4), Node::variable(0)],
                ),
                Node::primitive(
                    PrimitiveOperator::Or,
                    vec![Node::variable(4), Node::variable(0)],
                ),
            ],
        );
        let mined = mine_with_seed_in_domain(
            &[program.clone(), program.clone(), program],
            &Library::new(),
            &MineConfig {
                iterations: 1,
                ..MineConfig::default()
            },
            NUM_INPUTS,
        )
        .unwrap();
        assert!(!mined.rewritten.is_empty());
        crate::mine::assert_semantic_equivalence_5(
            &mined.source_corpus,
            &Library::new(),
            &mined.rewritten,
            &mined.library,
        )
        .unwrap();
    }
}
