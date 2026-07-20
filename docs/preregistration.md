# Preregistration — Abstraction Under Drift

> [!danger] SKELETON — NOT YET FILLED IN
> This document is written and committed at checklist §22.5, after §22.1–22.4
> freeze the contract and **before** any final run begins. Every `TBD` below is
> a value that must be fixed by a stage gate, not chosen after looking at policy
> results.
>
> Once committed, its commit hash is recorded in the final run configurations
> (`ExperimentConfig`), so any later edit is visible in the artifact chain.
>
> Filling this in early is not helpful. Filling it in late is misconduct.

**Status:** skeleton
**Preregistration commit:** *(recorded here when committed)*
**Code commit at freeze:** TBD
**Benchmark manifest hashes:** TBD

---

## 1. Research questions

*(§1 of `Abstraction Under Drift.md`)*

Primary: how does changing the vocabulary in which search occurs alter future
search effort, and which library-maintenance policy best manages the tradeoff
between useful compression and search-space pollution?

Secondary:

- TBD — transfer under distribution shift;
- TBD — representational debt after a regime the library was tuned for ends;
- TBD — whether compression score predicts forward leverage.

## 2. Hypotheses

State each as a directional prediction over a named metric and a named contrast.

- H1: TBD
- H2: TBD
- H3: TBD

## 3. Non-claims

What this experiment does *not* claim, stated before results exist so it cannot
be quietly widened afterwards.

- Not a new abstraction-learning algorithm; the miner is deliberately the
  simplest thing that produces valid, semantics-preserving, nesting
  abstractions (spec §9).
- Not a claim about neural or learned search guidance.
- Not a claim that results generalize beyond four-input Boolean functions
  without the §30.6 replication.
- TBD — anything else the results will tempt an over-reading of.

## 4. Conditions

Seven, all on identical task streams and the same search procedure
(checklist §19):

| Condition | Library maintenance |
|---|---|
| `FLAT` | base DSL permanently; never mines |
| `ORACLE` | regime-specific hand-built library; diagnostic upper bound, not a policy |
| `FROZEN-C` | mine once at the first checkpoint, then freeze |
| `APPEND-C` | append `M` abstractions per checkpoint, never remove |
| `HISTORY-C` | reselect a bounded library of `N` from full history each checkpoint |
| `WINDOW-C` | reselect from the last `W` tasks only |
| `REPLAY-C` | recent window plus a reservoir of `R` older solutions |

Frozen parameters (checklist §22.2): `N = 8`, `K = 25`, `W = 100`, `R = 50`,
`M = 1`, maximum abstraction arity 3, maximum expanded body size 20.
Miner commit and `MineConfig`: TBD.

## 5. Benchmark construction

- Task universe: all 65,536 four-input Boolean functions (spec §4.1).
- Generators: `P`, `S`, `T`, `P′`, `MIX`, plus the `RANDOM` control (§9).
- Difficulty bins from the frozen exact base-complexity distribution: TBD.
- Regime order and lengths: TBD.
- Number of independent streams: TBD (≥12; the stream is the replication unit).
- Pool and manifest hashes: TBD.
- Seeds: master seed per stream, with derived `benchmark_generation`,
  `task_sampling`, `reservoir`, and `bootstrap` streams (`rng.rs`, spec §13.4).

## 6. Task budget

- Budget `B` (logical candidate applications per task): TBD, calibrated at
  §11.5 against the base language, never tuned per policy.
- Hard resource ceiling: TBD, reported as a distinct failure status.
- Charged cost of an unsolved task: `min(rank, B) = B`.

## 7. Primary metrics

*(checklist §24; the primary search metric is logical candidate rank, never
wall-clock time)*

- Charged search cost per task, and cumulative charged cost per stream.
- Solve rate within budget.
- Transfer gain relative to `FLAT` on matched tasks.
- Cumulative regret against the best fixed condition.
- Adaptation: cost over the first tasks after each regime shift.
- Library dynamics: size, churn, age, reuse rate.
- Meta-cost: mining and pricing effort, reported separately and never netted
  against search savings without saying so.

## 8. Primary contrasts

*(checklist §22.4 — these are the preregistered tests; everything else is
exploratory and will be labeled as such)*

1. `HISTORY-C` vs `APPEND-C` on full-stream cumulative charged cost.
2. `REPLAY-C` vs `WINDOW-C` within the `P′` return regime.
3. `APPEND-C` vs `FLAT` on the first ten tasks after each of the `S` and `T`
   shifts.
4. Best learned policy vs `FLAT` on solve rate and cumulative charged cost.
5. Miner net utility (`Utility::net`) vs next-block leverage (§27).

Statistical design: stream as the replication unit; paired stream bootstrap;
confidence-interval level TBD; Holm correction across the contrasts above if
formal multiple tests are reported.

## 9. Exclusion and failure rules

Fixed in advance so no stream can be dropped for being inconvenient.

- A failed policy update leaves the previous library in place and is recorded;
  it is never silently replaced (rule 5).
- A failed mining step: TBD (record, keep previous library, continue).
- Budget-censored tasks are included at charged cost `B` and reported as
  censored, never dropped.
- A stream is excluded only for an infrastructure fault (crash, corrupt
  artifact), and the exclusion plus its reason is reported.
- No stream, task, or checkpoint is excluded on the basis of its result.

## 10. Robustness runs

*(checklist §30, secondary to the core result)*

- Library bound `N = 16`.
- Macro cost sensitivity (learned-operator weight).
- Alternative regime orders.
- Checkpoint size `K` sensitivity.
- Window `W` and replay `R` sensitivity.
- Optional five-input headline replication.

## 11. Completion criteria

The core project is complete when:

- all conditions have run on ≥12 streams with no design change mid-run;
- the preregistered contrasts are reported with their intervals, including any
  that came out null;
- figures and tables regenerate from the released artifacts;
- the reproducibility bundle passes the §32.5 clean-room test.
