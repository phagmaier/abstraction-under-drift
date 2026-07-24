# Abstraction Under Drift

An exact Boolean program-synthesis experiment measuring how learned abstraction
libraries affect future search effort under changing task distributions.

Seven library-maintenance policies are compared on identical task streams and an
identical search procedure. The question is not whether a synthesizer can
discover XOR — it is what happens to *future* search when you change the
vocabulary search happens in, and which policy best manages the tradeoff between
useful compression and search-space pollution.

> **How does changing the vocabulary in which search occurs alter future search
> effort, and what library-maintenance policy best manages the tradeoff between
> useful compression and search-space pollution?**

## The setup

- **Domain.** All 65,536 four-input Boolean functions, represented exactly as
  `u16` truth tables. No sampling, no approximation, no held-out estimate of
  correctness — a program either computes the target function or it does not.
- **Language.** `x0..x3`, `NOT`, `AND`, `OR`. Functionally complete, and small
  enough that the entire search space can be enumerated.
- **Search.** Deterministic bottom-up cost-ordered enumeration with semantic
  deduplication and symmetry pruning. The cost unit is the **logical candidate
  rank** — the position at which a program is generated — never wall-clock time.
  One enumeration run prices every reachable target at once.
- **Abstractions.** Arity 1–3 operators mined from previously solved programs by
  a native greedy-MDL miner, identified semantically by a content hash so that
  two implementations of the same concept are the same concept.
- **Policies.** `FLAT`, `ORACLE`, `FROZEN-C`, `APPEND-C`, `HISTORY-C`,
  `WINDOW-C`, `REPLAY-C` — fixed, oracle, frozen, accumulating, bounded-history,
  recent-window, and replay-based library maintenance.
- **Drift.** Task streams move through parity-like, selection-like, and
  threshold-like regimes, then *return* to an earlier one. A library tuned for a
  regime that ended is representational debt, and the return regime is where it
  is paid or refunded.

Everything is exact and everything is reproducible from a seed: same master
seed, byte-identical output.

## Status

The exact machinery, task generation, benchmark manifests, all seven policies,
the continual runner, the §12 metrics, and the §13 statistics (`stats.rs` —
stream-level bootstrap intervals) are done and green, so every reported
difference carries a stream-resampled interval.

The experiment is complete through Stage 4. `docs/preregistration.md` froze the
Stage 3 design (source commit `7637b1a`) before any final result was seen; the
preregistered core run `stage3-core-12s` (12 streams × 7 policies × 500 tasks)
is validated in `docs/core_run_report.md` and interpreted in
`docs/core_result.md` — four of five preregistered contrasts supported, two
reversed, one null, with every learned policy losing to FLAT in the threshold
regime while ORACLE gains there. Stage 4 robustness (`docs/robustness_report.md`)
ran eleven valid arms, zero failures; the five-input work is a separate
`u32` extension with its own human-inspected manifest
(`docs/five_input_extension_result.md`). The pilot-stage diagnostics that came
first are preserved as frozen history in `docs/full_run_report.md` and
`docs/pilot_report.md`.

```bash
cargo test              # unit + conformance suites
cargo test --release    # full-universe enumeration tests are much faster here
cargo clippy -- -D warnings
cargo fmt --check
```

Rust 2024 edition. **Two dependencies, deliberately:** `sha2` and `thiserror`.
JSON, canonical hashing, RFC3339 timestamps, SVG output, and the seeded RNG are
all hand-rolled so that byte-level output is frozen and not at the mercy of a
dependency bump.

`AGENTS.md` has the current module-by-module state and the working quickstart.

## Layout

```text
src/
  semantics.rs    u16 truth tables, frozen bit order, bitwise ops, diagnostics
  ast.rs          programs, costs, expansion, the abstraction→operator bridge
  operators.rs    operator identity, truth tables, symmetry, frozen order
  abstraction.rs  SearchLibrary — the active search vocabulary
  enumerator.rs   the canonical deterministic search order
  pricing.rs      one enumeration run → O(1) per-task price lookup
  mincost.rs      full-universe base-complexity tables and artifacts
  mine.rs         greedy-MDL abstraction miner
  rng.rs          seeded xoshiro256** with independent named streams
  schemas.rs      canonical JSON, hashing, run records, experiment config
tests/
  python_parity.rs      frozen values from the Python reference implementation
  experiment_contract.rs  executable form of docs/experiment_contract.md
  mining.rs             miner ↔ enumerator ↔ pricing integration
docs/
  implementation_checklist.md   the plan of record; the spec cross-references its numbering
  experiment_contract.md        frozen conventions — change these and regenerate everything
  preregistration.md            frozen Stage 3 contract (source commit 7637b1a)
```

`Abstraction Under Drift.md` is the full specification.

## The rules that matter

1. Never let later tasks influence the library used to solve earlier tasks.
2. Never use regime labels, hidden generator programs, or future tasks during
   synthesis or library selection.
3. The primary search metric is logical candidate rank, never wall-clock time.
4. Never let parallelism, hash-map ordering, or chunking alter enumeration order.
5. Never silently replace a failed library or a failed policy update.
6. Never tune different policies with different abstraction filters.
7. Never change benchmark manifests after inspecting final policy results.

A Python prototype came first and was abandoned for being too slow; it survives
only as the conformance reference behind `tests/python_parity.rs`.

## License

MIT — see `LICENSE`.
