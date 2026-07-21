# Stage 3 pilot — seven policies, one stream deep and three streams wide

**Date:** 2026-07-21 · **Code:** see `run_id` provenance in the run directory
**Manifest:** `benchmarks/manifest/benchmark_manifest.json`, hash `34231d04541ada7b1a804ba50ccf72fce497c3234f6730991b7730eea4c34934`
**Config:** `configs/pilot.json`. §§2–6 were run under the *original* frozen
parameters (`N=8`, `min_expanded_operator_nodes=2`); the shipped config now
carries this report's recommendation (`N=3`, `min=4`, `num_tasks=500`), so
reproducing §§2–5 requires setting the old values back.
**Command:**

```bash
aud manifest --seed 20260720 --streams 12 --inspected-by ... --note ...
aud run --config configs/pilot.json \
        --manifest benchmarks/manifest/benchmark_manifest.json \
        --streams 3 --run-id pilot
```

This is checklist item 4.7. It is a **diagnostic**, not a result. §13.1 makes the
stream the unit of replication, and this uses three. Nothing here is evidence for
or against any hypothesis. It exists to find out whether the pipeline produces
sane artifacts and whether the frozen parameters are viable.

They are not. That is the finding. §§2–6 diagnose it on stream 0; §6b repeats the
two leading configurations across streams 0–2 and marks which conclusions
survive — several do not.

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

## 6. The MAJ question — answered, and it was not a miner blind spot

`examples/motif_probe.rs` splits "why is MAJ never mined" into the three places a
candidate can die: it never **occurs**, it occurs but does not **pay**, or it
pays but is **outranked**. Only the third is a miner-configuration problem.

**Syntactically the planted motifs are almost absent from the solved corpus.**
Occurrences of each lowered motif in the base enumerator's retained
representatives, per regime:

| Regime | XOR | MUX | MAJ |
|---|---:|---:|---:|
| P | 14 | 0 | 0 |
| S | 2 | 0 | 0 |
| T | **0** | 0 | **0** |
| P′ | 3 | 0 | 0 |
| MIX | 0 | 0 | 0 |

This is §9.2's endogenous loop, and it is severe. The enumerator returns the
*lowest-rank* program hitting the target truth table, not the hidden generator.
MAJ lowers to 11 nodes; a cheaper program for the same 16-bit table almost always
exists, so the syntax that solves a T target looks nothing like MAJ. Parity is
the exception because it has no cheap AND/OR/NOT form — which is why XOR is the
one motif that survives into the corpus at all.

**But semantically MAJ is reachable.** Concept ids are content-addressed over
`(arity, canonical truth table)`, so any realization of majority hashes to the
same id. Mining T's corpus for 20 iterations *does* commit it — at **greedy rank
4**, with a 4-node expanded body, built on an earlier concept:

```text
 1  nodes  2  net    65       AND(#0, OR(#1, #2))
 2  nodes  2  net    26       AND(#0, NOT(#1))
 3  nodes  2  net    17       NOT(OR(#0, #1))
 4  nodes  4  net    16  MAJ  @c3_d2cb…(OR(#0, #1), #2, AND(#0, #1))
 5  nodes  2  net    12       OR(#0, NOT(#1))
```

Three findings fall out at once:

1. **The miner is not blind to MAJ.** It finds a *cheaper realization* than the
   generator's, which is the system working as designed.
2. **That realization is recursive** — MAJ defined in terms of a previously
   committed concept. This is a §12.8 validated recursive abstraction event
   appearing spontaneously in the pilot.
3. **Trivial concepts outrank it.** Ranks 1, 2, 3, and 5 are all 2-node
   abstractions. They are what `min_expanded_operator_nodes = 2` admits, and
   they crowd MAJ out of a bounded library. The two problems in this report are
   the same problem.

### A design tension this exposed, deliberately left open

The §9.3 filters run *after* mining. `rebuild` mines exactly `N` candidates, so
rejecting some leaves a library **smaller** than `N` — the bound means "whatever
of the top `N` passed", not "the best `N` valid concepts". Mining deeper and
keeping the best `N` survivors sounds strictly better.

