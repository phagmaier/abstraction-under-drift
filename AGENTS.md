# Abstraction Under Drift — Agent Quickstart

An exact Boolean program-synthesis experiment measuring how learned abstraction
libraries affect future search effort under changing task distributions,
comparing seven library-maintenance policies on identical task streams.

**The implementation is Rust.** A Python prototype came first and was abandoned
for being too slow. It is **gone** — deleted in `d9281e2`, not archived under
`src/`. What survives of it is `tests/python_parity.rs`, which holds expected
values captured from it while it still ran; those values are a frozen contract,
not a live comparison.

> **Status:** everything through Phase 5.2 is done and green (`cargo test`,
> 310 tests). Per-module state is in the Layout table below; `stats.rs`
> (Phase 5.2, §13) is now written — every `src/` module exists.
>
> The exact base-complexity tables are frozen in `benchmarks/base_complexity/`.
> Complexity bins were chosen at the §10.1 gate on 2026-07-20 and live in
> `pool::SELECTED_COMPLEXITY_BINS`.
>
> **Stage 1 manual leverage gate: passed.** `docs/manual_leverage_gate.md`
> records the separate-pilot calibration (`B=372542`), positive transfer, debt,
> and a ~0.22 h conservative release-runtime projection.
>
> **Read `docs/pilot_report.md` and `docs/full_run_report.md` before touching
> policies or the miner.** The pilot found every learned policy losing to FLAT;
> the parameter change in `b31e410` (`N=3`, `min_expanded_operator_nodes=4`)
> inverted that, and the 12-stream run in `docs/full_run_report.md` is the
> current evidence. Both are **pilot-stage** results: `docs/preregistration.md`
> is not yet filled in, so no learning parameter is frozen and no result here
> may be reported as a core-run finding.
>
> `to-do.md` is the ordered plan being worked through; its Phase 0 is stale
> (both items are done).

## Get running

```bash
cargo test              # 310 tests: 276 unit + 5 cli + 1 artifact + 15 contract + 7 mining + 6 parity
cargo test --release    # the full-universe enumeration tests are much faster here
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

The binary is `aud <subcommand>`. `mincost`, `leverage-gate`, `manifest`, and
`run` are implemented; `taskgen`, `price`, `mine`, and `analyze` are reserved
names that exit non-zero.

```bash
aud manifest --seed 20260720 --streams 12   # prints the pool audit, writes nothing
aud manifest ... --inspected-by WHO --note TEXT   # freezes the manifest
aud run --config configs/pilot.json --manifest benchmarks/manifest/benchmark_manifest.json \
        --streams 1 --tasks 500 --run-id pilot-s0
