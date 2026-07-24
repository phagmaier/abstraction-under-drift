# Five-Input Sparse-Ledger Extension (§30.6)

This is an extension, not a Stage 3 rerun and not a robustness sweep. It is
versioned as `five-input-sparse-ledger-v1` in every pilot, manifest, audit, and
run artifact. It reports only the approved headline comparison: `WINDOW-C`
versus `FLAT`.

## Domain And Search

- A target is a `u32` truth table for `f: {0,1}^5 -> {0,1}`. Assignment bit `i`
  is `(x0, x1, x2, x3, x4)`, with `x0` the most significant index bit and `x4`
  the least. Thus `x0 = 0xFFFF0000` and `x4 = 0xAAAAAAAA`.
- The extension uses deterministic bottom-up enumeration, semantic
  deduplication, and operator symmetry pruning. Candidate rank includes the
  five variables and every retained/duplicate operator application considered
  before a target is first retained.
- `SparseLedger` records only requested targets and their first representative,
  rank, and language cost. It does not create a `2^32` table or consume any
  four-input base-complexity artifact.
- The native miner is reused through `mine_with_seed_in_domain(..., 5)`. Its
  rewrite check evaluates original and rewritten programs using the five-input
  `u32` semantics before an abstraction can be activated. `WINDOW-C` also uses
  the shared §9.3 candidate filter and dependency-closure repair before pricing
  any mined vocabulary.

## Protocol

1. Run a separate pilot and record its exact observed language-cost histogram:

   ```bash
   cargo run --release -- five-input pilot --output benchmarks/five-input/pilot.json \
     --seed 30060601 --samples 24 --budget 100000
   ```

2. Select three ranges from that pilot before producing evaluation tasks. The
   manifest command rejects a range with no observed pilot cost. These bins are
   supplied explicitly and never borrowed from
   `pool::SELECTED_COMPLEXITY_BINS` or a four-input manifest.

3. Create the new manifest only after inspection. The command refuses to write
   without both inspection fields and writes a separate audit containing hidden
   programs. Existing extension artifacts are never overwritten.

   ```bash
   cargo run --release -- five-input manifest \
     --pilot benchmarks/five-input/pilot.json \
     --output benchmarks/five-input/manifest \
     --bins 7-8,9-10,11-12 --streams 12 --tasks 100 \
     --inspected-by NAME --note "reviewed target and bin samples"
   ```

4. Run exactly the paired headline policies. A WINDOW-C update uses only solved
   representatives from prior blocks; the block it selects never enters the
   library that solves it.

   ```bash
   cargo run --release -- five-input run \
     --manifest benchmarks/five-input/manifest/five_input_manifest.json \
     --output runs/five-input-window-v-flat.json \
     --checkpoint 25 --window 100 --library-bound 8
   ```

## Limits

- There is no full-universe exact-complexity table: enumerating all `2^32`
  functions is intentionally out of scope. A target's reported rank and
  language cost are exact for the extension search order if it is reached by
  the declared budget; otherwise it is charged exactly that budget.
- The extension does not produce the frozen runner's JSONL schema, §18 figures,
  ORACLE, RANDOM controls, or the full seven-policy matrix. Its result must not
  be merged with the four-input core statistics.
- `ExperimentConfig` is four-input only. It now rejects `num_inputs = 5`, so a
   four-input `aud run` cannot silently claim a five-input provenance.

## Completed Extension

The prescribed pilot, manifest inspection, and paired 12-stream run completed
on 2026-07-23. `docs/five_input_extension_result.md` records the pilot
histogram, selected bins, artifact hashes, and extension-only paired result.
It is not pooled with the Stage 3 or Stage 4 analyses.
