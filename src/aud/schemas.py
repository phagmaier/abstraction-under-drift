"""Reproducibility metadata, version constants, and validated run-record schemas.

Section 1.4 of the implementation checklist requires deterministic, hash-pinned
identifiers for every artefact that could affect experimental results.
"""

from __future__ import annotations

import hashlib
import json
import subprocess
from datetime import UTC, datetime
from pathlib import Path
from typing import Any

from pydantic import BaseModel, Field, field_validator

# ---------------------------------------------------------------------------
# 1.4  Version constants
# ---------------------------------------------------------------------------

DSL_VERSION: str = "0.1.0"
"""Base DSL version string.  Increment the minor version whenever the
language of Boolean expressions changes (new operators, changed arities,
removed forms, etc.).  The patch component is reserved for doc / comment
changes that do not affect semantics."""

ENUMERATION_ORDER_VERSION: str = "1.0.0"
"""Enumeration-order version string.  Must be incremented whenever the
canonical enumeration order (the sequence in which programs are visited by
the reference enumerator) changes, even if the DSL itself is unchanged."""

SCHEMA_VERSION: str = "1.0.0"
"""Schema version for all serialised output files (JSON, YAML, etc.).
Bump the major version on breaking changes, minor on additive changes,
patch on clarifications that do not affect machine-readability."""

# ---------------------------------------------------------------------------
# 1.4  Hashing helpers
# ---------------------------------------------------------------------------

_REPO_ROOT: Path | None = None


def _repo_root() -> Path:
    """Return the absolute path to the repository root (cached)."""
    global _REPO_ROOT
    if _REPO_ROOT is None:
        # Assume schemas.py lives in src/aud/ relative to the repo root.
        _REPO_ROOT = Path(__file__).resolve().parent.parent.parent
    return _REPO_ROOT


def get_git_commit_hash() -> str:
    """Return the full SHA of the current Git HEAD.

    Returns the empty string when called outside a Git repository so that
    tests in ephemeral environments do not crash.
    """
    try:
        result = subprocess.run(
            ["git", "rev-parse", "HEAD"],
            cwd=_repo_root(),
            capture_output=True,
            text=True,
            check=True,
        )
        return result.stdout.strip()
    except (subprocess.CalledProcessError, FileNotFoundError):
        return ""


def canonical_config_serialization(config: dict[str, Any]) -> str:
    """Produce a canonical, deterministic JSON serialization of *config*.

    Keys are sorted recursively; all values must be JSON-serialisable.
    """
    return json.dumps(config, sort_keys=True, ensure_ascii=False, default=str)


def compute_config_hash(config: dict[str, Any]) -> str:
    """Cryptographic (SHA-256) hash of the canonical config serialization."""
    canonical = canonical_config_serialization(config)
    return hashlib.sha256(canonical.encode("utf-8")).hexdigest()


def compute_benchmark_manifest_hash(manifest: dict[str, Any]) -> str:
    """Cryptographic (SHA-256) hash of a benchmark manifest.

    The manifest is serialised with the same canonical serialisation as
    configuration objects.
    """
    canonical = canonical_config_serialization(manifest)
    return hashlib.sha256(canonical.encode("utf-8")).hexdigest()


def get_dependency_versions() -> dict[str, str]:
    """Return a dict of key runtime dependencies and their installed versions."""
    deps: dict[str, str] = {}
    for pkg in ("numpy", "pandas", "pydantic", "pyyaml", "scipy", "matplotlib", "seaborn"):
        try:
            mod = __import__(pkg)
            deps[pkg] = getattr(mod, "__version__", "unknown")
        except ImportError:
            deps[pkg] = "not-installed"
    return deps


# ---------------------------------------------------------------------------
# 1.4  Run record
# ---------------------------------------------------------------------------


class RunRecord(BaseModel, frozen=True):
    """Every experiment run must record these fields (section 1.4)."""

    run_id: str
    timestamp: datetime = Field(default_factory=lambda: datetime.now(UTC))
    code_commit: str
    configuration_hash: str
    benchmark_manifest_hash: str
    dependency_versions: dict[str, str]
    random_seeds: list[int]

    # Derived / convenience fields ------------------------------------------------

    dsl_version: str = DSL_VERSION
    enumeration_order_version: str = ENUMERATION_ORDER_VERSION
    schema_version: str = SCHEMA_VERSION

    @field_validator("code_commit")
    @classmethod
    def _commit_must_be_nonempty(cls, v: str) -> str:
        if not v:
            raise ValueError("code_commit must be a non-empty Git SHA")
        return v

    @field_validator("configuration_hash", "benchmark_manifest_hash")
    @classmethod
    def _hash_must_be_64_hex_chars(cls, v: str) -> str:
        if len(v) != 64 or not all(c in "0123456789abcdef" for c in v):
            raise ValueError("Hash must be a 64-character hexadecimal string")
        return v

    @field_validator("random_seeds")
    @classmethod
    def _seeds_not_empty(cls, v: list[int]) -> list[int]:
        if not v:
            raise ValueError("random_seeds must contain at least one seed")
        return v


# ---------------------------------------------------------------------------
# 1.3  Configuration model (used for loading / validating YAML configs)
# ---------------------------------------------------------------------------


class ExperimentConfig(BaseModel, frozen=True):
    """Validated experiment configuration loaded from YAML."""

    name: str
    description: str = ""
    random_seed: int = 42
    num_tasks: int = Field(default=1000, ge=1)
    num_inputs: int = Field(default=4, ge=1, le=5)
    policies: list[str] = Field(default_factory=list)
    abstraction_filters: list[str] = Field(default_factory=list)
    max_program_depth: int = Field(default=6, ge=1)
    max_program_size: int = Field(default=15, ge=1)