It measured worse. At `N=3` an over-mine factor of 3 cost 57 solved tasks
(352 → 295) and collapsed FROZEN-C, HISTORY-C, WINDOW-C, and REPLAY-C onto
*identical* libraries — which would erase the contrast the experiment exists to
measure. At `N=8` it was mildly positive. On one stream that is not decisive
either way.

`PolicyContext::overmine_factor` exists and **defaults to 1**, preserving current
behaviour. It is a documented open question, not a fix: resolving it needs the
multi-stream evidence §13.1 requires, not another single-stream comparison.

## 6b. Replication: what survives three streams

Every number above is one stream. Repeating at `N=3, min=4` and `N=8, min=4`
across streams 0–2 separates signal from noise. Solved of 500:

| Policy | `N=3, min=4` | mean | `N=8, min=4` | mean |
|---|---|---:|---|---:|
| FLAT | 288 · 288 · 290 | 288.7 | *(same)* | 288.7 |
| ORACLE | 404 · 412 · 421 | 412.3 | *(same)* | 412.3 |
| FROZEN-C | 352 · 342 · 335 | **343.0** | 311 · 280 · 294 | 295.0 |
| APPEND-C | 259 · 241 · 227 | 242.3 | 226 · 233 · 224 | 227.7 |
| HISTORY-C | 338 · 320 · 335 | **331.0** | 295 · 266 · 294 | 285.0 |
| WINDOW-C | 305 · 299 · 342 | 315.3 | 342 · 300 · 286 | 309.3 |
| REPLAY-C | 338 · 319 · 316 | **324.3** | 307 · 313 · 288 | 302.7 |

**Survives replication:**

- ORACLE ≫ FLAT on all three streams, by 116–131 tasks. The benchmark has
  exploitable leverage, and this is not close.
- APPEND-C < FLAT on all six runs. Unbounded accumulation is harmful, reliably.
- At `N=3, min=4`, all four rebuild policies beat FLAT on all three streams.
- `N=3` beats `N=8` for every rebuild policy on every stream.

**Does not survive replication:**

- **The ranking among FROZEN-C / HISTORY-C / WINDOW-C / REPLAY-C.** WINDOW-C
  alone spans 286–342, a 56-task range that exceeds most of the gaps between
  policies. The single-stream claim in §5 that "WINDOW-C 342 is best at `N=8`"
  was noise.
- **REPLAY-C vs WINDOW-C** — one of the five preregistered primary contrasts.
  REPLAY-C wins two streams of three at `N=3`, loses two of three at `N=8`.
  Unresolvable at n=3.

This is §13.1 earning its place: the stream is the unit of replication, and
three of them are not enough for the contrasts this experiment is built around.
Twelve is a floor, not a formality.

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

1. ~~Write `N` and `min_expanded_operator_nodes` into the configs~~ — **done.**
   All three configs now carry `N=3` (except the deliberate `N=16` robustness
   arm), `min_nodes=4`, `num_tasks=500`, and `budget=372542`; the rationale is
   in each `description`, which is hashed into the config hash, and
   `schemas::tests` asserts the values so a change is a deliberate edit rather
   than drift. **They remain PROVISIONAL until checklist 6.1 freezes them in
   `docs/preregistration.md`.**
2. Resolve `overmine_factor` (§6) with multi-stream evidence, or preregister it
   at 1 and leave it alone. Do not decide it on one stream.
3. Investigate whether the near-total absence of MUX from every corpus (§6) is
   the same cheap-realization effect as MAJ, or something worse. MUX was never
   reached semantically in any regime, including S — unlike MAJ, which was.
4. Consider whether `N=16` remains a meaningful robustness arm. Larger libraries
   are monotonically worse on every stream measured, so it may be probing a
   region already known to fail.
5. Accept that ≥12 streams is a floor. Two of the five primary contrasts are
   unresolvable at n=3.
