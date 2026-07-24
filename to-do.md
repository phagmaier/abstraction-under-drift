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

## Phase 2 — Stage 1: manual leverage gate (§16) ☑

**Passed on 2026-07-20.** `aud leverage-gate --output docs/manual_leverage_gate.md`
uses disjoint pilot/held-out pools, froze `B=372542` in `configs/pilot.json`,
and recorded both positive-transfer and abstraction-debt passes. The release
projection is approximately 0.22 h under the conservative §17 formula; the hard per-library
ceiling is 1.0 s / 134,217,728 B. See `docs/manual_leverage_gate.md`.

**This is a real stop/go decision, not a formality.** It answers whether the
domain contains exploitable leverage at all, before any learning machinery is
built on top of it.

### 2.1 ☑ Manual libraries

- [x] Build `SearchLibrary` variants: base only; base+XOR; base+MUX; base+MAJ;
      base + 8 semantically distinct irrelevant operators; base + 16 irrelevant.
- [x] "Irrelevant" operators are plausible Boolean gates (NAND/NOR/XNOR,
      implication, inhibit, one-hot, and compound gates), not deliberate garbage.

### 2.2 ☑ Budget calibration (§5.6)

- [x] Use **separate pilot pools**, never the frozen evaluation manifests.
- [x] Choose `B` so `FLAT` solves ~60–85% of the middle bin (72.5%).
- [x] **Freeze `B` before generating final evaluation manifests** — `B=372542`
      is recorded in `configs/pilot.json` before any final manifest exists.

### 2.3 ☑ Evaluate and decide

- [x] Price each library once; evaluate on held-out P, S, T, MIX, RANDOM pools
      exactly matched by base complexity.
- [x] **Positive-transfer gate:** XOR materially helps P, MUX helps S, MAJ helps
      T, relative to FLAT, on ≥1 nontrivial bin.
- [x] **Debt gate:** ≥1 realistic irrelevant library produces measurable negative
      transfer or solve-rate loss somewhere.
- [ ] ☐ **If positive transfer fails:** stop. The search order, cost model, or
      generator isn't expressing the phenomenon. Do not proceed to mining.
- [ ] ☐ **If debt fails:** either narrow the claim to positive transfer, or
      change exactly one factor (larger N, tighter B, five inputs, operator
      cost/order) and rerun. Do not claim to test debt in a configuration where
      it cannot be induced on purpose.

### 2.4 ☑ Runtime projection (§17)

- [x] Median pricing time for libraries of size 0, 8, 16, 20 in a release build.
- [x] Project: `streams × policy-checkpoint library states × median pricing time
      + mining time` ≈ 0.22 h (target ≤12 wall-clock hours).
- [x] No escalation required.
- [x] Set the hard per-library resource ceiling: 1.0 s / 134,217,728 B.

---

## Phase 3 — Learning loop

### 3.1 ☑ Complete the §9.3 candidate filters

`mine.rs` enforces: arity bounds, all parameters used, positive net utility,
primitives never re-learned, concept-id dedup. The task-shaped checks now live
in `policies::CandidateFilter`, which consumes `MiningResult` plus base-expanded
per-task provenance rather than widening `MineConfig`:

- [x] occurrence in ≥3 distinct task solutions;
- [x] occurrence below the root in ≥2 distinct task solutions;
- [x] recursively expanded body ≥2 operator nodes;
- [x] recursively expanded body ≤20 operator nodes (configurable).
- [x] `CandidateFilter` is in the policy layer, so the miner remains
      corpus-shaped and unaware of task identities.
- [x] Thresholds are one reportable, hashed `ExperimentConfig::candidate_filter`
      value, structurally shared by every policy (rule 6).
- [x] Designed positive and negative cases cover every filter.

### 3.2 ☑ Dependency closure on filtering (§9.5)

- [x] `CandidateFilter::close_dependencies` inlines a removed prerequisite into
      each later dependent, retains the miner's commit order, and recomputes
      semantic concept + realization identity, exact utility, use count, and
      task-aware filters. A dependent that fails becomes removed in turn.
- [x] `SearchLibrary::validate` runs before direct and cached pricing. No
      dangling definitions are priced.

### 3.3 ☑ Realization IDs (§9.4)

Concept IDs exist (`compute_concept_id`). Realization IDs are now the hash of
the normalized definition AST over base primitives and referenced concept IDs.

