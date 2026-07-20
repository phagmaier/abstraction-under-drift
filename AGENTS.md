# Abstraction Under Drift — Agent Quickstart

An exact Boolean program-synthesis experiment measuring how learned abstraction
libraries affect future search effort under changing task distributions,
comparing seven library-maintenance policies on identical task streams.

**The implementation is Rust.** A Python prototype (`src/aud/`) came first and
was abandoned for being too slow; it is retained *only* as a conformance
reference and is not built, tested, or imported by anything.

> **Status:** the exact machinery is done and green (`cargo test`, 167 tests).
> Ported and complete: reproducibility/versioning (`schemas.rs`), exact
> semantics (`semantics.rs`), program AST (`ast.rs`), operators
> (`operators.rs`), the deterministic reference enumerator (`enumerator.rs`),
> discovery-index pricing (`pricing.rs`), and the base-complexity pipeline
> (`mincost.rs`). Beyond the Python: `abstraction.rs` (the `SearchLibrary`
> container, never implemented in Python) and `mine.rs` — a native greedy-MDL
> miner that **replaces Stitch entirely**.
>
> Also ported: seeded determinism (`rng.rs`), the reference docs (`docs/`), and
> the configs (`configs/*.json`).
>
> **Not yet built:** task generation, benchmark manifests, policies, the
> continual runner, metrics, and stats. Also missing from the repo: a binary
> entry point (`mincost::run_cli` is unreachable dead code) and the generated
> `benchmarks/base_complexity/` tables.
>
> **Next:** wire a real CLI, regenerate the base-complexity artifacts, then
> structured task generation (§9 of the spec).

## Get running

```bash
cargo test              # 167 tests: 135 unit + 3 cli + 1 artifact + 15 contract + 7 mining + 6 parity
cargo test --release    # the full-universe enumeration tests are much faster here
cargo clippy -- -D warnings
cargo fmt --check
cargo run --example mine_scale   # timing probe for the miner
```

Rust 2024 edition. Dependencies are deliberately two: `sha2` and `thiserror`.
JSON parsing/serialization, canonical hashing, RFC3339 timestamps, and SVG
histogram output are all hand-rolled in `schemas.rs` / `mincost.rs` so that
byte-level output is frozen and not at the mercy of a dependency bump. **Do not
add `serde`, `serde_json`, or a plotting crate to avoid writing 50 lines.**

## Non-negotiable rules

1. Never let later tasks influence the library used to solve earlier tasks.
2. Never use regime labels, hidden generator programs, or future tasks during
   synthesis or library selection.
3. Primary search metric is logical candidate rank, never wall-clock time.
4. Never let parallelism, hash-map ordering, or chunking alter enumeration
   order. Determinism means `BTreeMap`/`BTreeSet` on any path that feeds
   ordering or hashing — `HashMap` only where iteration order cannot escape.
5. Never silently replace a failed library or a failed policy update.
6. Never tune different policies with different abstraction filters.
7. Never change benchmark manifests after inspecting final policy results.
8. No neural guidance or richer languages until the core experiment is done.
9. `enumerator.rs` is the canonical definition of the search order. Any faster
   backend must reproduce its ranks, representatives, and candidate counters
   exactly — `tests/python_parity.rs` is the contract, and a diff there means a
   port drifted, not that a test needs updating.
10. Treat every stage gate as a real decision point.

## Domain in brief

- **Domain:** 4-input Boolean functions → `u16` truth tables (65,536 total).
- **Base DSL:** `x0..x3`, `NOT(e)`, `AND(e,e)`, `OR(e,e)`. Functionally complete.
- **Cost model:** variable = 1; each operator/learned call adds `weight + Σ child costs`.
- **Enumeration:** bottom-up, cost-ordered, semantic dedup (first representative
  kept), symmetry pruning for AND/OR and learned operators.
- **Abstractions:** arity 1–3, mined natively by `mine.rs`, keyed by concept ids
  (`sha256` over `(arity, canonical operator truth table)`).
- **Policies:** FLAT, ORACLE, FROZEN-C, APPEND-C, HISTORY-C, WINDOW-C, REPLAY-C.
- **Replication unit:** the stream (≥12 independent streams).

## Layout

```
src/
  semantics.rs    DONE ✅  u16 truth tables, frozen bit-order, bitwise ops, XOR/MUX/MAJ diagnostics
  ast.rs          DONE ✅  immutable Node/Abstraction, eval, substitute, expand, costs,
                           text parse/print, the abstraction→operator bridge
  operators.rs    DONE ✅  PrimitiveOperator + unified Operator, operator truth tables,
                           symmetry groups, concept ids, frozen operator order, pricing signature
  abstraction.rs  DONE ✅  SearchLibrary — active operators + definitions + unpriced metadata
  enumerator.rs   DONE ✅  the canonical deterministic search order; candidate counters, traces
  pricing.rs      DONE ✅  PricedLibrary, price_library, library_hash, PricingCache
  mincost.rs      DONE ✅  full-universe base tables, audit, read-only artifacts, SVG histogram
  mine.rs         DONE ✅  greedy-MDL abstraction miner (replaces the Stitch spike)
  schemas.rs      DONE ✅  ConfigValue, canonical JSON + hashing, RunRecord, ExperimentConfig
  rng.rs          DONE ✅  SplitMix64 + xoshiro256**, unbiased next_below, named per-purpose streams
  errors.rs       DONE ✅  one thiserror enum per module
  main.rs         STUB ⬜  still a toy; needs to become the real CLI
  (missing)       TODO ⬜  taskgen · benchmark · policies · runner · metrics · stats

tests/
  python_parity.rs        frozen expected values captured from the Python reference
  experiment_contract.rs  executable form of docs/experiment_contract.md
  mining.rs               miner ↔ enumerator ↔ pricing integration
configs/
  {pilot,core,robustness}.json   loaded and validated by `ExperimentConfig::from_json`
docs/
  implementation_checklist.md   the plan of record; the spec cross-references its numbering
  experiment_contract.md        the frozen conventions
  preregistration.md            skeleton, filled in at §22.5
examples/
  mine_scale.rs      miner timing probe over enumerated corpora

src/aud/             ARCHIVE — the abandoned Python prototype. Reference only.
```

