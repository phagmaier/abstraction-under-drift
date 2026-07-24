# Stage 4 robustness plan (§16 Stage 4 / §30)

**Declared before any arm was run.** Written after `docs/core_result.md` was
complete, as preregistration §13 and §29's core-write-up gate require.

**Base point:** `configs/core.json`, the frozen Stage 3 configuration.
**Manifest:** `benchmarks/manifest/benchmark_manifest.json`, unchanged
(content hash `34231d04541ada7b1a804ba50ccf72fce497c3234f6730991b7730eea4c34934`).
**Seed:** `random_seed = 42`, unchanged, so every arm sees the *same task
sequences* the core run saw and each arm is paired with it stream by stream.

No arm may replace the primary result. If an arm reverses a contrast, that is a
robustness finding reported beside `docs/core_result.md` §8.1, not a correction
to it.

## The arms

One factor at a time. Every config in `configs/robustness/` was generated from
`configs/core.json` by changing exactly one field, and that property is checked
mechanically at generation rather than by eye.

| Arm | Field | Core | Arm | Run id |
|---|---|---:|---:|---|
| N=16 | `library_bound` | 8 | 16 | `stage4-n16` |
| λ=0.25 | `cost_model_lambda` | 0.0 | 0.25 | `stage4-lambda025` |
| λ=0.5 | `cost_model_lambda` | 0.0 | 0.5 | `stage4-lambda050` |
| λ=1.0 | `cost_model_lambda` | 0.0 | 1.0 | `stage4-lambda100` |
| K=10 | `checkpoint_size` | 25 | 10 | `stage4-k10` |
| K=50 | `checkpoint_size` | 25 | 50 | `stage4-k50` |
| W=50 | `window` | 100 | 50 | `stage4-w50` |
| W=200 | `window` | 100 | 200 | `stage4-w200` |
| R=25 | `replay_reservoir` | 50 | 25 | `stage4-r25` |
| R=100 | `replay_reservoir` | 50 | 100 | `stage4-r100` |

Ten arms, no Cartesian product. `N`, `λ`, and `K` are fixed by preregistration
§13. The W and R values are **not** preregistered — §13 says only "alternate
W/R sizes" — so they are declared here, before running, as one halving and one
doubling of each core value. That is a stated choice, not a search: no other
W or R value will be run and then filtered on its result.

## What is measured per arm

The five preregistered primary contrast families, recomputed by the *same*
`stats.rs` estimators the core result used:

1. `HISTORY-C − APPEND-C`, full-stream cumulative charged cost
2. `REPLAY-C − WINDOW-C`, charged cost in `P′`
3. `APPEND-C − FLAT`, first ten tasks after the `S` and `T` shifts, separately
4. Prespecified best learned policy versus `FLAT`, cost and solve rate
5. Spearman ρ, promotion utility versus next-block individual leverage

Contrasts 1–4 come from `cargo run --release --example contrast_probe -- <run>`,
which loads a finished run through `analysis::load_run` and hands the
reconstructed `RunIndex` to the frozen estimators. It re-synthesizes nothing.
Contrast 5 comes from `aud analyze --run <run>`, which runs the §12.7 pricing
pass and caches it.

`contrast_probe` reproduces every published core number exactly — all four
contrast point estimates, all four intervals, the selected best learned policy,
and both contrast-4 endpoints — which is the check that the loader and the
estimator path are intact before any arm is read through them.

The selection rule for "best learned" is re-applied **within each arm**, exactly
as frozen: lowest mean full-stream cumulative charged cost over `FROZEN-C`,
`APPEND-C`, `HISTORY-C`, `WINDOW-C`, `REPLAY-C`, ties broken in that order. An
arm may therefore select a different policy than the core run did, and that is
itself a result.

## Built-in controls

Because only one field moves per arm, several conditions are *predicted* to
reproduce the core run bit for bit. These are free correctness checks, and any
violation invalidates the arm rather than being an interesting finding:

- **Every arm:** `FLAT` never mines and holds no context, so it must be
  identical in all ten arms except the λ arms, where the cost model itself
  changes what a base program costs.
- **N, W, R arms:** `ORACLE`'s handcrafted 3-concept library is unaffected by
  any of them, so `ORACLE` must be identical.
- **W arms:** only `WINDOW-C` and `REPLAY-C` read `window`; the other five
  conditions must be identical to core.
- **R arms:** only `REPLAY-C` reads `replay_reservoir`; the other six must be
  identical to core.

## A structural caveat about the N arm, recorded before its results are read

`N` is not purely a library bound. `policies::AppendC` uses
`library_bound.max(append_per_checkpoint) * overmine_factor` as the **miner
iteration count** — the depth of the candidate pool it mines before committing
the best *valid* `M = 1` concept — while its active set stays genuinely
unbounded and grows by at most one concept per checkpoint regardless of `N`.

For `HISTORY-C`, `WINDOW-C`, and `REPLAY-C`, `rebuild` passes `N` as both the
mining depth and the number kept, so for those conditions `N` is a bound in the
ordinary sense.

So the `N = 16` arm asks two questions at once, and §30.1's "determine whether
conclusions depend on an eight-concept bound" must be answered separately for
the two groups:

- for the rebuilding policies, whether doubling the bound changes the result;
- for `APPEND-C`, whether doubling the *mining pool depth* changes the result —
  because its concept count was never bounded by `N` at all.

This is a property of the frozen implementation, not something to fix mid-Stage
4. It is disclosed here so the arm is not read as a clean bound sweep.

## §30.3 alternative regime order — preregistered 2026-07-23

**One arm, declared here before it is generated or run.** After a human decision
(sign-off recorded 2026-07-23), the curriculum order was made configurable
(`BenchmarkConfig::regime_order`, default `Regime::ALL`; only the block *layout*
moves, the pool is still curriculum-generated so its per-regime target sets and
`P'`'s disjointness from `P` are unchanged) and one alternative order is frozen:

- **Order:** `P → T → S → P′ → MIX` — the curriculum with the **`S` and `T`
  shifts swapped**. `P` still leads and `P′` still returns after both shifts, so
  the returning-regime semantics hold; only *selection-before-threshold* becomes
  *threshold-before-selection*.
- **Rationale:** it is the one clean permutation. `P` must lead and `P′` must
  follow the shifts (it is *the return of* `P`), and `MIX` composes the motifs,
  so it belongs last — which leaves the `S`/`T` order as the only free choice.
- **What it tests:** whether any core conclusion depends on the shift order —
  the adaptation metrics, and specifically whether the `T` collapse needs `T` to
  arrive *second*. Because sampling is identity-keyed, the `S` and `T` blocks are
  the *same tasks* as core, only relocated, so the arm isolates order alone.
- **Reporting:** exploratory and **reported separately**, never merged into the
  primary estimate (§30.3, preregistration §13). Run id `stage4-regime-tswap`;
  manifest under `benchmarks/manifest-tswap/`, frozen with `--inspected-by` after
  the pool audit — identical to the already-inspected core pool — is reviewed.
- **Status: run 2026-07-23.** Human sign-off recorded in the frozen manifest's
  inspection note. Results in `docs/robustness_report.md` §9: every core
  conclusion survives the swap. The one incidental finding was a latent `ORACLE`
  defect (it hardcoded the curriculum schedule), now fixed.

## Not run, and why

- **§30.6 five-input replication — not feasible as a robustness arm.** The
  domain is `u16` throughout: `semantics.rs` defines the universe as the 65,536
  functions on four inputs and the frozen truth-table convention packs exactly
  16 assignment bits. `ExperimentConfig` validates `num_inputs` in `1..=5`, but
  nothing downstream honours a value other than 4, and the committed
  base-complexity tables enumerate the 4-input universe. A five-input
  replication is a domain port plus a new exact-complexity artifact, not a
  config sweep. §30.6 and `to-do.md` both mark it optional.
