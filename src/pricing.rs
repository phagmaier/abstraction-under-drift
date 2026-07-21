//! Discovery-index pricing and cache reuse for active operator libraries (§7).
//!
//! Pricing runs the canonical reference enumerator once, materializes dense
//! tables for all 65,536 four-input truth tables, and then answers target
//! searches by constant-time lookup.  Logical results never depend on runtime,
//! memory instrumentation, cache state, or non-search abstraction metadata.
//!
//! # Sentinels
//!
//! The dense tables are flat arrays indexed directly by truth table, with the
//! maximum value of each element type reserved as "not reached":
//! [`UNSEEN_RANK`], [`UNSEEN_COST`], and [`UNSEEN_REPRESENTATIVE`].  Candidate
//! ranks are one-based and language costs are positive, so the sentinels are
//! unambiguous rather than merely unlikely.
//!
//! # Instrumentation
//!
//! [`PricedLibrary::runtime_seconds`] and [`PricedLibrary::peak_memory_bytes`]
//! are observational only.  The Python implementation measured peak memory with
//! `tracemalloc`, which tracks interpreter allocations; Rust has no equivalent,
//! so [`peak_memory_bytes`] reports the OS's process-wide high-water mark
//! instead.  The number therefore is not comparable across the two ports — which
//! is fine, because nothing logical may read it.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use sha2::{Digest, Sha256};

use crate::abstraction::SearchLibrary;
use crate::ast::Node;
use crate::enumerator::{
    CandidateCount, CandidatePartitionKey, CostModel, EnumerationResult, EnumeratorInputs,
    StopStatus, enumerate_programs,
};
use crate::errors::PricingError;
use crate::operators::library_pricing_signature;
use crate::schemas::{
    ConfigValue, DSL_VERSION, ENUMERATION_ORDER_VERSION, canonical_compact_json, parse_json,
};
use crate::semantics::{MASK_16, TruthTable};

// ---------------------------------------------------------------------------
// 7.1  Dense-table shape and sentinels
// ---------------------------------------------------------------------------

/// One entry per four-input truth table: 65,536.
pub const TABLE_SIZE: usize = MASK_16 as usize + 1;

/// Dense discovery-table sentinel. Candidate ranks are one-based, so it is unambiguous.
pub const UNSEEN_RANK: u64 = u64::MAX;

/// Dense minimal-cost sentinel; valid language costs are positive.
pub const UNSEEN_COST: u64 = u64::MAX;

/// Dense AST-store-reference sentinel; at most 65,536 representatives are retained.
pub const UNSEEN_REPRESENTATIVE: u32 = u32::MAX;

/// Largest budget that can be represented without colliding with [`UNSEEN_RANK`].
pub const MAX_CANDIDATE_RANK: u64 = UNSEEN_RANK - 1;

// ---------------------------------------------------------------------------
// 7.2  Result records
// ---------------------------------------------------------------------------

/// Structured failure metadata from a reference-enumerator pricing run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PricingFailure {
    pub status: StopStatus,
    pub message: String,
}

/// Immutable aggregate and grouped logical-candidate instrumentation.
///
/// The grouped vectors are sorted: by cost ascending, by operator id, and by
/// `(language_cost, operator_id, child_costs)` — the ordering
/// [`CandidatePartitionKey`]'s derived [`Ord`] already gives, and the same
/// ordering the Python snapshot applied explicitly before freezing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PricingCandidateCounts {
    pub total: CandidateCount,
    pub by_cost: Vec<(u32, CandidateCount)>,
    pub by_operator: Vec<(String, CandidateCount)>,
    pub by_child_cost_partition: Vec<(CandidatePartitionKey, CandidateCount)>,
}

/// Exact result of looking up one target in a priced discovery table.
///
/// `discovery_rank` and `language_cost` are `None` exactly when `solved` is
/// false; an unsolved target is charged the full budget and has no
/// representative.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskPrice {
    pub solved: bool,
    pub discovery_rank: Option<u64>,
    pub charged_cost: u64,
    pub representative_ast: Option<Node>,
    pub language_cost: Option<u64>,
}