```

A 12-stream × 7-policy × 500-task run takes **172 s** and 1.4 GiB peak RSS
(measured, run `phase5-full-12s`); pricing one library at `B=372542` is ~260 ms.
§17's escalation ladder is not needed.

```bash
cargo run --release -- mincost --help
cargo run --example mine_scale             # miner timing probe
cargo run --release --example bin_survey   # cost distribution + reachable targets (§10.1)
cargo run --release --example pool_probe   # a full-sized task pool + its audit report
```

Regenerating the base tables is normally unnecessary and not cheap: the frozen
run took **684 s** and 192 MiB peak RSS to enumerate 1,262,091,744 logical
candidates up to cost 35 (recorded in the artifact itself, which is the
authority — `docs/implementation_checklist.md` §8.2 still quotes a Python-era
1,739 s for the same content hash). `--verify-repeat` triples that. See the
known gaps below before deleting anything in `benchmarks/`.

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
- **Regimes:** `P` (parity), `S` (selection), `T` (threshold), `P′` (parity's
  return, disjoint targets), `MIX` (composition). Curriculum order, 100 tasks
  each. `XOR`/`MUX`/`MAJ` are *generator-only* — never in the solver's DSL.
- **Complexity bins:** easy `12–13`, middle `14–15`, hard `16–17`, on exact
  `base_mincost`. Reachable costs run 5–31; nothing structured reaches 1–4 or
  32–35, and `T` reaches nothing above 22.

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
  taskgen.rs      DONE ✅  GenNode + generator-only motifs, the P/S/T/P′/MIX grammars,
                           TargetFilter (§8.2 constraints), rejection tallies
  pool.rs         DONE ✅  oversized deduplicated pools, per-bin quotas, audit report,
                           motif-recurrence check, inspection record
  policies.rs     DONE ✅  candidate filtering + dependency closure (§9.3/§9.5),
                           the `Policy` trait, shared `PolicyContext`, and all
                           seven conditions (§10)
  runner.rs       DONE ✅  append-only TaskResult history, checkpoint-bounded
                           leakage-safe policy view, block execution with §11
                           failure handling, and `runs/<run_id>/` output (§14.4)
  metrics.rs      DONE ✅  §12 metrics over finished runs: charged cost, solve
                           rate, transfer gain, regret, adaptation, library
                           dynamics, meta-cost
  stats.rs        DONE ✅  §13 statistical design: stream-level percentile
                           bootstrap, hierarchical regime×bin bootstrap, paired
                           contrasts, McNemar summaries, Spearman (§12.7), Holm
  main.rs         PART ⬜  `aud <subcommand>` dispatcher; only `mincost` is wired,
                           the rest are reserved names that exit non-zero

tests/
  python_parity.rs            frozen expected values captured from the Python reference
  experiment_contract.rs      executable form of docs/experiment_contract.md
  mining.rs                   miner ↔ enumerator ↔ pricing integration
  base_complexity_artifact.rs the committed base tables load, verify, and hash as frozen
configs/
  {pilot,core,robustness}.json   loaded and validated by `ExperimentConfig::from_json`
docs/
  implementation_checklist.md   the plan of record; the spec cross-references its numbering
  experiment_contract.md        the frozen conventions
  preregistration.md            skeleton, filled in at §22.5
examples/
  mine_scale.rs      miner timing probe over enumerated corpora
  bin_survey.rs      exact cost distribution + reachable targets per regime (§10.1)
  pool_probe.rs      generates a full-sized pool against the exact tables
  motif_probe.rs     why a planted motif is or is not mined (§12.8 diagnostic)
  price_probe.rs     pricing time and memory for one library
  metrics_probe.rs   runs an experiment in-process and prints every §12 table
  stats_probe.rs     runs an experiment and prints the §13 contrasts + CIs
  blackout_probe.rs  reproduces + diagnoses the stream-7 mining blackout (§5.3)
benchmarks/base_complexity/
  base_complexity.json         the exact tables — READ-ONLY, committed in cf6f18a
  base_complexity_audit.json   cost histogram, sparse/dense costs, representatives
  base_mincost_histogram.svg   the distribution, hand-rolled SVG

Abstraction Under Drift.md   the spec
to-do.md                     the ordered implementation plan being worked through
README.md                    project-level introduction
```

### Where the real code lives

`semantics.rs` is the 16-bit universe. `ast.rs` holds programs and everything
structural about them, including `operator_truth_table` / `learned_operator`,
the bridge that turns an `Abstraction` into a callable search `Operator`.
`operators.rs` owns identity and ordering. `enumerator.rs` is the machine whose
logical candidate rank *is* the experiment's cost unit. `pricing.rs` turns one
enumeration run into an O(1) per-task price lookup. `mine.rs` learns new
operators from solved programs.

`metrics.rs` is the read-only end: a pure function of a finished run's rows,
with no enumerator, policy, or manifest in reach. `RunIndex` establishes the
comparison guarantees once — each condition appears once per stream, and every
condition saw the same task sequence as FLAT — so no individual metric has to
re-check them, and a mispaired run is an error rather than a plausible number.
Charged cost is work *consumed*: an unsolved task is charged exactly `B`, never
an estimate of what it would have cost. Because that censoring flattens real
differences, every transfer gain is reported twice, all-tasks and both-solved.

`taskgen.rs` and `pool.rs` are the task side. `taskgen.rs` owns `GenNode` — a
second AST, separate from `ast::Node`, carrying the generator-only `XOR`/`MUX`/
`MAJ`. The separation is the enforcement of rule 2: a hidden program cannot
reach the enumerator because it does not typecheck. `TargetFilter` re-checks
each candidate semantically (constants, projections, bare motifs and their input
permutations, ≥3 essential inputs, the complexity gate) since no grammar can
guarantee those. `pool.rs` turns single draws into the artifact: per-bin quotas
at ≥10× one stream's need, dedup across the *whole* pool, and an audit that
re-verifies the finished artifact rather than trusting the drawer.

`runner.rs` and `policies.rs` are the continual-experiment side. `History` is
append-only and private to the runner; a policy only ever receives a
`HistoryView` bounded at the block it is selecting for, which is why "no task
enters the library used to solve itself" is a property of the argument type
rather than a convention. All seven conditions draw their bounds, miner config,
and §9.3 thresholds from one shared `PolicyContext`, so rule 6 is structural.
`ORACLE` is the sole exception to rule 2 and is a *diagnostic*, not a learner —
label it that way in every output table. FLAT deliberately holds no context at
all. `run_stream` drives the §11 loop; a failed policy update or a §17 ceiling
breach becomes a recorded `LibraryOutcome`, never a substituted library and
never a dropped row.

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

