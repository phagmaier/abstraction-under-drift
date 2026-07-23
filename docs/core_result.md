# The core result (§19 / §29)

**Run id:** `stage3-core-12s` · **Date:** 2026-07-23

**Code:** `da5ccdb322922d6eaf2c5b1ba30d1d6bbc534ce0`

**Preregistration source:** `7637b1a6534a73e95cf89cd0fb9bfe639d9a3365`

**Config hash:** `1d6b15c09528050329c3b2ed70ba2db613c16c5c873b42e719592c0878bcc69f`

**Manifest content hash:** `34231d04541ada7b1a804ba50ccf72fce497c3234f6730991b7730eea4c34934`

This is the write-up the project was built to produce. It reports every
preregistered comparison — including the two that came out reversed and the one
that came out null — before any robustness arm or extension is run, as §16
Stage 3 and §29 require.

It does not restate the run's integrity evidence (`docs/core_run_report.md`) or
the §18 figures (`docs/required_outputs.md`). It interprets them.

Everything here is a function of `runs/stage3-core-12s/`. Nothing was re-run,
retuned, or re-selected. Every claim is tagged with the tier it belongs to:
**primary** (preregistered), **secondary** (descriptive summaries of the saved
rows), or **exploratory** (post-hoc, and labelled as such wherever it appears).

---

## 1. The claim

Filling §20's template with this run's numbers:

> Within an exact four-input Boolean synthesis domain, under a fixed per-task
> budget of `B = 372,542` logical candidates, matched task complexity, and four
> controlled distribution shifts across twelve independent streams, the
> prespecified best learned policy (`WINDOW-C`) reduced cumulative logical
> search effort by **15,650,538 candidates per stream** (95% percentile
> bootstrap [−20,565,217, −10,049,269], ≈ 12.3% of `FLAT`'s 127,039,655) and
> raised solve rate by **3.53 percentage points** ([+0.47, +6.67]) relative to
> fixed primitives. Negative transfer did emerge, and it is regime-specific:
> across the threshold regime `T` every learned policy was *worse* than `FLAT`,
> with `APPEND-C` paying **+669,013** candidates over just the first ten tasks
> after the `T` shift ([+386,248, +932,071]). Replay did **not** improve
> return-regime performance — `REPLAY-C` was **+1,313,639** candidates worse
> than `WINDOW-C` in `P′` ([+329,143, +2,490,121]), the opposite of the
> prediction. And retrospective compression predicted future leverage to degree
> **ρ = −0.300** ([−0.377, −0.228]): negatively, with the interval excluding
> zero.

Two sentences of framing that the numbers do not carry on their own:

- **The aggregate win is real but narrow.** It is bought entirely in the two
  parity regimes (`P`, `P′`) and partly given back everywhere else. §2 shows
  where.
- **The diagnostic ceiling is far above every learner.** `ORACLE`, handed the
  generator motifs, solves 81.80% against `FLAT`'s 57.00% and the best learner's
  60.53%. It captures **3.3×** the cumulative cost reduction and **7.0×** the
  solve-rate gain that `WINDOW-C` does. That gap, not the aggregate win, is the
  most informative number in the run.

---

## 2. The preregistered comparisons (§29.1)

All five frozen contrast families, reported whatever their sign. Each cost
estimate is the mean of 12 signed per-stream differences `A − B`; intervals are
two-sided 95% percentile bootstrap over streams, 10,000 draws, frozen seed
`f5feb6954e912df0`. Negative cost favours `A`. No p-values were computed
(preregistration §11).

| # | Contrast | Hypothesis | Estimate | 95% interval | Verdict |
|---|---|---|---:|---:|---|
| 1 | `HISTORY-C − APPEND-C`, full cost | H1: `< 0` | **−11,193,304** | [−15,115,807, −6,831,104] | **Supported** |
| 2 | `REPLAY-C − WINDOW-C`, `P′` cost | H2: `< 0` | **+1,313,639** | [+329,143, +2,490,121] | **Reversed** |
| 3-S | `APPEND-C − FLAT`, first 10 `S` tasks | H3: `> 0` | −102,852 | [−403,705, +239,638] | **Null** — interval spans zero |
| 3-T | `APPEND-C − FLAT`, first 10 `T` tasks | H3: `> 0` | **+669,013** | [+386,248, +932,071] | **Supported** |
| 4a | best learned (`WINDOW-C`) `− FLAT`, full cost | H4: `< 0` | **−15,650,538** | [−20,565,217, −10,049,269] | **Supported** |
| 4b | best learned (`WINDOW-C`) `− FLAT`, solve rate | H4: `> 0` | **+3.53 pp** | [+0.47, +6.67] pp | **Supported** |
| 5 | Spearman ρ, promotion utility vs next-block leverage | H5: `> 0` | **−0.300** | [−0.377, −0.228] | **Reversed** |

Four supported, two reversed, one null. Taken one at a time:

**1 — bounded reselection beats append-only accumulation.** The largest effect
among the contrasts that do not involve within-run selection, and the only
secondary question in the preregistration answered decisively in the predicted
direction. `APPEND-C` ends a stream with a mean of 15.9 active concepts against
the rebuilders' 3.7–5.8 (mean-over-time 3.2–4.5 against 8.8), and it is
the only learned condition that loses solve rate to `FLAT` outright (49.85% vs
57.00%). Unbounded growth is not free in this search machine: every retained
operator widens the enumeration frontier at every subsequent cost level.

**2 — replay did not protect the returning regime; it cost.** `REPLAY-C` is
worse than `WINDOW-C` in `P′` by 1.31M candidates, interval excluding zero.
This is the reverse of H2 and it is not a small reversal relative to the
regime's scale. §3's per-regime table shows why: `WINDOW-C` had nothing to
recover *from*. Its window at the `P′` boundary still contained enough parity
structure to rebuild the useful vocabulary directly, so the reservoir bought no
stability and its 50 older solved tasks diluted the mining corpus with `S`/`T`
material that does not transfer.

**3 — debt is real, but only across one of the two measured shifts.** After the
`T` shift `APPEND-C` pays 669k extra candidates over ten tasks; after the `S`
shift the estimate is small, negative, and its interval spans zero. Reporting
3-S as "supported because 3-T was" would be the exact error the split
preregistration was written to prevent. The honest statement is: **post-shift
debt was demonstrated for the `S → T` transition and not demonstrated for the
`P → S` transition.**

**4 — the prespecified best learned policy beats `FLAT` on both endpoints.**
The frozen rule (lowest mean full-stream cumulative charged cost over the five
learned conditions, ties in listed order) selected `WINDOW-C` before any
comparison was drawn. It wins on cost and on solve rate, both intervals
excluding zero. **This remains a same-sample selected-best comparison**, exactly
as preregistration §3 and §9 state — it is not an unbiased estimate for a policy
selected on independent data, and the honest reading of the effect is "the best
of five, chosen and evaluated on the same twelve streams."

**5 — compression is a mildly negative predictor of forward leverage.** H5
predicted positive. Each of the 41 distinct promoted concepts was priced
individually as `base` vs `base + concept` at this run's own budget and cost
model; each of the 493 promotions was scored by median charged log gain over its
next 25 chronological tasks. ρ = −0.300, interval excluding zero. A secondary
same-regime cross-stream holdout, drawn from streams the lineage never saw,
agrees in sign and magnitude (ρ = −0.254, [−0.323, −0.182]), so this is not an
artifact of the next-block window. §4 gives the mechanism.

---

## 3. Where the aggregate win comes from — and where it is given back

*Secondary, descriptive.* These are sums and means of the `charged_cost` field
in `task_metrics.jsonl`; no metric is recomputed and no interval is estimated,
because the frozen analysis code does not produce per-regime cost intervals and
a second implementation would be free to drift from the one the primary result
was computed with. Read the signs and magnitudes, not the precision.

Total charged cost by regime (1,200 tasks per cell = 12 streams × 100 tasks):

| Condition | P | S | T | P′ | MIX |
|---|---:|---:|---:|---:|---:|
| `FLAT` | 302,934,641 | 303,208,337 | 301,170,839 | 310,156,799 | 307,005,241 |
| `ORACLE` *(diagnostic)* | 74,729,169 | 249,191,196 | 212,159,874 | 135,353,249 | 238,939,949 |
| `FROZEN-C` | 180,684,849 | 281,146,472 | 354,737,331 | 207,895,665 | 318,872,551 |
| `APPEND-C` | 176,633,643 | 310,253,919 | 388,939,946 | 281,171,183 | 359,438,476 |
| `HISTORY-C` | 180,684,849 | 286,542,213 | 359,742,236 | 226,172,536 | 328,975,686 |
| `WINDOW-C` | 180,684,849 | 286,951,198 | 355,304,686 | 208,078,027 | 305,650,641 |
| `REPLAY-C` | 180,684,849 | 288,362,101 | 348,567,977 | 223,841,697 | 321,767,943 |

Mean paired per-stream difference vs `FLAT` (negative favours the policy):

| Condition | P | S | T | P′ | MIX |
|---|---:|---:|---:|---:|---:|
| `ORACLE` *(diagnostic)* | −19,017,123 | −4,501,428 | −7,417,580 | −14,566,962 | −5,672,108 |
| `FROZEN-C` | −10,187,483 | −1,838,489 | **+4,463,874** | −8,521,761 | +988,942 |
| `APPEND-C` | −10,525,083 | +587,132 | **+7,314,092** | −2,415,468 | +4,369,436 |
| `HISTORY-C` | −10,187,483 | −1,388,844 | **+4,880,950** | −6,998,689 | +1,830,870 |
| `WINDOW-C` | −10,187,483 | −1,354,762 | **+4,511,154** | −8,506,564 | −112,883 |
| `REPLAY-C` | −10,187,483 | −1,237,186 | **+3,949,762** | −7,192,925 | +1,230,225 |

Three things read straight off this table:

1. **Every learned policy is worse than `FLAT` in `T`, and only in `T`** (plus
   `MIX`, mildly). The threshold regime costs the learners 3.9M–7.3M candidates
   per stream, against `FLAT`. `ORACLE` *gains* 7.4M there. The leverage exists;
   the miner does not recover it. This is the run's central negative finding and
   §5 explains it.
2. **The parity regimes carry the entire aggregate win.** `P` and `P′` together
   contribute −18.7M for `WINDOW-C`; `S`, `T`, and `MIX` give back +3.0M. The
   headline −15.7M is that residual.
3. **The four rebuilding policies are identical in `P`** (−10,187,483 to the
   candidate) — and not merely in outcome: `FROZEN-C`, `HISTORY-C`, `WINDOW-C`,
   and `REPLAY-C` share the same `library_hash` in **all 48** `P`
   stream×checkpoint cells. Before the first shift every bounded-rebuild rule
   sees the same history and selects the same vocabulary; `APPEND-C` joins them
   in 29 of the 48. The policies only become distinguishable once the
   distribution moves, which is the experiment working as designed.

---

## 4. Why compression and leverage came apart

*Primary contrast 5, plus the §12.7 in-sample group as secondary context.*

Median charged log gain across all 493 promotions:

| Group | Median gain | Held out? |
|---|---:|---|
| Mining corpus | 1.884 | **no — in-sample by construction** |
| Next block (next 25 tasks) | 0.580 | yes |
| Same-regime cross-stream holdout | 0.324 | yes |

Split by the regime the concept was promoted in, which is where the finding
lives:

| Regime at creation | Promotions | Corpus (in-sample) | Next block (held out) |
|---|---:|---:|---:|
| P | 192 | 2.711 | 2.168 |
| S | 123 | 2.023 | **0.000** |
| T | 71 | 1.149 | **0.000** |
| P′ | 71 | 0.960 | 0.942 |
| MIX | 36 | 0.792 | **0.000** |

**The miner is not failing to compress.** It compresses `S`, `T`, and `MIX`
corpora successfully — median in-sample gains of 2.02, 1.15, 0.79 — and buys
exactly nothing forward from any of them. In `P` and `P′` the concepts that
compress also transfer, losing only ~20% and ~2% of their in-sample gain
respectively. **164 of 493 promotions** show the pathological shape outright:
corpus leverage above 0.5 with next-block leverage at or below zero.

That is the mechanism behind ρ = −0.300. High `Utility::net` concentrates in the
`S`/`T`/`MIX` concepts that sit at zero forward leverage; the concepts that
actually save search are low-utility parity concepts. The correlation is
negative because the two populations are ordered oppositely on the two axes.

Corpus leverage is measured and reported but never counted as held-out utility
and never enters §12.8's condition 3. A concept gaining on the tasks it was
mined from is compression, not transfer; counting it would validate
memorization, and 164 promotions have precisely that shape.

**This is one finding, not three.** Contrast 2's reversal, the `T` collapse in
§3, and ρ = −0.300 are the same fact seen from three directions: the miner's
retrospective MDL objective and the enumerator's forward cost come apart outside
the parity regimes.

---

## 5. Negative and null results (§29.2)

§29.2 names eight outcomes that must be discussed explicitly whenever they
occur. Each is addressed below, whether or not it occurred.

### 5.1 "No learned policy beats FLAT" — **did not occur**

Four of five learned policies beat `FLAT` on cumulative charged cost
(`FROZEN-C`, `HISTORY-C`, `WINDOW-C`, `REPLAY-C`; `APPEND-C` is nominally ahead
by 0.53%, 1,516,437,167 vs 1,524,475,857) and the prespecified best beats it on
both registered endpoints with intervals excluding zero. The §19 row that reads
"language expansion and redundant derivations cancel the benefit" does **not**
apply to this run at the aggregate level. It does apply regime-by-regime in `T`,
where it is the correct description of what happened.

### 5.2 "APPEND-C does not incur debt" — **partially occurred**

Debt after the `T` shift: demonstrated (3-T, +669,013, interval excluding zero).
Debt after the `S` shift: **not** demonstrated (3-S, −102,852, interval spanning
zero). Over full regimes the pattern is stronger and one-sided: `APPEND-C` is
+587,132 worse than `FLAT` across `S`, +7,314,092 across `T`, and +4,369,436
across `MIX`. The preregistered ten-task window is the estimand, and it says
debt is a `T`-shift phenomenon here, not a general property of every shift.

### 5.3 "WINDOW-C does not adapt faster" — **occurred**

The §12.5 initial-shift penalties (across-stream median of median `G` over the
first ten tasks of a regime; positive favours the policy) are:

| Condition | S | T | P′ | MIX |
|---|---:|---:|---:|---:|
| `FROZEN-C` | 0.0000 | −0.0317 | 0.5282 | 0.0000 |
| `APPEND-C` | 0.0000 | −0.1019 | 0.0350 | −0.0427 |
| `HISTORY-C` | 0.0000 | −0.0217 | 0.3750 | 0.0000 |
| `WINDOW-C` | 0.0000 | −0.0215 | 0.5476 | 0.0000 |
| `REPLAY-C` | 0.0000 | −0.0215 | 0.5123 | 0.0000 |

`WINDOW-C`'s recency bias bought **nothing** measurable at the shift boundaries:
its `T` penalty (−0.0215) is indistinguishable from `HISTORY-C`'s (−0.0217) and
`REPLAY-C`'s (−0.0215), and every rebuilding policy sits at exactly 0.0000
entering `S` and `MIX`. Whatever advantage `WINDOW-C` has over `HISTORY-C`
(−3,787,343 per stream cumulative) accrues *within* regimes, not at transitions.

Recovery times are reported in `analysis/policy_comparison.md` but should not be
compared across the `FLAT` row: transfer gain `G` is defined relative to `FLAT`,
so `FLAT`'s `G` is identically zero and its 19.0 is the floor of the 20-task
rolling-window definition rather than a measurement.

### 5.4 "Replay does not help returning regimes" — **occurred**

This is primary contrast 2 and it is reversed: `REPLAY-C` is +1,313,639 worse
than `WINDOW-C` in `P′`, interval excluding zero. `REPLAY-C` also loses to
`WINDOW-C` in three of the other four regimes (§3). The stability/plasticity
tradeoff that replay is supposed to improve did not bind in this design, because
`WINDOW-C` never exhibited the catastrophic representational forgetting the
mechanism exists to prevent — see 5.8.

### 5.5 "The miner does not recover oracle-like concepts" — **partially occurred**

*Exploratory.* Concept ids are content-addressed over `(arity, canonical
operator truth table)`, so the handcrafted `ORACLE` motifs and any mined
realization of the same function share an id regardless of how each is written.
Intersecting `ORACLE`'s three ids against the 493 learned promotions in
`abstractions.jsonl`:

| Motif | Concept id | Promotions | Streams | Earliest checkpoint | Regime(s) at creation |
|---|---|---:|---:|---:|---|
| XOR | `c2_4526fb2d82c60441` | 33 | **12 / 12** | 1 (`P`) | P×26, S×3, T×3, MIX×1 |
| MUX | `c3_d352b1da8d4271f4` | 9 | **6 / 12** | 10 (`T`) | T×3, P′×3, MIX×3 |
| MAJ | `c3_5fc44ed82dd04177` | **0** | 0 | — | — |

So the honest version of this finding has three parts:

1. **XOR is recovered reliably** — every stream, at the first checkpoint that
   can mine, during `P`. Its median next-block leverage is 2.168 and its
   same-regime holdout leverage 2.318. This is the vocabulary that buys the
   `P`/`P′` win.
2. **MUX is recovered, but too late to matter.** It is mined in half the streams
   — earliest at checkpoint 10, which is inside `T`. **Zero** MUX promotions
   occurred during `S`, the regime it generates. By the time the miner has it,
   the selection tasks are over: its median next-block leverage is exactly
   **0.000**. (This differs from the pilot, where MUX was never reached at all;
   `N = 8` and `min_expanded_operator_nodes = 4` changed that, but not usefully.)
3. **MAJ is never recovered, in any stream, under any policy.** This replicates
   the pilot and the `N=3` full run, and `docs/pilot_report.md` §6 already
   established the cause with `examples/motif_probe.rs`: the planted motifs are
   almost absent from the *solved corpus*, because the enumerator returns the
   lowest-rank program hitting a truth table, not the generator's program. MAJ
   lowers to 11 nodes and a cheaper AND/OR/NOT form for the same 16-bit table
   almost always exists. Parity is the exception precisely because it has no
   cheap form — which is why XOR is the one motif that survives into the corpus.

This is §9.2's endogenous-corpus loop, measured: **the domain contains the
leverage (`ORACLE` gains 7.4M candidates per stream in `T`) and the mining
corpus does not contain the syntax.** It is a miner/corpus result, not evidence
against learned abstraction in general.

### 5.6 "Recursive reuse does not occur" — **did not occur**

Recursive reuse is abundant. Of 493 promotions, 253 have definitions that call
another learned concept; **427 satisfy §12.8's conditions 1–3** (mined from ≥3
earlier solutions, used outside the mining corpus, positive individually priced
leverage on at least one held-out group), and **131 of those are themselves a
dependency of another validated event** (condition 4). Conditions are also
reported singly so the total cannot hide which one did the work: 493 / 460 / 448
for conditions 1 / 2 / 3.

