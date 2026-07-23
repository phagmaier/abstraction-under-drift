# Required outputs (§18) — Stage 3 core run

**Run id:** `stage3-core-12s`

**Source rows:** `runs/stage3-core-12s/` (gitignored; hashes in
`docs/core_run_report.md`)

**Code:** the `analysis` and `figures` modules, plus `aud analyze`.

Every figure and table below is a pure function of the saved result rows. No
task is re-attempted and no policy is re-run; the only recomputation is the
§12.7 individual concept pricing, which is cached so that redrawing never
repeats it. Two successive regenerations produce byte-identical files.

## Regenerating

```bash
aud analyze --run runs/stage3-core-12s              # figures + tables
aud analyze --run runs/stage3-core-12s --remeasure  # also re-price §12.7
aud analyze --run runs/stage3-core-12s --no-leverage  # refuse to price at all
```

Outputs land in `runs/<run_id>/analysis/`:

| File | Spec | Contents |
|---|---|---|
| `primary_figure.svg` | §18.1 | Five-panel time series |
| `policy_comparison.md` | §18.2 | Six comparison tables |
| `policy_comparison.json` | §18.2 | The same numbers, machine-readable |
| `compression_leverage.svg` | §18.3 | Compression vs forward leverage |
| `recursive_reuse.svg` | §18.4 | Validated-event tally and lineage DAG |
| `recursive_reuse.md` | §18.4 / §12.8 | The tally, condition by condition |
| `leverage.json` | §12.7 | Cached individual concept pricing |

`aud analyze` took **19 s** end to end from cold, of which 17 s was the §12.7
pricing pass; from the cache it is under 3 s.

`runs/` is gitignored, so these files are not committed — the code that produces
them is, which is what §18.5 asks for. SHA-256 of the outputs as generated from
`runs/stage3-core-12s`:

| File | SHA-256 |
|---|---|
| `primary_figure.svg` | `3d5a74e3c801cf315600412f84ecab28d4e9b9e4113d96ece3651714906b97f4` |
| `policy_comparison.md` | `30a6c192931d2342bcb321552ac57b730f6d9b670e3e67f4c0a589e594a3a203` |
| `policy_comparison.json` | `4c8a20d5e6ad44f323b3a4b2425feb9c32cffe5744f64a1bbb8724256f75b512` |
| `compression_leverage.svg` | `a01d93644871eb9c2f7cf1b383c17414480816115019a11f41607159f3b5808b` |
| `recursive_reuse.svg` | `ffc56e05172658abb608d218807a007c1ca082aca648f0bc064309df7ea7d285` |
| `recursive_reuse.md` | `959a55952eb14687a95cd7709687fba77c8b24e11efa25e0d372b681b80f2e0a` |

`leverage.json` is deliberately not hashed here: every measured value in it is
reproducible, but it also records `pricing_seconds` — the §12.9 disclosure of
what the analysis pass itself cost — which is wall clock and will differ. Two
measurement passes agree in every other field.

## §18.1 Primary figure

Five panels rather than the spec's four. §18.1's third item asks for library
size *and* turnover; overlaying a unitless Jaccard ratio on a concept count
makes both harder to read, so they are separate panels.

1. rolling median transfer gain vs `FLAT` (25-task trailing window);
2. cumulative charged-cost regret vs `FLAT`;
3. active library size, with the `N = 8` bound marked;
4. Jaccard turnover against the previous checkpoint;
5. `REPLAY-C` concept timeline — entry, survival, death, reappearance.

P/S/T/P′/MIX boundaries are marked on every panel. Each line is the
across-stream median; each band is its two-sided 95% percentile bootstrap over
the twelve streams, 10,000 draws, from the run's own frozen `experiment/bootstrap`
seed `f5feb6954e912df0`. The stream is the resampling unit, per §13.1.

`ORACLE` is drawn dashed and labelled *(diagnostic)* in the legend, since it
reads regime structure and bounds the leverage the benchmark contains rather
than learning anything.