/// Immutable discovery-index output for one search library and budget.
///
/// Ranks and minimal costs are `u64` — exact for every accepted budget, with the
/// maximum value reserved as the unseen sentinel.  Representative references are
/// `u32` indices into [`representative_asts`](PricedLibrary::representative_asts);
/// their maximum value is the unseen sentinel.
///
/// The three dense tables are private and exposed only as shared slices, which
/// is how a value that has been handed out of a [`PricingCache`] stays immutable
/// for every holder.
#[derive(Debug, Clone, PartialEq)]
pub struct PricedLibrary {
    pub library_hash: String,
    pub budget: u64,
    pub cost_model_id: String,
    pub base_dsl_version: String,
    pub enumeration_order_version: String,
    pub operator_signature: String,
    pub status: StopStatus,
    pub failure: Option<PricingFailure>,
    pub logical_candidate_count: u64,
    pub retained_count: usize,
    pub candidate_counts: PricingCandidateCounts,
    pub discovery_table_hash: String,
    pub runtime_seconds: f64,
    pub peak_memory_bytes: Option<u64>,

    discovery_rank: Box<[u64]>,
    representative_ref: Box<[u32]>,
    minimal_cost: Box<[u64]>,
    representative_asts: Vec<Node>,
}

impl PricedLibrary {
    /// Discovery rank per truth table, [`UNSEEN_RANK`] where not reached.
    pub fn discovery_rank(&self) -> &[u64] {
        &self.discovery_rank
    }

    /// Index into [`representative_asts`](Self::representative_asts) per truth
    /// table, [`UNSEEN_REPRESENTATIVE`] where not reached.
    pub fn representative_ref(&self) -> &[u32] {
        &self.representative_ref
    }

    /// Descriptive alias for [`representative_ref`](Self::representative_ref).
    pub fn representative_reference(&self) -> &[u32] {
        self.representative_ref()
    }

    /// Minimal language cost per truth table, [`UNSEEN_COST`] where not reached.
    pub fn minimal_cost(&self) -> &[u64] {
        &self.minimal_cost
    }

    /// Retained representative programs, ordered by ascending discovery rank.
    pub fn representative_asts(&self) -> &[Node] {
        &self.representative_asts
    }

    /// Return exact solved status, rank, charge, AST, and language cost.
    ///
    /// Unseen targets are charged exactly the fixed budget.  No rank beyond the
    /// enumerated budget is estimated.  Failed pricing runs cannot be queried,
    /// preventing partial enumerator state from being used silently.
    ///
    /// The Python implementation additionally rejected out-of-range truth
    /// tables; here [`TruthTable`] is a `u16`, so an invalid one is
    /// unrepresentable and the check has nothing to reject.
    pub fn lookup(&self, tt: TruthTable) -> Result<TaskPrice, PricingError> {
        if let Some(failure) = &self.failure {
            return Err(PricingError::FailedPricing {
                library_hash: self.library_hash.clone(),
                message: failure.message.clone(),
            });
        }

        let rank = self.discovery_rank[tt as usize];
        if rank == UNSEEN_RANK {
            return Ok(TaskPrice {
                solved: false,
                discovery_rank: None,
                charged_cost: self.budget,
                representative_ast: None,
                language_cost: None,
            });
        }

        let reference = self.representative_ref[tt as usize];
        let language_cost = self.minimal_cost[tt as usize];
        if reference == UNSEEN_REPRESENTATIVE || language_cost == UNSEEN_COST {
            return Err(PricingError::CorruptTable { semantics: tt });
        }
        Ok(TaskPrice {
            solved: true,
            discovery_rank: Some(rank),
            charged_cost: rank.min(self.budget),
            representative_ast: Some(self.representative_asts[reference as usize].clone()),
            language_cost: Some(language_cost),
        })
    }
}

// ---------------------------------------------------------------------------
// 7.3  Price key
// ---------------------------------------------------------------------------

fn validate_budget(budget: u64) -> Result<(), PricingError> {
    // Python also had to reject negative and non-integer budgets; `u64` does
    // both at the type level, leaving only the capacity ceiling to check.
    if budget > MAX_CANDIDATE_RANK {
        return Err(PricingError::BudgetTooLarge {
            budget,
            max: MAX_CANDIDATE_RANK,
        });
    }
    Ok(())
}

