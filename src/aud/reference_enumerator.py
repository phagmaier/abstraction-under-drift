"""Deterministic, cost-ordered Python reference enumerator (checklist §6).

This module is the executable definition of the experiment's logical search
order.  It intentionally favors explicit, auditable control flow over speed.
Every optimized backend must reproduce its discovery ranks, representatives,
and candidate counters exactly.

Frozen order
------------

* variables are considered first at language cost 1, in ``x0`` .. ``x3`` order;
* language costs increase monotonically;
* operators use :func:`aud.operators.sort_operators`;
* child-cost partitions are positive, ordered tuples in lexicographic order;
* representatives inside a cost group remain in discovery order;
* an argument tuple is emitted only when its child discovery-rank tuple is the
  lexicographically least member of its declared symmetry orbit.

Logical candidate rank counts variables and emitted operator applications.  It
is incremented before semantic deduplication, so duplicate semantics still cost
search effort.  Tuples removed by declared symmetry are pruning decisions, not
logical candidates, and therefore do not receive ranks.
"""

from __future__ import annotations

import hashlib
import itertools
from collections.abc import Iterator, Mapping
from dataclasses import dataclass, field
from enum import StrEnum

from aud.ast import (
    Abstraction,
    AbstractionCall,
    Node,
    PrimitiveCall,
    ProgramRep,
    Variable,
    collect_dependencies,
    expanded_tree_cost,
    operator_truth_table,
    to_text,
    validate_abstraction,
)
from aud.operators import (
    PRIMITIVE_OPERATOR_BY_ID,
    Operator,
    PrimitiveOperator,
    compute_symmetry_permutations,
    sort_operators,
)
from aud.schemas import ENUMERATION_ORDER_VERSION
from aud.semantics import (
    MASK_16,
    NUM_INPUTS,
    VARS,
    TruthTable,
    is_valid_truth_table,
    tt_and,
    tt_not,
    tt_or,
)

VARIABLE_OPERATOR_ID = "VARIABLE"
"""Stable pseudo-operator id used for variable candidate instrumentation."""

TOTAL_TARGET_SEMANTICS = MASK_16 + 1
"""Number of four-input Boolean truth tables required for full coverage."""


@dataclass(frozen=True, slots=True)
class CostModel:
    """Deterministic language-cost model used by the reference enumerator.

    Variables always cost one, as required by the frozen DSL.  Each operator's
    call cost is its immutable :attr:`~aud.operators.Operator.weight`; this
    supports both the unit-node core model and weighted-abstraction robustness
    runs without introducing callbacks into the search order.
    """

    model_id: str = "operator-weights-v1"
    variable_weight: int = 1

    def __post_init__(self) -> None:
        if self.variable_weight != 1:
            raise ValueError("the frozen DSL requires variable_weight == 1")
        if not self.model_id:
            raise ValueError("cost-model id must be non-empty")

    def operator_weight(self, operator: Operator) -> int:
        """Return the positive call weight encoded in *operator*."""
        return operator.weight


CORE_COST_MODEL = CostModel()


class StopStatus(StrEnum):
    """Structured reason an enumeration run stopped."""

    BUDGET_EXHAUSTED = "budget_exhausted"
    TARGET_FOUND = "target_found"
    FULL_SEMANTIC_COVERAGE = "full_semantic_coverage"
    RESOURCE_CEILING_FAILURE = "resource_ceiling_failure"
    MAX_LANGUAGE_COST_REACHED = "max_language_cost_reached"
    SEARCH_EXHAUSTED = "search_exhausted"
    INTERNAL_ERROR = "internal_error"


@dataclass(frozen=True, slots=True)
class CandidateCount:
    """Candidate instrumentation for one deterministic grouping.

    ``raw_tuples`` includes tuples subsequently removed by symmetry.
    ``considered`` is the number that received logical ranks.  Every considered
    candidate is exactly one of ``retained`` or ``duplicates``.
    """

    raw_tuples: int = 0
    symmetry_pruned: int = 0
    considered: int = 0
    retained: int = 0
    duplicates: int = 0


@dataclass(frozen=True, slots=True)
class CandidatePartitionKey:
    """Unambiguous key for counters grouped by child-cost partition."""

    language_cost: int
    operator_id: str
    child_costs: tuple[int, ...]