- [x] `Abstraction::new` computes and stores `realization_id` beside `concept_id`.
- [x] Concept IDs remain semantic for deduplication; realization IDs preserve
      implementation/dependency lineage and stay outside the pricing hash.
- [x] Test: flat and hierarchical implementations of one concept share a
      concept ID and differ in realization ID.

### 3.4 ☐ Stage 2 — stationary automatic-learning gate (§16)

- [X] Run FLAT, ORACLE, and one bounded compression library on **stationary P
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

### 4.1 ☑ `src/runner.rs` — history and leakage prevention (§11)

Built before the policies, so policy implementations receive an interface that
makes leakage unrepresentable.

- [x] `TaskResult`: charged cost, solved flag, discovery rank, representative
      AST, abstractions used.
- [x] `History`: append-only, indexed by attempted-task position.
- [x] **Leakage prevention in the type system, not in review comments.** The
      handle a policy receives at checkpoint `c` cannot expose tasks at index
      `≥ c·K`, regime labels, or hidden programs.
- [x] Test: attempting to read beyond the checkpoint boundary fails loudly at
      runtime.

### 4.2 ☑ `src/policies.rs` — the `Policy` trait

- [x] `fn library_for_next_block(&mut self, history: &HistoryView, checkpoint: usize) -> Result<SearchLibrary, PolicyError>`
- [x] Every policy sees identical manifests, checkpoints, budgets, base DSL,
      miner config, and filters — one shared `PolicyContext` built by
      `PolicyContext::from_config`, which `build_policy` hands to all seven.
- [x] Checkpoint every **K=25 attempted** tasks, not 25 solved. `check_alignment`
      re-asserts the boundary on every call rather than trusting the runner.

### 4.3 ☑ The seven conditions

- [x] **FLAT** (§10.1) — never learns. Holds no context at all, so there is
      nothing it *could* tune; the runner's pricing cache prices the base DSL once.
- [x] **ORACLE** (§10.2) — handcrafted: P/P′→XOR, S→MUX, T→MAJ, MIX→all three.
      Uses forbidden regime knowledge by design; labelled a diagnostic, never a
      learner, in the type's own docs and in every output table.
- [x] **FROZEN-C** (§10.3) — rebuild at each checkpoint during the first P block;
      freeze permanently after task 100. The boundary is an *attempted-task*
      index, never a regime label, so rule 2 still holds.
- [x] **APPEND-C** (§10.4) — append ≤M=1 best new concept per checkpoint; never
      remove. Previous definitions seed the miner, so a new concept can nest on
      one already held and a semantic duplicate is never re-learned.
- [x] **HISTORY-C** (§10.5) — rebuild ≤N=8, dependency-closed, from all solved
      history. Stateless: a pure function of the visible history.
- [x] **WINDOW-C** (§10.6) — rebuild ≤N from the most recent W=100 attempted.
- [x] **REPLAY-C** (§10.7) — recent W=100 plus R=50 reservoir-sampled older
      solved tasks. Reservoir seed fixed per stream (`policies::reservoir_seed`);
      updated **only** from tasks that policy actually solved, exactly once each.

Shared pipeline: `rebuild` runs mine (§9.1) → `CandidateFilter::filter` (§9.3) →
`close_dependencies` (§9.5) → truncate to a **prefix** of the closure. The prefix
is load-bearing twice: the miner commits greedily, so a prefix is the
highest-net-utility set, and it only references earlier commits, so a prefix is
still dependency-closed. Selecting by utility across the whole closure could drop
a prerequisite and dangle a reference.

### 4.4 ☑ Policy unit tests (§15.6)

Each is a rule the experiment's validity rests on:

- [x] no task enters the library used to solve itself — two histories agreeing on
      a prefix give identical libraries, for all seven;
- [x] updates occur at identical attempted-task indices for every policy, and a
      misaligned view is a hard error rather than a quietly shifted corpus;
- [x] FROZEN-C never changes after task 100;
- [x] APPEND-C never deletes and adds ≤1 per checkpoint;
- [x] HISTORY-C never exceeds N and uses all solved history — paired against
      WINDOW-C on a history whose only recurring motif is older than W;
- [x] WINDOW-C never touches a task older than W;
- [x] REPLAY-C reservoir updates are deterministic and bounded, hold only solved
      tasks, and a repeated or skipped checkpoint fails loudly;