Two caveats stated rather than buried. Condition 1 is satisfied **structurally**
— every promotion cleared the run-wide `min_distinct_task_solutions = 3` filter
— not by per-candidate evidence, which the miner does not persist. And nesting
depth alone is not the result: the DAG is drawn only because held-out leverage
validated the nodes. The zero path is implemented and tested
(`zero_validated_events_are_reported_as_zero`), not assumed unreachable.

### 5.7 "Compression predicts leverage strongly" — **did not occur; it predicts negatively**

Covered in §2 (contrast 5) and §4 (mechanism). ρ = −0.300, [−0.377, −0.228],
with a same-regime cross-stream holdout agreeing at −0.254. Of 493 promotions,
294 had positive next-block leverage, 160 exactly zero, and 39 negative.

### 5.8 "Only unrealistic junk libraries create pollution" — **did not occur**

The Stage 1 gate (`docs/manual_leverage_gate.md`) produced debt with
`IRRELEVANT-8` and `IRRELEVANT-16` — 8 and 16 plausible Boolean gates, not
deliberate garbage — and passed the debt gate on that basis. The core run
strengthens the conclusion: **`APPEND-C`, an ordinary learned policy running the
frozen miner on its own solved history, is a polluting library.** It ends a
stream with a mean of 15.9 active concepts, loses 7.15 percentage points of
solve rate to `FLAT`, and is worse than `FLAT` in three of five regimes.
Pollution here is not an artifact of adversarial construction; it is what an
unbounded accumulation rule produces on its own.

