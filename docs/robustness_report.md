# Stage 4 robustness report (§16 Stage 4 / §30)

**Date:** 2026-07-23 (macro-weight arms wired and rerun 2026-07-23) · **Code:**
`da5ccdb…` for the seven N/K/W/R arms; the three λ arms at the λ-wiring commit
(§8).

**Base point:** `runs/stage3-core-12s` — the frozen Stage 3 core run.
**Plan:** `docs/robustness_plan.md`, written before any arm was run.
**Interpretation of the core result:** `docs/core_result.md`, written before Stage 4.

**Eleven arms are now valid.** Ten were declared in the plan (`N`, three λ, `K`
×2, `W` ×2, `R` ×2), and one more — the §30.3 alternative regime order — was
added after a recorded human sign-off (§9). Two histories on this file:

- The three macro-weight arms (§30.2, λ ∈ {0.25, 0.5, 1.0}) were void in the
  first pass — λ was declared, hashed, and validated but never reached the search
  machine, so every λ run reproduced core byte-for-byte (diagnosis preserved in
  §8 and in `runs/stage4-lambda*-void-prewiring/`). λ is now wired as a single
  cost model — the greedy-MDL miner scores compression under `w_A(λ)` **and**
  every priced library carries λ-weighted operators — and the three arms are rerun.
- The regime-order arm (§30.3, `P,T,S,P′,MIX`) surfaced a latent defect: `ORACLE`
  hardcoded the *curriculum* regime schedule, so under any reordering it applied
  the wrong handcrafted library. It now reads the manifest's order (§9); the fix
  is a no-op for every curriculum manifest, so no earlier run moves.

Only one of §30's six items — five-input replication — still cannot be run (§10).
Nothing here replaces the primary result; where an arm reverses a core conclusion
it is reported as a robustness finding beside `docs/core_result.md` §8.1, not as a
correction to it.

Every arm: 12 streams × 7 conditions × 500 tasks, the frozen manifest, `seed =
42`, **zero policy-update / pricing / resource-ceiling failures, and zero mining
blackouts**. The λ = 0 case reproduces `stage3-core-12s` byte-for-byte (every
scientific field of all 42,000 rows; only the `run_id` and `code_commit` stamps
differ), which is the regression that certifies the wiring.

---

## 1. Headline: what survives and what does not

Counts are over the eleven valid arms. Only λ changes any verdict: the `T`
collapse — the project's firmest result — is the **one** contrast any Stage 4
factor touches, and it is λ, not `N`/`K`/`W`/`R`, nor the regime order, that
touches it.

| Preregistered contrast | Core | Valid arms agreeing | Verdict |
|---|---|---|---|
| **T collapse** (every learner worse than FLAT in `T`) | +3.9M…+7.3M | 8 / 8 for `N`/`K`/`W`/`R` + regime-swap; **softens under λ, dissolves at λ=1** | **Robust to everything but λ** |
| 1. `HISTORY-C − APPEND-C` < 0 | −11,193,304 | **11 / 11** intervals exclude zero | **Robust** |
| 3-T. `APPEND-C − FLAT` > 0 after `T` | +669,013 | **11 / 11** exclude zero (shrinks with λ) | **Robust** |
| 4. best learned beats `FLAT`, cost + solve | −15.7M, +3.53 pp | **11 / 11** exclude zero (strengthens with λ) | **Robust** |
| 5. Spearman ρ < 0 | −0.300 | **10 / 11** exclude zero | **Robust except K=50** |
| 3-S. `APPEND-C − FLAT` after `S` | null | 8 / 11 null; **K=50 and λ=1 reverse** | **Fragile** |
| 2. `REPLAY-C − WINDOW-C` > 0 in `P′` | +1,313,639 | only **4 / 11** exclude zero | **NOT robust** |

The compression/leverage decoupling (ρ < 0) survives every arm but K=50. The
replay reversal survives no arm — the three λ arms add three more nulls to
contrast 2, though the regime swap keeps it significant. And the `T` collapse,
which no `N`/`K`/`W`/`R` value and not even swapping the `S`/`T` shift order
moved, softens monotonically as macros are priced less generously and is
statistically gone by λ = 1 — but so is ORACLE's true-`MAJ` advantage, the tell
that λ prices *all* macro leverage away rather than recovering the threshold
regime (§3). The regime-order arm (§9) is the cleanest of all: the `S` and `T`
blocks are the *same tasks* as core, only encountered in swapped order, and
every core conclusion survives it.

