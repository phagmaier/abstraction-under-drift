"""Discovery-index pricing and cache reuse for active operator libraries (§7).

Pricing runs the canonical reference enumerator once, materializes dense tables
for all 65,536 four-input truth tables, and then answers target searches by
constant-time lookup.  Logical results never depend on runtime, memory
instrumentation, cache state, or non-search abstraction metadata.
"""

from __future__ import annotations

import hashlib
import json
import time
import tracemalloc
from collections.abc import Mapping
from dataclasses import dataclass, field
from types import MappingProxyType

import numpy as np
from numpy.typing import NDArray

from aud.ast import Abstraction, Node
from aud.operators import PRIMITIVE_OPERATORS, Operator, library_pricing_signature
from aud.reference_enumerator import (
    CORE_COST_MODEL,
    CandidateCount,
    CandidatePartitionKey,
    CostModel,
    StopStatus,
    enumerate_programs,
)
from aud.schemas import DSL_VERSION, ENUMERATION_ORDER_VERSION
from aud.semantics import MASK_16, TruthTable, is_valid_truth_table

TABLE_SIZE = MASK_16 + 1
RANK_DTYPE = np.dtype(np.uint64)
REFERENCE_DTYPE = np.dtype(np.uint32)
UNSEEN_RANK = int(np.iinfo(RANK_DTYPE).max)
"""Dense discovery-table sentinel. Candidate ranks are one-based, so it is unambiguous."""
UNSEEN_COST = UNSEEN_RANK
"""Dense minimal-cost sentinel; valid language costs are positive."""
UNSEEN_REPRESENTATIVE = int(np.iinfo(REFERENCE_DTYPE).max)
"""Dense AST-store-reference sentinel; at most 65,536 representatives are retained."""
MAX_CANDIDATE_RANK = UNSEEN_RANK - 1

UInt64Array = NDArray[np.uint64]
UInt32Array = NDArray[np.uint32]


@dataclass(frozen=True, slots=True)
class Library:
    """An active search library plus metadata that must not enter its price key.

    ``operators`` is the complete active search language, normally the base
    primitives plus learned operators. ``abstractions`` supplies learned-call
    definitions required to validate and expand retained ASTs. Realization and
    lineage metadata are deliberately separate and excluded from pricing hashes:
    callable semantics, canonical order, and search weights determine search.
    """

    operators: tuple[Operator, ...] = PRIMITIVE_OPERATORS
    abstractions: Mapping[str, Abstraction] = field(default_factory=dict)
    realization_metadata: Mapping[str, object] = field(default_factory=dict)
    lineage_metadata: Mapping[str, object] = field(default_factory=dict)

    def __post_init__(self) -> None:
        object.__setattr__(self, "operators", tuple(self.operators))
        object.__setattr__(self, "abstractions", MappingProxyType(dict(self.abstractions)))
        object.__setattr__(
            self,
            "realization_metadata",
            MappingProxyType(dict(self.realization_metadata)),
        )
        object.__setattr__(
            self,
            "lineage_metadata",
            MappingProxyType(dict(self.lineage_metadata)),
        )


@dataclass(frozen=True, slots=True)
class PricingFailure:
    """Structured failure metadata from a reference-enumerator pricing run."""

    status: StopStatus
    message: str


@dataclass(frozen=True, slots=True)
class PricingCandidateCounts:
    """Immutable aggregate and grouped logical-candidate instrumentation."""

    total: CandidateCount
    by_cost: tuple[tuple[int, CandidateCount], ...]
    by_operator: tuple[tuple[str, CandidateCount], ...]
    by_child_cost_partition: tuple[tuple[CandidatePartitionKey, CandidateCount], ...]


@dataclass(frozen=True, slots=True)
class TaskPrice:
    """Exact result of looking up one target in a priced discovery table."""

    solved: bool
    discovery_rank: int | None
    charged_cost: int
    representative_ast: Node | None
    language_cost: int | None