Panel 5 shows one stream, because a lifecycle is a property of a lineage and
averaging twelve of them would erase exactly the death-and-return pattern the
panel exists to show. The stream is picked by **median concept diversity**, not
by appearance, and the figure says which one it is.

## §18.2 Policy comparison

`policy_comparison.md` reproduces `docs/core_run_report.md`'s solve rates and
charged costs exactly — the same rows, read back through the loader — and adds
the §12.5, §12.6 and §12.9 columns §18.2 requires.

One thing the table now makes explicit: **`APPEND-C` is unbounded by design.**
It appends at most `M = 1` concept per checkpoint and never removes one, so
`N = 8` constrains only the conditions that rebuild. `APPEND-C` ends the stream
with a mean of 15.9 active concepts, roughly twice the bound the other learned
conditions sit at, and it is the only learned condition that loses solve rate to
`FLAT` overall (49.85% vs 57.00%).

`pricing_seconds` remains shared, as §12.9 documents: it is charged to whichever
condition first enumerated a vocabulary. `pricing_cache_hits` sits beside it in
the table so a cheap-looking condition is identifiable rather than convincing —
`APPEND-C`'s 80 hits out of 240 calls against `HISTORY-C`'s 222 is why the two
pricing columns differ by 8×.

## §18.3 Compression versus leverage — primary contrast 5

Each of the 41 distinct promoted concepts was priced once as `base` versus
`base + concept` at the run's own `B = 372542` and cost model. Nested concepts
are flattened to pure base DSL first; since a concept id is
`sha256(arity, operator truth table)`, the flattened operator is provably the
same operator, and `measure_concept_leverage` re-derives the id and refuses the
concept if it is not.

A promotion is the first appearance of a concept in one policy/stream lineage,
as `docs/preregistration.md` §9 froze it. 493 promotions; handcrafted `ORACLE`
concepts are excluded because they were never mined and carry no compression
score.

**Primary contrast 5 (preregistered):** Spearman correlation of promotion
`Utility::net` with next-block individually priced leverage, median charged log
gain over the next 25 chronological tasks, stream-grouped bootstrap.

| Contrast | Spearman ρ | 95% interval | n |
|---|---:|---:|---:|
| **5. utility vs next-block leverage** (primary) | **−0.300** | [−0.377, −0.228] | 493 promotions, 12 streams |
| utility vs same-regime holdout leverage (secondary) | −0.254 | [−0.323, −0.182] | 493 promotions, 12 streams |

**The preregistered direction is reversed.** H5 predicted a positive
correlation; the estimate is negative and its interval excludes zero. Within
this run, how well a concept compressed the corpus it was mined from is a mildly
*negative* predictor of how much search effort it later saves. The secondary
holdout measure, drawn from streams the lineage never saw, agrees in sign and
magnitude, so this is not an artifact of the next-block window.

The scatter shows why: the high-utility tail is almost entirely S/T/MIX concepts
clustered near zero leverage, while the concepts with real forward leverage are
low-utility P and P′ concepts. Median next-block leverage by regime at creation:

| Regime at creation | Promotions | Median next-block leverage |
|---|---:|---:|
| P | 192 | 2.168 |
| S | 123 | 0.000 |
| T | 71 | 0.000 |
| P′ | 71 | 0.942 |
| MIX | 36 | 0.000 |

294 promotions had positive next-block leverage, 160 exactly zero, and 39
negative. This is the same qualitative finding the pilot reported, now measured
by individual pricing rather than inferred from active-library performance.

### In-sample versus forward — the mechanism

§12.7's first group, leverage on the corpus the concept was mined from, is
measured too. It is **in-sample by construction** and is excluded from §12.8's
condition 3: the concept was mined from those tasks, so a gain there is
compression, not transfer, and counting it as held-out utility would validate
memorization.

Its value is the comparison. Median leverage across all 493 promotions:

| Group | Median charged log gain |
|---|---:|
| Mining corpus (in-sample) | 1.884 |
| Next block (held out) | 0.580 |
| Same-regime cross-stream holdout (held out) | 0.324 |