### Where the real code lives

`semantics.rs` is the 16-bit universe. `ast.rs` holds programs and everything
structural about them, including `operator_truth_table` / `learned_operator`,
the bridge that turns an `Abstraction` into a callable search `Operator`.
`operators.rs` owns identity and ordering. `enumerator.rs` is the machine whose
logical candidate rank *is* the experiment's cost unit. `pricing.rs` turns one
enumeration run into an O(1) per-task price lookup. `mine.rs` learns new
operators from solved programs.

Two things both called "library", kept apart deliberately:
`AbstractionLibrary` (concept id → definition, what `ast.rs` needs to expand)
versus `SearchLibrary` (the active vocabulary the enumerator ranks over). Only
the latter's *operators* enter the price key; realization/lineage metadata rides
along for provenance and is excluded so that re-deriving the same vocabulary by
a different route hits the pricing cache.

## The miner (`mine.rs`) — what changed from the spec

The spec was written around Stitch (`stitch_core`, Python). That is gone. The
Python spike had to flatten programs to prefix s-expressions, then undo Stitch's
*curried* applications (`(AND (fn_0 #0 x0))`) with a pending-argument stack
before anything could be evaluated. None of that survives.

`mine.rs` works directly on `Node`/`Abstraction`: no serialization round trip,
no currying, no external dependency, no pinned-version risk. One iteration
proposes every *frontier* of every corpus subtree (antichains cutting each
root-to-leaf path exactly once, so every candidate leaf is a hole and the body
is a pure function of its parameters), shortlists by a cheap over-estimate,
scores the survivors by actually rewriting the corpus, and commits the single
best. Iterations nest, so later abstractions can call earlier ones. Ties break
on `(arity, definition cost, normalized text)` — two runs give byte-identical
libraries.

**Where the spec still describes Stitch, the miner is the referent.** Compression
score → `Utility::net`. Stitch iterations → `MineConfig::iterations`. Stitch
failure → `MineError`.

## Known gaps (do not assume these work)

- **No binary.** `main.rs` prints an assignment index. `mincost::run_cli` and
  `CliOptions` are fully implemented but nothing calls them, so the
  base-complexity artifacts have never been generated in this repo.
- **`benchmarks/` and `runs/` do not exist here.** The Python project at
  `~/Code/abstraction-under-drift/` has a generated `benchmarks/base_complexity/`;
  regenerate those artifacts rather than copying them. Docs and configs are
  ported (`docs/`, `configs/`).
- **Candidate validity filters are partial.** `mine.rs` enforces arity bounds,
  all-parameters-used, positive net utility, and never re-learning a primitive.
  The spec's corpus-occurrence thresholds (≥3 distinct task solutions, ≥2
  below-root) and the expanded-body size cap are not implemented — they belong
  with the policy layer, which will supply the per-task corpus structure the
  miner currently does not see.
- **`budget` is a placeholder.** `configs/*.json` carry a provisional `B`;
  checklist §11.5 calibrates it against the base language and §22.3 freezes it.
  Nothing has calibrated it yet, so do not read a solve rate from a pilot run as
  if the budget were meaningful.

## Reference docs

| Document | Contents |
|---|---|
| `Abstraction Under Drift.md` | The full spec — domain, search machine, policies, metrics, gates. Rust-updated. |
| Module-level `//!` docs | The real design rationale. `mine.rs`, `enumerator.rs`, and `abstraction.rs` in particular explain *why*, not just what. Read them before changing those files. |
| `docs/implementation_checklist.md` | The plan of record. Its numbered sections are what the spec and this file cross-reference — do not renumber. Ported to Rust; §2 (the Stitch spike) is retained only as history. |
| `docs/experiment_contract.md` | The frozen conventions: truth-table encoding, operator interface, concept identity, operator order, pricing hash, seeds. Verified against the Rust code during the port and enforced by `tests/experiment_contract.rs`. |
| `docs/preregistration.md` | Skeleton. Filled in at checklist §22.5, before the core run, never after. |

The Python-era `docs/specification.md` was **not** ported: `Abstraction Under
Drift.md` supersedes it. The two were diffed during the port and nothing of
substance was lost — every constraint, metric, and gate in the old document
appears in the new one.
