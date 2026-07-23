# Preregistration — Abstraction Under Drift

> [!danger] FROZEN BEFORE STAGE 3
> This contract was frozen on 2026-07-23 before the final dry run or core run.
> Pilot-stage results in `docs/pilot_report.md`, `docs/full_run_report.md`, and
> `docs/stream7_blackout.md` informed the choices below; they are not core
> results. No choice in this document may be revised in response to Stage 3.

**Status:** frozen for the Stage 3 core experiment

**Preregistration source commit:** recorded in the metadata follow-up before any run

**Code commit at freeze:** recorded in the metadata follow-up before any run

**Benchmark manifest content hash:** `34231d04541ada7b1a804ba50ccf72fce497c3234f6730991b7730eea4c34934`

**Benchmark manifest file SHA-256:** `98655d543b41fdf9c6d48e2f644a5cda05af6e031a57bed8e195804dd551653b`

---

## 1. Research questions

The primary question is how changing the vocabulary in which exact search
occurs alters future logical search effort, and which library-maintenance policy
best manages useful reuse versus search-space pollution under distribution
shift.

Secondary questions are:

- Does a bounded, reselected vocabulary outperform cumulative append-only
  growth when both use full history?
- Does replay reduce debt when parity-like tasks return after two intervening
  regimes?
- How large is the immediate debt carried across the S and T shifts?
- Can any learned policy improve both solve rate and cumulative charged cost
  relative to the fixed base DSL?
- Does retrospective mining utility predict forward next-block leverage?

## 2. Directional hypotheses

These predictions were fixed using pilot evidence, not core results. A charged
cost difference `A − B < 0` favors A.

- **H1:** `HISTORY-C − APPEND-C < 0` for full-stream cumulative charged cost.
- **H2:** `REPLAY-C − WINDOW-C < 0` for charged cost in P′.
- **H3:** `APPEND-C − FLAT > 0` for the sum of charged cost over the first ten
  tasks after each of the S and T shifts, estimated separately for S and T.
- **H4:** the prespecified best learned policy has higher solve rate and lower
  cumulative charged cost than `FLAT` over the full structured curriculum.
- **H5:** Spearman correlation between promotion net utility and next-block
  individual leverage is positive.

Null, reversed, or imprecise estimates will be reported rather than used to
revise the design.

## 3. Non-claims

- This is not a new abstraction-learning algorithm. The deterministic native
  miner is deliberately a simple greedy MDL procedure.
- This is not a claim about neural guidance, richer DSLs, or persistent search
  memory.
- `ORACLE` uses forbidden regime knowledge and is a diagnostic upper bound, not
  a learner or deployable policy.
- Results do not generalize beyond four-input Boolean functions without the
  separately labeled replication in spec §30.6.
- The 6,000 tasks are not independent observations; the replication count is
  twelve streams.
- A mined concept need not match the hidden generator motif, and compression is
  not treated as evidence of forward leverage without individual pricing.
- The selected “best learned” comparison is conditional on the prespecified
  within-run selection rule below; it is not an unbiased estimate for a policy
  selected on an independent sample.

## 4. Frozen domain, search, and conditions

The domain is all 65,536 functions from four Boolean inputs to one Boolean
output, represented by the frozen `u16` truth-table convention in
`docs/experiment_contract.md`. The base DSL is exactly `x0..x3`, `NOT`, `AND`,
and `OR`. Variables and every operator call have primary weight 1
(`cost_model_lambda = 0`). Enumeration is bottom-up by additive language cost,
uses the frozen primitive/operator/partition order and declared symmetry
orbits, increments logical candidate rank before semantic deduplication, and
retains the first representative of each truth table. Logical candidate rank,
never wall time, is the primary search metric.

Seven conditions run on identical task sequences, checkpoints, budgets, cost
model, miner, and validity filters:

| Condition | Frozen maintenance rule |
|---|---|
| `FLAT` | Base DSL permanently; never mines. |
| `ORACLE` | Regime-specific XOR/MUX/MAJ library; diagnostic only. |
| `FROZEN-C` | Rebuild during the first P block, then freeze after task 100. |
| `APPEND-C` | Append at most `M` concepts per checkpoint; never remove. |
| `HISTORY-C` | Rebuild a bounded library from all solved history. |
| `WINDOW-C` | Rebuild from the last `W` attempted tasks. |
| `REPLAY-C` | Recent window plus a deterministic reservoir of `R` older solved tasks. |

No current task, future task, hidden generator program, or regime label is
available to a learned policy.

## 5. Frozen learning parameters