The complementary observation is that the *bounded* rules never got near that
regime — `N = 8` left them at 3.7–5.8 final active concepts (3.2–4.5 averaged
over the stream), so this run does not locate the size at which a bounded
library starts to hurt. Robustness `N = 16` is the arm that would.

---

## 6. Meta-cost beside search cost (§29 gate)

The task-search numbers above are not the whole cost of learning. Per §12.9:

| Condition | Selection s | Max checkpoint s | Pricing s | Pricing calls | Cache hits | Libraries priced | Candidates proposed |
|---|---:|---:|---:|---:|---:|---:|---:|
| `FLAT` | 0.00 | 0.000 | 0.26 | 240 | 239 | 12 | 0 |
| `ORACLE` *(diagnostic)* | 0.00 | 0.000 | 1.46 | 240 | 236 | 48 | 0 |
| `FROZEN-C` | 1.68 | 0.091 | 9.63 | 240 | 219 | 50 | 144,225 |
| `APPEND-C` | 64.41 | 1.135 | 64.35 | 240 | 80 | 203 | 238,087 |
| `HISTORY-C` | 51.81 | 0.925 | 8.24 | 240 | 222 | 70 | 200,181 |
| `WINDOW-C` | 22.86 | 0.526 | 28.30 | 240 | 184 | 113 | 127,073 |
| `REPLAY-C` | 26.40 | 0.419 | 8.45 | 240 | 222 | 85 | 157,480 |