@dataclass(frozen=True, slots=True)
class PricedLibrary:
    """Immutable discovery-index output for one search library and budget.

    Ranks and minimal costs use read-only ``uint64`` arrays. ``uint64`` is exact
    for every accepted budget, and its maximum value is reserved as the unseen
    sentinel. Representative references are read-only ``uint32`` indices into
    ``representative_asts``; their maximum value is the unseen sentinel.
    """

    library_hash: str
    budget: int
    cost_model_id: str
    base_dsl_version: str
    enumeration_order_version: str
    operator_signature: str
    discovery_rank: UInt64Array
    representative_ref: UInt32Array
    minimal_cost: UInt64Array
    representative_asts: tuple[Node, ...]
    status: StopStatus
    failure: PricingFailure | None
    logical_candidate_count: int
    retained_count: int
    candidate_counts: PricingCandidateCounts
    discovery_table_hash: str
    runtime_seconds: float
    peak_memory_bytes: int

    @property
    def representative_reference(self) -> UInt32Array:
        """Descriptive alias for :attr:`representative_ref`."""
        return self.representative_ref

    def lookup(self, tt: TruthTable) -> TaskPrice:
        """Return exact solved status, rank, charge, AST, and language cost.

        Unseen targets are charged exactly the fixed budget. No rank beyond the
        enumerated budget is estimated. Failed pricing runs cannot be queried,
        preventing partial enumerator state from being used silently.
        """
        if self.failure is not None:
            raise RuntimeError(
                f"cannot query failed pricing {self.library_hash}: {self.failure.message}"
            )
        if not is_valid_truth_table(tt):
            raise ValueError(f"not a valid truth table: {tt!r}")

        rank = int(self.discovery_rank[tt])
        if rank == UNSEEN_RANK:
            return TaskPrice(
                solved=False,
                discovery_rank=None,
                charged_cost=self.budget,
                representative_ast=None,
                language_cost=None,
            )

        reference = int(self.representative_ref[tt])
        language_cost = int(self.minimal_cost[tt])
        if reference == UNSEEN_REPRESENTATIVE or language_cost == UNSEEN_COST:
            raise RuntimeError("corrupt priced library: solved target has unseen metadata")
        return TaskPrice(
            solved=True,
            discovery_rank=rank,
            charged_cost=min(rank, self.budget),
            representative_ast=self.representative_asts[reference],
            language_cost=language_cost,
        )


def _validate_budget(budget: int) -> None:
    if isinstance(budget, bool) or not isinstance(budget, int):
        raise TypeError("budget must be an integer")
    if budget < 0:
        raise ValueError("budget must be non-negative")
    if budget > MAX_CANDIDATE_RANK:
        raise OverflowError(f"budget exceeds exact uint64 rank capacity: {MAX_CANDIDATE_RANK}")