- [x] no policy reads regime labels or future manifest rows — structurally
      unrepresentable, since `HistoryView` yields only `TaskResult`.

### 4.5 ☑ Failure handling (§11)

- [x] On `MineError`, invalid candidate, or a library that blows the resource
      ceiling: **preserve the previous valid library and record a failure
      event.** Never silently substitute (rule 5). See `LibraryOutcome`.
- [x] A ceiling breach consumes the task budget for that block — it is a result,
      not an excluded row. `LibraryOutcome::NoLibrary` is that case.
- [x] Test: an induced mining failure produces a recorded event and an unchanged
      library; a breach at checkpoint 0 charges `B` for the whole block.

§11 ("preserve the prior valid library") and §17 ("consumes the task budget for
that block") read as if they conflict; they do not. §11 governs a failure that
*has* a valid predecessor — `Preserved`, the block runs normally on the old
library. §17 governs one that does not — `NoLibrary`, every task charged `B`.
Both agree the block stays in the results.

The ceiling itself is `RunnerConfig::resource_ceiling`, bounding *logical
candidate applications*, so a breach is as deterministic as the enumeration
order. It is deliberately **not** in `library_hash`: a ceiling changes only
whether an enumeration finishes, never its order. `PricingCache` therefore pins
the first ceiling it sees and errors on a mismatch rather than serving a table
priced under a different one.

### 4.6 ☑ Block execution and run output (§11, §14.4)

- [x] Price the current library once per block; look up each task's rank; charge
      `rank` if ≤B else `B` — `run_stream`.
- [x] The new library activates only for the **next** block.
- [x] `runs/<run_id>/`: `config.json`, `manifest.json`, `task_metrics.jsonl`,
      `library_events.jsonl`, `abstractions.jsonl`, `pricing_index.json`,
      `logs/`. An existing run directory is never overwritten.
- [x] Every row carries `run_id`, `stream_id`, `policy`, `checkpoint`, config
      hash, code commit (`schemas::git_commit_hash`), manifest hash — stamped in
      one place (`RunProvenance::stamp`) so a new row type cannot omit one.
- [x] Reuse `PricingCache` across policies/streams for identical library configs
      — a pure optimization that must not change any recorded number.

`regime`, `complexity_bin`, and `base_mincost` are copied from the manifest into
`task_metrics.jsonl`, where §12.2's solve-rate breakdown needs them. The flow is
one-way — out of the manifest, into results — and never reaches a policy, so
rule 2 holds while the analysis can still slice by regime.

### 4.7 ☑ End-to-end pilot (§16 Stage 3 prep)

- [x] One stream, reduced config, all seven policies — `aud run --streams 1
      --tasks 500`. Full 7-policy stream runs in **24.5 s**.
- [x] Manually inspect every artifact type — all seven present and read; see
      `docs/pilot_report.md` §7.
- [x] Verify comparability: identical task order and checkpoint indices across
      policies, and the provenance quadruple on every row.

Entry point is the **CLI**, not an example: `aud manifest` (pool → audit →
inspection gate → frozen manifest) and `aud run` (streams × policies →
`runs/<run_id>/`). Chosen over `examples/` so the pilot exercises the same code
path Stage 3 will, rather than validating something that then goes unused.

**The pilot found a real problem — read `docs/pilot_report.md` before Stage 3.**
Under the frozen defaults (`N=8`, `min_expanded_operator_nodes=2`) *every*
learned policy loses to FLAT (234–287 vs 288 solved), while ORACLE wins
decisively (404). The miner is not at fault: it mines XOR with the same concept
id ORACLE uses. It also mines 2-node NAND/NOR, which compress the corpus and
widen the branching factor — §12.7's compression-vs-leverage tension as a
first-order effect. Excluding trivial abstractions and shrinking `N` flips the
sign (`N=3, min=4`: FROZEN-C 352, HISTORY-C/REPLAY-C 338).

- [x] Configs updated to the pilot's recommendation: `N=3`, `min_nodes=4`,
      `num_tasks=500`, `budget=372542` (the frozen Stage 1 value — `core.json`
      and `robustness.json` had drifted to 100000). Rationale lives in each
      `description`, which is hashed into the config hash, and `schemas::tests`
      asserts all four so a change must be deliberate.
- [ ] **Freeze `N` and `min_expanded_operator_nodes` in the preregistration
      before Stage 3** (6.1). They were chosen by inspecting pilot outcomes,
      which §16 permits at this stage and rule 7 does not forbid — but only if
      the choice is frozen *now* rather than revisited after core results. The
      configs carry them; the preregistration does not yet.
- [x] Re-run on ≥3 streams — **done**. Surviving: ORACLE ≫ FLAT (+116..131 on
      every stream); APPEND-C < FLAT on all six runs; at `N=3, min=4` all four
      rebuild policies beat FLAT on every stream; `N=3` beats `N=8` everywhere.
      **Not** surviving: the ranking among FROZEN/HISTORY/WINDOW/REPLAY —
      WINDOW-C alone spans 286–342, wider than most gaps between policies — and
      REPLAY-C vs WINDOW-C, which is one of the five primary contrasts. Twelve
      streams is a floor, not a formality.
- [x] Investigate why MAJ is never mined — **done, `examples/motif_probe.rs`**.
      It is *not* a miner blind spot. The planted motifs are nearly absent from
      the solved corpus syntactically (MAJ and MUX: 0 occurrences in every
      regime) because the enumerator returns the cheapest program for a truth
      table, not the generator's. But MAJ *is* reachable semantically, at greedy
      rank 4 in T — via a **recursive** realization built on an earlier concept,
      a §12.8 event appearing spontaneously. What blocks it is the three 2-node
      concepts ranked above it. The two pilot findings are one finding.
- [ ] MUX was never reached semantically in *any* regime, including S, unlike
      MAJ. Determine whether that is the same cheap-realization effect or
      something worse.
- [ ] Resolve `PolicyContext::overmine_factor`, currently 1 (no change). Mining
      deeper than `N` before the §9.3 filter *sounds* strictly better and
      measured worse at `N=3` (−57 solved, and it collapsed four policies onto
      identical libraries). Needs multi-stream evidence, not another single
      stream.
- [ ] Reconsider the `N=16` robustness arm: larger libraries look monotonically
      worse, so it may be probing a region already known to fail.

## Phase 5 — Metrics and statistics (§12, §13)

### 5.1 ☑ `src/metrics.rs`

- [x] Charged cost `C*` (§12.1) — rank if solved by B, else B. This is work
      actually consumed, **not** an estimate of an unsolved target's true rank.
      `validate_charged_costs` re-derives every recorded cost from the rule.
- [x] Solve rate by policy × regime × exact base-complexity bin, plus paired
      outcomes vs FLAT (§12.2). `RunIndex` refuses to pair conditions whose task
      sequences disagree, so a mispaired comparison is an error, not a number.
- [x] Transfer gain `G = log(C*_FLAT + 1) − log(C*_p + 1)` (§12.3). Report the
      both-solved subset separately so budget censoring stays visible.
      `GainReport` carries both plus the one-sided-censored count.
- [x] Cumulative regret (§12.4) — the full per-task series, totals, and by regime.
- [x] Adaptation metrics (§12.5): initial shift penalty, steady state, recovery
      time, adaptation cost. Label steady-state as offline-only — it uses future
      observations and is not a signal available to the policy. The field is
      named `steady_state_offline` so the warning reaches every call site.
- [x] Library dynamics (§12.6): active count, concept + realization IDs, Jaccard
      turnover, creation/death/reappearance, lifetime, arity, expanded size,
      dependency depth, promotion score, use count, search weight.
- [x] Meta-cost (§12.9): mining time and peak memory per checkpoint; candidates
      proposed/shortlisted/exactly scored; pricing call count and time; total
      runtime. **A policy needing enormous meta-search is not "computationally
      superior" without this disclosed.**

Instrumentation this required, landed with it: `mine::IterationStats` counts
candidates per iteration; the rebuild pipeline attaches those counts and each
concept's post-closure promotion utility to the selected library's *lineage*
metadata (excluded from the pricing hash, so no price or rank moves); and the
runner records `AbstractionRecord::{dependency_depth, descendants,
search_weight, promotion_net_utility, promotion_corpus_uses}` plus a new
`checkpoint_costs.jsonl`. A promotion score is attributed only to the block in
which the concept became active — a frozen or re-selected library hands back the
same metadata every block, and recording it each time would turn one promotion
into twenty. `cargo run --release --example metrics_probe` prints every §12
table from a real short run.

**Exercised on a 12-stream run** (`docs/full_run_report.md`, run id
`phase5-full-12s`): 12 streams x 7 policies x 500 tasks in 172 s, zero library
failures in 1,680 checkpoints. It surfaced three things the pilot could not —
the T collapse survives the `N=3` fix and is systematic (10 of 12 streams for
every learned policy), library size predicts damage monotonically, and stream 7
mined nothing at all for three policies across 20 checkpoints. Read that report
before Phase 6.

### 5.2 ✅ `src/stats.rs`

- [x] **The stream is the unit of replication.** Aggregate per stream first.
      Never treat 6,000 tasks as 6,000 independent samples. `PairedDifference`
      makes the one-scalar-per-stream reduction explicit; every estimator
      resamples streams, never tasks.
- [x] Percentile bootstrap over streams resampled with replacement (seeded via
      the `bootstrap` RNG stream). `bootstrap_rng`, `bootstrap_statistic`,
      `bootstrap_mean`/`bootstrap_median`, `paired_difference_ci`, and the five
      §13.2 contrast builders (`cumulative_charged_cost_contrast`,
      `regime_charged_cost_contrast`, `initial_shift_cost_contrast`,
      `solve_rate_difference_ci`, `best_learned_policy_by_cost`).
- [x] Hierarchical bootstrap for regime×bin plots: resample streams, retain each
      resampled stream's complete task sequence. `hierarchical_ci` +
      `solve_rate_bands` / `charged_cost_bands`.
- [x] Paired solve-rate differences / McNemar-style summaries; stream-level
      intervals stay primary. `solve_rate_difference_ci` is primary;
      `mcnemar_summary` is the pooled descriptive secondary.
- [x] Spearman rank correlation for §12.7. `spearman` (average-rank tie
      handling) + `spearman_stream_bootstrap` (grouped by stream, §27.5).
      `LeverageObservation` is the typed input; the forward-leverage measurement
      itself is Stage 5 wiring.
- [x] Holm correction if formal tests are reported across the primary contrasts —
      but effect sizes and intervals lead the write-up, not p-values.
      `holm_correction`, kept explicitly secondary in the docstrings.
- [x] Exercised on real runner output: `cargo run --release --example stats_probe`
      computes every §13.2 contrast, the regime×bin hierarchical bands, the
      McNemar summary, and the §5.3 blackout report from a real short run —
      deterministic under the master seed, the statistics counterpart of
      `metrics_probe`.

---

### 5.3 ✅ Root-cause the stream-7 mining blackout

`docs/full_run_report.md` §4: on stream 7 FROZEN-C, APPEND-C, and HISTORY-C ran
all 20 checkpoints with an empty library and scored identically to FLAT. Not an
error — zero recorded failures, and FLAT solves 289/500 on that stream, the most
of any. **A replicate that silently contributes an exact zero to every contrast
is worth 8% of the evidence at n=12, and the core run will lose them the same
way unless this is understood.**

Diagnosis written up in `docs/stream7_blackout.md`; reproduce with
`cargo run --release --example blackout_probe`.

- [x] Test the §4 hypothesis — **confirmed, and sharper.** The greedy miner
      commits the single highest-utility candidate per iteration; small general
      patterns rank first and `min_expanded_operator_nodes=4` rejects them. With
      `overmine_factor=1` the miner commits only `N=3`, and the admissible motif
      sits *below* the trivial patterns in greedy rank. At checkpoint 12 the
      first admissible concept is at greedy rank **7** in the 176-program history
      corpus but rank **3** in the 57-program window corpus — so HISTORY-C misses
      it and WINDOW-C does not. Corpus size is the mechanism. The stream that
      solves the most (289/500) has the most diverse corpus, which crowds the
      greedy top and buries admissible motifs deepest.
- [x] Decide whether an empty library across a whole stream should be a
      recorded *condition* — **yes.** `metrics::LibraryParticipation` +
      `is_silent_blackout()` + `mining_blackouts()` record it, keyed off
      `Policy::is_learner`, distinguishing it from FLAT (empty by design) and
      from a recorded §11/§17 failure (already in `MetaCost::library_failures`).
- [x] Fix before freezing, not after — **deferred to §6.1 deliberately.** The fix
      (raise `overmine_factor`, or lower `min_expanded_operator_nodes`) is a real
      tradeoff, not a free win: deeper mining collapsed four policies onto
      identical libraries in the pilot (`pilot_report.md` §6). This task made the
      failure visible and recorded the tradeoff; it changed no parameter. The
      knob must be frozen in `docs/preregistration.md` before Stage 3.

---

## Phase 6 — Freeze, run, analyze

### 6.1 ☑ Freeze the contract (§13.2)

- [x] Freeze the five primary contrasts **before looking at any final result**:
      HISTORY-C vs APPEND-C (cumulative cost); REPLAY-C vs WINDOW-C (cost in P′);
      APPEND-C vs FLAT (10-task penalty after S and T shifts); best learned vs
      FLAT (solve rate + cumulative cost); Spearman(promotion utility,
      next-block leverage). Frozen in preregistration source commit `7637b1a`.
- [x] Freeze domain, learning parameters, benchmark choices, statistical design.
- [x] Write `docs/preregistration.md`. **Before Stage 3, not after.**
- [x] Persist every seed in the run manifest. Run schema 1.1 uses a purpose-keyed
      hexadecimal seed map (537 entries in the core run).

### 6.2 ☑ Stage 3 — core run (§16)

- [x] Final dry run on one stream, plus a deterministic rerun comparison.
- [x] All 7 policies × 12 streams. `N=8, K=25, W=100, R=50, M=1`, frozen primary
      cost model. Run id `stage3-core-12s`; 290.1 s.
- [x] Monitor without modifying design. The process-wide high-water-memory
      instrumentation limitation is recorded, not fixed mid-run.
- [x] Validate outputs: 42,000 task rows, 1,680 complete checkpoint transitions,
      zero failures, aligned manifests, representative semantics, dependency
      closure, provenance, seeds, and dry/core hashes all passed. See
      `docs/core_run_report.md`.

### 6.3 ☑ Required outputs (§18)

- [x] Primary multi-panel figure: rolling median gain vs FLAT; cumulative regret;
      library size/turnover; REPLAY-C concept timeline. P/S/T/P′/MIX boundaries
      marked, stream-level uncertainty bands. Five panels rather than four —
      size and turnover are separated because a unitless Jaccard ratio overlaid
      on a concept count makes both harder to read.
- [x] Policy comparison table (§18.2). Six tables in one document, plus a
      machine-readable `policy_comparison.json`. `ORACLE` carries the
      *(diagnostic)* label in every row and legend it appears in.
- [x] Compression-vs-leverage scatter (§18.3). Coloured by motif regime at
      creation, shaped by arity, labelled only at the extremes.
- [x] Recursive-reuse DAG (§18.4). 427 of 493 promotions validate under §12.8's
      first three conditions, so the DAG is drawn; the zero path is implemented
      and tested (`zero_validated_events_are_reported_as_zero`) rather than
      assumed unreachable.
- [x] All figures regenerate from saved results without rerunning synthesis.
      `aud analyze --run <dir>` reloads `runs/<id>/` into `StreamOutcome`s and
      hands them to the same `metrics`/`stats` code the run used. Two successive
      redraws are byte-identical.
- [x] SVG output hand-rolled, following `mincost::write_histogram`. No plotting
      crate; `src/figures.rs` owns one `Panel` abstraction and a `write!` body.

### 6.4 ◐ Stage 5 — compression vs leverage (§12.7)

Everything except leave-one-out is done and lives in `analysis/leverage.json`.
**Contrast 5 is estimated: ρ = −0.300, [−0.377, −0.228] — the preregistered
direction is reversed.** See `docs/required_outputs.md`.

- [x] Price `base` vs `base + concept` for every promoted concept. 41 distinct
      concepts, 493 promotions, ~17 s. Nested concepts are flattened to base and
      their concept id re-derived, which proves the flattened operator is the
      same operator rather than assuming it.
- [x] Leverage on: its mining corpus; same-regime holdout; next 25 chronological
      tasks; each later regime. The corpus group is measured as the solved tasks
      the condition had *available* before the promoting checkpoint — §12.7's own
      word, and the only definition the saved rows support, since a policy's
      window or RNG reservoir is internal state. It is reported beside the
      forward measures and **never** counted as held-out utility.
- [ ] Leave-one-out marginal leverage for a small **preregistered** sample.
      The sample was never declared, and declaring one now — with ρ already
      known to be negative — would be post-hoc. If run, it must be labelled
      exploratory. This is a decision, not a task.
- [x] Spearman correlation + scatter with intervals.

### 6.5 ☑ Validated recursive-abstraction events (§12.8)

- [x] Count only if: mined from ≥3 earlier solutions; used outside its mining
      corpus; positive measured leverage on ≥1 held-out group; optionally a
      dependency of a later abstraction meeting 1–3. 427 of 493 promotions
      validate; 131 are also a dependency of another validated event. Condition
      1 is satisfied by the run-wide filter (`min_distinct_task_solutions = 3`)
      rather than per-candidate evidence, and `analysis/recursive_reuse.md` says
      so; a run with a lower threshold is reported as *unverifiable*, not
      counted anyway.
- [x] Report raw promotions separately. Dependency depth without held-out utility
      is not evidence of hierarchy. Each condition is also reported alone, so
      "427 of 493" cannot hide which condition did the work, and in-sample
      corpus leverage is printed beside the forward measure without ever
      counting towards condition 3.

### 6.6 ☑ Write the core result before any extension (§19)

**Written: `docs/core_result.md`.** Four preregistered contrasts supported, two
reversed (contrast 2, replay in P′; contrast 5, ρ = −0.300), one null (3-S).

- [x] Report the preregistered comparisons, including negative results, at the
      scale the experiment supports. All five contrast families are in §2, with
      the reversals and the null stated in the same table and the same tone as
      the supported ones. §8 separates primary / secondary / exploratory /
      implementation / speculative / non-claims, and §9 names what is not
      measured.
- [x] Use §19's interpretation table honestly — "no learned policy beats FLAT" is
      a valid finding, not a cue to add mechanisms until something wins. §7 marks
      every §19 row against the run rather than selecting from them: four
      contradicted, one does not apply, and the central negative finding is that
      every learned policy loses to FLAT in T (+3.9M to +7.3M per stream) while
      ORACLE gains 7.4M there. §8.3 records the exploratory motif check behind
      it — XOR recovered in 12/12 streams, MUX in 6/12 but never during S, MAJ
      in 0/12.
- [x] No mechanism was added. Stage 4 is unblocked and `N=16` is the first arm,
      per preregistration §13.

---

## Phase 7 ☑ Robustness (§16 Stage 4)

One factor at a time around the frozen primary config. **No Cartesian product.**

**Eleven arms now valid**: the ten declared in `docs/robustness_plan.md` (`N`,
three λ once-void-now-wired, `K`×2, `W`×2, `R`×2) plus the §30.3 regime-order arm
added after a human sign-off. Results in `docs/robustness_report.md`. Zero
failures and zero mining blackouts in every arm. The `T` collapse is robust to
`N`/`K`/`W`/`R` and to the regime swap (40 of 40 cells) but softens under λ and
dissolves at λ = 1; contrasts 1/4/5 robust; contrast 2 **not** robust.
       Five-input (§30.6) is a separately versioned sparse-ledger extension and
       is **done**: it ran its own pilot bin decision, cleared a human inspection
       gate (recorded human sign-off 2026-07-23), and ran `WINDOW-C` vs `FLAT`;
       it is reported on its own in `docs/five_input_extension_result.md` and
       never enters the four-input analysis.

- [x] `N=16` — run `stage4-n16`. `HISTORY-C` becomes the best learned policy
      (58.33% → 60.28%); core conclusions survive. **Caveat recorded before the
      arm was read:** `AppendC` uses `library_bound` as the *miner iteration
      count*, not as a bound, so the arm asks two questions at once.
- [x] Macro weight sensitivity λ ∈ {0.25, 0.5, 1.0} (§5.2). **DONE — λ is now
      wired as a single cost model.** Was blocked: `ast::abstraction_weight`
      implemented the §5.2 formula but had no callers, so all three arms came out
      byte-identical to core (void; preserved under
      `runs/stage4-lambda*-void-prewiring/`). Now `w_A(λ)` reaches the greedy-MDL
      objective (`mine::rescore_and_rewrite` scores compression under the weighted
      `C`) **and** every priced library (`policies::build_library`,
      `close_dependencies`, ORACLE, `analysis::single_concept_library`,
      `leverage::make_library`) via `ast::learned_operator_lambda`. The enumerator
      was already weight-aware. λ = 0 reproduces `stage3-core-12s` byte-for-byte
      (regression test `mine::lambda_zero_prices_a_mined_operator_at_one` + the
      whole λ = 0 suite; a full 12-stream λ = 0 rerun matched all 42,000 rows).
      Result (`docs/robustness_report.md` §8): pricing macros less generously
      makes the learners **better**, best-vs-FLAT rising +3.53 pp → +13.57 pp at
      λ = 1, while ORACLE degrades — the vocabulary-pollution mechanism the core
      named. The `T` collapse dissolves by λ = 1 (§3); contrasts 1/4/5 robust;
      contrast 2 null in all three arms.
- [x] Alternative regime order (reported separately, never merged into the main
      estimate). **DONE** after a recorded human sign-off (2026-07-23). Was blocked
      on that decision plus a code change: `BenchmarkConfig::regime_order` now makes
      the curriculum order configurable (`aud manifest --regime-order`; omitted from
      the hash at the default, so the frozen core manifest and every other arm are
      byte-unchanged), preregistered in `docs/robustness_plan.md`, and frozen with
      `--inspected-by` after the pool audit — identical to the core pool
      (`06bf7931…`) — was reviewed. One arm: **`P,T,S,P′,MIX`** (S/T swapped), run
      `stage4-regime-tswap`. Only the block layout moves; the S/T blocks are the
      *same tasks* relocated. **Every core conclusion survives** (§9 of the report):
      contrasts 1/3-T/4 robust, 3-S null, 2 significant, ρ=−0.255, T collapse 5/5.
      Exposed and fixed a latent defect — `ORACLE` hardcoded the curriculum
      schedule; it now reads the manifest order (`PolicyContext::regime_schedule`),
      a no-op for curriculum manifests.
- [x] `K ∈ {10, 50}` — runs `stage4-k10`, `stage4-k50`. **`K=10` is the best arm
      in Stage 4** (63.85% solve, −20,687,868 vs FLAT, +6.85 pp) at ~3× the
      selection meta-cost. `K=50` is the only arm that breaks findings: ρ goes
      null (+0.011) and contrast 3-S reverses significantly (−474,413).
- [x] Alternate window/replay sizes — runs `stage4-w50`, `stage4-w200`,
      `stage4-r25`, `stage4-r100`. W and R values declared in the plan before
      running (one halving, one doubling each). `W=50` nearly matches `K=10`;
      **`R=100` makes `REPLAY-C` the best learned policy and collapses contrast
      2's penalty to +289,723, interval including zero.**
- [x] Optional five-input headline extension. **COMPLETED AS A SEPARATE
        EXTENSION** — `aud five-input` has independent `u32` semantics and a
        target-specific sparse exact ledger rather than misusing the frozen
        four-input `u16` artifact. The pilot selected bins `3-4`, `5-6`, and
        `7-8`; the separately inspected 12-stream manifest ran only `WINDOW-C`
        versus `FLAT`. The result is extension-only and never enters the
        primary-run analysis; see `docs/five_input_extension_result.md`.

---

## Phase 8 — Optional extensions

Only after the core result is written.

- [ ] **REPLAY-L** (§16 Stage 6) — leverage-selected policy. Gate on pricing
      speed first: Q≤24 candidates, ≤2N extra local-swap pricings, all pricing
      calls recorded as meta-cost. Never use future tasks or regime labels.
      Do **not** implement the unrestricted `N × candidates × checkpoints` greedy
      scheme unless pricing is demonstrably fast enough.
- [x] Reproducibility bundle (§18.5): source, pinned deps, frozen configs and
      manifests, enumeration contract, seeds, hashes, result tables, figure
      scripts, preregistration. **Done** — manifest and regeneration procedure in
      `docs/reproducibility_bundle.md`; assemble with `scripts/make_repro_bundle.sh`
      (bundles the git-tracked frozen inputs + a SHA256SUMS; the large
      deterministic `runs/` and core manifest are excluded and rebuilt from the
      recorded hashes/commands).

---

## Deferred / explicitly not doing

- ☒ Rewriting the enumerator in Rust — done; the whole system is Rust (§14).
- ☒ Keeping the Python implementation working — `src/aud/` is a conformance
      archive. Not built, not tested, not imported. Its only job is justifying
      the frozen values in `tests/python_parity.rs`.
- ☒ Stitch integration — replaced by `src/mine.rs` (§1, §9).
- ☒ Adding `serde`, `rand`, or a plotting crate (§14.1).
- ☐ Neural guidance, richer DSLs — not until the core experiment is complete.