| Parameter | Frozen value |
|---|---:|
| active-library bound `N` | **8** |
| checkpoint size `K` | **25 attempted tasks** |
| recency window `W` | **100 attempted tasks** |
| replay reservoir `R` | **50 solved older tasks** |
| append limit `M` | **1 per checkpoint** |
| maximum abstraction arity | **3** |
| miner maximum frontier holes | **6** |
| exact-scoring shortlist | **256 candidates/iteration** |
| minimum exact net utility | **1** |
| over-mine factor | **1** |
| minimum distinct task solutions | **3** |
| minimum distinct below-root solutions | **2** |
| minimum recursively expanded operator nodes | **4** |
| maximum recursively expanded operator nodes | **20** |

`MineConfig::iterations` is imposed by the policy operation: up to `N × 1 = 8`
for bounded rebuilds and up to `M × 1 = 1` for append updates. The miner is
deterministic and has no random seed. The implementation/miner commit is the
freeze commit recorded above.

The primary `N=8` follows the explicit Stage 3 contract. The minimum-size filter
of 4 is retained from the pilot diagnosis that admitted two-node macros widen
the search more than they help. The stream-7 blackout remains an observed pilot
risk; `overmine_factor=1` is frozen rather than changed after pilot comparisons
showed that deeper mining could collapse distinct policies onto the same
library.

## 6. Frozen benchmark construction

- Exact base-complexity content hash:
  `a9eb16cce8ffd26918d235bfbc221ed2e1d64c0c3fa1c536c54e016c69210e51`.
- Complexity bins: easy **12–13**, middle **14–15**, hard **16–17**.
- Curriculum: **P(100) → S(100) → T(100) → P′(100) → MIX(100)**.
- P′ targets are disjoint from P within each stream.
- Stream count: **12** independent structured streams; the stream is the
  replication unit.
- Checkpoints: **20** per policy/stream.
- Pool content hash:
  `06bf79313d667c34822f5947f6e1ec98823d4872be6a124d54d6d1ec7158cba2`.
- Frozen benchmark manifest: `benchmarks/manifest/benchmark_manifest.json`,
  with the content and file hashes at the top of this document.
- The manifest's matched RANDOM controls remain audit/secondary controls and
  are not substituted into the primary structured curriculum.
- Hidden programs remain only in the separate audit artifact and never enter
  the runner.

The manifest was generated and inspected before Stage 3. It will not be
regenerated, hand-selected, or modified in response to any run outcome.

## 7. Frozen budget, cost, and operational ceilings

The per-task budget is **`B = 372542` logical candidates**, calibrated once on
separate Stage 1 pools. A solved task is charged its exact discovery rank; an
unsolved task is charged exactly `B`. Censoring is retained in every all-task
estimate and additionally exposed with solve outcomes and both-solved transfer
summaries.

The primary learned-call cost is `1 + Σ child costs` (`lambda = 0`). Macro-cost
sensitivity is robustness work and cannot replace this core model.

The preregistered operational pricing thresholds are **1.0 second and 128 MiB
per library**, inherited from the Stage 1 gate. Runtime and peak-memory fields
are monitored and reported. A pricing or policy-update failure is an outcome,
not grounds to drop a block or replace a policy. The deterministic candidate
budget remains the scientific cost unit; wall time is never substituted for it.

## 8. Seed manifest

Benchmark master seed: **20260720** (`0000000001352770`). Experiment/analysis
master seed: **42** (`000000000000002a`). The run record uses schema `1.1.0` and
persists a purpose-keyed hexadecimal map containing every concrete benchmark
pool, task-sampling, RANDOM-control, experiment-reservoir, per-stream reservoir,
and bootstrap seed. The copied benchmark manifest also stores every task's
generator seed.

Frozen experiment-derived seeds are:

| Purpose | Seed (hex) |
|---|---|
| reservoir root | `cd6d78a5c6f76b19` |
| bootstrap | `f5feb6954e912df0` |
| reservoir stream 0 | `9e53fa2b68508484` |
| reservoir stream 1 | `ce21b1d14c99ec33` |
| reservoir stream 2 | `e9a0ad72dddcd7e8` |
| reservoir stream 3 | `d46656e3f24bed8f` |
| reservoir stream 4 | `7223ecfff5cbe284` |
| reservoir stream 5 | `ca9f258b24eba099` |
| reservoir stream 6 | `0441c516967f8aa6` |
| reservoir stream 7 | `ef58f43dfc00a4d6` |
| reservoir stream 8 | `2042e4d08f6ba884` |
| reservoir stream 9 | `a26e5ccee95e91e8` |
| reservoir stream 10 | `5a48dab2fd0a11a5` |
| reservoir stream 11 | `0b274822dea063c8` |

Seeds are derived by the frozen `splitmix64(master_seed ^ fnv1a64(purpose))`
contract. The enumerator and miner are deterministic and have no seeds.

## 9. Primary metrics and estimands

Primary operational outcomes are charged search cost and solve rate. Transfer
gain is `log(FLAT_cost + 1) − log(policy_cost + 1)`. Cumulative regret,
adaptation summaries, library dynamics, and meta-cost are required descriptive
outputs but do not replace the five primary contrast families.

