# Stage 3 pilot — one stream, seven policies

**Date:** 2026-07-21 · **Code:** see `run_id` provenance in the run directory
**Manifest:** `benchmarks/manifest/benchmark_manifest.json`, hash `34231d04541ada7b1a804ba50ccf72fce497c3234f6730991b7730eea4c34934`
**Config:** `configs/pilot.json` (`B=372542`, `K=25`, `N=8`, `W=100`, `R=50`, `M=1`)
**Command:**

```bash
aud manifest --seed 20260720 --streams 12 --inspected-by ... --note ...
aud run --config configs/pilot.json \
        --manifest benchmarks/manifest/benchmark_manifest.json \
        --streams 1 --tasks 500 --run-id pilot-s0
```

This is checklist item 4.7. It is a **diagnostic**, not a result: one stream is
one replicate, and §13.1 makes the stream the unit of replication. Nothing here
is evidence for or against any hypothesis. It exists to find out whether the
pipeline produces sane artifacts and whether the frozen parameters are viable.

They are not. That is the finding.

---

## 1. Feasibility — comfortable

| Quantity | Measured |
|---|---|
| Pricing one library at `B=372542` | **263 ms** |
| Pool generation (9,378 targets, 5 regimes) | **208 ms** |
| Full stream, 7 policies × 500 tasks | **24.5 s** |
| Projected core run (12 streams × 7 policies) | **≈ 5 min** |

§17 targets ≤12 wall-clock hours and lists five escalation steps. None are
needed. The 684 s figure in `AGENTS.md` is full-universe enumeration to cost 35;
pricing to `B` is three orders of magnitude cheaper.

## 2. Headline: every learned policy lost to FLAT

Solved tasks per regime, 100 tasks each, one stream.

| Policy | P | S | T | P′ | MIX | **total** |
|---|---:|---:|---:|---:|---:|---:|
| FLAT | 59 | 57 | 60 | 54 | 58 | **288** |
| ORACLE *(diagnostic)* | 95 | 73 | 76 | 91 | 69 | **404** |
| FROZEN-C | 68 | 44 | 16 | 73 | 38 | **239** |
| APPEND-C | 52 | 67 | 44 | 81 | 43 | **287** |
| HISTORY-C | 68 | 44 | 16 | 74 | 40 | **242** |
| WINDOW-C | 68 | 52 | 17 | 77 | 40 | **254** |
| REPLAY-C | 68 | 46 | 14 | 70 | 36 | **234** |

ORACLE is far ahead (404 vs 288, 39% lower charged cost). So **the benchmark
does contain exploitable representational leverage.** Every learned policy is at
or below FLAT, and T collapses from 60 to 14–17.

## 3. The mechanism: operators are not free

`retained_count` — targets of the 65,536 reachable within `B` — measures it
directly:

| Library | Learned ops | Reachable within `B` |
|---|---:|---:|
| Base DSL (FLAT) | 0 | 11,866 |
| ORACLE, XOR only | 1 | **25,088** |
| ORACLE, MUX only | 1 | 18,247 |
| ORACLE, MAJ only | 1 | 11,082 |
| Mined libraries | 7–8 | ~14,500–15,800 |
| APPEND-C at its largest | 13 | **9,568** |

Each active operator widens the branching factor at every cost level, so every
target moves later in the discovery order. One *apt* operator more than pays for
that: XOR doubles reachability. Thirteen mediocre ones cost more than they buy —
APPEND-C ends with worse coverage than the base DSL it started from.

Two things worth separating, because they are easy to conflate:

- **Coverage and aptness are different.** ORACLE-with-MAJ reaches *fewer* total
  targets than FLAT (11,082 vs 11,866) yet solves T far better (76 vs 60). Total
  reachability is not the objective; reaching *the manifest's* targets is.
- **This is §5.2 cost sensitivity and §12.7 compression-vs-leverage**, showing up
  as a first-order effect rather than a second-order correction.

## 4. The miner is not at fault

`to-do.md` Phase 3 anticipated this fork: *"If manual XOR helps but mined
abstractions don't: debug the solution-corpus syntax and the miner, not the
policies."*

It resolves the other way. The miner **finds XOR exactly** — mined concept
`c2_4526fb2d82c60441`, body `AND(OR(#0,#1), NOT(AND(#0,#1)))`, is byte-identical
to ORACLE's handcrafted XOR, and appears in 78 of 759 abstraction rows.

What it *also* finds is the problem. The most-mined concepts include:

| Body | Expanded operator nodes |
|---|---:|
| `NOT(OR(#0,#1))` (NOR) | 2 |
| `NOT(AND(#0,#1))` (NAND) | 2 |
| `OR(#0, AND(#1,#2))` | 2 |