@dataclass(frozen=True, slots=True)
class CandidateCounters:
    """Candidate counts grouped by cost, operator, and child-cost partition."""

    by_cost: Mapping[int, CandidateCount]
    by_operator: Mapping[str, CandidateCount]
    by_child_cost_partition: Mapping[CandidatePartitionKey, CandidateCount]

    @property
    def ternary_raw_tuples(self) -> int:
        """Raw arity-three tuples, exposing ternary candidate explosion."""
        return sum(
            count.raw_tuples
            for key, count in self.by_child_cost_partition.items()
            if len(key.child_costs) == 3
        )

    @property
    def ternary_considered(self) -> int:
        """Arity-three tuples remaining after declared symmetry pruning."""
        return sum(
            count.considered
            for key, count in self.by_child_cost_partition.items()
            if len(key.child_costs) == 3
        )


@dataclass(frozen=True, slots=True)
class CandidateTrace:
    """One ranked candidate event emitted only when diagnostic tracing is on."""

    rank: int
    language_cost: int
    operator_id: str
    child_costs: tuple[int, ...]
    child_discovery_ranks: tuple[int, ...]
    semantics: TruthTable
    ast_text: str
    retained: bool


@dataclass(frozen=True, slots=True)
class EnumeratorInputs:
    """All search-relevant and diagnostic inputs to the reference enumerator."""

    operators: tuple[Operator, ...]
    budget: int
    abstraction_library: Mapping[str, Abstraction] = field(default_factory=dict)
    cost_model: CostModel = CORE_COST_MODEL
    enumeration_order_version: str = ENUMERATION_ORDER_VERSION
    max_language_cost: int | None = None
    diagnostic_tracing: bool = False
    resource_ceiling: int | None = None
    variable_indices: tuple[int, ...] = tuple(range(NUM_INPUTS))
    chunk_size: int | None = None
    target_truth_table: TruthTable | None = None


@dataclass(frozen=True, slots=True)
class EnumerationResult:
    """Immutable-shape snapshot of retained state and diagnostics."""

    status: StopStatus
    logical_candidate_rank: int
    representatives: Mapping[TruthTable, ProgramRep]
    discovery_rank: Mapping[TruthTable, int]
    minimal_language_cost: Mapping[TruthTable, int]
    discovery_order_by_cost: Mapping[int, tuple[TruthTable, ...]]
    representatives_by_cost: Mapping[int, tuple[ProgramRep, ...]]
    candidate_counters: CandidateCounters
    discovery_table_hash: str
    trace: tuple[CandidateTrace, ...]
    enumeration_order_version: str
    cost_model_id: str
    error: str | None = None

    @property
    def retained_count(self) -> int:
        """Number of distinct target semantics retained."""
        return len(self.representatives)


def child_cost_partitions(child_total: int, arity: int) -> tuple[tuple[int, ...], ...]:
    """Return all positive ordered *arity*-partitions in lexicographic order."""
    if arity < 1 or child_total < arity:
        return ()

    def generate(remaining: int, slots: int, prefix: tuple[int, ...]) -> Iterator[tuple[int, ...]]:
        if slots == 1:
            if remaining >= 1:
                yield (*prefix, remaining)
            return
        largest_first = remaining - (slots - 1)
        for first in range(1, largest_first + 1):
            yield from generate(remaining - first, slots - 1, (*prefix, first))

    return tuple(generate(child_total, arity, ()))


def is_canonical_argument_tuple(
    child_discovery_ranks: tuple[int, ...],
    symmetry_permutations: tuple[tuple[int, ...], ...],
) -> bool:
    """Whether *child_discovery_ranks* is least in its declared symmetry orbit."""
    orbit = (
        tuple(child_discovery_ranks[permutation[i]] for i in range(len(child_discovery_ranks)))
        for permutation in symmetry_permutations
    )
    return child_discovery_ranks == min(orbit)