---

## 2. The arms

Point estimates; `*` marks a 95% interval that includes zero. Cost contrasts are
mean paired per-stream differences; negative favours the first-named policy.

| Arm | Best learned | 1. HIST−APP | 2. REP−WIN in P′ | 3-S | 3-T | 4a. best−FLAT | 4b. solve | 5. ρ |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| **CORE** | `WINDOW-C` | −11,193,304 | +1,313,639 | −102,852* | +669,013 | −15,650,538 | +3.53 pp | −0.300 |
| N=16 | **`HISTORY-C`** | −11,565,144 | +1,486,689 | −102,852* | +669,013 | −15,330,934 | +3.28 pp | −0.185 |
| K=10 | `WINDOW-C` | −10,163,329 | +990,703* | +103,090* | +856,976 | **−20,687,868** | **+6.85 pp** | −0.123 |
| K=50 | `WINDOW-C` | −5,243,506 | +707,508* | **−474,413** | +505,223 | −16,563,263 | +4.42 pp | **+0.011*** |
| W=50 | `WINDOW-C` | −11,193,304 | +1,973,444 | −102,852* | +669,013 | −19,061,157 | +6.35 pp | −0.300 |
| W=200 | `WINDOW-C` | −11,193,304 | +125,951* | −102,852* | +669,013 | −15,563,068 | +3.05 pp | −0.362 |
| R=25 | `WINDOW-C` | −11,193,304 | +855,837* | −102,852* | +669,013 | −15,650,538 | +3.53 pp | −0.286 |
| R=100 | **`REPLAY-C`** | −11,193,304 | +289,723* | −102,852* | +669,013 | −16,204,579 | +3.02 pp | −0.318 |
| λ=0.25 | **`HISTORY-C`** | −7,598,491 | +656,797* | −181,025* | +744,142 | −20,415,666 | +6.57 pp | −0.239 |
| λ=0.5 | **`REPLAY-C`** | −10,693,951 | +116,860* | −261,955* | +529,392 | −24,320,460 | **+12.23 pp** | −0.371 |
| λ=1.0 | `WINDOW-C` | −8,035,577 | −6,027* | **−221,036** | +251,806 | −21,557,496 | **+13.57 pp** | −0.322 |
| regime-swap | `WINDOW-C` | −9,307,802 | +1,403,090 | +108,446* | +544,473 | −15,832,385 | +4.33 pp | −0.255 |

The regime-swap arm (`P,T,S,P′,MIX`, §9) tracks core on every contrast — its
`WINDOW-C` best-learned line (−15.8M, +4.33 pp) is within noise of core's
(−15.7M, +3.53 pp), and it is one of only four arms where contrast 2 excludes
zero. Swapping which shift arrives second changes almost nothing.

The λ arms move all seven contrasts because — unlike `N`/`K`/`W`/`R` — λ changes
the cost model itself, so every learned and handcrafted operator is repriced.
Four points stand out: contrast 4 (best beats `FLAT`) does not merely survive but
**strengthens monotonically**, from +3.53 pp at core to +13.57 pp at λ=1;
contrast 5 stays negative and significant throughout; contrast 2 is null in all
three arms (three more nulls for an already non-robust contrast); and contrast
3-S reverses significantly at λ=1, the second arm after K=50 to do so.

### Controls passed

Because exactly one field moves per arm, several conditions were *predicted* to
reproduce the core run task-for-task. All predictions held, which is what makes
the differences above attributable to the swept factor:

| Arm | Conditions bit-identical to core | Predicted? |
|---|---|---|
| N=16 | `FLAT`, `ORACLE` | yes |
| K=10, K=50 | `FLAT`, `ORACLE` | yes |
| W=50, W=200 | `FLAT`, `ORACLE`, `FROZEN-C`, `APPEND-C`, `HISTORY-C` | yes — only `WINDOW-C`/`REPLAY-C` read `W` |
| R=25, R=100 | the above **plus `WINDOW-C`** | yes — only `REPLAY-C` reads `R` |
| λ=0.25/0.5/1.0 | **`FLAT` only** | yes — `FLAT` holds no learned operator, so no weight to reprice; **every** other condition, `ORACLE` included, changes |

