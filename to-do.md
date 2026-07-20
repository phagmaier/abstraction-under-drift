# Abstraction Under Drift — To-Do

Ordered implementation plan for the Rust crate. Section references (§) are to
`Abstraction Under Drift.md`.

**Ground rules that apply to every item below:**

- `cargo test`, `cargo clippy -- -D warnings`, and `cargo fmt --check` stay green
  at every step. Nothing gets committed red.
- Dependencies stay at `sha2` + `thiserror`. If a step seems to need a third
  crate, that is a signal to re-read §14.1, not to add it.
- `BTreeMap`/`BTreeSet` on any path feeding ordering, hashing, or output.
  `HashMap` only where iteration order provably cannot escape.
- `tests/python_parity.rs` must never be "updated to match" — a diff there means
  something drifted.
- New modules get a `//!` header explaining *why*, matching the density already
  set by `mine.rs` and `enumerator.rs`.

Legend: ☐ not started · ◐ partial · ☑ done

---

## Phase 0 — Unblock the repo

Small, mechanical, and everything downstream depends on it. Should be a day or
two, not a week.

### 0.1 ☐ Build a real CLI

`main.rs` currently prints `assignment_for_index(5)`. `mincost::run_cli` and
`mincost::CliOptions` are fully implemented and unit-tested but **unreachable** —
no caller anywhere in `src`, `tests`, or `examples`.

- [ ] Decide the shape: one `aud` binary with subcommands is preferable to N
      binaries — it keeps `RunRecord` provenance stamping in one place.
- [ ] Write a minimal hand-rolled arg dispatcher in `main.rs` (`std::env::args`,
      match on `argv[1]`). `CliOptions::parse` already models the style to copy;
      no `clap`.
- [ ] Wire subcommand `mincost` → `mincost::run_cli`, forwarding remaining args
      to `CliOptions::parse`, printing `mincost::USAGE` on error.
- [ ] Reserve subcommand names now so later phases slot in without a redesign:
      `mincost`, `taskgen`, `manifest`, `price`, `mine`, `run`, `analyze`.
- [ ] Exit codes: `0` success, `2` usage error, `1` everything else. Errors go to
      stderr via the `thiserror` `Display`.

**Accept:** `cargo run -- mincost --help` prints usage; `cargo run -- badcmd`
exits 2.

### 0.2 ☐ Generate and freeze the base-complexity artifacts (§7)

`mincost.rs` is complete but has never been *run* in this repo, so
`benchmarks/base_complexity/` does not exist. This table feeds difficulty
stratification, regime matching, the RANDOM control, and every audit — nothing
in Phase 1+ can start without it.

- [ ] `cargo run --release -- mincost --verify-repeat --sample-size 5`.
      **Release build is mandatory** — the full 65,536-function enumeration is
      roughly an order of magnitude slower in debug.
