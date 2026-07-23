# Twelve-stream run — seven policies, 500 tasks, full curriculum

**Run id:** `phase5-full-12s` · **Date:** 2026-07-21 · **Code:** Phase 5.1
(`metrics.rs` present; `stats.rs` not yet written)
**Config:** `configs/pilot.json` — `B=372542`, `K=25`, `N=3`,
`min_expanded_operator_nodes=4`, `num_tasks=500`
**Manifest:** `benchmarks/manifest/benchmark_manifest.json`,
hash `34231d04541ada7b…`
**Command:**

```bash
aud run --config configs/pilot.json \
        --manifest benchmarks/manifest/benchmark_manifest.json \
        --streams 12 --run-id phase5-full-12s
```

> **This is a pilot-stage run, not Stage 3.** `docs/preregistration.md` is still
> a skeleton: `N`, `min_expanded_operator_nodes`, and the five primary contrasts
> are **not frozen**. Nothing below may be reported as a core-run finding, and
> the §13.3 bootstrap intervals that would make these differences quantitative
> do not exist yet — `stats.rs` is Phase 5.2. Every number here is a point
> estimate over 12 streams with no interval attached.
>
> It supersedes `docs/pilot_report.md` only on the questions it re-measures.
> That document's diagnosis of the *mechanism* still stands and is not repeated
> here.

## Why this run happened

`docs/pilot_report.md` found every learned policy losing to FLAT under the
then-shipped parameters, and identified §9.3's thresholds admitting 2-node
abstractions as the cause. Commit `b31e410` changed the shipped configs to
`N=3` and `min_expanded_operator_nodes=4` — the setting the pilot's own sweep
said inverts the headline — but that inversion had been observed on one stream
at a time. This run is the first look at it across the §13.1 replication
minimum, and the first use of `metrics.rs`.

Feasibility, incidentally, is no longer a question: 12 streams × 7 policies ×
500 tasks completed in **172 s** at 1.4 GiB peak RSS, against §17's 12-hour
budget.

## 1. The headline did invert — but only outside T

Solved tasks per regime, pooled over 12 streams (1,200 tasks per cell):

| Policy | P | S | T | P′ | MIX | total |
|---|---:|---:|---:|---:|---:|---:|
| FLAT | 708 | 673 | **703** | 652 | 684 | 3420 |
| ORACLE (diagnostic) | 1151 | 872 | 897 | 1112 | 876 | 4908 |
| FROZEN-C | 933 | 745 | 531 | 1027 | 706 | **3942** |
| APPEND-C | 925 | 597 | 374 | 794 | 408 | 3098 |
| HISTORY-C | 933 | 749 | 517 | 1024 | 673 | 3896 |
| WINDOW-C | 933 | 746 | 474 | 932 | 611 | 3696 |
| REPLAY-C | 933 | 748 | 483 | 963 | 629 | 3756 |

Four of the five learned policies now beat FLAT overall, and the paired
per-stream picture is consistent rather than driven by one replicate:

| Policy | streams beating FLAT | losing | tied |
|---|---:|---:|---:|
| ORACLE | 12 | 0 | 0 |
| HISTORY-C | 11 | 0 | 1 |
| REPLAY-C | 11 | 1 | 0 |
| FROZEN-C | 10 | 1 | 1 |
| WINDOW-C | 10 | 1 | 1 |
| APPEND-C | 2 | 9 | 1 |

**The T collapse survived the fix.** It is smaller than the pilot's (which lost
roughly three-quarters of T on one stream) but it is now shown to be systematic:

T-regime solved, policy minus FLAT, in tasks out of 100, per stream:

| Policy | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| ORACLE | +16 | +13 | +24 | +17 | +12 | +9 | +16 | +13 | +20 | +23 | +14 | +17 |
| FROZEN-C | −16 | −19 | −19 | −19 | −25 | −8 | −24 | 0 | +8 | −16 | −13 | −21 |
| HISTORY-C | −22 | −29 | −19 | −19 | −25 | −8 | −24 | 0 | +8 | −14 | −13 | −21 |
| REPLAY-C | −22 | −29 | −20 | −13 | −25 | −25 | −32 | 0 | +1 | −14 | −13 | −28 |
| WINDOW-C | −34 | −29 | −18 | −14 | −28 | −16 | −33 | 0 | +1 | −14 | −16 | −28 |
| APPEND-C | −37 | −39 | −32 | −21 | −37 | −34 | −34 | 0 | −14 | −22 | −21 | −38 |

ORACLE gains T on 12 of 12; every learned policy loses it on 10 of 12, ties on
stream 7 (which learned nothing at all — see §4), and gains only on stream 8.
The two facts together are the finding: **the leverage is there, and the miner
is not finding it.** ORACLE gets MAJ handed to it. Nothing else recovers it,
which is exactly what `docs/pilot_report.md` §6 predicted would happen if MAJ's
cheapest realization is not the generator's.

## 2. Library size predicts damage, monotonically

