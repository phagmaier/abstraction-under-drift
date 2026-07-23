# Stage 4 robustness report (§16 Stage 4 / §30)

**Date:** 2026-07-23 · **Code:** `da5ccdb322922d6eaf2c5b1ba30d1d6bbc534ce0`

**Base point:** `runs/stage3-core-12s` — the frozen Stage 3 core run.
**Plan:** `docs/robustness_plan.md`, written before any arm was run.
**Interpretation of the core result:** `docs/core_result.md`, written before Stage 4.

Ten arms were declared and run. **Seven are valid, three are void**, and two of
§30's six items could not be run at all. Nothing here replaces the primary
result; where an arm reverses a core conclusion it is reported as a robustness
finding beside `docs/core_result.md` §8.1, not as a correction to it.

Every arm: 12 streams × 7 conditions × 500 tasks, the frozen manifest, `seed =
42`, **zero policy-update / pricing / resource-ceiling failures, and zero mining
blackouts**.

---

## 1. Headline: what survives and what does not

| Preregistered contrast | Core | Valid arms agreeing | Verdict |
|---|---|---|---|
| **T collapse** (every learner worse than FLAT in `T`) | +3.9M…+7.3M | **7 / 7** | **Robust** |
| 1. `HISTORY-C − APPEND-C` < 0 | −11,193,304 | **7 / 7** intervals exclude zero | **Robust** |
| 3-T. `APPEND-C − FLAT` > 0 after `T` | +669,013 | **7 / 7** exclude zero | **Robust** |
| 4. best learned beats `FLAT`, cost + solve | −15.7M, +3.53 pp | **7 / 7** exclude zero | **Robust** |
| 5. Spearman ρ < 0 | −0.300 | **6 / 7** exclude zero | **Robust except K=50** |
| 3-S. `APPEND-C − FLAT` after `S` | null | 6 / 7 null; **K=50 reverses** | **Fragile** |
| 2. `REPLAY-C − WINDOW-C` > 0 in `P′` | +1,313,639 | only **3 / 7** exclude zero | **NOT robust** |

The two conclusions the core result leaned on hardest — the `T` collapse and the
compression/leverage decoupling — both survive. The reversal the core reported
for replay does **not** survive: it is an artifact of the particular `W = 100`,
`R = 50` pairing.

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

---

## 3. The `T` collapse is the most robust finding in the project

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

**35 of 35 learned policy × arm cells are worse than `FLAT`**, and `ORACLE` gains
7.4M candidates per stream in every one. Not one setting of `N`, `K`, `W`, or `R`
recovers any part of the threshold regime's leverage. `docs/core_result.md` §5.5
attributes this to the endogenous-corpus loop — MAJ is never mined because the
enumerator returns the cheapest program for a truth table, not the generator's —
and Stage 4 confirms that no library-maintenance parameter can reach it. **This
is a miner/corpus problem, and it is now demonstrated not to be a policy-tuning
problem.**

The best any arm does is soften it: K=50 and W=50 cut `WINDOW-C`'s `T` penalty by
about a quarter, and K=50 cuts `APPEND-C`'s by a third — both by mining less
often or from less history, i.e. by learning *less*.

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

## 8. Void arms: λ is not wired into the search machine

**The three macro-weight arms (§30.2, λ ∈ {0.25, 0.5, 1.0}) produced no
experiment.** All three are byte-identical to the core run in **all seven
conditions and all 6,000 tasks each**.

This is not "λ has no effect". It was verified not to be an invocation error:

- each run's saved `config.json` records the intended `cost_model_lambda`
  (0.25 / 0.5 / 1.0) and each has a distinct configuration hash
  (`d54bef32…`, `f7e4384f…`, `d3519f2b…` against core's `1d6b15c0…`);
- yet every `charged_cost`, every solved flag, and every promotion is identical
  to core.

The cause is in the source. `ast::abstraction_weight` implements §5.2's
`weight(A, λ) = 1 + ceil(λ · (expanded_operator_nodes(A) − 1))` and is unit
tested (`abstraction_weight_follows_the_spec_formula`), but **nothing calls it**.
Its own doc comment says *"Not activated in the initial core run."*
`ast::WEIGHT_LAMBDAS` is likewise referenced only from a doc comment. Every
`SearchLibrary` is built through `ast::learned_operator`, which hardcodes
`weight = 1`; the parameterised `learned_operator_with` exists and is used only
by `ORACLE`, for display names. `ExperimentConfig::cost_model_lambda` is range
checked and folded into the config hash, then never read.

So §30.2 is **blocked on unimplemented functionality**, not merely unrun. Wiring
it is not a one-line change: λ has to reach the six `SearchLibrary` construction
sites (`policies.rs` ×3, `mine.rs`, `leverage.rs`, `analysis.rs`), and because
the miner scores candidates with `language_cost`, changing operator weights
changes *what gets mined* as well as what search costs — §30.2's own checklist
says "recompute abstraction search weights" **and** "reprice relevant
libraries". It also touches the enumerator's cost model, which rule 9 makes the
canonical definition of search order.

The one reassuring property: at λ = 0 the formula gives `1 + ceil(0) = 1`, the
current constant, so wiring it would be backward compatible and the core run
would have to reproduce exactly — a ready-made validation test.

The three runs are retained under `runs/stage4-lambda*/` as the evidence for
this diagnosis. **They must not be cited as a λ sensitivity result.**

---

## 9. Not run

- **§30.3 alternative regime orders — blocked on a human decision.**
  `taskgen::Regime::ALL` is a hardcoded `const` array in curriculum order that
  `pool.rs` and `benchmark.rs` both iterate to lay out every stream. This needs
  a code change to make the order configurable *and* a new frozen benchmark
  manifest, and `aud manifest` refuses to freeze one without a recorded human
  inspection of the pool audit (`--inspected-by WHO --note TEXT`). That gate is
  real, not advisory, and is not one an agent can self-certify. §30.3 also asks
  that the alternative orders be **preregistered**, which is a separate act from
  running them.
- **§30.6 five-input replication — not feasible as a robustness arm.** The
  domain is `u16` throughout; `semantics.rs` defines the universe as the 65,536
  four-input functions and the frozen truth-table convention packs exactly 16
  assignment bits. `ExperimentConfig` validates `num_inputs` in `1..=5`, but
  nothing downstream honours any value but 4, and the committed base-complexity
  artifact enumerates the 4-input universe. This is a domain port plus a new
  exact-complexity artifact. Both §30.6 and `to-do.md` mark it optional.

---

## 10. What Stage 4 changes in the core write-up

Nothing in `docs/core_result.md` §8.1 is retracted. Three entries gain a
robustness qualifier:

1. **§8.1 item 4 (replay did not improve the returning regime)** — keep the
   direction, drop the strength. The estimate is `R`-dependent: significant at
   `R = 50`, indistinguishable from zero at `R = 100`, where `REPLAY-C` becomes
   the best learned policy. Replay is not harmful; it was under-resourced.
2. **§8.1 item 5 (ρ = −0.300)** — robust in six of seven arms but **null at
   `K = 50`**. The decoupling is a property of frequent mining on small corpora.
3. **§8.2's "aggregate win is parity-regime leverage"** — unchanged in direction
   and strengthened in magnitude: at `K = 10` the best learned policy beats
   `FLAT` by 20.7M candidates and 6.85 pp, well above the core's 15.7M and
   3.53 pp. The core setting was not the best available; it was the frozen one.

And one is strengthened to the point of being the project's firmest result:

4. **The `T` collapse.** 35 of 35 learned policy × arm cells lose to `FLAT` in
   `T` while `ORACLE` gains 7.4M per stream in every one. No value of `N`, `K`,
   `W`, or `R` recovers it.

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
comparable to the core's.