- [ ] Confirm all 65,536 truth tables are reached (`require_complete_base_result`
      should pass; if it doesn't, stop and profile — do not weaken the claim).
- [ ] Confirm the repeated-generation content hash matches across both runs.
- [ ] Confirm the three artifacts are written and `0o444`:
      `base_complexity.json`, `base_complexity_audit.json`,
      `base_mincost_histogram.svg`.
- [ ] Record wall-clock time and peak memory — this is the first real datapoint
      for the §17 runtime projection.
- [ ] Commit `base_complexity.json` and the audit. Note in the commit message
      the code commit hash they were generated from.
- [ ] Eyeball the histogram: the cost distribution shape decides the bins in 2.1.

**Accept:** `load_base_complexity_artifact` round-trips the committed file and
`verify_base_complexity_tables` passes.

### 0.3 ☐ Seeded deterministic RNG (`src/rng.rs`)

**Nothing in the crate can currently generate a random number.** Task sampling,
the RANDOM control, REPLAY-C's reservoir, and the analysis bootstrap all need
one, and all four must be reproducible from a persisted seed. `rand` is a
dependency we are not taking.

- [ ] Implement SplitMix64 (seeding) + xoshiro256\*\* (streaming) — ~40 lines,
      public-domain reference algorithms, no crate needed.
- [ ] API: `Rng::from_seed(u64)`, `next_u64`, `next_below(n) -> u64` using
      rejection sampling (**not** modulo — modulo bias in task sampling is a
      silent benchmark defect), `shuffle(&mut [T])`, `choose`.
- [ ] Independent named streams so one subsystem's draws never shift another's:
      derive per-purpose seeds as `splitmix64(master_seed ^ hash(purpose))`.
      Purposes: `benchmark_generation`, `task_sampling`, `reservoir`, `bootstrap`
      (§13.4 — note the "miner nondeterminism" seed is gone; the miner is
      deterministic).
- [ ] Tests: a fixed seed reproduces a fixed sequence (freeze the first 8 values
      as constants); `next_below` is uniform over a large sample; two named
      streams from one master seed are uncorrelated and stable.

**Accept:** two runs from the same master seed produce byte-identical output
everywhere the RNG is used.

### 0.4 ☐ Port the reference docs

Not in this repo; still at `~/Code/abstraction-under-drift/docs/`.

- [ ] Copy `docs/implementation_checklist.md` — its numbered sections are what
      the spec cross-references. Update its Python-flavored items to match the
      Rust reality as you go, or mark them superseded by this file.
- [ ] Copy `docs/experiment_contract.md`. **Verify each frozen convention still
      holds in the Rust code** before trusting it: truth-table encoding, operator
      interface, operator truth-table convention, concept identity, operator
      order, pricing hash. Anything that drifted in the port must be caught here,
      not in Stage 3.
- [ ] Copy `docs/preregistration.md` as a skeleton (it gets filled in at 6.1).
- [ ] `docs/specification.md` is superseded by `Abstraction Under Drift.md` —
      diff them and salvage anything the spec lost, then don't copy it.
- [ ] Add a `README.md` and `LICENSE` (the old repo has one).

### 0.5 ☐ Config format decision (§14.1)

- [ ] Configs are **JSON**, not YAML — `schemas::parse_json` already exists and a
      YAML parser is a third dependency.
- [ ] Port `configs/{pilot,core,robustness}.yaml` → `.json`.
- [ ] **`ExperimentConfig` is stale.** Its `policies` field holds the old names
      (`primitive`, `frozen`, `accumulate`, `reselect`, `recent_window`,
      `recent_replay`); the spec's names are `FLAT`, `ORACLE`, `FROZEN-C`,
      `APPEND-C`, `HISTORY-C`, `WINDOW-C`, `REPLAY-C`. Reconcile now, before
      anything reads a config.
- [ ] Add the fields §10/§11 actually need and `ExperimentConfig` lacks: `budget`
      (B), `checkpoint_size` (K=25), `library_bound` (N=8), `window` (W=100),
      `replay_reservoir` (R=50), `append_per_checkpoint` (M=1), `num_streams`,
      `cost_model_lambda`.
- [ ] Extend `validate()` to bound every new field; extend `to_config_value()` so
      the config hash covers them (a field outside the hash is a reproducibility
      hole).
- [ ] Test: a config round-trips JSON → struct → `ConfigValue` → JSON unchanged,
      and its hash is stable.

---

## Phase 1 — Benchmark construction (§8)

Everything here must be frozen before any policy code runs.

### 1.1 ☐ `src/taskgen.rs` — hidden generator ASTs (§8.2)

- [ ] Generator grammars biased toward internal motifs, emitting `Node` trees
      over the base DSL plus the motif operators used *internally only*.
- [ ] `P` parity-like: internal `XOR(u,v)` / nested parity.
- [ ] `S` selection-like: internal `MUX(s,a,b)`.
- [ ] `T` threshold-like: internal `MAJ(a,b,c)` / carry-like.
- [ ] `P′`: fresh draws from the `P` generator, **disjoint from the P block** —
      enforce disjointness by construction, not by filtering afterwards.
- [ ] `MIX`: at least two motif families in genuine composition (e.g. a MUX whose
      branches contain parity and majority structure).
- [ ] Every generator takes an `Rng` stream and is reproducible from its seed.

### 1.2 ☐ Generator constraints (§8.2)

Each is a rejection filter on a candidate target; all must hold:

- [ ] the named motif is **not** the root of the hidden program;
- [ ] bare XOR/MUX/MAJ, their input permutations, constants, and projections are
      excluded as targets;
- [ ] the target depends essentially on ≥3 of the 4 inputs (prefer all 4) —
      "essentially" = flipping that input changes the output for some assignment;
- [ ] duplicate truth tables removed;
- [ ] targets outside the selected base-complexity bins rejected.
- [ ] Test each filter against a hand-built positive and negative case.

### 1.3 ☐ Pool generation and audit (§8.2)

- [ ] Pools ≥10× the per-bin size one stream requires.
- [ ] Deduplicate by truth table across the whole pool.
- [ ] Audit report: per-regime, per-bin counts; motif-recurrence check; a sample
      for manual inspection.
- [ ] **Manually inspect a sample — but never hand-pick evaluation targets.**
      Record that the inspection happened.

### 1.4 ☐ Complexity bins (§8.4)

- [ ] Do **not** hard-code bins. Read the real distribution from the committed
      `base_complexity.json` (0.2) and choose three contiguous bins — easy,
      middle, hard — with adequate representation in *every* structured regime.
- [ ] Record final boundaries in the frozen manifest; they never change again.

### 1.5 ☐ RANDOM control (§8.3)

- [ ] Sample random truth tables matching each structured stream's exact
      `base_mincost` histogram, excluding that stream's targets and trivial
      functions.
- [ ] Document in the output that this is "unstructured by construction" only in
      the sampling sense — it does not prove a random Boolean function is
      incompressible.

### 1.6 ☐ `src/benchmark.rs` — frozen manifests (§8.6)

- [ ] Task record: `stream_id`, `task_index`, `target_truth_table`, `regime`,
      `base_mincost`, `complexity_bin`, `generator_seed`, `hidden_program_hash`.
- [ ] Main curriculum `P(100) → S(100) → T(100) → P′(100) → MIX(100)`; 500 tasks,
      20 checkpoints at K=25.
- [ ] Regime blocks equal in size and matched per complexity bin, at the exact
      cost-value level where pool size allows.
- [ ] ≥12 independent main-order streams (20 if runtime permits).
- [ ] **Hidden programs go in a separate audit file that the runner never
      opens.** Enforce this with module structure, not discipline: the runner's
      manifest type simply has no field for them.
- [ ] Manifest hash via `compute_benchmark_manifest_hash`; write read-only.
- [ ] Test: a manifest round-trips; hidden programs are absent from the runner's
      view; regenerating from the same seed is byte-identical.

**Gate:** manifests frozen and committed. After this point, changing them
invalidates results.

---

## Phase 2 — Stage 1: manual leverage gate (§16)

**This is a real stop/go decision, not a formality.** It answers whether the
domain contains exploitable leverage at all, before any learning machinery is
built on top of it.

### 2.1 ☐ Manual libraries

- [ ] Build `SearchLibrary` variants: base only; base+XOR; base+MUX; base+MAJ;
      base + 8 semantically distinct irrelevant operators; base + 16 irrelevant.
- [ ] "Irrelevant" operators must be *realistic* — plausible Boolean functions
      that simply don't match the planted motifs, not deliberate garbage.

### 2.2 ☐ Budget calibration (§5.6)

- [ ] Use **separate pilot pools**, never the frozen evaluation manifests.
- [ ] Choose `B` so `FLAT` solves ~60–85% of the middle bin.
- [ ] **Freeze `B` before generating final evaluation manifests** — if 1.6 is
      already frozen and B changes, regenerate.

### 2.3 ☐ Evaluate and decide

- [ ] Price each library once; evaluate on held-out P, S, T, MIX, RANDOM pools
      matched by base complexity.
- [ ] **Positive-transfer gate:** XOR materially helps P, MUX helps S, MAJ helps
      T, relative to FLAT, on ≥1 nontrivial bin.
- [ ] **Debt gate:** ≥1 realistic irrelevant library produces measurable negative
      transfer or solve-rate loss somewhere.
- [ ] ☐ **If positive transfer fails:** stop. The search order, cost model, or
      generator isn't expressing the phenomenon. Do not proceed to mining.
- [ ] ☐ **If debt fails:** either narrow the claim to positive transfer, or
      change exactly one factor (larger N, tighter B, five inputs, operator
      cost/order) and rerun. Do not claim to test debt in a configuration where
      it cannot be induced on purpose.

### 2.4 ☐ Runtime projection (§17)

- [ ] Median pricing time for libraries of size 0, 8, 16, 20. **Release build —
      a debug timing inflates the projection by roughly an order of magnitude
      and would trigger the §17 escalation ladder for a problem that isn't
      there.**
- [ ] Project: `streams × policy-checkpoint library states × median pricing time
      + mining time`. Target ≤12 wall-clock hours.
- [ ] If over: escalate per §17 (profile → `PricingCache` → lower
      `MineConfig::max_holes`/`shortlist` → optimize the enumerator with parity
      tests green → parallelize independent pricings only).
- [ ] Set the hard per-library resource ceiling from these measurements.

---

## Phase 3 — Learning loop

### 3.1 ◐ Complete the §9.3 candidate filters

`mine.rs` enforces: arity bounds, all parameters used, positive net utility,
primitives never re-learned, concept-id dedup. Missing, because they need
per-task corpus structure the miner cannot see:

- [ ] occurrence in ≥3 distinct task solutions;
- [ ] occurrence below the root in ≥2 distinct task solutions;
- [ ] recursively expanded body ≥2 operator nodes;
- [ ] recursively expanded body ≤20 operator nodes (configurable).
- [ ] Decide where these live. Recommended: a `CandidateFilter` in the policy
      layer that consumes `MiningResult` plus per-task provenance, rather than
      widening `MineConfig` — it keeps the miner corpus-shaped and unaware of
      tasks.
- [ ] Thresholds are config values and must be reported. **Identical for every
      policy** (rule 6).
- [ ] Test: designed positive and negative cases per filter.

### 3.2 ☐ Dependency closure on filtering (§9.5)

- [ ] When a filter removes an abstraction that a later one depends on, expand it
      inside the dependent, renormalize, and **revalidate score and identity** —
      the concept ID may change.
- [ ] `SearchLibrary::validate` is called before any library is priced. No
      dangling references, ever.

### 3.3 ☐ Realization IDs (§9.4)

Concept IDs exist (`compute_concept_id`). Realization IDs — hash of the
normalized definition AST over base primitives and referenced concept IDs — do
not.

- [ ] Implement; store alongside concept ID.
- [ ] Concept ID drives dedup/survival/death/reappearance; realization ID drives
      dependency-depth and lineage analysis. Do not conflate them.
- [ ] Test: two different hierarchical implementations of one concept share a
      concept ID and differ in realization ID.

### 3.4 ☐ Stage 2 — stationary automatic-learning gate (§16)

- [ ] Run FLAT, ORACLE, and one bounded compression library on **stationary P
      streams**.
- [ ] Accept: ≥1 valid abstraction mined from prior solutions; used on later
      held-out P tasks; improves median charged cost or solve rate vs FLAT; all
      rewrites semantically exact.
- [ ] The FLAT↔ORACLE gap diagnoses miner quality — record it.
- [ ] ☐ **If manual XOR helps but mined abstractions don't:** debug the
      solution-corpus syntax and the miner, not the policies. The planted motif
      may simply not recur in the synthesizer's actual representatives, and no
      policy change fixes that.

---

## Phase 4 — Policies and runner (§10, §11)

### 4.1 ☐ `src/runner.rs` — history and leakage prevention (§11)

Build this **before** the policies, so the policies are written against an
interface that already makes leakage unrepresentable.

- [ ] `TaskResult`: charged cost, solved flag, discovery rank, representative
      AST, abstractions used.
- [ ] `History`: append-only, indexed by attempted-task position.
- [ ] **Leakage prevention in the type system, not in review comments.** The
      handle a policy receives at checkpoint `c` must be incapable of exposing
      tasks at index > `c·K`, regime labels, or hidden programs. If a policy
      *can* read the future, someone eventually will.
- [ ] Test: attempting to read beyond the checkpoint boundary does not compile,
      or fails loudly at runtime.

### 4.2 ☐ `src/policies.rs` — the `Policy` trait

- [ ] `fn library_for_next_block(&mut self, history: &HistoryView, checkpoint: usize) -> Result<SearchLibrary, PolicyError>`
- [ ] Every policy sees identical manifests, checkpoints, budgets, base DSL,
      miner config, and filters.
- [ ] Checkpoint every **K=25 attempted** tasks, not 25 solved.

### 4.3 ☐ The seven conditions

- [ ] **FLAT** (§10.1) — never learns. Base DSL priced once.
- [ ] **ORACLE** (§10.2) — handcrafted: P/P′→XOR, S→MUX, T→MAJ, MIX→all three.
      Uses forbidden regime knowledge by design; label it a diagnostic, never a
      learner, in every output table.
- [ ] **FROZEN-C** (§10.3) — rebuild at each checkpoint during the first P block;
      freeze permanently after task 100.
- [ ] **APPEND-C** (§10.4) — append ≤M=1 best new concept per checkpoint; never
      remove. Max 20 learned concepts over 20 checkpoints.
- [ ] **HISTORY-C** (§10.5) — rebuild ≤N=8, dependency-closed, from all solved
      history.
- [ ] **WINDOW-C** (§10.6) — rebuild ≤N from the most recent W=100 attempted.
- [ ] **REPLAY-C** (§10.7) — recent W=100 plus R=50 reservoir-sampled older
      solved tasks. Reservoir seed fixed per stream; updated **only** from tasks
      that policy actually solved.

### 4.4 ☐ Policy unit tests (§15.6)

Each is a rule the experiment's validity rests on:

- [ ] no task enters the library used to solve itself;
- [ ] updates occur at identical attempted-task indices for every policy;
- [ ] FROZEN-C never changes after task 100;
- [ ] APPEND-C never deletes and adds ≤1 per checkpoint;
- [ ] HISTORY-C never exceeds N and uses all solved history;
- [ ] WINDOW-C never touches a task older than W;
- [ ] REPLAY-C reservoir updates are deterministic and bounded;
- [ ] no policy reads regime labels or future manifest rows.

### 4.5 ☐ Failure handling (§11)

- [ ] On `MineError`, invalid candidate, or a library that blows the resource
      ceiling: **preserve the previous valid library and record a failure
      event.** Never silently substitute (rule 5).
- [ ] A ceiling breach consumes the task budget for that block — it is a result,
      not an excluded row.
- [ ] Test: an induced mining failure produces a recorded event and an unchanged
      library.

### 4.6 ☐ Block execution and run output (§11, §14.4)

- [ ] Price the current library once per block; look up each task's rank; charge
      `rank` if ≤B else `B`.
- [ ] The new library activates only for the **next** block.
- [ ] `runs/<run_id>/`: `config.json`, `manifest.json`, `task_metrics.jsonl`,
      `library_events.jsonl`, `abstractions.jsonl`, `pricing_index.json`,
      `logs/`.
- [ ] Every row carries `run_id`, `stream_id`, `policy`, `checkpoint`, config
      hash, code commit (`schemas::git_commit_hash`), manifest hash.
- [ ] Reuse `PricingCache` across policies/streams for identical library configs
      — a pure optimization that must not change any recorded number.

### 4.7 ☐ End-to-end pilot (§16 Stage 3 prep)

- [ ] One stream, reduced config, all seven policies.
- [ ] Manually inspect every artifact type.
- [ ] Verify comparability: identical task order and checkpoint indices across
      policies.

---

## Phase 5 — Metrics and statistics (§12, §13)

### 5.1 ☐ `src/metrics.rs`

- [ ] Charged cost `C*` (§12.1) — rank if solved by B, else B. This is work
      actually consumed, **not** an estimate of an unsolved target's true rank.
- [ ] Solve rate by policy × regime × exact base-complexity bin, plus paired
      outcomes vs FLAT (§12.2).
- [ ] Transfer gain `G = log(C*_FLAT + 1) − log(C*_p + 1)` (§12.3). Report the
      both-solved subset separately so budget censoring stays visible.
- [ ] Cumulative regret (§12.4).
- [ ] Adaptation metrics (§12.5): initial shift penalty, steady state, recovery
      time, adaptation cost. Label steady-state as offline-only — it uses future
      observations and is not a signal available to the policy.
- [ ] Library dynamics (§12.6): active count, concept + realization IDs, Jaccard
      turnover, creation/death/reappearance, lifetime, arity, expanded size,
      dependency depth, promotion score, use count, search weight.
- [ ] Meta-cost (§12.9): mining time and peak memory per checkpoint; candidates
      proposed/shortlisted/exactly scored; pricing call count and time; total
      runtime. **A policy needing enormous meta-search is not "computationally
      superior" without this disclosed.**

### 5.2 ☐ `src/stats.rs`

- [ ] **The stream is the unit of replication.** Aggregate per stream first.
      Never treat 6,000 tasks as 6,000 independent samples.
- [ ] Percentile bootstrap over streams resampled with replacement (seeded via
      the `bootstrap` RNG stream).
- [ ] Hierarchical bootstrap for regime×bin plots: resample streams, retain each
      resampled stream's complete task sequence.
- [ ] Paired solve-rate differences / McNemar-style summaries; stream-level
      intervals stay primary.
- [ ] Spearman rank correlation for §12.7.
- [ ] Holm correction if formal tests are reported across the primary contrasts —
      but effect sizes and intervals lead the write-up, not p-values.

---

## Phase 6 — Freeze, run, analyze

### 6.1 ☐ Freeze the contract (§13.2)

- [ ] Freeze the five primary contrasts **before looking at any final result**:
      HISTORY-C vs APPEND-C (cumulative cost); REPLAY-C vs WINDOW-C (cost in P′);
      APPEND-C vs FLAT (10-task penalty after S and T shifts); best learned vs
      FLAT (solve rate + cumulative cost); Spearman(promotion utility,
      next-block leverage).
- [ ] Freeze domain, learning parameters, benchmark choices, statistical design.
- [ ] Write `docs/preregistration.md`. **Before Stage 3, not after.**
- [ ] Persist every seed in the run manifest.

### 6.2 ☐ Stage 3 — core run (§16)

- [ ] Final dry run on one stream.
- [ ] All 7 policies × ≥12 streams. `N=8, K=25, W=100, R=50, M=1`, frozen primary
      cost model.
- [ ] Monitor without modifying design. Anything that looks wrong gets recorded,
      not fixed mid-run.
- [ ] Validate outputs: row counts, no missing checkpoints, all hashes stable.

### 6.3 ☐ Required outputs (§18)

- [ ] Primary multi-panel figure: rolling median gain vs FLAT; cumulative regret;
      library size/turnover; REPLAY-C concept timeline. P/S/T/P′/MIX boundaries
      marked, stream-level uncertainty bands.
- [ ] Policy comparison table (§18.2).
- [ ] Compression-vs-leverage scatter (§18.3).
- [ ] Recursive-reuse DAG (§18.4) — **if zero validated events, report zero.** Do
      not substitute a graph of unvalidated nested macros.
- [ ] All figures regenerate from saved results without rerunning synthesis.
- [ ] SVG output hand-rolled, following `mincost::write_histogram`.

### 6.4 ☐ Stage 5 — compression vs leverage (§12.7)

- [ ] Price `base` vs `base + concept` for every promoted concept.
- [ ] Leverage on: its mining corpus; same-regime holdout; next 25 chronological
      tasks; each later regime.
- [ ] Leave-one-out marginal leverage for a small **preregistered** sample.
- [ ] Spearman correlation + scatter with intervals.

### 6.5 ☐ Validated recursive-abstraction events (§12.8)

- [ ] Count only if: mined from ≥3 earlier solutions; used outside its mining
      corpus; positive measured leverage on ≥1 held-out group; optionally a
      dependency of a later abstraction meeting 1–3.
- [ ] Report raw promotions separately. Dependency depth without held-out utility
      is not evidence of hierarchy.

### 6.6 ☐ Write the core result before any extension (§19)

- [ ] Report the preregistered comparisons, including negative results, at the
      scale the experiment supports.
- [ ] Use §19's interpretation table honestly — "no learned policy beats FLAT" is
      a valid finding, not a cue to add mechanisms until something wins.

---

## Phase 7 — Robustness (§16 Stage 4)

One factor at a time around the frozen primary config. **No Cartesian product.**

- [ ] `N=16`
- [ ] Macro weight sensitivity λ ∈ {0.25, 0.5, 1.0} (§5.2). `Operator::weight`
      and `abstraction_weight` already support this.
- [ ] Alternative regime orders (reported separately, never merged into the main
      estimate)
- [ ] `K ∈ {10, 50}`
- [ ] Alternate window/replay sizes
- [ ] Optional five-input replication of the headline contrast only

---

## Phase 8 — Optional extensions

Only after the core result is written.

- [ ] **REPLAY-L** (§16 Stage 6) — leverage-selected policy. Gate on pricing
      speed first: Q≤24 candidates, ≤2N extra local-swap pricings, all pricing
      calls recorded as meta-cost. Never use future tasks or regime labels.
      Do **not** implement the unrestricted `N × candidates × checkpoints` greedy
      scheme unless pricing is demonstrably fast enough.
- [ ] Reproducibility bundle (§18.5): source, pinned deps, frozen configs and
      manifests, enumeration contract, seeds, hashes, result tables, figure
      scripts, preregistration.

---

## Deferred / explicitly not doing

- ☒ Rewriting the enumerator in Rust — done; the whole system is Rust (§14).
- ☒ Keeping the Python implementation working — `src/aud/` is a conformance
      archive. Not built, not tested, not imported. Its only job is justifying
      the frozen values in `tests/python_parity.rs`.
- ☒ Stitch integration — replaced by `src/mine.rs` (§1, §9).
- ☒ Adding `serde`, `rand`, or a plotting crate (§14.1).
- ☐ Neural guidance, richer DSLs — not until the core experiment is complete.