Zero mining, pricing, policy-update, or resource-ceiling failures across all
1,680 checkpoint transitions. Read with three disclosures:

- **`pricing_seconds` is shared and therefore misleading in isolation.** It is
  charged to whichever condition first enumerated a vocabulary, so a policy that
  selected a library an earlier policy had already priced looks free.
  `cache_hits` sits beside it for exactly that reason: `APPEND-C`'s 80 hits out
  of 240 calls against `HISTORY-C`'s 222 is why their pricing columns differ by
  8×, not because `APPEND-C` prices 8× more expensively per library.
  `selection_seconds` and the candidate counts are never shared and are the
  honest comparison.
- **`APPEND-C` is the most expensive policy on every unshared axis** —
  selection time, candidates proposed, distinct libraries priced — while also
  being the worst-performing learner. It loses on both ledgers.
- **Meta-cost is measured in wall-clock seconds and the scientific unit is
  logical candidate rank.** These are not commensurable and no attempt is made
  to fold one into the other. The relevant fact is one of scale: the whole
  12-stream run cost 290.1 s of wall clock, and the maximum single library
  pricing was 0.805 s against a 1.0 s preregistered threshold. Learning was
  never near being operationally infeasible in this domain; the interesting
  costs are representational, not computational.

The recorded memory-instrumentation anomaly (`peak_memory_bytes` is process-wide
high-water RSS, not an incremental per-library measure, and so exceeded the
128 MiB per-library threshold without meaning what the threshold means) was
noted before the core invocation, the design was not changed, and no row was
removed. See `docs/core_run_report.md` §1.