| Policy | mean concepts / stream | pooled solve rate |
|---|---:|---:|
| FROZEN-C | 1.8 | 65.7% |
| HISTORY-C | 2.2 | 64.9% |
| REPLAY-C | 2.7 | 62.6% |
| WINDOW-C | 3.3 | 61.6% |
| ORACLE | 3.0 | 81.8% |
| APPEND-C | 11.0 | 51.6% |
| FLAT | 0.0 | 57.0% |

Among the *learned* policies the ordering is perfectly monotone and inverted:
every additional concept costs solve rate. ORACLE is the control that shows
this is not a law of nature — three concepts, if they are the right three, buy
25 points. APPEND-C's eleven buy −5.

This is the pilot report's "operators are not free" mechanism, now replicated:
each active operator widens the enumerator's branching factor, so a concept
that does not pay for itself on the *current* regime is a pure tax. APPEND-C
never removes, so it accumulates taxes and pays them in every later regime —
it is the only policy that loses ground in all five, and it is worst precisely
where the library is largest (MIX: 408 vs FLAT's 684).

## 3. Censoring is doing exactly what §12.3 warned it would

Median transfer gain `G`, aggregated as the median over 12 stream medians:

| Policy | all tasks | both-solved subset | median stream regret |
|---|---:|---:|---:|
| ORACLE | +0.680 | +0.856 | −50,900,533 |
| FROZEN-C | **+0.000** | +0.376 | −23,676,737 |
| HISTORY-C | **+0.000** | +0.376 | −22,891,444 |
| REPLAY-C | **+0.000** | +0.354 | −17,573,060 |
| WINDOW-C | **+0.000** | +0.335 | −17,580,873 |
| APPEND-C | **+0.000** | +0.239 | +3,699,105 |

Every learned policy has an all-tasks median of exactly zero while its
both-solved median is clearly positive and its cumulative regret is large and
negative. That is not a contradiction — it is budget censoring. With FLAT
solving 57%, the median task is one both conditions either solved at the same
trivial rank or both failed at `B`, and both cases give `G = 0` exactly. The
effect is real and lives in the tails.

Reporting only the all-tasks median would have said "no effect" for five
policies simultaneously. Reporting only the both-solved subset would have
hidden that APPEND-C's positive +0.239 sits on top of *positive* regret — it
looks good on the tasks it solves and loses anyway, because it solves fewer.
This is the case §12.3 exists for, and it is the first time the experiment has
actually produced it.

## 4. Stream 7 learned nothing, and it was not an error

FROZEN-C, APPEND-C, and HISTORY-C ran all 20 checkpoints of stream 7 with an
**empty library**, scoring identically to FLAT (regret exactly 0, zero censored
tasks). WINDOW-C and REPLAY-C found a single arity-3 concept at checkpoint 12
and 11 respectively, and nothing before.

It is not a failure and not a crash. Across all 1,680 checkpoints of this run
there were **zero** recorded library failures — no policy-update error, no
pricing error, no §17 ceiling breach. The miner simply proposed nothing that
survived §9.3 on that stream, for 20 consecutive checkpoints, on a corpus of
289 solved tasks.

Stream 7 is not degenerate: FLAT solves 289/500 on it, the highest of the 12,
and 17/25 in the very first block — the *most* material any stream offers the
first mining call. So "nothing to learn from" is not the explanation.

The suspicious part is the ordering. HISTORY-C, which mines the entire solved
history, found nothing; WINDOW-C, which mines only a recent window, found
something. A larger corpus producing *fewer* admissible abstractions is
backwards on its face, and points at an interaction between corpus size and the
`min_expanded_operator_nodes=4` filter: the greedy miner commits the single
highest-utility candidate per iteration, and on a large diverse corpus that
candidate is likely to be a small, general pattern that the size filter then
rejects — leaving the iteration with nothing, repeatedly.

**This was a hypothesis, not a diagnosis, when this report was written.** It has
since been tested and confirmed — see `docs/stream7_blackout.md` and
`cargo run --release --example blackout_probe`. At checkpoint 12 the first
admissible (≥4-node) concept sits at greedy rank 7 in the 176-program history
corpus but at rank 3 in the 57-program window corpus; with `overmine_factor=1`
the miner commits only `N=3`, so HISTORY-C misses it and WINDOW-C does not.
Corpus size is the mechanism. It matters because a policy contributing an exact
zero to every contrast is a silently lost replicate, and at n=12 that is 8% of
the evidence — which is why the blackout is now a recorded condition
(`metrics::mining_blackouts`), not an ordinary result.

## 5. The planted motif is mined on a third of streams

XOR (`c2_4526fb2d82c60441`) — the P/P′ generator motif — is promoted by
HISTORY-C on streams 0, 3, 6, and 10 only. On the other eight it is **never**
mined, yet those streams still show P at 933/1200 against FLAT's 708. The gain
in P is therefore coming from stream-specific concepts that are not the planted
motif.

This is consistent with `docs/pilot_report.md` §4's finding that the enumerator
returns the cheapest program for a truth table rather than the generator's, so
the planted structure is largely absent from the solved corpus. What is new is
that it does not prevent transfer: the miner finds *something* reusable on
nearly every stream. It just is not the thing the benchmark planted, which
means "did the policy learn the intended abstraction?" and "did the policy
transfer?" are separate questions here, and only the second is currently
answered in the affirmative.

## 6. Meta-cost (§12.9)

Totals across the whole run. `selection` is policy time, mining included;
`priced` counts pricing calls, not distinct enumerations.

| Policy | selection s | pricing s | candidates proposed | shortlisted | exactly scored |
|---|---:|---:|---:|---:|---:|
| FLAT | 0.00 | 0.21 | 0 | 0 | 0 |
| ORACLE | 0.00 | 1.39 | 0 | 0 | 0 |
| FROZEN-C | 1.07 | 5.07 | 64,129 | 28,935 | 28,758 |
| WINDOW-C | 12.62 | 4.99 | 60,620 | 27,141 | 26,936 |
| REPLAY-C | 17.25 | 0.95 | 71,601 | 33,337 | 33,098 |
| HISTORY-C | 38.65 | 1.89 | 86,503 | 45,745 | 45,454 |
| APPEND-C | 43.72 | 42.93 | 102,332 | 56,145 | 46,278 |
| **total** | **113.31** | **57.43** | **385,185** | **191,303** | **180,524** |

Total runtime 172.4 s; peak RSS 1,375 MiB.

Two things this disclosure buys:

- **APPEND-C is expensive twice over.** It has the largest meta-search *and*
  the largest pricing bill (42.9 s, three-quarters of all pricing time in the
  run). It is the worst policy on solve rate and by far the most expensive to
  run. Neither fact is visible without the other.
- **Pricing time is a function of library *churn*, not of policy effort**, and
  must be read that way:

  | Policy | distinct libraries | pricing cache-hit rate | pricing s |
  |---|---:|---:|---:|
  | FLAT | 1 | 99.6% | 0.35 |
  | ORACLE | 4 | 98.3% | 1.63 |
  | FROZEN-C | 17 | 95.0% | 5.22 |
  | HISTORY-C | 20 | 98.3% | 1.82 |
  | REPLAY-C | 26 | 99.6% | 0.51 |
  | WINDOW-C | 32 | 95.8% | 4.76 |
  | APPEND-C | 109 | 58.8% | 43.48 |

  Every policy except APPEND-C re-selects a previously priced vocabulary ≥95%
  of the time, and the cache is shared across streams, so the marginal cost of
  a checkpoint is usually zero. APPEND-C's 109 distinct libraries are the whole
  of its pricing bill. `pricing_cache_hits` is recorded beside the time for
  exactly this reason: a low pricing figure means "priced something already
  seen", not "was cheap to price". `selection_seconds` and the candidate counts
  are never shared and are the honest per-policy figures.

## 7. What this changes

Nothing is frozen and nothing should be re-tuned on the strength of this run
alone. Concretely:

1. **`stats.rs` (Phase 5.2) is now the blocking item.** Every table above is a
   point estimate. The T collapse is large enough that an interval will not
   change its sign, but the FROZEN-C / HISTORY-C / REPLAY-C ordering — 65.7 /
   64.9 / 62.6 — is well inside the range where 12 streams cannot separate
   them, and saying otherwise without a bootstrap would be unsupported.
2. **Stream 7 needs a root cause before Stage 3**, or the core run will lose
   replicates the same way without anyone noticing. The `min_expanded` /
   corpus-size interaction in §4 is the first thing to test.
3. **The T/MAJ gap is now a replicated, quantified result**, not a one-stream
   observation. It is the strongest candidate for the write-up's central
   negative finding, and `docs/pilot_report.md` §6's design tension — that MAJ
   is reachable semantically but never cheapest — is its explanation.
4. **§16's tuning licence is nearly spent.** `N` and
   `min_expanded_operator_nodes` were already chosen by looking at pilot
   outcomes. Changing them again on the strength of *this* run is still
   permitted at pilot stage, but each such round makes the eventual
   preregistration weaker. Prefer fixing the stream-7 mechanism, then freeze.

## Reproducing

The run is deterministic given the config, manifest, and seed:

```bash
aud run --config configs/pilot.json \
        --manifest benchmarks/manifest/benchmark_manifest.json \
        --streams 12 --run-id <new-id>
cargo run --release --example metrics_probe 500 12   # the §12 tables
```

`runs/` is gitignored, so the artifacts behind this report are not committed;
the command above regenerates them byte-for-byte. Per-regime and per-stream
tables in §1–§5 were computed directly from `task_metrics.jsonl`,
`abstractions.jsonl`, and `library_events.jsonl`; §3 and §6 come from
`metrics.rs` via `examples/metrics_probe.rs`.