- **Four subcommands exist.** `mincost`, `leverage-gate`, `manifest`, and `run`
  are wired end to end; `taskgen`, `price`, `mine`, and `analyze` are reserved
  names that exit non-zero. `aud manifest` gates on a recorded human inspection
  of the pool audit — that gate is real, not advisory.
- **Meta-cost pricing time is shared, deliberately.** `MetaCost::pricing_seconds`
  is charged to whichever condition first enumerated a vocabulary, so a policy
  that selected a library an earlier policy had already priced looks free.
  `pricing_cache_hits` sits beside it so that is visible. `selection_seconds`
  and the candidate counts are never shared.
- **`runs/` does not exist here.** `benchmarks/base_complexity/` does: generated
  by `aud mincost` at code commit `07aa212`, committed in `cf6f18a`, read-only
  on disk, content hash `a9eb16cc…` asserted by
  `tests/base_complexity_artifact.rs`. The files are never overwritten —
  `write_base_complexity_artifacts` errors if they exist, so regenerating means
  deliberately removing them first, and the hash must come back identical.
- **Bins are chosen but not in the config schema.** `pool::SELECTED_COMPLEXITY_BINS`
  is `(12,13) / (14,15) / (16,17)`, decided at the §10.1 gate from
  `cargo run --release --example bin_survey`. It is the single source of truth
  until §8.6 writes a manifest; `configs/*.json` has no field for it yet
  (`ExperimentConfig::from_json` rejects unknown fields), and
  `docs/preregistration.md` records it at §22.5, not before.
- **Candidate validation is split deliberately.** `mine.rs` enforces arity
  bounds, all-parameters-used, positive net utility, primitive exclusion, and
  concept-id dedup. `policies::CandidateFilter` applies the task-aware
  occurrence and recursively-expanded-size checks to base-expanded solved-task
  provenance using the one hashed `ExperimentConfig::candidate_filter` shared
  by every policy, then repairs rejected dependencies before activation.
- **Identity is two-level.** `Abstraction` stores semantic `concept_id` and
  normalized-definition `realization_id`; the latter is lineage-only and stays
  outside the pricing hash.
- **Stage 1 budget is frozen.** The manual gate calibrated `B=372542` against
  separate pilot pools (72.5% FLAT middle-bin solve rate); see
  `docs/manual_leverage_gate.md`. All three configs now carry it —
  `core.json` and `robustness.json` had drifted to `100000` and were corrected.
- **Config parameters are provisional, not frozen.** `N=3` and
  `min_expanded_operator_nodes=4` come from the pilot, not the spec (which says
  8 and 2). Each `description` records why, `schemas::tests` asserts them, and
  `docs/preregistration.md` must freeze them before Stage 3. `num_tasks=500` is
  the whole curriculum and is what the runner attempts; a value at or below 100
  would run one regime and therefore no drift at all.

## Reference docs

| Document | Contents |
|---|---|
| `Abstraction Under Drift.md` | The full spec — domain, search machine, policies, metrics, gates. Rust-updated. |
| Module-level `//!` docs | The real design rationale. `mine.rs`, `enumerator.rs`, and `abstraction.rs` in particular explain *why*, not just what. Read them before changing those files. |
| `docs/implementation_checklist.md` | The plan of record. Its numbered sections are what the spec and this file cross-reference — do not renumber. Ported to Rust; §2 (the Stitch spike) is retained only as history. |
| `docs/experiment_contract.md` | The frozen conventions: truth-table encoding, operator interface, concept identity, operator order, pricing hash, seeds. Verified against the Rust code during the port and enforced by `tests/experiment_contract.rs`. |
| `docs/preregistration.md` | Skeleton. Filled in at checklist §22.5, before the core run, never after. Do not fill it in early — the bins decision lives in code until then. |
| `to-do.md` | The ordered implementation plan, phased and numbered. Phase 0 is stale: the CLI exists and the base tables are generated. |
| `docs/pilot_report.md` | The Stage 3 pilot: feasibility, the compression-vs-leverage finding, and what must be frozen before the core run. |
| `docs/full_run_report.md` | The 12-stream run. Supersedes the pilot's headline: four of five learned policies now beat FLAT, but the T collapse survived and is systematic, and stream 7 mined nothing at all. Pilot-stage, not Stage 3. |
| `docs/stream7_blackout.md` | Diagnosis of the §4 stream-7 blackout (§5.3): corpus size × greedy rank × the size filter. Confirmed, sharpened, and reproducible via `cargo run --release --example blackout_probe`. |
| `README.md` | Project-level introduction — the question, the design, the policies. |

The Python-era `docs/specification.md` was **not** ported: `Abstraction Under
Drift.md` supersedes it. The two were diffed during the port and nothing of
substance was lost — every constraint, metric, and gate in the old document
appears in the new one.