def discovery_table_hash(representatives: Mapping[TruthTable, ProgramRep]) -> str:
    """Hash discovery ranks, costs, exact representative ASTs, and dependencies."""
    digest = hashlib.sha256()
    for semantics in sorted(representatives):
        rep = representatives[semantics]
        fields = (
            f"{semantics:04X}",
            str(rep.discovery_rank),
            str(rep.language_cost),
            str(rep.expanded_tree_cost),
            to_text(rep.ast),
            ",".join(rep.used_abstraction_ids),
        )
        digest.update("|".join(fields).encode("utf-8"))
        digest.update(b"\n")
    return digest.hexdigest()


@dataclass(slots=True)
class _MutableCandidateCount:
    raw_tuples: int = 0
    symmetry_pruned: int = 0
    considered: int = 0
    retained: int = 0
    duplicates: int = 0

    def freeze(self) -> CandidateCount:
        return CandidateCount(
            raw_tuples=self.raw_tuples,
            symmetry_pruned=self.symmetry_pruned,
            considered=self.considered,
            retained=self.retained,
            duplicates=self.duplicates,
        )


class ReferenceEnumerator:
    """Stateful runner implementing the frozen deterministic enumeration order."""

    def __init__(self, inputs: EnumeratorInputs) -> None:
        self.inputs = inputs
        self.operators = sort_operators(inputs.operators)
        self.library: dict[str, Abstraction] = dict(inputs.abstraction_library)
        self.variable_indices = tuple(sorted(inputs.variable_indices))

        self.representatives: dict[TruthTable, ProgramRep] = {}
        self.discovery_rank: dict[TruthTable, int] = {}
        self.minimal_language_cost: dict[TruthTable, int] = {}
        self._representatives_by_cost: dict[int, list[ProgramRep]] = {}
        self._discovery_order_by_cost: dict[int, list[TruthTable]] = {}
        self._by_cost: dict[int, _MutableCandidateCount] = {}
        self._by_operator: dict[str, _MutableCandidateCount] = {}
        self._by_partition: dict[CandidatePartitionKey, _MutableCandidateCount] = {}
        self._trace: list[CandidateTrace] = []
        self.rank = 0

        self._validate_inputs()

    def _validate_inputs(self) -> None:
        inputs = self.inputs
        if inputs.budget < 0:
            raise ValueError("budget must be non-negative")
        if inputs.enumeration_order_version != ENUMERATION_ORDER_VERSION:
            raise ValueError(
                "enumeration-order version mismatch: "
                f"expected {ENUMERATION_ORDER_VERSION!r}, got "
                f"{inputs.enumeration_order_version!r}"
            )
        if inputs.max_language_cost is not None and inputs.max_language_cost < 1:
            raise ValueError("max_language_cost must be at least 1")
        if inputs.resource_ceiling is not None and inputs.resource_ceiling < 0:
            raise ValueError("resource_ceiling must be non-negative")
        if inputs.chunk_size is not None and inputs.chunk_size < 1:
            raise ValueError("chunk_size must be positive")
        if inputs.target_truth_table is not None and not is_valid_truth_table(
            inputs.target_truth_table
        ):
            raise ValueError(f"invalid target truth table: {inputs.target_truth_table!r}")
        if not self.variable_indices:
            raise ValueError("at least one variable is required")
        if len(self.variable_indices) != len(set(self.variable_indices)):
            raise ValueError("variable indices must be unique")
        if any(index < 0 or index >= NUM_INPUTS for index in self.variable_indices):
            raise ValueError(f"variable indices must be in 0..{NUM_INPUTS - 1}")

        concept_ids = [operator.concept_id for operator in self.operators]
        if len(concept_ids) != len(set(concept_ids)):
            raise ValueError("operator concept ids must be unique")

        active_learned = {
            operator.concept_id for operator in self.operators if not operator.is_primitive
        }
        for operator in self.operators:
            if self.inputs.cost_model.operator_weight(operator) < 1:
                raise ValueError(f"operator {operator.concept_id!r} must have positive weight")
            expected_symmetry = compute_symmetry_permutations(operator.truth_table, operator.arity)
            if operator.symmetry_permutations != expected_symmetry:
                raise ValueError(
                    f"operator {operator.concept_id!r} has incomplete or "
                    "noncanonical symmetry metadata"
                )
            if operator.is_primitive:
                expected = PRIMITIVE_OPERATOR_BY_ID.get(operator.concept_id)
                if expected is None or operator != expected:
                    raise ValueError(
                        f"invalid primitive operator metadata: {operator.concept_id!r}"
                    )
                continue
            abstraction = self.library.get(operator.concept_id)
            if abstraction is None:
                raise ValueError(
                    f"learned operator {operator.concept_id!r} has no abstraction definition"
                )
            validate_abstraction(abstraction, self.library)
            if abstraction.arity != operator.arity:
                raise ValueError(f"arity mismatch for learned operator {operator.concept_id!r}")
            if operator_truth_table(abstraction, self.library) != operator.truth_table:
                raise ValueError(f"semantic mismatch for learned operator {operator.concept_id!r}")
            dependencies = collect_dependencies(
                AbstractionCall(
                    operator.concept_id, tuple(Variable(0) for _ in range(operator.arity))
                ),
                self.library,
            )
            if not dependencies.issubset(active_learned):
                missing = sorted(dependencies - active_learned)
                raise ValueError(
                    f"active learned operator {operator.concept_id!r} has inactive "
                    f"dependencies: {missing}"
                )

    def run(self) -> EnumerationResult:
        """Run until target, budget, coverage, resource ceiling, or configured cost limit."""
        try:
            status = self._run()
            return self._snapshot(status)
        except (
            Exception
        ) as exc:  # structured internal failure; configuration errors fail in __init__
            error = f"{type(exc).__name__}: {exc}"
            return self._snapshot(StopStatus.INTERNAL_ERROR, error=error)

    def _run(self) -> StopStatus:
        status = self._generate_variables()
        if status is not None:
            return status
        if not self.operators:
            return StopStatus.SEARCH_EXHAUSTED
        if self.inputs.max_language_cost == 1:
            return StopStatus.MAX_LANGUAGE_COST_REACHED

        language_cost = 2
        while True:
            if (
                self.inputs.max_language_cost is not None
                and language_cost > self.inputs.max_language_cost
            ):
                return StopStatus.MAX_LANGUAGE_COST_REACHED
            status = self._generate_operator_cost(language_cost)
            if status is not None:
                return status
            language_cost += 1

    def _pre_candidate_stop(self) -> StopStatus | None:
        if self.rank >= self.inputs.budget:
            return StopStatus.BUDGET_EXHAUSTED
        ceiling = self.inputs.resource_ceiling
        if ceiling is not None and self.rank >= ceiling:
            return StopStatus.RESOURCE_CEILING_FAILURE
        return None

    def _generate_variables(self) -> StopStatus | None:
        language_cost = self.inputs.cost_model.variable_weight
        for index in self.variable_indices:
            status = self._pre_candidate_stop()
            if status is not None:
                return status
            key = CandidatePartitionKey(language_cost, VARIABLE_OPERATOR_ID, ())
            counters = self._counters(language_cost, VARIABLE_OPERATOR_ID, key)
            for counter in counters:
                counter.raw_tuples += 1
                counter.considered += 1

            node = Variable(index)
            semantics = VARS[index]
            self.rank += 1
            retained = self._retain(
                semantics,
                node,
                language_cost,
                self.rank,
                expanded_cost=1,
                used_abstractions=(),
            )
            self._record_outcome(counters, retained)
            self._record_trace(key, (), semantics, node, retained)
            if retained and semantics == self.inputs.target_truth_table:
                return StopStatus.TARGET_FOUND
            if len(self.representatives) == TOTAL_TARGET_SEMANTICS:
                return StopStatus.FULL_SEMANTIC_COVERAGE
        return self._pre_candidate_stop()

    def _generate_operator_cost(self, language_cost: int) -> StopStatus | None:
        for operator in self.operators:
            child_total = language_cost - self.inputs.cost_model.operator_weight(operator)
            apply = self._operator_application(operator)
            has_identity_symmetry_only = len(operator.symmetry_permutations) == 1
            has_binary_swap_symmetry = operator.symmetry_permutations == ((0, 1), (1, 0))
            for partition in child_cost_partitions(child_total, operator.arity):
                groups = tuple(self._representatives_by_cost.get(cost, []) for cost in partition)
                if any(not group for group in groups):
                    continue
                key = CandidatePartitionKey(language_cost, operator.concept_id, partition)
                counters = self._counters(language_cost, operator.concept_id, key)
                for children in self._argument_tuples(groups):
                    status = self._pre_candidate_stop()
                    if status is not None:
                        return status
                    for counter in counters:
                        counter.raw_tuples += 1

                    child_ranks = tuple(child.discovery_rank for child in children)
                    if has_identity_symmetry_only:
                        canonical = True
                    elif has_binary_swap_symmetry:
                        canonical = child_ranks[0] <= child_ranks[1]
                    else:
                        canonical = is_canonical_argument_tuple(
                            child_ranks, operator.symmetry_permutations
                        )
                    if not canonical:
                        for counter in counters:
                            counter.symmetry_pruned += 1
                        continue

                    for counter in counters:
                        counter.considered += 1
                    child_semantics = tuple(child.semantics for child in children)
                    semantics = apply(child_semantics)
                    self.rank += 1
                    retained = semantics not in self.representatives
                    # Duplicates need no AST unless diagnostic tracing requests one.
                    if retained or self.inputs.diagnostic_tracing:
                        node = self._make_call(operator, tuple(child.ast for child in children))
                    if retained:
                        self._retain(semantics, node, language_cost, self.rank)
                    self._record_outcome(counters, retained)
                    if self.inputs.diagnostic_tracing:
                        self._record_trace(key, child_ranks, semantics, node, retained)
                    if retained and semantics == self.inputs.target_truth_table:
                        return StopStatus.TARGET_FOUND
                    if len(self.representatives) == TOTAL_TARGET_SEMANTICS:
                        return StopStatus.FULL_SEMANTIC_COVERAGE
        return self._pre_candidate_stop()

    @staticmethod
    def _operator_application(operator: Operator):
        """Bind a semantics function without changing the frozen candidate order."""
        if operator.is_primitive:
            if operator.concept_id == "NOT":
                return lambda args: tt_not(args[0])
            if operator.concept_id == "AND":
                return lambda args: tt_and(args[0], args[1])
            if operator.concept_id == "OR":
                return lambda args: tt_or(args[0], args[1])
        return operator.apply_truth_table

    def _argument_tuples(
        self, groups: tuple[list[ProgramRep], ...]
    ) -> Iterator[tuple[ProgramRep, ...]]:
        iterator = itertools.product(*groups)
        chunk_size = self.inputs.chunk_size
        if chunk_size is None:
            yield from iterator
            return
        while True:
            chunk = tuple(itertools.islice(iterator, chunk_size))
            if not chunk:
                return
            yield from chunk

    @staticmethod
    def _make_call(operator: Operator, children: tuple[Node, ...]) -> Node:
        if operator.is_primitive:
            primitive = PRIMITIVE_OPERATOR_BY_ID[operator.concept_id]
            # The AST stores the enum rather than unified search metadata.
            return PrimitiveCall(PrimitiveOperator(primitive.concept_id), children)
        return AbstractionCall(operator.concept_id, children)

    def _retain(
        self,
        semantics: TruthTable,
        node: Node,
        language_cost: int,
        rank: int,
        *,
        expanded_cost: int | None = None,
        used_abstractions: tuple[str, ...] | None = None,
    ) -> bool:
        if semantics in self.representatives:
            return False
        if expanded_cost is None:
            expanded_cost = expanded_tree_cost(node, self.library)
        if used_abstractions is None:
            used_abstractions = tuple(sorted(collect_dependencies(node, self.library)))
        representative = ProgramRep(
            semantics=semantics,
            ast=node,
            language_cost=language_cost,
            expanded_tree_cost=expanded_cost,
            discovery_rank=rank,
            used_abstraction_ids=used_abstractions,
        )
        self.representatives[semantics] = representative
        self.discovery_rank[semantics] = rank
        self.minimal_language_cost[semantics] = language_cost
        self._representatives_by_cost.setdefault(language_cost, []).append(representative)
        self._discovery_order_by_cost.setdefault(language_cost, []).append(semantics)
        return True

    def _counters(
        self,
        language_cost: int,
        operator_id: str,
        partition_key: CandidatePartitionKey,
    ) -> tuple[_MutableCandidateCount, _MutableCandidateCount, _MutableCandidateCount]:
        return (
            self._by_cost.setdefault(language_cost, _MutableCandidateCount()),
            self._by_operator.setdefault(operator_id, _MutableCandidateCount()),
            self._by_partition.setdefault(partition_key, _MutableCandidateCount()),
        )

    @staticmethod
    def _record_outcome(counters: tuple[_MutableCandidateCount, ...], retained: bool) -> None:
        for counter in counters:
            if retained:
                counter.retained += 1
            else:
                counter.duplicates += 1

    def _record_trace(
        self,
        key: CandidatePartitionKey,
        child_ranks: tuple[int, ...],
        semantics: TruthTable,
        node: Node,
        retained: bool,
    ) -> None:
        if not self.inputs.diagnostic_tracing:
            return
        self._trace.append(
            CandidateTrace(
                rank=self.rank,
                language_cost=key.language_cost,
                operator_id=key.operator_id,
                child_costs=key.child_costs,
                child_discovery_ranks=child_ranks,
                semantics=semantics,
                ast_text=to_text(node),
                retained=retained,
            )
        )

    def _snapshot(self, status: StopStatus, *, error: str | None = None) -> EnumerationResult:
        counters = CandidateCounters(
            by_cost={key: value.freeze() for key, value in sorted(self._by_cost.items())},
            by_operator={key: value.freeze() for key, value in sorted(self._by_operator.items())},
            by_child_cost_partition={
                key: value.freeze()
                for key, value in sorted(
                    self._by_partition.items(),
                    key=lambda item: (
                        item[0].language_cost,
                        item[0].operator_id,
                        item[0].child_costs,
                    ),
                )
            },
        )
        return EnumerationResult(
            status=status,
            logical_candidate_rank=self.rank,
            representatives=dict(self.representatives),
            discovery_rank=dict(self.discovery_rank),
            minimal_language_cost=dict(self.minimal_language_cost),
            discovery_order_by_cost={
                cost: tuple(order) for cost, order in sorted(self._discovery_order_by_cost.items())
            },
            representatives_by_cost={
                cost: tuple(representatives)
                for cost, representatives in sorted(self._representatives_by_cost.items())
            },
            candidate_counters=counters,
            discovery_table_hash=discovery_table_hash(self.representatives),
            trace=tuple(self._trace),
            enumeration_order_version=self.inputs.enumeration_order_version,
            cost_model_id=self.inputs.cost_model.model_id,
            error=error,
        )