/// Hash every search-relevant property of a priced library.
///
/// Display names, abstraction bodies/realizations, policy ownership, and lineage
/// are excluded because they cannot affect logical enumeration when operator
/// semantics and effective search weights are unchanged.
///
/// The operator signature is re-serialized through [`parse_json`] and
/// [`canonical_compact_json`] rather than concatenated, exactly as the Python
/// implementation round-tripped it through `json.loads`/`json.dumps`: the
/// signature itself is emitted with `json.dumps` default separators, but the
/// hashed payload uses compact ones, and the digest depends on that difference.
pub fn library_hash(
    library: &SearchLibrary,
    budget: u64,
    cost_model: &CostModel,
) -> Result<String, PricingError> {
    validate_budget(budget)?;
    let operator_signature = library_pricing_signature(library.operators());
    let payload = ConfigValue::map([
        ("base_dsl_version", ConfigValue::str(DSL_VERSION)),
        ("budget", ConfigValue::Int(budget as i64)),
        ("cost_model_id", ConfigValue::str(cost_model.model_id())),
        (
            "enumeration_order_version",
            ConfigValue::str(ENUMERATION_ORDER_VERSION),
        ),
        ("operators", parse_json(&operator_signature)?),
    ]);
    let canonical = canonical_compact_json(&payload);
    Ok(Sha256::digest(canonical.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

// ---------------------------------------------------------------------------
// 7.4  Pricing
// ---------------------------------------------------------------------------

/// Run the reference enumerator once and materialize an immutable price table.
pub fn price_library(
    library: &SearchLibrary,
    budget: u64,
    cost_model: &CostModel,
) -> Result<PricedLibrary, PricingError> {
    price_library_with_ceiling(library, budget, cost_model, None)
}

/// [`price_library`] under §17's hard per-library resource ceiling.
///
/// The ceiling bounds *logical candidate applications*, not wall-clock time, so
/// a breach is as deterministic as the enumeration order itself: the same
/// library under the same ceiling fails identically on every machine.  A breach
/// is reported as a [`PricedLibrary`] whose `failure` is set — never as an
/// `Err` — because §17 requires it to be a recorded policy failure that
/// consumes the block's task budget rather than a row missing from the results.
pub fn price_library_with_ceiling(
    library: &SearchLibrary,
    budget: u64,
    cost_model: &CostModel,
    resource_ceiling: Option<u64>,
) -> Result<PricedLibrary, PricingError> {
    // Library construction and pricing are separate steps, so enforce closure
    // at the boundary too: no malformed or dangling vocabulary can be priced.
    library.validate()?;
    validate_budget(budget)?;
    let price_hash = library_hash(library, budget, cost_model)?;
    let operator_signature = library_pricing_signature(library.operators());

    let mut inputs = EnumeratorInputs::new(library.operators().to_vec(), budget)
        .with_abstraction_library(library.abstractions().clone())
        .with_cost_model(cost_model.clone());
    if let Some(ceiling) = resource_ceiling {
        inputs = inputs.with_resource_ceiling(ceiling);
    }

    let start = Instant::now();
    let result = enumerate_programs(inputs);
    let runtime_seconds = start.elapsed().as_secs_f64();
    let peak = peak_memory_bytes();
    let result = result?;

    let mut discovery_rank = vec![UNSEEN_RANK; TABLE_SIZE].into_boxed_slice();
    let mut representative_ref = vec![UNSEEN_REPRESENTATIVE; TABLE_SIZE].into_boxed_slice();
    let mut minimal_cost = vec![UNSEEN_COST; TABLE_SIZE].into_boxed_slice();

    // Representatives are stored in discovery order, so a reference index is
    // itself a rank ordering — the AST store needs no separate sort key.
    let mut representatives: Vec<_> = result.representatives.values().collect();
    representatives.sort_by_key(|rep| rep.discovery_rank);

    let mut representative_asts = Vec::with_capacity(representatives.len());
    for (reference, representative) in representatives.iter().enumerate() {
        let tt = representative.semantics as usize;
        discovery_rank[tt] = u64::from(representative.discovery_rank);
        representative_ref[tt] = reference as u32;
        minimal_cost[tt] = u64::from(representative.language_cost);
        representative_asts.push(representative.ast.clone());
    }

    Ok(PricedLibrary {
        library_hash: price_hash,
        budget,
        cost_model_id: cost_model.model_id().to_owned(),
        base_dsl_version: DSL_VERSION.to_owned(),
        enumeration_order_version: ENUMERATION_ORDER_VERSION.to_owned(),
        operator_signature,
        status: result.status,
        failure: failure_for(&result),
        logical_candidate_count: result.logical_candidate_rank,
        retained_count: result.retained_count(),
        candidate_counts: candidate_counts(&result),
        discovery_table_hash: result.discovery_table_hash.clone(),
        runtime_seconds,
        peak_memory_bytes: peak,
        discovery_rank,
        representative_ref,
        minimal_cost,
        representative_asts,
    })
}

fn candidate_counts(result: &EnumerationResult) -> PricingCandidateCounts {
    let counters = &result.candidate_counters;
    // The counters are already `BTreeMap`s, so collecting preserves the sorted
    // order the Python implementation had to reimpose with an explicit `sorted`.
    let by_cost: Vec<(u32, CandidateCount)> =
        counters.by_cost.iter().map(|(&k, &v)| (k, v)).collect();
    let by_operator = counters
        .by_operator
        .iter()
        .map(|(k, &v)| (k.clone(), v))
        .collect();
    let by_child_cost_partition = counters
        .by_child_cost_partition
        .iter()
        .map(|(k, &v)| (k.clone(), v))
        .collect();

    let mut total = CandidateCount::default();
    for (_, count) in &by_cost {
        total.raw_tuples += count.raw_tuples;
        total.symmetry_pruned += count.symmetry_pruned;
        total.considered += count.considered;
        total.retained += count.retained;
        total.duplicates += count.duplicates;
    }

    PricingCandidateCounts {
        total,
        by_cost,
        by_operator,
        by_child_cost_partition,
    }
}

fn failure_for(result: &EnumerationResult) -> Option<PricingFailure> {
    if !matches!(
        result.status,
        StopStatus::ResourceCeilingFailure | StopStatus::InternalError
    ) {
        return None;
    }
    Some(PricingFailure {
        status: result.status,
        message: result
            .error
            .clone()
            .unwrap_or_else(|| result.status.as_str().to_owned()),
    })
}

/// Process peak resident memory, when the host OS exposes it.
///
/// Reads `VmHWM` from `/proc/self/status` on Linux and reports `None` anywhere
/// else, so a run on an unsupported platform records "not measured" rather than
/// a fabricated zero.  Purely observational; see the module docs.
pub fn peak_memory_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let line = status.lines().find(|l| l.starts_with("VmHWM:"))?;
        let kilobytes: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(kilobytes * 1024)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

// ---------------------------------------------------------------------------
// 7.5  Cache
// ---------------------------------------------------------------------------

/// Observable cache accounting; never part of logical pricing results.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PricingCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub entries: usize,
}

/// In-memory cache keyed only by the full search-relevant library hash.
///
/// Entries are handed out as [`Rc`] so a hit shares the ~1 MiB of dense tables
/// rather than copying them, while [`PricedLibrary`]'s private fields keep the
/// shared value immutable.
/// The resource ceiling is **not** part of [`library_hash`], because a ceiling
/// changes only whether an enumeration completes, never the order it enumerates
/// in.  That makes a cache shared across two different ceilings ambiguous, so
/// the first priced entry pins the ceiling for the cache's lifetime and a later
/// mismatch is an error rather than a silent reuse of the wrong table.
#[derive(Debug, Default)]
pub struct PricingCache {
    entries: HashMap<String, Rc<PricedLibrary>>,
    resource_ceiling: Option<Option<u64>>,
    hits: u64,
    misses: u64,
}

impl PricingCache {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Hit/miss counts and current entry count.
    pub fn stats(&self) -> PricingCacheStats {
        PricingCacheStats {
            hits: self.hits,
            misses: self.misses,
            entries: self.entries.len(),
        }
    }

    /// Drop entries and reset accounting without touching any enumerator state.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.resource_ceiling = None;
        self.hits = 0;
        self.misses = 0;
    }

    /// Reuse a verified immutable price, or run an entirely fresh enumerator.
    pub fn price(
        &mut self,
        library: &SearchLibrary,
        budget: u64,
        cost_model: &CostModel,
    ) -> Result<Rc<PricedLibrary>, PricingError> {
        self.price_with_ceiling(library, budget, cost_model, None)
    }

    /// [`PricingCache::price`] under a §17 resource ceiling.
    ///
    /// Reusing one cache across policies and streams is the §17 escalation step
    /// that makes the core run affordable, and it is a *pure* optimization: a
    /// hit is returned only when the full search-relevant library hash, operator
    /// signature, budget, and cost model all match, so no recorded number can
    /// differ from a run with the cache disabled.
    pub fn price_with_ceiling(
        &mut self,
        library: &SearchLibrary,
        budget: u64,
        cost_model: &CostModel,
        resource_ceiling: Option<u64>,
    ) -> Result<Rc<PricedLibrary>, PricingError> {
        match self.resource_ceiling {
            None => self.resource_ceiling = Some(resource_ceiling),
            Some(pinned) if pinned != resource_ceiling => {
                return Err(PricingError::CacheCeilingMismatch {
                    pinned: describe_ceiling(pinned),
                    requested: describe_ceiling(resource_ceiling),
                });
            }
            Some(_) => {}
        }

        // Validate even on a cache hit: a cached price for the same operator
        // signature must not make an invalid realization silently acceptable.
        library.validate()?;
        let expected_hash = library_hash(library, budget, cost_model)?;
        let expected_signature = library_pricing_signature(library.operators());

        if let Some(cached) = self.entries.get(&expected_hash) {
            if !matches(
                cached,
                &expected_hash,
                &expected_signature,
                budget,
                cost_model.model_id(),
            ) {
                return Err(PricingError::CacheMetadataMismatch {
                    library_hash: expected_hash,
                });
            }
            self.hits += 1;
            return Ok(Rc::clone(cached));
        }

        self.misses += 1;
        let priced = Rc::new(price_library_with_ceiling(
            library,
            budget,
            cost_model,
            resource_ceiling,
        )?);
        if !matches(
            &priced,
            &expected_hash,
            &expected_signature,
            budget,
            cost_model.model_id(),
        ) {
            return Err(PricingError::FreshPricingMetadataMismatch);
        }
        self.entries.insert(expected_hash, Rc::clone(&priced));
        Ok(priced)
    }
}

/// Render a ceiling for an error message, distinguishing "none" from a value.
fn describe_ceiling(ceiling: Option<u64>) -> String {
    match ceiling {
        None => "none".to_owned(),
        Some(value) => value.to_string(),
    }
}

fn matches(
    priced: &PricedLibrary,
    expected_hash: &str,
    expected_signature: &str,
    budget: u64,
    cost_model_id: &str,
) -> bool {
    priced.library_hash == expected_hash
        && priced.operator_signature == expected_signature
        && priced.budget == budget
        && priced.cost_model_id == cost_model_id
        && priced.base_dsl_version == DSL_VERSION
        && priced.enumeration_order_version == ENUMERATION_ORDER_VERSION
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enumerator::core_cost_model;
    use crate::semantics::{X0, X1, tt_and};

    fn base() -> SearchLibrary {
        SearchLibrary::base()
    }

    #[test]
    fn budget_beyond_the_rank_capacity_is_rejected() {
        assert!(matches!(
            library_hash(&base(), UNSEEN_RANK, &core_cost_model()),
            Err(PricingError::BudgetTooLarge { .. })
        ));
    }

    #[test]
    fn library_hash_ignores_metadata_but_not_budget() {
        let model = core_cost_model();
        let plain = library_hash(&base(), 500, &model).unwrap();
        let annotated = base().with_lineage_metadata(
            [("origin".to_owned(), ConfigValue::str("run-7"))]
                .into_iter()
                .collect(),
        );

        assert_eq!(library_hash(&annotated, 500, &model).unwrap(), plain);
        assert_ne!(library_hash(&base(), 501, &model).unwrap(), plain);
        assert_eq!(plain.len(), 64);
    }

    #[test]
    fn pricing_rejects_a_library_with_dangling_definitions_before_enumeration() {
        let mut definitions = crate::abstraction::AbstractionLibrary::new();
        definitions.insert(
            "dangling".to_owned(),
            crate::ast::Abstraction::new(
                "dangling",
                1,
                Node::abstraction("missing", vec![Node::parameter(0)]),
            ),
        );
        let library = base().with_abstractions(definitions);

        assert!(matches!(
            price_library(&library, 200, &core_cost_model()),
            Err(PricingError::Ast(
                crate::errors::AstError::DanglingAbstraction { .. }
            ))
        ));
        assert!(matches!(
            PricingCache::new().price(&library, 200, &core_cost_model()),
            Err(PricingError::Ast(
                crate::errors::AstError::DanglingAbstraction { .. }
            ))
        ));
    }

    #[test]
    fn solved_and_unsolved_targets_are_priced_exactly() {
        let priced = price_library(&base(), 200, &core_cost_model()).unwrap();
        assert!(priced.failure.is_none());

        // `x0` is the very first candidate the frozen order ranks.
        let first = priced.lookup(X0).unwrap();
        assert!(first.solved);
        assert_eq!(first.discovery_rank, Some(1));
        assert_eq!(first.charged_cost, 1);
        assert_eq!(first.language_cost, Some(1));
        assert!(first.representative_ast.is_some());

        // `x0 AND x1` is reachable well inside a 200-candidate budget.
        let conjunction = priced.lookup(tt_and(X0, X1)).unwrap();
        assert!(conjunction.solved);
        assert_eq!(conjunction.language_cost, Some(3));

        // Every table entry is either fully populated or fully unseen.
        for tt in 0..TABLE_SIZE {
            let seen = priced.discovery_rank()[tt] != UNSEEN_RANK;
            assert_eq!(
                seen,
                priced.representative_ref()[tt] != UNSEEN_REPRESENTATIVE
            );
            assert_eq!(seen, priced.minimal_cost()[tt] != UNSEEN_COST);
        }
    }

    #[test]
    fn unseen_targets_are_charged_the_full_budget() {
        let budget = 60;
        let priced = price_library(&base(), budget, &core_cost_model()).unwrap();
        let unseen = (0..TABLE_SIZE)
            .find(|&tt| priced.discovery_rank()[tt] == UNSEEN_RANK)
            .expect("a 60-candidate budget cannot reach all 65,536 semantics");

        let price = priced.lookup(unseen as TruthTable).unwrap();
        assert!(!price.solved);
        assert_eq!(price.discovery_rank, None);
        assert_eq!(price.language_cost, None);
        assert_eq!(price.representative_ast, None);
        assert_eq!(price.charged_cost, budget);
    }

    #[test]
    fn candidate_totals_agree_with_the_grouped_counts() {
        let priced = price_library(&base(), 300, &core_cost_model()).unwrap();
        let counts = &priced.candidate_counts;
        let by_operator: u64 = counts.by_operator.iter().map(|(_, c)| c.considered).sum();

        assert_eq!(counts.total.considered, by_operator);
        assert_eq!(
            counts.total.considered,
            counts.total.retained + counts.total.duplicates
        );
        assert!(counts.by_cost.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[test]
    fn cache_reuses_one_priced_library_per_key() {
        let mut cache = PricingCache::new();
        let model = core_cost_model();

        let first = cache.price(&base(), 200, &model).unwrap();
        let second = cache.price(&base(), 200, &model).unwrap();
        assert!(Rc::ptr_eq(&first, &second));
        assert_eq!(
            cache.stats(),
            PricingCacheStats {
                hits: 1,
                misses: 1,
                entries: 1
            }
        );

        // A different budget is a different key, not a different view.
        cache.price(&base(), 201, &model).unwrap();
        assert_eq!(cache.stats().entries, 2);

        cache.clear();
        assert_eq!(cache.stats(), PricingCacheStats::default());
    }
}