def library_hash(
    library: Library,
    budget: int,
    cost_model: CostModel = CORE_COST_MODEL,
) -> str:
    """Hash every search-relevant property of a priced library.

    Display names, abstraction bodies/realizations, policy ownership, and
    lineage are excluded because they cannot affect logical enumeration when
    operator semantics and effective search weights are unchanged.
    """
    _validate_budget(budget)
    operator_signature = library_pricing_signature(library.operators)
    payload = {
        "base_dsl_version": DSL_VERSION,
        "budget": budget,
        "cost_model_id": cost_model.model_id,
        "enumeration_order_version": ENUMERATION_ORDER_VERSION,
        "operators": json.loads(operator_signature),
    }
    canonical = json.dumps(payload, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    return hashlib.sha256(canonical.encode("utf-8")).hexdigest()


def _readonly_uint64(values: UInt64Array) -> UInt64Array:
    """Copy a uint64 array onto an immutable bytes backing store."""
    contiguous = np.asarray(values, dtype=RANK_DTYPE, order="C")
    return np.frombuffer(contiguous.tobytes(), dtype=RANK_DTYPE)


def _readonly_uint32(values: UInt32Array) -> UInt32Array:
    """Copy a uint32 array onto an immutable bytes backing store."""
    contiguous = np.asarray(values, dtype=REFERENCE_DTYPE, order="C")
    return np.frombuffer(contiguous.tobytes(), dtype=REFERENCE_DTYPE)


def _candidate_counts(result_counts) -> PricingCandidateCounts:
    by_cost = tuple(sorted(result_counts.by_cost.items()))
    by_operator = tuple(sorted(result_counts.by_operator.items()))
    by_partition = tuple(
        sorted(
            result_counts.by_child_cost_partition.items(),
            key=lambda item: (
                item[0].language_cost,
                item[0].operator_id,
                item[0].child_costs,
            ),
        )
    )
    total = CandidateCount(
        raw_tuples=sum(count.raw_tuples for _, count in by_cost),
        symmetry_pruned=sum(count.symmetry_pruned for _, count in by_cost),
        considered=sum(count.considered for _, count in by_cost),
        retained=sum(count.retained for _, count in by_cost),
        duplicates=sum(count.duplicates for _, count in by_cost),
    )
    return PricingCandidateCounts(
        total=total,
        by_cost=by_cost,
        by_operator=by_operator,
        by_child_cost_partition=by_partition,
    )


def _failure_for(status: StopStatus, error: str | None) -> PricingFailure | None:
    if status not in {StopStatus.RESOURCE_CEILING_FAILURE, StopStatus.INTERNAL_ERROR}:
        return None
    return PricingFailure(status=status, message=error or status.value)


def price_library(
    library: Library,
    budget: int,
    cost_model: CostModel = CORE_COST_MODEL,
) -> PricedLibrary:
    """Run the reference enumerator once and materialize an immutable price table."""
    _validate_budget(budget)
    price_hash = library_hash(library, budget, cost_model)
    operator_signature = library_pricing_signature(library.operators)

    tracing_was_active = tracemalloc.is_tracing()
    if not tracing_was_active:
        tracemalloc.start()
    start = time.perf_counter()
    try:
        result = enumerate_programs(
            library.operators,
            budget,
            abstraction_library=library.abstractions,
            cost_model=cost_model,
        )
    finally:
        runtime_seconds = time.perf_counter() - start
        _, peak_memory_bytes = tracemalloc.get_traced_memory()
        if not tracing_was_active:
            tracemalloc.stop()

    ranks = np.full(TABLE_SIZE, UNSEEN_RANK, dtype=RANK_DTYPE)
    references = np.full(TABLE_SIZE, UNSEEN_REPRESENTATIVE, dtype=REFERENCE_DTYPE)
    costs = np.full(TABLE_SIZE, UNSEEN_COST, dtype=RANK_DTYPE)

    representatives = sorted(result.representatives.values(), key=lambda rep: rep.discovery_rank)
    representative_asts = tuple(rep.ast for rep in representatives)
    for reference, representative in enumerate(representatives):
        tt = representative.semantics
        ranks[tt] = representative.discovery_rank
        references[tt] = reference
        costs[tt] = representative.language_cost

    return PricedLibrary(
        library_hash=price_hash,
        budget=budget,
        cost_model_id=cost_model.model_id,
        base_dsl_version=DSL_VERSION,
        enumeration_order_version=ENUMERATION_ORDER_VERSION,
        operator_signature=operator_signature,
        discovery_rank=_readonly_uint64(ranks),
        representative_ref=_readonly_uint32(references),
        minimal_cost=_readonly_uint64(costs),
        representative_asts=representative_asts,
        status=result.status,
        failure=_failure_for(result.status, result.error),
        logical_candidate_count=result.logical_candidate_rank,
        retained_count=result.retained_count,
        candidate_counts=_candidate_counts(result.candidate_counters),
        discovery_table_hash=result.discovery_table_hash,
        runtime_seconds=runtime_seconds,
        peak_memory_bytes=peak_memory_bytes,
    )


@dataclass(frozen=True, slots=True)
class PricingCacheStats:
    """Observable cache accounting; never part of logical pricing results."""

    hits: int
    misses: int
    entries: int


class PricingCache:
    """In-memory cache keyed only by the full search-relevant library hash."""

    def __init__(self) -> None:
        self._entries: dict[str, PricedLibrary] = {}
        self._hits = 0
        self._misses = 0

    @property
    def stats(self) -> PricingCacheStats:
        return PricingCacheStats(self._hits, self._misses, len(self._entries))

    def clear(self) -> None:
        """Drop entries and reset accounting without touching any enumerator state."""
        self._entries.clear()
        self._hits = 0
        self._misses = 0

    def price(
        self,
        library: Library,
        budget: int,
        cost_model: CostModel = CORE_COST_MODEL,
    ) -> PricedLibrary:
        """Reuse a verified immutable price, or run an entirely fresh enumerator."""
        expected_hash = library_hash(library, budget, cost_model)
        expected_signature = library_pricing_signature(library.operators)
        cached = self._entries.get(expected_hash)
        if cached is not None:
            if not self._matches(
                cached,
                expected_hash=expected_hash,
                expected_signature=expected_signature,
                budget=budget,
                cost_model_id=cost_model.model_id,
            ):
                raise RuntimeError(f"pricing cache metadata mismatch for {expected_hash}")
            self._hits += 1
            return cached

        self._misses += 1
        priced = price_library(library, budget, cost_model)
        if not self._matches(
            priced,
            expected_hash=expected_hash,
            expected_signature=expected_signature,
            budget=budget,
            cost_model_id=cost_model.model_id,
        ):
            raise RuntimeError("fresh pricing output does not match its cache key metadata")
        self._entries[expected_hash] = priced
        return priced

    @staticmethod
    def _matches(
        priced: PricedLibrary,
        *,
        expected_hash: str,
        expected_signature: str,
        budget: int,
        cost_model_id: str,
    ) -> bool:
        return (
            priced.library_hash == expected_hash
            and priced.operator_signature == expected_signature
            and priced.budget == budget
            and priced.cost_model_id == cost_model_id
            and priced.base_dsl_version == DSL_VERSION
            and priced.enumeration_order_version == ENUMERATION_ORDER_VERSION
        )