def enumerate_programs(
    operators: tuple[Operator, ...],
    budget: int,
    *,
    abstraction_library: Mapping[str, Abstraction] | None = None,
    cost_model: CostModel = CORE_COST_MODEL,
    enumeration_order_version: str = ENUMERATION_ORDER_VERSION,
    max_language_cost: int | None = None,
    diagnostic_tracing: bool = False,
    resource_ceiling: int | None = None,
    variable_indices: tuple[int, ...] = tuple(range(NUM_INPUTS)),
    chunk_size: int | None = None,
    target_truth_table: TruthTable | None = None,
) -> EnumerationResult:
    """Enumerate deterministic first representatives under an active library.

    ``resource_ceiling`` is a deterministic hard ceiling on logical candidate
    applications.  When lower than ``budget`` it produces an explicit resource
    failure rather than normal budget exhaustion.  ``target_truth_table`` is a
    diagnostic target-specific mode that stops immediately after retaining that
    target. ``chunk_size`` only changes how stable argument tuples are batched;
    it must never change logical order.
    """
    inputs = EnumeratorInputs(
        operators=operators,
        budget=budget,
        abstraction_library={} if abstraction_library is None else abstraction_library,
        cost_model=cost_model,
        enumeration_order_version=enumeration_order_version,
        max_language_cost=max_language_cost,
        diagnostic_tracing=diagnostic_tracing,
        resource_ceiling=resource_ceiling,
        variable_indices=variable_indices,
        chunk_size=chunk_size,
        target_truth_table=target_truth_table,
    )
    return ReferenceEnumerator(inputs).run()