The λ control is the sharpest of all: `FLAT` reproduces core to the byte because
it carries no abstraction whose weight λ could change, while `ORACLE` — which
does carry `XOR`/`MUX`/`MAJ` — moves for the first time in any arm. A λ run in
which `ORACLE` had stayed identical would have been the old wiring bug, not a
result.

---

## 3. The `T` collapse: robust to `N`/`K`/`W`/`R`, dissolved only by λ

Mean paired per-stream charged cost in `T` versus `FLAT` (positive = worse than
fixed primitives):

| Arm | FROZEN-C | APPEND-C | HISTORY-C | WINDOW-C | REPLAY-C | ORACLE *(diagnostic)* |
|---|---:|---:|---:|---:|---:|---:|
| CORE | +4,463,874 | +7,314,092 | +4,880,950 | +4,511,154 | +3,949,762 | −7,417,580 |
| N=16 | +4,900,174 | +7,314,092 | +4,188,806 | +4,306,538 | +4,132,380 | −7,417,580 |
| K=10 | +4,688,482 | +7,063,461 | +5,190,255 | +3,453,419 | +4,799,681 | −7,417,580 |
| K=50 | +3,708,735 | +4,681,145 | +4,036,388 | +3,370,639 | +3,208,323 | −7,417,580 |
| W=50 | +4,463,874 | +7,314,092 | +4,880,950 | +3,437,492 | +4,522,487 | −7,417,580 |
| W=200 | +4,463,874 | +7,314,092 | +4,880,950 | +4,843,730 | +4,948,476 | −7,417,580 |
| R=25 | +4,463,874 | +7,314,092 | +4,880,950 | +4,511,154 | +3,897,770 | −7,417,580 |
| R=100 | +4,463,874 | +7,314,092 | +4,880,950 | +4,511,154 | +4,113,523 | −7,417,580 |
| regime-swap | +4,463,874 | +5,573,557 | +4,743,798 | +4,673,126 | +4,676,798 | −7,417,580 |
| λ=0.25 | +5,065,263 | +6,939,862 | +4,024,402 | +4,038,996 | +4,511,462 | −6,237,349 |
| λ=0.5 | +2,837,990\* | +5,217,232 | +861,142\* | +1,445,111\* | +715,903\* | −5,468,658 |
| λ=1.0 | +236,362\* | +2,861,895 | −453,247\* | −280,132\* | −499,070\* | −1,475,319 |

`*` marks a 95% stream-bootstrap interval that includes zero — i.e. no longer
distinguishable from `FLAT`.

**Across the seven `N`/`K`/`W`/`R` arms plus the regime swap, 40 of 40 learned
policy × arm cells are worse than `FLAT`** and `ORACLE` gains a flat 7.4M per
stream in every one. Not one setting of `N`, `K`, `W`, or `R` recovers any part
of the threshold regime, and neither does making `T` arrive *before* `S` instead
of after it (regime-swap row): the collapse is indifferent to shift order. The
`ORACLE` column is *bit-identical* down all eight of these rows — none of these
factors touches `T` at all. `docs/core_result.md` §5.5 attributes this to the
endogenous-corpus loop: `MAJ` is never mined because the enumerator returns the
cheapest program for a truth table, not the generator's.

**λ is the one Stage 4 factor that reaches `T`, and it confirms the diagnosis
rather than contradicting it.** As macros are priced less generously the learner
penalty falls monotonically, and by λ = 1 it is statistically gone for four of
five policies: only `APPEND-C` is still significantly worse than `FLAT`, while
`FROZEN-C`/`HISTORY-C`/`WINDOW-C`/`REPLAY-C` are indistinguishable from it (point
estimates dip slightly negative but every interval includes zero — **no learner
significantly beats `FLAT` in `T` at any λ**). The decisive tell is the `ORACLE`
column: its true-`MAJ` advantage collapses in lock-step, from −7.4M to −1.5M. λ
does not let the learners *find* the threshold structure; it prices *all* macro
leverage in `T` toward zero — the polluting learned macros that made learning
actively harmful and `ORACLE`'s correct `MAJ` alike. The `T` collapse is a
compression/pollution phenomenon, λ is the pollution knob, and that is exactly
why it is the only knob that moves it. **A miner/corpus problem, still not a
policy-tuning one.**

---

## 4. Contrast 2 does not survive — replay was mis-sized, not useless

The core reported `REPLAY-C − WINDOW-C` in `P′` = **+1,313,639**, interval
excluding zero, and read it as "replay did not protect the returning regime; it
cost." Stage 4 shows that conclusion is specific to `R = 50` against `W = 100`:

| Arm | `REPLAY-C − WINDOW-C` in P′ | Interval excludes zero? |
|---|---:|---|
| W=50 | +1,973,444 | yes |
| N=16 | +1,486,689 | yes |
| CORE | +1,313,639 | yes |
| K=10 | +990,703 | no |
| R=25 | +855,837 | no |
| K=50 | +707,508 | no |
| **R=100** | **+289,723** | no |
| W=200 | +125,951 | no |

The penalty shrinks monotonically as the reservoir grows relative to the window,
and at `R = 100` — reservoir equal to the window — it is indistinguishable from
zero and **`REPLAY-C` becomes the prespecified best learned policy of the arm**
(1,330,020,911 charged, below `WINDOW-C`'s 1,336,669,401). It is also the only
arm in which `REPLAY-C` beats `FLAT` in `MIX` (−385,033).

The honest restatement: **replay never *helped* `P′` in any arm** — no interval
puts `REPLAY-C − WINDOW-C` below zero — but the core's finding that it actively
*hurts* is not robust. A 50-task reservoir against a 100-task window dilutes the
mining corpus with `S`/`T` material; a 100-task reservoir does not. H2 remains
unsupported; the core's stronger claim of a reversal should be reported as
`R`-dependent.

---

## 5. Plasticity helps more than any other factor

The two arms that improved most on the core both make the learner *faster*, not
smarter:

| Arm | Best learned solve rate | Charged cost | 4a vs FLAT | 4b vs FLAT |
|---|---:|---:|---:|---:|
| K=10 | **63.85%** (`WINDOW-C`) | 1,276,221,436 | **−20,687,868** | **+6.85 pp** |
| W=50 | 63.35% (`WINDOW-C`) | 1,295,741,971 | −19,061,157 | +6.35 pp |
| CORE | 60.53% (`WINDOW-C`) | 1,336,669,401 | −15,650,538 | +3.53 pp |
| W=200 | 60.05% (`WINDOW-C`) | 1,337,719,038 | −15,563,068 | +3.05 pp |

Mining every 10 tasks instead of every 25 is worth about 3.3 percentage points
of solve rate; halving the window is worth about 2.8. Both push in the same
direction — **the frozen core setting is too slow to adapt**, and §5.3 of
`docs/core_result.md` ("WINDOW-C does not adapt faster") reads differently in
this light: recency did not help *at W = 100*, and does help at `W = 50`.

`K = 10` also produces by far the most library churn (`WINDOW-C`: 58 deaths, 30
reappearances against the core's 36 and 7), which is the mechanism — more
frequent rebuilds track the distribution instead of averaging over it.

This is bought with meta-cost. `K = 10` roughly triples selection time
(`APPEND-C` 150.8 s vs 64.4 s; `HISTORY-C` 137.1 s vs 51.8 s; `WINDOW-C` 67.7 s
vs 22.9 s) and prices 159 libraries against 113. `K = 50` more than halves it
(`WINDOW-C` 9.7 s, 75 libraries) and still beats the core on cost. Since the
scientific unit is logical candidate rank and not wall clock, none of this
changes a contrast — but §12.9 requires it reported beside the task numbers, and
a practitioner reading §5 should see that the cheapest arm (`K = 50`) and the
best arm (`K = 10`) sit at opposite ends of a 15× meta-cost range.

---

## 6. `N = 16` — and what `N` actually controls

`N = 16` changes the answer to §30.1's question in a way that needs the caveat
recorded in `docs/robustness_plan.md` to interpret.

**For the rebuilding policies `N` is a genuine bound**, and doubling it helps
`HISTORY-C` most: it improves from 58.33% to 60.28% solve and from 1,382,117,520
to 1,340,504,644 charged, which is enough to make it the arm's prespecified best
learned policy over `WINDOW-C`. Its mean active library grows from 4.16 to 6.60.
So the core's `N = 8` was mildly *constraining* for full-history reselection, not
generously sized — the opposite of what the pilot's "larger libraries are
monotonically worse" note predicted, and a direct answer to §30.1: **the core
conclusions do not depend on the eight-concept bound, but the ranking among
learned policies does.**

**For `APPEND-C`, `N` is not a bound at all.** `policies::AppendC` passes
`library_bound` as the *miner iteration count* — the depth of the candidate pool
mined before committing the best valid `M = 1` concept — while its active set
grows unbounded at one concept per checkpoint. Doubling `N` therefore doubled
`APPEND-C`'s candidate pool, improving it from 49.85% to 52.38%, and its first
divergence from the core run is at task 377, long after both shift windows.
That is why contrasts 3-S and 3-T are **bit-identical** to core in this arm:
they are computed over the ten tasks after the `S` (task 100) and `T` (task 200)
shifts, which `N` cannot yet have touched.

This is a property of the frozen implementation, disclosed before the arm was
read. It means the `N` sweep answers two questions, and the `APPEND-C` half of
it is a mining-depth result rather than a pollution result.

---

## 7. K = 50 is the one arm that breaks things

Two core findings weaken or invert at `K = 50`, and it is the only arm where that
happens:

- **Contrast 5 goes null.** ρ = **+0.011**, 95% [−0.094, +0.118] — the
  compression/leverage decoupling disappears. With 10 checkpoints instead of 20
  there are only 373 promotions instead of 493, mined from corpora twice as
  large. The same-regime holdout agrees (−0.011).
- **Contrast 3-S reverses and becomes significant.** `APPEND-C − FLAT` over the
  first ten `S` tasks = **−474,413** with the interval excluding zero: at
  `K = 50`, `APPEND-C` is *better* than `FLAT` right after the `S` shift, the
  opposite of H3's prediction. Its full-regime `S` cost also flips from +587,132
  to −2,577,835.
- Contrast 1 halves, from −11.2M to −5.2M, though it still excludes zero.

The reading is that `K` sets how much evidence a mining decision rests on. At
`K = 50` the miner sees 50 tasks per decision, promotes fewer and better-supported
concepts, and the relationship between compression score and forward leverage
becomes noise rather than negative. That does not restore H5 — a null is not a
positive correlation — but it does bound the core's ρ = −0.300: **the negative
correlation is a property of frequent mining on small corpora, not of the domain
as such.**

---

## 8. λ, now wired: less generous macro pricing helps the learners

**In the first pass the three macro-weight arms (§30.2) were void** — λ was
declared, range-checked, and folded into the config hash, but never reached the
search machine, so every λ run reproduced core byte-for-byte in all seven
conditions. `ast::abstraction_weight` implemented §5.2's `weight(A, λ) =
1 + ⌈λ·(o_A − 1)⌉` and was unit-tested, but nothing called it; every library was
built through a `learned_operator` that hardcoded `weight = 1`. That diagnosis
is preserved verbatim in `runs/stage4-lambda*-void-prewiring/`, which **must not
be cited as a λ sensitivity result.**

**λ is now wired as a single cost model.** §5.2 redefines the language cost
`C(A(·)) = w_A(λ) + Σ C(aᵢ)`, §4.4 makes that same `C` the quantity that controls
enumeration, and §9's greedy-MDL objective is corpus description length under
`C`. So λ enters in two coupled places, not one: the miner scores compression
with the weighted `C` (an expensive macro compresses the corpus by less, so a
different set gets promoted) **and** every priced library — policy, `ORACLE`,
and the §12.7 leverage pass — is built with `w_A(λ)`-weighted operators. The
enumerator needed no change: it already prices each call at `operator.weight()`,
and that weight is part of the library pricing-cache signature, so a λ-weighted
library cannot collide with a λ = 0 cached price. At λ = 0, `w_A = 1` for every
abstraction, and the core run reproduces to the byte — the regression that
certifies the wiring, now a standing test (`mine::lambda_zero_prices_a_mined_
operator_at_one` plus the whole λ = 0 suite).

The result is the opposite of a survival check: **pricing macros less generously
makes the learned policies better, not worse.**

| λ | best learned vs `FLAT` (solve) | best vs `FLAT` (cost) | `ORACLE` solve | promotions |
|---|---:|---:|---:|---:|
| 0 (core) | +3.53 pp | −15.7M | 81.8% | 493 |
| 0.25 | +6.57 pp | −20.4M | 78.1% | 451 |
| 0.5 | +12.23 pp | −24.3M | 76.4% | 398 |
| 1.0 | **+13.57 pp** | −21.6M | **71.8%** | 315 |

The two columns move in opposite directions, and that is the whole story. The
core's central pathology (§8.2, `docs/core_result.md`) was vocabulary pollution:
the greedy-MDL miner promotes trivial 2-node macros that compress the solved
corpus but widen the enumerator's branching factor, so the learners underperform
`FLAT`. λ taxes exactly those macros — a 2-node concept that saved one node per
call now barely pays for itself — so the miner promotes fewer of them (493 → 315
promotions) and the pollution that dragged the learners down is suppressed. The
same tax falls on `ORACLE`'s genuinely useful `XOR`/`MUX`/`MAJ`, which is why
`ORACLE` degrades in the same sweep: λ cannot tell a polluting macro from a
leveraged one, it only makes *all* macros cost more to invoke. The learners win
because they had more pollution to lose.

This does not overturn the core result; it sharpens its mechanism. "No learned
policy beats `FLAT`" was a statement about the frozen λ = 0 cost model, and it
holds there. Under a stricter macro price the learners do beat `FLAT` — by up to
13.6 pp — precisely because that price removes the pollution the core identified.
The compression/leverage decoupling (ρ < 0, §2) survives every λ arm, and the
`T` collapse dissolves for the reason §3 gives. λ is a coherent robustness axis
whose answer is: **the core's negative headline is specific to the generous
primary cost model, and the mechanism behind it is the one the core named.**

---

## 9. Regime order (§30.3): the curriculum's shift order drives nothing

**One arm, preregistered (`docs/robustness_plan.md`) then run after a recorded
human sign-off of the pool audit.** The curriculum block order was made
configurable (`BenchmarkConfig::regime_order`; the frozen core manifest and every
other arm are byte-unchanged, the field being omitted from the hash at the
curriculum default) and one alternative frozen: **`P → T → S → P′ → MIX`**, the
`S` and `T` shifts swapped. Run id `stage4-regime-tswap`, manifest hash
`91bc880f…` under `benchmarks/manifest-tswap/`.

The arm is exceptionally clean because it changes **only** the order. The pool is
still generated in curriculum order and each regime is drawn by an identity-keyed
RNG, so the swap manifest's pool content hash (`06bf7931…`) is *identical to the
core manifest's* and the `S` and `T` blocks are the very same tasks — just
relocated. Three conditions were therefore predicted to reproduce core exactly,
per `(policy, stream, regime, target)`, and all three did:

| Condition | cells differing from core | why |
|---|---:|---|
| `FLAT` | 0 / 6000 | never learns; per-task cost is order-free |
| `ORACLE` | 0 / 6000 | now reads the manifest order (below); applies the right library per block |
| `FROZEN-C` | 0 / 6000 | freezes on the first `P` block, which leads in both orders |
| `APPEND-C`/`HISTORY-C`/`WINDOW-C`/`REPLAY-C` | 1504–2465 / 6000 | continuously adapt, so the order of `S` vs `T` in history changes their libraries |

**Every preregistered contrast survives** (row `regime-swap` in §2): contrast 1
−9.3M, 3-T +544k, 4 −15.8M / +4.33 pp, and ρ = −0.255 all exclude zero; 3-S is
null as in core; contrast 2 stays significant (+1.4M). The `T` collapse holds at
5 of 5 learners worse than `FLAT` (§3) even though `T` now arrives *before* `S`.
Swapping which shift comes second moves the aggregate learner solve rates by at
most ~2 pp. **No core conclusion depends on the curriculum's shift ordering.**

### A latent `ORACLE` defect this arm exposed

Before this arm, `Oracle::regime_for_task` mapped a task's block position through
the hardcoded `Regime::ALL`, i.e. it assumed the *curriculum* schedule. Under any
reordering that is wrong: on the first `stage4-regime-tswap` run `ORACLE` applied
`MUX` during the `T` block and `MAJ` during the `S` block, and differed from core
in 2003 cells. `ORACLE` is the one condition allowed regime knowledge (rule 2
forbids it to every learner), so the fix is to give it the *true* schedule:
`PolicyContext::regime_schedule`, set by the runner from the loaded manifest.
Because a curriculum manifest carries the default order, the fix is a no-op for
the core run and every other arm — reverified: `ORACLE` is now 0/6000 against
core here, and the λ = 0 core reproduction is unchanged. The defect was invisible
until an arm actually reordered the curriculum, which is the arm's incidental
contribution to the codebase.

---

## 10. Not run

- **§30.6 five-input replication — not feasible as a robustness arm.** The
  domain is `u16` throughout; `semantics.rs` defines the universe as the 65,536
  four-input functions and the frozen truth-table convention packs exactly 16
  assignment bits. `ExperimentConfig` validates `num_inputs` in `1..=5`, but
  nothing downstream honours any value but 4, and the committed base-complexity
  artifact enumerates the 4-input universe. This is a domain port plus a new
  exact-complexity artifact. Both §30.6 and `to-do.md` mark it optional. It is
  the only one of §30's six items still unrun.

---

## 11. What Stage 4 changes in the core write-up

Nothing in `docs/core_result.md` §8.1 is retracted. Four entries gain a
robustness qualifier:

1. **§8.1 item 4 (replay did not improve the returning regime)** — keep the
   direction, drop the strength. The estimate is `R`-dependent: significant at
   `R = 50`, indistinguishable from zero at `R = 100`, where `REPLAY-C` becomes
   the best learned policy. The three λ arms agree — contrast 2 is null in all
   of them. Replay is not harmful; it was under-resourced.
2. **§8.1 item 5 (ρ = −0.300)** — robust in ten of eleven arms, **null only at
   `K = 50`**. The three λ arms keep it negative and significant (−0.239, −0.371,
   −0.322), as does the regime swap (−0.255). The decoupling is a property of
   frequent mining on small corpora, not of the macro price or the shift order.
3. **§8.2's "aggregate win is parity-regime leverage"** — unchanged in direction
   and strengthened in magnitude by two different factors: at `K = 10` the best
   learned policy beats `FLAT` by 20.7M candidates and 6.85 pp, and under a
   stricter macro price it does better still — **+13.57 pp at λ = 1**. The core
   setting was neither the best available nor the most favourable cost model; it
   was the frozen one.

And two findings the core stated at full strength are now bounded:

4. **The `T` collapse.** Robust to library maintenance *and to shift order* —
   40 of 40 learned policy × arm cells lose to `FLAT` across the `N`/`K`/`W`/`R`
   arms and the regime swap, `ORACLE` bit-identical throughout — but **not to the
   cost model**: it softens monotonically with λ and is statistically gone by
   λ = 1 for four of five policies, in lock-step with `ORACLE`'s own `MAJ`
   advantage. This *supports* the core's compression/pollution diagnosis (§3); it
   does not reopen the miner/corpus question.
5. **§7's core headline "no learned policy beats `FLAT`"** is specific to the
   λ = 0 primary cost model. It holds there and at every `N`/`K`/`W`/`R` setting
   and under the regime swap, but under a less generous macro price the learners
   *do* beat `FLAT` — by up to 13.6 pp — because that price removes the vocabulary
   pollution the core named as the cause. The negative headline and its mechanism
   are the same fact (§8).

And one conclusion is newly *established* rather than bounded:

6. **No conclusion depends on the curriculum's shift ordering.** The `P,T,S,P′,MIX`
   arm (§9) swaps the `S` and `T` blocks — the same tasks, relocated — and every
   preregistered contrast survives, including the `T` collapse with `T` now second.
   Order-independence of the shift schedule was assumed by the core write-up; it is
   now measured.

## Reproducing

```bash
target/release/aud run --config configs/robustness/<arm>.json \
  --manifest benchmarks/manifest/benchmark_manifest.json \
  --streams 12 --tasks 500 --run-id stage4-<arm>
target/release/aud analyze --run runs/stage4-<arm>          # contrast 5 + §18 outputs
cargo run --release --example contrast_probe -- runs/stage4-<arm>   # contrasts 1-4
```

`contrast_probe` loads a finished run and calls the same `stats.rs` estimators
the core result used; run against `runs/stage3-core-12s` it reproduces every
published core number exactly, which is the check that the numbers above are
comparable to the core's. For the λ arms, `<arm>` is `lambda025` / `lambda050`
/ `lambda100`; contrast 5 (Spearman ρ over `analysis/leverage.json`, stream
bootstrap) is −0.239 / −0.371 / −0.322, all intervals excluding zero.

The regime-swap arm uses its own manifest and the unchanged core config:

```bash
target/release/aud manifest --regime-order "P,T,S,P',MIX" \
  --output benchmarks/manifest-tswap --inspected-by WHO --note TEXT
target/release/aud run --config configs/core.json \
  --manifest benchmarks/manifest-tswap/benchmark_manifest.json \
  --streams 12 --run-id stage4-regime-tswap
```

Its pool content hash is identical to the core manifest's (`06bf7931…`), so the
`S`/`T` blocks are the same tasks relocated; its ρ is −0.255, interval excluding
zero.