For all paired cost contrasts, each stream is first reduced to one signed
`policy A − policy B` value. The headline point is the arithmetic mean of those
twelve paired differences.

“Best learned” ranges over exactly `FROZEN-C`, `APPEND-C`, `HISTORY-C`,
`WINDOW-C`, and `REPLAY-C`; it excludes `FLAT` and diagnostic `ORACLE`. Select
the policy with the lowest mean full-stream cumulative charged cost, with ties
broken in that listed order. Compare that selected policy with `FLAT` on (a)
mean paired full-stream cumulative cost and (b) mean paired per-stream solve-rate
difference.

For the compression/leverage contrast, a promotion is the first appearance of a
concept within one policy/stream lineage. Measure the concept individually as
`base` versus `base + concept` on the next 25 chronological tasks, summarize its
next-block leverage by median charged log gain, and correlate that scalar with
promotion `Utility::net`. Repeated utilities and leverages receive average
ranks. Resample whole streams, carrying every selected stream's promotions
together. A promotion without a chronological next block would be unavailable
for this contrast and reported, not assigned zero; under the 20-block protocol
no post-final update is scheduled.

## 10. Frozen primary contrasts

These are the only preregistered primary contrast families; all other policy
pairs are secondary or exploratory.

1. `HISTORY-C − APPEND-C`: full-stream cumulative charged cost.
2. `REPLAY-C − WINDOW-C`: cumulative charged cost restricted to P′.
3. `APPEND-C − FLAT`: charged cost over the first ten tasks after the S shift
   and, separately, after the T shift.
4. Prespecified best learned policy versus `FLAT`: full-stream cumulative
   charged cost and full-stream solve-rate difference.
5. Spearman correlation of promotion net utility with next-block individual
   leverage.

## 11. Frozen statistical design

- Replication unit: the stream (`n = 12`), never the task.
- Point estimates: mean paired stream differences for cost and solve-rate
  contrasts; Spearman's rho for promotion utility/leverage.
- Intervals: two-sided **95% percentile bootstrap** intervals.
- Draws: **10,000** per interval.
- Paired bootstrap: resample streams with replacement and retain both policies'
  aggregate from every selected stream.
- Regime×bin figures: hierarchical bootstrap over streams, retaining each
  resampled stream's complete task sequence.
- Solve outcomes: stream-level solve-rate intervals remain primary; pooled
  McNemar discordant counts are descriptive secondary summaries.
- Bootstrap RNG: the frozen `bootstrap` seed in §8.
- Formal null-hypothesis tests are not planned. If p-values are nevertheless
  reported, apply Holm correction across the seven endpoint tests represented
  by contrasts 1, 2, 3-S, 3-T, 4-cost, 4-solve, and 5. Effect sizes and 95%
  intervals remain primary and are not hidden when they include zero.

## 12. Exclusion and failure rules

- No stream, task, checkpoint, or policy is excluded based on performance,
  learned-library size, a mining blackout, or an inconvenient result.
- Budget-censored tasks remain present at charged cost `B`.
- A failed update preserves the previous valid library and records the failure.
  If no prior valid library exists, the block remains present and every task is
  charged `B`.
- Mining, candidate-validation, pricing, dependency-closure, and resource
  failures are reported by kind. No failed policy is silently replaced.
- A stream may be rerun only for a documented infrastructure fault such as a
  crash, corrupt write, or failed integrity check. The failed artifact and
  reason are retained/reported; parameters and manifest rows do not change.
- A silent all-stream empty library is reported as a mining blackout, not a
  failure and not an exclusion.
- Anything suspicious during Stage 3 is recorded and investigated only after
  the frozen run; the design is not modified mid-run.

## 13. Robustness and secondary work

After the complete core estimates are written, change one factor at a time:
`N=16`; learned-call penalties `lambda ∈ {0.25, 0.5, 1.0}`; preregistered
alternative regime orders; `K ∈ {10, 50}`; alternate W/R sizes; and optionally
a five-input replication of only the headline contrast. No Cartesian sweep and
no robustness arm may replace the primary result.

Individual concept pricing, same-regime holdout leverage, later-regime leverage,
leave-one-out contextual leverage for a separately declared sample, validated
recursive-reuse events, and any new policy are Stage 5/secondary analyses unless
explicitly part of primary contrast 5 above.

## 14. Completion criteria

The Stage 3 core run is complete only when:

- the final frozen dry run passes before the core invocation;
- all seven conditions complete all 500 tasks on all twelve streams;
- every policy/stream has exactly 20 aligned checkpoint transitions;
- required provenance and seed maps are present and all internal hashes verify;
- solved rows have representatives and manifest order is identical across
  policies;
- failures, operational-threshold breaches, and mining blackouts are retained;
- all primary contrasts, including null or reversed estimates, are reported
  before any extension is introduced; and
- released tables and figures regenerate from saved artifacts without rerunning
  synthesis.