Split by regime at creation, the gap is where the whole finding lives:

| Regime at creation | Promotions | Corpus (in-sample) | Next block (held out) |
|---|---:|---:|---:|
| P | 192 | 2.711 | 2.168 |
| S | 123 | 2.023 | **0.000** |
| T | 71 | 1.149 | **0.000** |
| P′ | 71 | 0.960 | 0.942 |
| MIX | 36 | 0.792 | **0.000** |

In P and P′ the concepts that compress also transfer, losing about 20% and 2%
of their in-sample gain respectively. In S, T and MIX the entire in-sample gain
vanishes: the median forward leverage is exactly zero. **164 of 493 promotions**
show that shape outright — corpus leverage above 0.5 with next-block leverage at
or below zero.

That is the mechanism behind ρ = −0.300. The miner is not failing to compress;
it is compressing S/T/MIX corpora successfully and buying nothing forward,
while the concepts that do transfer are low-utility parity concepts. It also
lines up with the T solve-rate collapse in `docs/core_run_report.md` §2 — those
are one finding, not three.

The corpus is defined as the solved tasks this condition had **available** to
mine from before the promoting checkpoint, which is §12.7's own word. Which
subset a policy actually sampled — `WINDOW-C`'s window, `REPLAY-C`'s RNG
reservoir — is a function of the policy's internal state and is not
reconstructible from results, so the available corpus is measured and the
superset relation stated rather than a window guessed at.

## §18.4 Recursive reuse

| Quantity | Count |
|---|---:|
| Raw promotions | 493 |
| Promotions whose definition calls another learned concept | 253 |
| **Validated events (§12.8 conditions 1–3)** | **427** |
| Validated events that are a dependency of another validated event (condition 4) | 131 |

Each condition alone:

| Condition | Promotions satisfying it |
|---|---:|
| 1. mined from ≥3 earlier task solutions | 493 |
| 2. used in a solution outside its mining corpus | 460 |
| 3. positive individual leverage on ≥1 held-out group | 448 |
| 3a. …on the next-block group specifically | 294 |
| 3a. …on the same-regime cross-stream holdout specifically | 278 |

**Condition 1 is satisfied structurally, not per candidate.** The miner's
per-candidate evidence is not persisted; what is persisted is the run-wide
`candidate_filter.min_distinct_task_solutions = 3` that every promotion had to
clear. `recursive_reuse.md` states that basis rather than implying the count was
checked concept by concept. A run whose filter allowed fewer than three
solutions is reported as **unverifiable** — the events are not counted anyway.

The three held-out groups are the next 25 chronological tasks, same-regime tasks
from every *other* stream, and each strictly later regime in the same stream.
All three are outside the mining corpus, which was bounded at the promotion
checkpoint.

The figure draws the dependency DAG of the most useful validated lineage, where
"most useful" is the preregistered forward measure and not a use count: stream 2
under `WINDOW-C`, headed by `c2_bc731f76` (arity 2, promoted at checkpoint 1 in
P, next-block leverage 3.394, 71 later uses). Green borders mark validated
nodes, red marks lineage members that are not validated — `c3_63fcbed4` is in
that lineage with utility 8 and next-block leverage **−0.398**.

**The zero path is implemented and tested, not assumed unreachable.** When no
promotion validates, the figure prints the count and explicitly declines to draw
a graph of nested macros; `tests/analysis_outputs.rs` exercises exactly that by
stripping the measured gains from a run whose nesting is intact.

## What is not here

- **Leave-one-out marginal leverage** for a preregistered sample (§12.7,
  to-do 6.4) is not measured. The sample has not been declared, and declaring
  one now — after ρ is known to be negative — would be post-hoc. If it is run,
  it has to be labelled exploratory, not preregistered.
- Formal p-values are not computed, per `docs/preregistration.md` §11. Effect
  sizes and 95% intervals are primary and are reported when they include zero.