A 2-node abstraction saves ~1 unit of language cost per use and costs a full
operator's worth of branching factor. Under an MDL objective it scores
positively; under a search-rank objective it is strictly harmful. **`mine.rs` is
optimising the wrong thing — correctly.** The defect is in the §9.3 thresholds
that admit its output, not in the miner.

## 5. Confirming the diagnosis

Three variants, same manifest, same stream:

| Config | FROZEN-C | APPEND-C | HISTORY-C | WINDOW-C | REPLAY-C |
|---|---:|---:|---:|---:|---:|
| `N=8, min_nodes=2` (frozen default) | 239 | 287 | 242 | 254 | 234 |
| `N=3, min_nodes=2` | 295 | 287 | 295 | 292 | 294 |
| `N=8, min_nodes=4` | 311 | 226 | 295 | **342** | 307 |
| `N=3, min_nodes=4` | **352** | 259 | **338** | 305 | **338** |

(FLAT 288 and ORACLE 404 are invariant — neither reads these parameters.)

Both knobs matter and they are partly independent. At `N=3, min_nodes=4` four of
five learned policies clear FLAT, and T recovers from 16 to 38–44.

**APPEND-C is the exception, and that is a result rather than a defect.** It is
the only policy that cannot discard, so it is the only one that accumulates past
the point where operators stop paying for themselves — visible as its coverage
falling from 25,088 at one concept to 9,568 at thirteen. This is precisely the
HISTORY-C vs APPEND-C contrast §10.8 predicts, appearing on its own.

## 6. Open question for Stage 3

**T is still the weakest regime for every learned policy** (best 44, FLAT 60,
ORACLE-with-MAJ 76). MAJ-like structure is not being mined even once T solutions
are in the corpus, though the handcrafted operator clearly works. Whether that is
the frontier-proposal budget (`MineConfig::max_holes`), MAJ's larger expanded
body, or the greedy objective preferring parity structure is not yet known. Worth
resolving before Stage 3, and worth reporting either way.

## 7. Artifact inspection (4.7 checklist)

All seven artifact types were produced and read.

| Artifact | Rows | Verified |
|---|---:|---|
| `config.json` | — | Experiment config + run record, canonical JSON |
| `manifest.json` | — | Full benchmark manifest, hash matches the run record |
| `task_metrics.jsonl` | 3,500 | 7 policies × 500 tasks; charge = rank when solved, `B` otherwise |
| `library_events.jsonl` | 140 | 7 × 20 checkpoints; every transition classified |
| `abstractions.jsonl` | 759 | Concept + realization ids, arity, definition, expanded size |
| `pricing_index.json` | 76 KB | One entry per distinct library hash, with cache stats |
| `logs/` | — | Created empty |

Checked and holding:

- Provenance quadruple (`run_id`, `configuration_hash`, `code_commit`,
  `benchmark_manifest_hash`) present on every row of all three JSONL files.
- Task order and checkpoint indices identical across all seven policies.
- Zero library failures — no `MineError`, no ceiling breach, so §11's failure
  path is exercised only by unit tests so far, not by a real run.
- FLAT reports `unchanged` at every checkpoint after the first; ORACLE reports
  `unchanged` within a regime and `activated` at each regime boundary — exactly
  the expected shape, and a useful check that the transition classifier works.

## 8. What must happen before Stage 3

> **Methodological warning.** Section 5 chose parameters by looking at outcomes
> across four settings. §16 authorises exactly this at the pilot stage —
> *"such failures should trigger optimization or arity/library-size revision
> before the final manifest is frozen"* — and rule 7 is not violated, because
> these are pilot results, not final policy results.
>
> But the licence expires here. `N` and `min_expanded_operator_nodes` must be
> **frozen in `docs/preregistration.md` before the core run**, together with the
> five primary contrasts (checklist 6.1). Re-tuning either after seeing Stage 3
> results would make the core run uninterpretable, and this document is the
> record that the tuning happened *before* preregistration rather than after.

1. Decide `N` and `min_expanded_operator_nodes` and write them into
   `configs/core.json` and the preregistration. `N=3, min_nodes=4` is the
   pilot's best guess, on one stream.
2. Re-run this pilot on ≥3 streams before trusting the direction of any effect.
   Every number above is a single replicate.
3. Investigate the T/MAJ gap (§6).
4. Consider whether `N=16` remains a meaningful robustness arm. On this
   evidence, larger libraries are monotonically worse, so the robustness
   condition may be testing a region already known to fail.