---

## 7. §19's interpretation table, applied honestly

§19 lists candidate readings written before the data existed. Each is marked
against this run rather than selected from.

| §19 reading | This run |
|---|---|
| "APPEND-C improves continually; the bounded-ecology hypothesis is not supported." | **Contradicted.** `APPEND-C` is the worst learner and the only one to lose solve rate to `FLAT`. Bounded ecology *is* supported here. |
| "APPEND-C helps within regimes but incurs post-shift debt." | **Supported, with one shift.** Debt at the `T` shift; null at the `S` shift. |
| "HISTORY-C beats APPEND-C; bounded reselection is useful." | **Supported.** Contrast 1, the largest clean effect in the run. |
| "WINDOW-C beats HISTORY-C after shifts but loses badly on P′." | **Half supported, half contradicted.** `WINDOW-C` does beat `HISTORY-C` (−3,787,343 per stream cumulative) but it does **not** lose on `P′` — it is the *best* learner there (−8,506,564 vs `HISTORY-C`'s −6,998,689). No catastrophic representational forgetting was observed, and §5.3 shows the advantage is not a shift-boundary effect. |
| "REPLAY-C beats WINDOW-C on P′; replay improves the tradeoff." | **Contradicted.** Contrast 2 is reversed with an interval excluding zero. |
| "Compression weakly predicts future leverage." | **Contradicted, and in the informative direction.** It predicts *negatively*, ρ = −0.300. The misalignment §19 anticipated is present and stronger than "weak". |
| "No learned policy beats FLAT." | **Does not apply.** Four of five do on cost; the prespecified best does on both endpoints. |
| "Manual operators help but mined ones do not." | **Regime-specific and the central negative finding.** True in `T`: `ORACLE` gains 7.4M/stream, every learner loses 3.9–7.3M, and MAJ is never mined. False in `P`/`P′`: XOR is recovered in 12/12 streams and is what produces the aggregate win. |
| "Debt can only be induced with absurd junk libraries." | **Contradicted.** `APPEND-C` induces it with no adversarial input at all. |

The §19 row this project was most at risk of misreading is the last one on the
list — "no learned policy beats FLAT … this is a valid negative result, not a
cue to add neural guidance until a positive result appears." It did not occur,
and it is worth saying plainly that had it occurred, it would have been the
finding, and this document would report it in the same tone as the four rows
above that were contradicted.

---

## 8. Conclusions, separated by tier (§29.3)

### 8.1 Claims supported by the primary experiment

1. A bounded, periodically rebuilt learned vocabulary reduces cumulative exact
   search effort relative to fixed primitives in this domain: `WINDOW-C − FLAT`
   = **−15,650,538** candidates/stream, [−20,565,217, −10,049,269], and
   **+3.53 pp** solve rate, [+0.47, +6.67], with the policy selected by a rule
   frozen in advance and both intervals excluding zero.
2. Bounded reselection dominates unbounded accumulation:
   `HISTORY-C − APPEND-C` = **−11,193,304**, [−15,115,807, −6,831,104]. This is
   the largest effect in the run not conditioned on within-run selection.
3. Distribution shift imposes measurable representational debt on an
   accumulating library: `APPEND-C − FLAT` over the first ten post-`T` tasks =
   **+669,013**, [+386,248, +932,071]. The same estimand at the `S` shift is
   null.
4. Deterministic replay of older solved tasks did **not** improve return-regime
   performance: `REPLAY-C − WINDOW-C` in `P′` = **+1,313,639**,
   [+329,143, +2,490,121].
5. Retrospective compression utility is a **negative** predictor of forward
   individually priced leverage: **ρ = −0.300**, [−0.377, −0.228].

### 8.2 Secondary findings

- The aggregate win is entirely parity-regime leverage. `P` and `P′` contribute
  −18.7M per stream for `WINDOW-C`; `S`, `T`, and `MIX` give back +3.0M.
- **Every** learned policy is worse than `FLAT` in `T` (+3.9M to +7.3M per
  stream) while `ORACLE` gains 7.4M there.
- The four rebuilding policies select the same library — identical
  `library_hash` — in all 48 `P` stream×checkpoint cells, and diverge only after
  the first shift. The design behaves as intended.
- Recursive reuse is real: 427 of 493 promotions validate under §12.8's
  held-out conditions 1–3, and 131 of those are dependencies of another
  validated event.
- The compression/leverage decoupling is regime-structured, not uniform: in
  `S`/`T`/`MIX` the median forward gain is exactly 0.000 while median in-sample
  gain is 0.79–2.02, and 164 of 493 promotions have that shape individually.
- `APPEND-C` is the most expensive policy in unshared meta-cost as well as the
  worst in task cost.

### 8.3 Exploratory findings

Labelled exploratory because they were computed after the primary estimates were
written and were not preregistered.

- XOR is recovered by the miner in 12/12 streams at the first available
  checkpoint; MUX in 6/12 streams but never during `S` and with median
  next-block leverage 0.000; MAJ in 0/12 streams.
- The MUX result differs from the pilot (where MUX was never reached at all).
  `N = 8` and `min_expanded_operator_nodes = 4` made it reachable without making
  it timely.

### 8.4 Implementation observations

- Determinism held end to end: core stream 0 matched the final dry run in every
  non-timing field and all 29 library/discovery hashes; two successive `analyze`
  passes are byte-identical.
- No mining, pricing, policy-update, or resource-ceiling failure occurred in
  1,680 checkpoint transitions, and no whole-stream mining blackout recurred —
  the pilot's stream-7 failure mode (`docs/stream7_blackout.md`) did not
  reappear under the frozen parameters.
- Operational cost was never near binding: 290.1 s for the full run, 0.805 s
  maximum library pricing against a 1.0 s threshold.
- The one instrumentation defect (process-wide RSS reported as a per-library
  peak) was recorded before the run and left uncorrected mid-run, per
  preregistration §12.

### 8.5 Speculative implications

Flagged as speculation; none of this is established by this experiment.

- If the corpus a miner learns from is produced by the same search the miner is
  meant to accelerate, the abstractions it can find are bounded by what that
  search already finds cheaply. The `MAJ` result suggests this loop, not miner
  capacity, is the binding constraint — which would predict that better
  compression objectives help less than better corpora.
- A selection criterion measured *forward* (prospective leverage) rather than
  *backward* (MDL over the mined corpus) would have ranked this run's concepts
  close to oppositely. That is the motivation for §16 Stage 6's `REPLAY-L`, and
  ρ = −0.300 is the strongest argument the project has produced for it. It is
  also a reason for caution: a policy selected to fix a correlation observed in
  this run is a policy fitted to this run.
- The regime-specificity of the result — parity yes, threshold no — may be a
  property of which functions have cheap base-DSL forms rather than anything
  about drift. A domain where every regime's motif lacks a cheap form might show
  none of the collapse reported here.

### 8.6 Explicit non-claims

Carried forward from preregistration §3 and restated because they bound
everything above.

- This is **not** a new abstraction-learning algorithm. The miner is a
  deliberately simple deterministic greedy MDL procedure.
- This says **nothing** about neural guidance, richer DSLs, or persistent search
  memory. Rule 8 stands.
- `ORACLE` uses forbidden regime knowledge. It is a diagnostic upper bound, and
  it is labelled *(diagnostic)* in every table it appears in. It is not a
  learner and not a deployable policy.
- Nothing generalizes beyond four-input Boolean functions without the separately
  labelled replication in spec §30.6.
- The 6,000 tasks are **not** 6,000 observations. `n = 12` streams.
- The "best learned vs `FLAT`" result is conditional on a within-run selection
  rule applied to the same twelve streams. It is not an unbiased estimate for a
  policy selected on independent data.
- A mined concept matching a generator motif is not required, and compression is
  never treated as evidence of forward leverage without individual pricing.
- No p-values were computed. Effect sizes and 95% percentile bootstrap intervals
  are primary and are reported when they include zero (contrast 3-S).

---

## 9. What is not measured

Named here rather than discovered later.

- **Leave-one-out marginal leverage (§12.7).** The sample was never declared.
  Declaring one now, with ρ = −0.300 already known, would be post-hoc. If it is
  ever run it must be labelled exploratory. All four leverage groups §12.7 lists
  are otherwise measured.
- **Per-regime cost intervals.** §3's paired differences are point estimates
  only; the frozen analysis code produces intervals for the preregistered
  contrasts, and a second bootstrap implementation would be free to drift.
- **Where a bounded library starts to hurt.** `N = 8` left every rebuilding
  policy at 3.7–5.8 final active concepts. Only `APPEND-C` explored the polluted
  regime, and it is confounded with never removing anything.
- **Whether the `T` collapse survives a different cost model.** `lambda = 0`
  throughout; a learned-call penalty would change the tradeoff and is Stage 4
  work.
- **RANDOM controls.** Present in the manifest as audit/secondary controls,
  never substituted into the primary structured curriculum, and not analysed
  here.

---

## 10. What this licenses next

The core result is written, so §16 Stage 4 is unblocked. In the order the
preregistration §13 fixes, one factor at a time, no Cartesian sweep:

`N = 16` first — it is the arm that addresses §9's largest gap, the untested
region between bounded and polluted. Then macro-weight sensitivity
`λ ∈ {0.25, 0.5, 1.0}`, alternative regime orders (reported separately, never
merged into the main estimate), `K ∈ {10, 50}`, and alternate window/replay
sizes.

Two disciplines carry forward from §19 and rule 10:

- **No robustness arm replaces the primary result.** If `N = 16` reverses a
  contrast, that is a robustness finding reported beside §8.1, not a correction
  to it.
- **`REPLAY-L` (Stage 6) is motivated but not justified by a fitted
  correlation.** ρ = −0.300 says compression is the wrong selection signal in
  this run. Building a leverage-selected policy against that specific number
  risks fitting the run rather than the domain, and its gate — pricing speed
  first, `Q ≤ 24` candidates, all pricing recorded as meta-cost — exists for
  that reason.

The finding does not need a mechanism added to it to be worth having. Two
preregistered predictions were reversed, one was null, and the negative results
in §5 are the parts of this run most likely to matter.
