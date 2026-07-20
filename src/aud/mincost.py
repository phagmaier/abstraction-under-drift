"""Exact, persistent base-DSL complexity tables (implementation checklist §8).

This module runs the canonical reference enumerator with *only* the three base
primitives until every four-input Boolean function has a retained first
representative.  It deliberately does not introduce an optimized enumeration
path: the reference enumerator remains the executable definition of exact base
complexity.

The saved JSON document is canonical and content-addressed.  It is written
atomically and then made read-only, so later benchmark and policy runs can load
rather than regenerate or mutate the baseline.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import sys
import time
from collections import Counter
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path
from types import MappingProxyType
from typing import Any

from aud.ast import evaluate_truth_table, parse, to_text
from aud.operators import PRIMITIVE_OPERATORS
from aud.reference_enumerator import (
    TOTAL_TARGET_SEMANTICS,
    EnumerationResult,
    StopStatus,
    enumerate_programs,
)
from aud.schemas import DSL_VERSION, ENUMERATION_ORDER_VERSION, get_git_commit_hash

BASE_COMPLEXITY_SCHEMA_VERSION = "1.0.0"
"""Schema for the immutable exact-base-complexity artifact."""

DEFAULT_ARTIFACT_DIRECTORY = Path("benchmarks/base_complexity")
ARTIFACT_FILENAME = "base_complexity.json"
HISTOGRAM_FILENAME = "base_mincost_histogram.png"
AUDIT_REPORT_FILENAME = "base_complexity_audit.json"


@dataclass(frozen=True, slots=True)
class BaseComplexityTables:
    """All exact base-language tables, indexed directly by truth table 0..65535."""

    mincost: tuple[int, ...]
    discovery_rank: tuple[int, ...]
    representative: tuple[str, ...]
    logical_candidate_count: int
    max_language_cost: int
    enumeration_hash: str
    wall_clock_seconds: float
    peak_memory_bytes: int | None

    @property
    def content_hash(self) -> str:
        """Hash only the three required tables and their enumeration identity."""
        return _content_hash(self._content())

    def _content(self) -> dict[str, object]:
        return {
            "base_discovery_rank": self.discovery_rank,
            "base_mincost": self.mincost,
            "base_representative": self.representative,
            "enumeration_hash": self.enumeration_hash,
            "logical_candidate_count": self.logical_candidate_count,
            "max_language_cost": self.max_language_cost,
        }

    @classmethod
    def from_enumeration(
        cls,
        result: EnumerationResult,
        *,
        wall_clock_seconds: float,
        peak_memory_bytes: int | None,
    ) -> BaseComplexityTables:
        """Materialize direct-index tables from a complete reference result."""
        _require_complete_base_result(result)
        return cls(
            mincost=tuple(result.minimal_language_cost[tt] for tt in range(TOTAL_TARGET_SEMANTICS)),
            discovery_rank=tuple(result.discovery_rank[tt] for tt in range(TOTAL_TARGET_SEMANTICS)),
            representative=tuple(
                to_text(result.representatives[tt].ast) for tt in range(TOTAL_TARGET_SEMANTICS)
            ),
            logical_candidate_count=result.logical_candidate_rank,
            max_language_cost=max(result.minimal_language_cost.values()),
            enumeration_hash=result.discovery_table_hash,
            wall_clock_seconds=wall_clock_seconds,
            peak_memory_bytes=peak_memory_bytes,
        )


@dataclass(frozen=True, slots=True)
class BaseComplexityAudit:
    """Non-binding inspection data for selecting later difficulty bins."""

    functions_by_cost: Mapping[int, int]
    sparse_costs: tuple[int, ...]
    dense_costs: tuple[int, ...]
    provisional_contiguous_ranges: Mapping[str, tuple[int, int]]
    representative_samples: Mapping[int, Mapping[str, object]]
    all_entries_populated: bool
    representatives_semantically_valid: bool
    recomputed_sample_truth_tables: tuple[int, ...]


@dataclass(frozen=True, slots=True)
class BaseComplexityArtifactPaths:
    """Locations of immutable base tables and their audit histogram."""

    table_path: Path
    histogram_path: Path


def compute_base_complexity(
    *, recompute_sample_size: int = 3
) -> tuple[BaseComplexityTables, BaseComplexityAudit]:
    """Enumerate the complete base DSL and audit the resulting exact tables.

    ``sys.maxsize`` is intentionally unrelated to any later task budget.  The
    reference enumerator exits only when all 65,536 target semantics are found.
    """
    start = time.perf_counter()
    result = enumerate_programs(PRIMITIVE_OPERATORS, sys.maxsize)
    elapsed = time.perf_counter() - start
    tables = BaseComplexityTables.from_enumeration(
        result,
        wall_clock_seconds=elapsed,
        peak_memory_bytes=_peak_memory_bytes(),
    )
    return tables, audit_base_complexity(tables, recompute_sample_size=recompute_sample_size)


def audit_base_complexity(
    tables: BaseComplexityTables, *, recompute_sample_size: int = 3
) -> BaseComplexityAudit:
    """Validate all representatives and describe, but do not freeze, cost ranges."""
    verify_base_complexity_tables(tables)
    counts = dict(sorted(Counter(tables.mincost).items()))
    minimum = min(counts.values())
    maximum = max(counts.values())
    samples = _representative_samples(tables, counts)
    recomputed = recompute_sample(tables, sample_size=recompute_sample_size)
    return BaseComplexityAudit(
        functions_by_cost=MappingProxyType(counts),
        sparse_costs=tuple(cost for cost, count in counts.items() if count == minimum),
        dense_costs=tuple(cost for cost, count in counts.items() if count == maximum),
        provisional_contiguous_ranges=MappingProxyType(_provisional_ranges(tuple(counts))),
        representative_samples=MappingProxyType(samples),
        all_entries_populated=True,
        representatives_semantically_valid=True,
        recomputed_sample_truth_tables=recomputed,
    )


def verify_base_complexity_tables(tables: BaseComplexityTables) -> None:
    """Raise if a table is incomplete, malformed, or has a wrong representative."""
    expected = TOTAL_TARGET_SEMANTICS
    if not (
        len(tables.mincost) == len(tables.discovery_rank) == len(tables.representative) == expected
    ):
        raise ValueError("base complexity tables must each contain exactly 65,536 entries")
    if tables.logical_candidate_count < expected:
        raise ValueError("logical candidate count cannot be lower than retained semantics")
    if tables.max_language_cost != max(tables.mincost):
        raise ValueError("maximum language cost does not match base_mincost")

    for tt, (cost, rank, text) in enumerate(
        zip(tables.mincost, tables.discovery_rank, tables.representative, strict=True)
    ):
        if cost < 1 or rank < 1 or not text:
            raise ValueError(f"missing base-complexity entry at truth table {tt:#06x}")
        if evaluate_truth_table(parse(text)) != tt:
            raise ValueError(f"representative does not evaluate to truth table {tt:#06x}")


def recompute_sample(tables: BaseComplexityTables, *, sample_size: int = 3) -> tuple[int, ...]:
    """Freshly re-enumerate a deterministic sample and compare exact entries.

    Each target-specific run starts from an empty enumerator.  This is purposely
    expensive and is an audit, not a shortcut that reuses stored state.
    """
    if sample_size < 0:
        raise ValueError("sample_size must be non-negative")
    if sample_size == 0:
        return ()
    sample_size = min(sample_size, TOTAL_TARGET_SEMANTICS)
    # Keep a fresh-generation audit fast enough to run routinely: evenly spaced
    # entries from the first 10,000 logical candidates exercise multiple cost
    # levels without requiring a second near-complete enumeration per target.
    early = sorted(range(TOTAL_TARGET_SEMANTICS), key=tables.discovery_rank.__getitem__)[:10_000]
    denominator = max(sample_size - 1, 1)
    positions = tuple((index * (len(early) - 1)) // denominator for index in range(sample_size))
    targets = tuple(sorted({early[position] for position in positions}))
    for tt in targets:
        result = enumerate_programs(PRIMITIVE_OPERATORS, sys.maxsize, target_truth_table=tt)
        if result.status is not StopStatus.TARGET_FOUND:
            raise ValueError(f"fresh audit enumeration did not find truth table {tt:#06x}")
        representative = result.representatives[tt]
        if (
            representative.language_cost != tables.mincost[tt]
            or representative.discovery_rank != tables.discovery_rank[tt]
            or to_text(representative.ast) != tables.representative[tt]
        ):
            raise ValueError(f"fresh audit enumeration disagrees at truth table {tt:#06x}")
    return targets


def write_base_complexity_artifacts(
    tables: BaseComplexityTables,
    audit: BaseComplexityAudit,
    output_directory: Path = DEFAULT_ARTIFACT_DIRECTORY,
) -> BaseComplexityArtifactPaths:
    """Persist hash-checked tables and audit plot, then make both files read-only.

    Existing artifacts are never overwritten: callers must explicitly inspect
    and compare them rather than silently changing the experimental baseline.
    """
    verify_base_complexity_tables(tables)
    output_directory.mkdir(parents=True, exist_ok=True)
    table_path = output_directory / ARTIFACT_FILENAME
    histogram_path = output_directory / HISTOGRAM_FILENAME
    if table_path.exists() or histogram_path.exists():
        raise FileExistsError(f"base-complexity artifacts already exist in {output_directory}")

    payload = {
        "artifact_schema_version": BASE_COMPLEXITY_SCHEMA_VERSION,
        "base_dsl_version": DSL_VERSION,
        "content_hash": tables.content_hash,
        "enumeration_order_version": ENUMERATION_ORDER_VERSION,
        "generating_commit_hash": get_git_commit_hash(),
        "measurement": {
            "logical_candidate_count": tables.logical_candidate_count,
            "max_language_cost": tables.max_language_cost,
            "peak_memory_bytes": tables.peak_memory_bytes,
            "wall_clock_seconds": tables.wall_clock_seconds,
        },
        "tables": tables._content(),
        "audit": _audit_to_dict(audit),
    }
    temporary = table_path.with_suffix(".json.tmp")
    try:
        temporary.write_text(_canonical_json(payload) + "\n", encoding="utf-8")
        os.replace(temporary, table_path)
        _write_histogram(audit.functions_by_cost, histogram_path)
        table_path.chmod(0o444)
        histogram_path.chmod(0o444)
    except Exception:
        temporary.unlink(missing_ok=True)
        table_path.unlink(missing_ok=True)
        histogram_path.unlink(missing_ok=True)
        raise
    return BaseComplexityArtifactPaths(table_path=table_path, histogram_path=histogram_path)


def write_base_complexity_audit_report(
    tables: BaseComplexityTables,
    audit: BaseComplexityAudit,
    output_directory: Path = DEFAULT_ARTIFACT_DIRECTORY,
) -> Path:
    """Persist a separately rerunnable read-only audit linked to table content."""
    report_path = output_directory / AUDIT_REPORT_FILENAME
    if report_path.exists():
        raise FileExistsError(f"base-complexity audit report already exists: {report_path}")
    payload = {
        "artifact_schema_version": BASE_COMPLEXITY_SCHEMA_VERSION,
        "base_table_content_hash": tables.content_hash,
        "base_dsl_version": DSL_VERSION,
        "enumeration_order_version": ENUMERATION_ORDER_VERSION,
        "audit": _audit_to_dict(audit),
    }
    temporary = report_path.with_suffix(".json.tmp")
    try:
        temporary.write_text(_canonical_json(payload) + "\n", encoding="utf-8")
        os.replace(temporary, report_path)
        report_path.chmod(0o444)
    except Exception:
        temporary.unlink(missing_ok=True)
        report_path.unlink(missing_ok=True)
        raise
    return report_path


def load_base_complexity_artifact(path: Path) -> BaseComplexityTables:
    """Load and validate a persisted exact-base artifact without mutating it."""
    payload = json.loads(path.read_text(encoding="utf-8"))
    if payload.get("artifact_schema_version") != BASE_COMPLEXITY_SCHEMA_VERSION:
        raise ValueError("unsupported base-complexity artifact schema")
    if payload.get("base_dsl_version") != DSL_VERSION:
        raise ValueError("base DSL version mismatch")
    if payload.get("enumeration_order_version") != ENUMERATION_ORDER_VERSION:
        raise ValueError("enumeration-order version mismatch")
    content = payload.get("tables")
    if not isinstance(content, dict):
        raise ValueError("base-complexity artifact has no tables")
    if payload.get("content_hash") != _content_hash(content):
        raise ValueError("base-complexity artifact content hash mismatch")
    tables = BaseComplexityTables(
        mincost=tuple(int(value) for value in content["base_mincost"]),
        discovery_rank=tuple(int(value) for value in content["base_discovery_rank"]),
        representative=tuple(str(value) for value in content["base_representative"]),
        logical_candidate_count=int(content["logical_candidate_count"]),
        max_language_cost=int(content["max_language_cost"]),
        enumeration_hash=str(content["enumeration_hash"]),
        wall_clock_seconds=float(payload["measurement"]["wall_clock_seconds"]),
        peak_memory_bytes=(
            None
            if payload["measurement"]["peak_memory_bytes"] is None
            else int(payload["measurement"]["peak_memory_bytes"])
        ),
    )
    verify_base_complexity_tables(tables)
    return tables


def verify_repeated_generation(*, recompute_sample_size: int = 0) -> str:
    """Run the full computation twice and return its shared table-content hash."""
    first, _ = compute_base_complexity(recompute_sample_size=recompute_sample_size)
    second, _ = compute_base_complexity(recompute_sample_size=recompute_sample_size)
    if first.content_hash != second.content_hash:
        raise ValueError("repeated exact base generation produced different content hashes")
    return first.content_hash


def _require_complete_base_result(result: EnumerationResult) -> None:
    if result.status is not StopStatus.FULL_SEMANTIC_COVERAGE:
        raise ValueError(f"base enumeration did not reach full coverage: {result.status}")
    if result.retained_count != TOTAL_TARGET_SEMANTICS:
        raise ValueError(f"base enumeration retained {result.retained_count}, not 65,536 semantics")
    if result.enumeration_order_version != ENUMERATION_ORDER_VERSION:
        raise ValueError("reference enumeration-order version mismatch")


def _content_hash(content: Mapping[str, object]) -> str:
    return hashlib.sha256(_canonical_json(content).encode("utf-8")).hexdigest()


def _canonical_json(value: object) -> str:
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), sort_keys=True)


def _peak_memory_bytes() -> int | None:
    """Return process peak resident memory when supported by the host OS."""
    try:
        import resource

        peak = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
        return peak if sys.platform == "darwin" else peak * 1024
    except (ImportError, AttributeError):
        return None


def _provisional_ranges(costs: tuple[int, ...]) -> dict[str, tuple[int, int]]:
    """Divide observed contiguous costs into exploratory thirds; this freezes no bins."""
    if not costs:
        return {}
    groups = ("easy", "middle", "hard")
    return {
        name: (costs[(index * len(costs)) // 3], costs[((index + 1) * len(costs)) // 3 - 1])
        for index, name in enumerate(groups)
    }


def _representative_samples(
    tables: BaseComplexityTables, counts: Mapping[int, int]
) -> dict[int, Mapping[str, object]]:
    selected_costs = tuple(sorted({min(counts), max(counts), sorted(counts)[len(counts) // 2]}))
    samples: dict[int, Mapping[str, object]] = {}
    for cost in selected_costs:
        tt = next(tt for tt, actual_cost in enumerate(tables.mincost) if actual_cost == cost)
        samples[cost] = MappingProxyType(
            {
                "truth_table": f"0x{tt:04X}",
                "discovery_rank": tables.discovery_rank[tt],
                "program": tables.representative[tt],
            }
        )
    return samples


def _audit_to_dict(audit: BaseComplexityAudit) -> dict[str, Any]:
    return {
        "all_entries_populated": audit.all_entries_populated,
        "dense_costs": list(audit.dense_costs),
        "functions_by_cost": {str(key): value for key, value in audit.functions_by_cost.items()},
        "provisional_contiguous_ranges": {
            key: list(value) for key, value in audit.provisional_contiguous_ranges.items()
        },
        "recomputed_sample_truth_tables": [
            f"0x{tt:04X}" for tt in audit.recomputed_sample_truth_tables
        ],
        "representative_samples": {
            str(key): dict(value) for key, value in audit.representative_samples.items()
        },
        "representatives_semantically_valid": audit.representatives_semantically_valid,
        "sparse_costs": list(audit.sparse_costs),
    }


def _write_histogram(counts: Mapping[int, int], path: Path) -> None:
    """Write the audit-only minimal-cost histogram after a successful table write."""
    import matplotlib

    matplotlib.use("Agg")
    import matplotlib.pyplot as plt

    figure, axis = plt.subplots(figsize=(8, 4.5))
    axis.bar(list(counts), list(counts.values()), color="#4C78A8")
    axis.set(xlabel="Exact base-language cost", ylabel="Number of truth tables")
    axis.set_title("Four-input Boolean functions by exact base minimal cost")
    figure.tight_layout()
    figure.savefig(path, dpi=160)
    plt.close(figure)


def main() -> None:
    """Generate immutable base tables from the command line."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-directory", type=Path, default=DEFAULT_ARTIFACT_DIRECTORY)
    parser.add_argument("--sample-size", type=int, default=3)
    parser.add_argument(
        "--verify-repeat", action="store_true", help="run full generation twice before persisting"
    )
    args = parser.parse_args()
    if args.verify_repeat:
        print(f"Repeated-generation content hash: {verify_repeated_generation()}")
    tables, audit = compute_base_complexity(recompute_sample_size=args.sample_size)
    paths = write_base_complexity_artifacts(tables, audit, args.output_directory)
    print(f"Wrote read-only exact base tables: {paths.table_path}")
    print(f"Wrote minimal-cost histogram: {paths.histogram_path}")
    print(f"Content hash: {tables.content_hash}")
    print(f"Logical candidates: {tables.logical_candidate_count}")
    print(f"Maximum language cost: {tables.max_language_cost}")
    print(f"Wall-clock seconds: {tables.wall_clock_seconds:.3f}")
    print(f"Peak memory bytes: {tables.peak_memory_bytes}")


if __name__ == "__main__":
    main()
