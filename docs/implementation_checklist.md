# Abstraction Under Drift — Implementation Checklist

> [!abstract] Project Objective
> Build an exact Boolean program-synthesis experiment that measures how learned abstraction libraries affect future search effort under changing task distributions.
>
> The central comparison is between:
>
> - [ ] a fixed primitive language;
>
> - [ ] frozen learned abstractions;
>
> - [ ] append-only accumulation;
>
> - [ ] bounded full-history reselection;
>
> - [ ] recent-window learning;
>
> - [ ] recent-window plus replay.
>
>
> The core project is complete after the preregistered four-input Boolean experiment. Five-input tasks, richer DSLs, and leverage-selected policies are optional extensions.

---

> [!important] Port status — read this first
> This checklist was written for the Python implementation. **The system is now
> a single Rust crate** (`Abstraction Under Drift.md` §14), and the Python code
> at `src/aud/` in the old repository is a conformance archive only. The
> scientific content of every section is unchanged; the tooling references are
> not. Read it with these substitutions:
>
> | Written here | Means now |
> |---|---|
> | `src/aud/<name>.py` | `src/<name>.rs` |
> | `reference_enumerator.py` | `enumerator.rs` |
> | `stitch_adapter.py`, "Stitch" | `mine.rs`, the native greedy-MDL miner (§15) |
> | "Stitch compression score" | `Utility::net` |
> | "Stitch iterations" | `MineConfig::iterations` |
> | "Stitch fails" | `MineError` |
> | `pytest` / `test_*.py` | `cargo test`, `#[cfg(test)]` modules and `tests/*.rs` |
> | `configs/*.yaml` | `configs/*.json` (§0.5 — no YAML parser, no third dependency) |
>
> Sections rewritten for the Rust reality: **§1** (environment and layout),
> **§12** (backend decision — resolved), **§15** (the miner), **§34**, **§35**.
> **§2** (the Stitch feasibility spike) is retained as a historical record and is
> superseded; nothing in it is a live task.
>
> Section numbers are load-bearing: the specification cross-references them and
> so does `AGENTS.md`. Do not renumber.

---

# 0. Project Rules

These rules apply throughout implementation.

- [ ] Do not allow later tasks to influence the library used to solve earlier tasks.
- [ ] Do not use regime labels, hidden generator programs, or future tasks during synthesis or library selection.
- [ ] Do not use wall-clock time as the primary task-search metric.
- [ ] Do not allow parallelism, hash-map ordering, or vector chunking to alter logical enumeration order.
- [ ] Do not silently replace failed libraries or failed policy updates.
- [ ] Do not tune different policies using different abstraction filters.
- [ ] Do not change benchmark manifests after inspecting final policy results.
- [ ] Do not add neural guidance or richer languages before completing the core experiment.
- [ ] Keep `enumerator.rs` as the canonical, auditable definition of the search order even if a
      faster backend is added; `tests/python_parity.rs` is the contract it must reproduce.
- [ ] Treat every stage gate as a real decision point rather than a suggestion.


> [!warning] Scope Discipline
> The minimum complete project ends after:
>
> 1. exact four-input Boolean semantics;
>
> 2. exact enumeration and discovery tables;
>
> 3. frozen matched task streams;
>
> 4. seven core conditions;
>
> 5. preregistered analyses;
>
> 6. reproducible figures and tables.
>

---

# 1. Repository and Development Environment

## 1.1 Create the repository

- [x] Create the project directory.


```text
abstraction-under-drift/
```

- [x] Initialize Git.
- [x] Add a Rust `.gitignore`.
- [x] Add a license.
- [x] Add an initial `README.md`.
- [x] Record the current specification in `Abstraction Under Drift.md` (it supersedes the
      Python-era `docs/specification.md`, which is not carried over).
- [x] Create `docs/implementation_checklist.md` containing this checklist.


## 1.2 Create the initial layout

- [x] Create the following directory structure.

```text
aud/
├── Cargo.toml
├── README.md
├── LICENSE
├── Abstraction Under Drift.md      # the specification
├── AGENTS.md                       # working quickstart, current status
├── configs/
│   ├── pilot.json
│   ├── core.json
│   └── robustness.json
├── src/
│   ├── lib.rs
│   ├── main.rs                     # the CLI
│   ├── semantics.rs
│   ├── ast.rs
│   ├── operators.rs
│   ├── abstraction.rs
│   ├── enumerator.rs               # the reference enumerator
│   ├── pricing.rs
│   ├── mincost.rs
│   ├── mine.rs                     # the native miner (replaces stitch_adapter.py)
│   ├── rng.rs
│   ├── schemas.rs
│   ├── errors.rs
│   ├── taskgen.rs
│   ├── benchmark.rs
│   ├── pool.rs
│   ├── policies.rs
│   ├── runner.rs
│   ├── leverage.rs                 # the Stage 1 manual gate
│   ├── metrics.rs                  # §24 metrics over a finished run
│   └── stats.rs                    # TODO
├── tests/
│   ├── python_parity.rs            # frozen values from the Python reference
│   ├── mining.rs
│   ├── experiment_contract.rs
│   └── base_complexity_artifact.rs
├── examples/
│   ├── mine_scale.rs
│   ├── bin_survey.rs
│   ├── pool_probe.rs
│   └── metrics_probe.rs
├── benchmarks/
│   ├── base_complexity/
│   ├── manifests/
│   ├── pools/
│   └── audit_hidden_programs/
├── runs/
└── docs/
    ├── implementation_checklist.md
    ├── experiment_contract.md
    └── preregistration.md
```

Unit tests live in `#[cfg(test)]` modules beside the code they cover; `tests/`
holds only cross-module and conformance suites. There is no separate analysis
package: figures and tables are emitted by the crate itself (`mincost.rs`
already hand-rolls its SVG histogram).

## 1.3 Configure Rust

- [x] Rust 2024 edition.
- [x] Keep the dependency list minimal and justified:
    - [x] `sha2` — content hashing (concept ids, config and manifest hashes);
    - [x] `thiserror` — one error enum per module.
- [x] Hand-roll rather than take a dependency, so that byte-level output is frozen
      and not at the mercy of a dependency bump:
    - [x] JSON parsing and canonical serialization (`schemas.rs`);
    - [x] RFC3339 timestamps (`schemas.rs`);
    - [x] SVG histogram output (`mincost.rs`);
    - [x] seeded RNG (`rng.rs`) — no `rand`.
- [x] Commands:
    - [x] formatting — `cargo fmt`;
    - [x] linting — `cargo clippy -- -D warnings`;
    - [x] type checking — `cargo check` (the compiler is the type checker);
    - [x] unit tests — `cargo test`;
    - [x] full validation tests — `cargo test --release` (full-universe enumeration).

## 1.4 Establish reproducibility metadata

- [x] Define a function that obtains the Git commit hash.
- [x] Define canonical configuration serialization.
- [x] Define a cryptographic configuration hash.
- [x] Define a benchmark manifest hash.
- [x] Define a base DSL version string.
- [x] Define an enumeration-order version string.
- [x] Define a schema version for output files.
- [x] Require every run to record:
    - [x] run ID
    - [x] timestamp
    - [x] code commit
    - [x] configuration hash
    - [x] benchmark manifest hash
    - [x] dependency versions
    - [x] all random seeds
## Phase 1 completion gate

- [x] Repository builds in a fresh checkout (`cargo build`).
- [x] Test suite runs successfully.
- [x] The crate exposes every module through `lib.rs`.
- [x] Configuration files can be loaded and validated.
- [x] Git and configuration hashes can be generated deterministically.

---

# 2. Stage 0A — Stitch Feasibility Spike (SUPERSEDED — historical record)

> [!failure] Superseded
> Stitch is no longer part of this project. The spike below was completed and
> its findings are in the old repository's `docs/stitch_integration_report.md`;
> the outcome was that the integration cost dominated the benefit — programs had
> to be flattened to prefix s-expressions, Stitch returns *curried* applications
> that must be un-curried before they can be evaluated, and the whole path
> pinned the project to one external package's release cadence.
>
> Mining is now done by `mine.rs`, a native greedy-MDL miner operating directly
> on `Node`/`Abstraction` (§15, specification §9). **Nothing in this section is
> a live task.** It is retained because §16's acceptance gate and the spec's
> narrative both refer back to it.

> [!important] Do This Before Building the Continual System
> The project depends on extracting reusable abstractions from solved programs. Prove that Stitch provides the required behavior before building policy machinery around it.

## 2.1 Install and pin Stitch

- [x] Investigate the official `stitch_core` Python package.
- [x] Install a known working version.
- [x] Record the exact version.
- [x] Record installation instructions.
- [x] Determine whether the Python API exposes:
    - [x]  abstraction definitions;
    - [x] abstraction arity;
    - [x] rewritten programs;
    - [x] compression scores or enough data to calculate them;
    - [x] iterative extraction;
    - [x] references from later abstractions to earlier abstractions.
- [x] Test the official Stitch CLI as a fallback.
- [x] Document differences between the Python API and CLI.

## 2.2 Define a temporary Stitch-facing syntax
- [x] Choose a serialization for:
    - [x] variables;
    - [x] `NOT`;
    - [x] `AND`;
    - [x] `OR`;
    - [x] formal abstraction parameters;
    - [x] learned abstraction calls.
- [x] Ensure the syntax can be parsed without ambiguity.
- [x] Ensure program argument order is preserved.
- [x] Ensure abstraction references can be resolved.

## 2.3 Build a hand-authored corpus
- [x] Write a small corpus containing repeated XOR-like syntax.
- [x] Write a small corpus containing repeated MUX-like syntax.
- [x] Write a corpus in which one reusable abstraction can be expressed using another.
- [x] Include examples where the repeated fragment:
    - [x] appears below the program root;
    - [x] appears in at least three programs;
    - [x] uses two parameters;
    - [x] uses three parameters.

## 2.4 Test abstraction extraction
- [x] Send the hand-authored corpus to Stitch.
- [x]  Verify extraction of an arity-two abstraction.
- [x]  Verify extraction of an arity-three abstraction.
- [x] Verify that maximum arity can be set to three.
- [x] Verify that high-arity abstractions can be rejected.
- [x] Verify that rewritten programs are returned.
- [x] Recover all formal parameters in the correct positions.
- [x] Recover abstraction definitions.
- [x] Recover or compute corpus compression gain.
- [x] Verify iterative extraction.
- [x] Verify that a later abstraction can reference an earlier abstraction.

## 2.5 Implement a temporary semantic round trip

- [x] Parse the original corpus programs.
- [x] Parse Stitch’s rewritten programs.
- [x] Parse Stitch’s abstraction definitions.
- [x] Expand all learned calls recursively.
- [x] Evaluate original and rewritten programs on all Boolean inputs.
- [x] Assert exact semantic equivalence.
- [x] Add this corpus as a permanent test fixture.

## 2.6 Write the Stitch integration report

- [x] Document the API used.
- [x] Document the exact input syntax.
- [x] Document the exact output syntax.
- [x] Document maximum-arity behavior.
- [x] Document how iterative abstractions are represented.
- [x] Document how compression scores are obtained.
- [x] Document any nondeterminism.
- [x] Document the fallback CLI invocation.
- [x] Record unresolved integration risks.

## Stage 0A acceptance gate

- [x] Stitch can ingest programs from the intended DSL.
- [x] Stitch can extract valid arity-two abstractions.
- [x] Stitch can extract valid arity-three abstractions.
- [x] Stitch can rewrite the corpus.
- [x] Stitch can perform iterative extraction.
- [x] Rewritten programs remain semantically equivalent.
- [x] Required metadata can be recovered.

> [!failure] Stop or Revise
> If the Python binding cannot provide the required behavior:
>
> - [x] Try the official CLI.
>
>
> If neither interface works:
>
> - [x] Do not immediately write a custom abstraction miner.
>
> - [x] Continue through the manual-library experiment.
>
> - [x] Reassess whether a custom miner is justified only after manual representational leverage has been demonstrated.
>

---

# 3. Stage 0B — Exact Boolean Semantics

## 3.1 Freeze the truth-table convention

- [x] Define the lexicographic order of four-input assignments.
- [x] Decide which assignment corresponds to bit 0.
- [x] Decide which assignment corresponds to bit 15.
- [x] Document the convention in `semantics.rs`.
- [x] Document the convention in `experiment_contract.md`.
- [x] Do not change the convention after benchmark generation.

Suggested assignment order:

```text
0000
0001
0010
0011
0100
0101
0110
0111
1000
1001
1010
1011
1100
1101
1110
1111
```

## 3.2 Implement truth-table primitives

- [x] Define `TruthTable = int`.
- [x] Define a `MASK_16 = 0xFFFF`.
- [x] Generate truth tables for:
    - [x] `x0`;
    - [x] `x1`;
    - [x] `x2`;
    - [x] `x3`.
- [x] Implement bitwise Boolean operations:
    - [x] `tt_not(a)`;
    - [x] `tt_and(a, b)`;
    - [x] `tt_or(a, b)`.
- [x] Ensure every result is masked to 16 bits.
- [x] Implement scalar evaluation for comparison tests.
- [x] Implement truth-table construction from a scalar Boolean function.

## 3.3 Implement diagnostic operators

These are not part of the base language, but they are required for testing and the oracle experiment.

- [x] Implement XOR semantics.
- [x] Implement MUX semantics.
- [x] Freeze MUX argument order, for example:

```text
MUX(select, if_true, if_false)
```

- [x] Implement majority-of-three semantics.
- [x] Verify each diagnostic operator over all possible input combinations.

## 3.4 Semantic tests

- [x] Verify each variable truth table against all 16 assignments.
- [x] Exhaustively compare bitwise `NOT` with scalar evaluation.
- [x] Exhaustively compare bitwise `AND` with scalar evaluation.
- [x] Exhaustively compare bitwise `OR` with scalar evaluation.
- [x] Verify known XOR identities.
- [x] Verify known MUX identities.
- [x] Verify known majority identities.
- [x] Verify masking behavior.
- [x] Verify serialization and deserialization of truth tables.
- [x] Verify truth tables are always in the range `0x0000` through `0xFFFF`.

## Semantics completion gate

- [x] All semantic tests pass.
- [x] Truth-table ordering is documented.
- [x] Truth-table serialization is stable.
- [x] Diagnostic XOR, MUX, and MAJ tables are known and tested.

---

# 4. Implement the Program AST

## 4.1 Define node types

- [x] Define immutable AST node variants:
    - [x] variable;
    - [x] unary primitive call;
    - [x] binary primitive call;
    - [x] learned abstraction call;
    - [x] formal parameter reference.
- [x] Do not add constants to the base DSL.
- [x] Do not add XOR, MUX, or MAJ as base primitives.
- [x] Make AST nodes hashable.
- [x] Make AST nodes serializable.
- [x] Ensure child order is explicit.

Possible structure:

```rust
pub enum Node {
    Variable { index: u32 },
    Parameter { index: u32 },
    PrimitiveCall {
        operator: PrimitiveOperator,
        children: Vec<Node>,
    },
    AbstractionCall {
        concept_id: String,
        children: Vec<Node>,
    },
}
```

## 4.2 Define program metadata

- [x] Define `ProgramRep`.
- [x] Store:
    - [x] semantic truth table;
    - [x] AST or AST-store reference;
    - [x] language cost;
    - [x] expanded tree cost;
    - [x] discovery rank;
    - [x] used abstraction IDs.
- [x] Decide whether used abstraction IDs are:
    - [x] stored directly;
    - [x] calculated lazily;
    - [x] stored as an interned small tuple.

## 4.3 Implement AST operations

- [x] Scalar AST evaluation.
- [x] Truth-table AST evaluation.
- [x] Structural traversal.
- [x] Operator-node counting.
- [x] Parameter collection.
- [x] Parameter substitution.
- [x] Recursive abstraction expansion.
- [x] Used-abstraction collection.
- [x] Dependency collection.
- [x] Maximum dependency-depth calculation.
- [x] Stable textual serialization.
- [x] Stable normalized serialization.
- [x] AST parsing.
- [x] AST pretty printing.

## 4.4 Implement costs

- [x] Implement primary language cost:

```text
variable                  = 1
NOT(a)                    = 1 + cost(a)
AND(a, b)                 = 1 + cost(a) + cost(b)
OR(a, b)                  = 1 + cost(a) + cost(b)
A(a1, ..., ak)            = 1 + sum(cost(ai))
```

- [x] Implement recursively expanded tree cost.
- [x] Keep language cost and expanded tree cost separate.
- [x] Implement optional weighted abstraction cost:

```text
weight(A, λ) = 1 + ceil(λ × (expanded_operator_nodes(A) - 1))
```

- [x] Support:
    - [x] `λ = 0.25`;
    - [x] `λ = 0.5`;
    - [x] `λ = 1.0`.
- [x] Do not activate weighted costs in the initial core run.
- [x] Add unit tests for all cost models.

## 4.5 AST invariants

- [x] Variables must be in the allowed range.
- [x] Formal parameters must be in the abstraction’s arity range.
- [x] Primitive calls must have correct arity.
- [x] Abstraction calls must have correct arity.
- [x] Abstraction definitions may not contain dangling references.
- [x] Base programs may not contain formal parameters.
- [x] Cyclic abstraction dependencies must be rejected.

## AST completion gate

- [x] Every AST can be serialized and parsed without change.
- [x] Every AST has deterministic language cost.
- [x] Every AST has deterministic expanded cost.
- [x] Recursive expansion preserves semantics.
- [x] Invalid arity and dependency structures are rejected.

---

# 5. Implement Operators and Abstraction Semantics

## 5.1 Define the operator interface

- [x] Define an immutable `Operator` type containing:
    - [x] concept ID;
    - [x] display name;
    - [x] arity;
    - [x] operator truth table;
    - [x] search weight;
    - [x] symmetry permutations.
- [x] Distinguish primitive operators from learned operators.
- [x] Give primitives fixed global identities and ordering.

## 5.2 Represent operator truth tables

A learned operator of arity `k` is itself a Boolean function of `k` Boolean arguments.

- [x] Represent unary operator semantics with 4 bits or a normalized integer.
- [x] Represent binary operator semantics with 16 bits.
- [x] Represent ternary operator semantics with 256 bits or another exact representation.
- [x] Do not confuse:
    - [x] a four-variable target truth table;
    - [x] an abstraction’s own arity-specific operator truth table.
- [x] Implement application of unary operator semantics to argument truth tables.
- [x] Implement application of binary operator semantics to argument truth tables.
- [x] Implement application of ternary operator semantics to argument truth tables.
- [x] Test abstraction application against scalar evaluation.

## 5.3 Define fixed operator order

- [x] Freeze a deterministic primitive order.
- [x] Define where learned operators appear relative to primitives.
- [x] Sort learned operators by a deterministic key, such as:
    - [x] concept ID;
    - [x] promotion order;
    - [x] explicitly frozen library order.
- [x] Record the final rule in the enumeration contract.
- [x] Include operator order in the library pricing hash.

## Operator completion gate

- [x] Operator application is exact for arity one through three.
- [x] Operator ordering is deterministic.
- [x] Operator metadata can be serialized.
- [x] Primitive and learned operators use one common interface.

---

# 6. Implement the Deterministic Reference Enumerator (`enumerator.rs`)

> [!important] Reference First
> The reference enumerator is the experiment’s executable definition. Optimize only after its behavior is stable and thoroughly tested.

## 6.1 Define enumerator inputs

- [x] Active operator library.
- [x] Search budget.
- [x] Cost model.
- [x] Enumeration-order version.
- [x] Optional maximum language cost.
- [x] Optional diagnostic tracing.

## 6.2 Define retained state

- [x] Representative indexed by semantic truth table.
- [x] Discovery rank indexed by semantic truth table.
- [x] Minimal language cost indexed by semantic truth table.
- [x] Discovery order within each cost level.
- [x] Representatives grouped by language cost.
- [x] Candidate counters grouped by:
    - [x] cost;
    - [x] operator;
    - [x] child-cost partition.

## 6.3 Implement cost-ordered generation

For each language cost:

- [x] Enumerate operators in fixed global order.
- [x] Generate all valid child-cost partitions.
- [x] Sort partitions deterministically.
- [x] Enumerate child representatives in stable discovery order.
- [x] Apply symmetry canonicalization.
- [x] Compute candidate semantics.
- [x] Increment logical candidate rank before deduplication.
- [x] Check whether semantics is new.
- [x] Retain only the first representative for each semantic truth table.
- [x] Store its:
    - [x] language cost;
    - [x] AST;
    - [x] discovery rank;
    - [x] expanded cost;
    - [x] used abstractions.

## 6.4 Unary operators

- [x] Generate unary candidates from child cost `total_cost - operator_weight`.
- [x] Skip invalid or negative child costs.
- [x] Preserve child discovery order.
- [x] Count duplicate semantic candidates in logical rank.

## 6.5 Binary operators

- [x] Generate ordered child-cost partitions.
- [x] For noncommutative operators, enumerate all ordered pairs.
- [x] For `AND` and `OR`, enforce canonical child order.
- [x] Define canonical ordering using stable representative IDs or discovery rank.
- [x] Verify commutativity pruning does not alter reached semantics or minimal cost.

## 6.6 Ternary operators

- [x] Generate ordered three-child cost partitions.
- [x] Enumerate argument tuples deterministically.
- [x] Apply each operator’s permutation-symmetry group.
- [x] Retain only the lexicographically least tuple in each symmetry orbit.
- [x] Add instrumentation for ternary candidate explosion.

## 6.7 Stopping conditions

- [x] Stop when the logical rank reaches budget `B`.
- [x] For full base coverage, stop after all 65,536 target truth tables have been discovered.
- [x] Allow an optional hard resource ceiling.
- [x] Distinguish:
    - [x] normal budget exhaustion;
    - [x] full semantic coverage;
    - [x] resource-ceiling failure;
    - [x] internal error.

## 6.8 Determinism tests

- [x] Same input produces the same discovery-table hash.
- [x] Same input produces the same representative ASTs.
- [x] Different process hash seeds produce identical results.
- [x] Different dictionary insertion patterns produce identical results.
- [x] Diagnostic logging does not alter results.
- [x] Repeated runs produce identical candidate counts.
- [x] Serial and chunked implementations produce identical order.

## 6.9 Tiny hand-enumerated fixture

- [x] Create a reduced two-variable DSL.
- [x] Manually enumerate the first several cost levels.
- [x] Record:
    - [x] candidate order;
    - [x] duplicate candidates;
    - [x] retained semantics;
    - [x] discovery ranks.
- [x] Assert exact equality with the reference enumerator.

## Reference enumerator completion gate

- [x] Cost ordering is correct.
- [x] Candidate rank increments before semantic deduplication.
- [x] First representatives are retained.
- [x] Commutative pruning is deterministic.
- [x] Learned-operator symmetry pruning is deterministic.
- [x] Tiny hand-enumerated fixtures match exactly.
- [x] Repeated runs have identical hashes.

---

# 7. Implement Discovery-Index Pricing

## 7.1 Define `PricedLibrary`

- [x] Store:
    - [x] library hash;
    - [x] budget;
    - [x] cost-model ID;
    - [x] discovery-rank array;
    - [x] representative-reference array;
    - [x] minimal-cost array;
    - [x] status and failure metadata.
- [x] Use a clear sentinel for unseen truth tables.
- [x] Use an exact integer type large enough for candidate ranks.

## 7.2 Implement `price_library`

```rust
pub fn price_library(
    library: &SearchLibrary,
    budget: u64,
    cost_model: &CostModel,
) -> Result<PricedLibrary, PricingError>;
```

- [x] Run the reference enumerator once.
- [x] Store the first discovery rank for each target truth table.
- [x] Store the first representative.
- [x] Stop at budget.
- [x] Return immutable pricing output.
- [x] Record aggregate candidate counts.
- [x] Record runtime and memory as secondary metadata.

## 7.3 Implement task lookup

- [x] Given target truth table `tt`, return:
    - [x] solved or unsolved;
    - [x] exact discovery rank when solved;
    - [x] charged cost `min(rank, B)`;
    - [x] representative AST when solved.
- [x] Ensure unsolved tasks are charged exactly `B`.
- [x] Do not estimate eventual ranks beyond the budget.

## 7.4 Implement library hashing

Hash all search-relevant properties:

- [x] semantic identity of every operator;
- [x] canonical operator order;
- [x] operator weights;
- [x] base DSL version;
- [x] enumeration-order version;
- [x] budget;
- [x] cost-model ID.
- [x] Exclude non-search metadata that cannot affect pricing.
- [x] Keep realization and lineage metadata separately.

## 7.5 Implement pricing cache

- [x] Store priced libraries by hash.
- [x] Verify cache entry metadata before reuse.
- [x] Allow identical libraries across policies to reuse pricing.
- [x] Do not transfer mutable enumerator state between libraries.
- [x] Record cache hit and miss counts.
- [x] Keep cache behavior from affecting logical results.

## 7.6 Discovery-table equivalence test

For random libraries and targets:

- [x] Run a target-specific enumerator that stops immediately when the target is retained.
- [x] Look up the same target in the complete discovery table.
- [x] Compare:
    - [x] solved status;
    - [x] discovery rank;
    - [x] representative AST;
    - [x] language cost.
- [x] Repeat across:
    - [x] base-only language;
    - [x] base plus unary abstraction;
    - [x] base plus binary abstraction;
    - [x] base plus ternary abstraction;
    - [x] libraries containing symmetric operators.

## Pricing completion gate

- [x] Discovery lookup exactly matches fresh target-specific search.
- [x] Library hashes are stable.
- [x] Cache reuse does not alter outputs.
- [x] Unsolved targets are charged exactly the fixed budget.

---

# 8. Compute Exact Base Complexity

## 8.1 Run full base-language enumeration

- [x] Use only:
    - [x] `x0`;
    - [x] `x1`;
    - [x] `x2`;
    - [x] `x3`;
    - [x] `NOT`;
    - [x] `AND`;
    - [x] `OR`.
- [x] Continue beyond the later task budget.
- [x] Continue until all 65,536 four-input truth tables are discovered.
- [x] Record total logical candidate count.
- [x] Record maximum required language cost.
- [x] Record wall-clock time and peak memory.

## 8.2 Persist exact tables

- [x] Save:

```text
base_mincost[tt]
base_discovery_rank[tt]
base_representative[tt]
```

- [x] Store a content hash.
- [x] Store base DSL version.
- [x] Store enumeration-order version.
- [x] Store the generating commit hash.
- [x] Make these artifacts read-only for later experimental runs.

## 8.3 Audit the distribution

- [x] Count functions at each minimal cost.
- [x] Plot the minimal-cost histogram.
- [x] Identify sparse and dense cost values.
- [x] Identify candidate contiguous easy, middle, and hard ranges.
- [x] Do not freeze bins yet.
- [x] Inspect representative programs at several costs.
- [x] Verify all 65,536 entries are populated.
- [x] Verify every representative evaluates to its indexed truth table.
- [x] Recompute a sample from scratch and compare.

**Recorded result:** table content hash `a9eb16cce8ffd26918d235bfbc221ed2e1d64c0c3fa1c536c54e016c69210e51`; 1,262,091,744 logical candidates; maximum cost 35; first run 1,739.539 s and 68,599,808 B peak RSS. The independently repeated full run produced the same hash.

## Exact base-complexity gate

- [x] All 65,536 functions are reached.
- [x] Every table entry has a representative.
- [x] Repeated generation produces the same hash.
- [x] No silently missing truth tables remain.

> [!failure] Stop or Revise
> If full coverage is not feasible:
>
> - [ ] Profile and optimize the exact enumerator.
>
> - [ ] Do not quietly replace exact complexity with hidden-generator size.
>
> - [ ] If exactness must be abandoned, explicitly weaken every matching and minimality claim.
>

---

# 9. Build Structured Task Generators

## 9.1 Implement hidden generator ASTs

The hidden generator may use motifs unavailable to the solver.

- [ ] Add generator-only XOR.
- [ ] Add generator-only MUX.
- [ ] Add generator-only MAJ.
- [ ] Add generator-only composition templates.
- [ ] Keep generator AST types separate from solver ASTs where useful.
- [ ] Store hidden generator programs only for auditing.

## 9.2 Implement the parity-like generator `P`

- [ ] Require internal XOR-like structure.
- [ ] Support nested parity structure.
- [ ] Prevent the motif from being the entire root program.
- [ ] Reject bare XOR targets.
- [ ] Reject simple input permutations of bare XOR.
- [ ] Vary surrounding base operations.
- [ ] Require essential dependence on at least three inputs.
- [ ] Prefer dependence on all four inputs.

## 9.3 Implement the selection-like generator `S`

- [ ] Require internal MUX structure.
- [ ] Prevent MUX from being the entire root.
- [ ] Reject bare MUX targets.
- [ ] Reject simple input permutations.
- [ ] Vary selector and branch subexpressions.
- [ ] Require essential dependence on at least three inputs.
- [ ] Prefer dependence on all four inputs.


## 9.4 Implement the threshold-like generator `T`

- [ ] Require internal MAJ or carry-like structure.
- [ ] Prevent MAJ from being the entire root.
- [ ] Reject bare majority targets.
- [ ] Reject simple input permutations.
- [ ] Vary surrounding expressions.
- [ ] Require essential dependence on at least three inputs.
- [ ] Prefer dependence on all four inputs.


## 9.5 Implement the return generator `P′`

- [ ] Use the same generative family as `P`.
- [ ] Use independent random seeds.
- [ ] Require truth-table disjointness from the earlier `P` block within a stream.
- [ ] Keep generator records distinguishable from `P`.


## 9.6 Implement `MIX`

- [ ] Require genuine composition of at least two motif families.
- [ ] Include examples such as:
    - [ ] MUX with parity-bearing branches;
    - [ ] MUX with majority-bearing branches;
    - [ ] parity over threshold-like subexpressions;
    - [ ] majority containing parity-bearing inputs.
- [ ] Reject programs in which motifs merely occur in disconnected or trivial form.
- [ ] Require semantic dependence on at least three inputs.
- [ ] Prefer all four inputs.


## 9.7 Implement semantic dependency checks

For each generated target:

- [ ] Determine whether each input is essential.
- [ ] Reject targets depending on fewer than three inputs.
- [ ] Record the essential-input mask.
- [ ] Reject constants.
- [ ] Reject projections.
- [ ] Reject explicitly excluded trivial motif functions.


## 9.8 Deduplicate pools

- [ ] Deduplicate by target truth table.
- [ ] Retain one hidden program for the main manifest audit.
- [ ] Optionally retain multiple hidden realizations in a separate diagnostics file.
- [ ] Record rejection reasons:
    - [ ] duplicate;
    - [ ] trivial;
    - [ ] insufficient input dependence;
    - [ ] wrong complexity;
    - [ ] root motif;
    - [ ] excluded semantic form.


## 9.9 Generate oversized pools

- [ ] Generate at least ten times the targets required per bin and regime.
- [ ] Keep pool-generation seeds.
- [ ] Record acceptance rates.
- [ ] Record base minimal-cost distributions.
- [ ] Verify adequate pool size before continuing.


---

# 10. Select Difficulty Bins and Build Random Controls

## 10.1 Choose pilot bins

- [x] Inspect exact base-mincost distribution.
- [x] Inspect available target counts for P, S, T, and MIX.
- [x] Choose three contiguous bins:
    - [x] easy;
    - [x] middle;
    - [x] hard.
- [x] Ensure every structured regime has adequate targets in every bin.
- [ ] Prefer matching exact cost values rather than only broad bins.
- [ ] Record provisional boundaries in `configs/pilot.json`.

**Recorded result (2026-07-20):** bins `easy (12,13)`, `middle (14,15)`,
`hard (16,17)`, chosen at this stage gate from `examples/bin_survey.rs` over the
frozen base-complexity tables. The weakest `(regime, bin)` cell is `T`'s hard bin
at 4,173 reachable targets — twelve times the 340 a default pool requires. Full
matrix and rationale are on `pool::SELECTED_COMPLEXITY_BINS`, which is the single
source of truth until a manifest exists (§8.6).

Two boxes stay open deliberately. Exact-cost matching *within* a bin is §10.2's
per-block cost profile, not a property of the boundaries. And
`ExperimentConfig::from_json` rejects unknown fields, so recording the boundaries
in `configs/pilot.json` needs a schema field first — the constant is not a
substitute for that, only for the interim.

The survey also produced a design fact worth keeping: the threshold regime has no
hard tail. `T` reaches no target above base cost 22 and nothing at all above 31,
because majority is cheap in the base language. A harder bin would starve `T`
rather than make the benchmark harder.


## 10.2 Match structured regimes

- [ ] Decide per-block target count at each exact cost.
- [ ] Sample P, S, T, P′, and MIX using the same target-count profile.
- [ ] Verify no duplicate truth tables within a stream.
- [ ] Record deviations when exact matching is impossible.
- [ ] Minimize those deviations deterministically.


## 10.3 Build the RANDOM control

For each structured stream:

- [ ] Sample random truth tables from the same exact base-mincost histogram.
- [ ] Exclude trivial functions.
- [ ] Exclude targets already in the corresponding structured stream.
- [ ] Preserve exact counts by complexity value where possible.
- [ ] Record the random-control sampling seed.
- [ ] Do not claim random targets contain no compressible structure.


## 10.4 Audit benchmark pools

- [ ] Plot target counts by regime and exact base cost.
- [ ] Plot essential-input counts.
- [ ] Inspect a random sample of hidden programs.
- [ ] Verify no evaluation target was selected because it produced a desirable result.
- [ ] Save pool hashes.


## Benchmark-pool gate

- [ ] P, S, T, P′, MIX, and RANDOM pools exist.
- [ ] Pools are deduplicated.
- [ ] Every target has exact base complexity.
- [ ] Pools support at least three matched bins.
- [ ] There are at least ten times as many candidates as one stream requires.


---

# 11. Stage 1 — Manual Representational-Leverage Gate

> [!important] Purpose
> Before integrating automatic library learning, prove that the search machine and benchmark can exhibit both useful transfer and vocabulary pollution.

## 11.1 Define manual operators

- [ ] Create a canonical XOR-like binary abstraction.
- [ ] Create a canonical MUX ternary abstraction.
- [ ] Create a canonical MAJ ternary abstraction.
- [ ] Verify exact semantics.
- [ ] Compute symmetry groups.
- [ ] Assign stable concept IDs.
- [ ] Assign primary search weight `1`.


## 11.2 Generate irrelevant operators

- [ ] Generate candidate Boolean operators of arity one through three.
- [ ] Exclude:
    - [ ] constants;
    - [ ] projections;
    - [ ] `NOT`;
    - [ ] `AND`;
    - [ ] `OR`;
    - [ ] XOR;
    - [ ] MUX;
    - [ ] MAJ;
    - [ ] semantic duplicates.
- [ ] Select eight semantically distinct irrelevant operators.
- [ ] Select sixteen semantically distinct irrelevant operators.
- [ ] Freeze the selected sets before evaluation.
- [ ] Record how irrelevance was defined without looking at final results.


## 11.3 Price manual libraries

Price:

- [ ] base only;
- [ ] base plus XOR;
- [ ] base plus MUX;
- [ ] base plus MAJ;
- [ ] base plus eight irrelevant operators;
- [ ] base plus sixteen irrelevant operators.


## 11.4 Evaluate on held-out pools

For each library, evaluate:

- [ ] P pool;
- [ ] S pool;
- [ ] T pool;
- [ ] MIX pool;
- [ ] RANDOM pool.


Report by:

- [ ] exact base cost;
- [ ] easy/middle/hard bin;
- [ ] solve rate;
- [ ] median charged cost;
- [ ] transfer gain relative to FLAT;
- [ ] candidate-generation counts by operator.


## 11.5 Calibrate the task budget

- [ ] Use only separate pilot pools.
- [ ] Try candidate budgets.
- [ ] Find a budget where FLAT solves roughly 60–85% of the middle bin.
- [ ] Ensure the budget is neither universally permissive nor universally impossible.
- [ ] Inspect sensitivity around the chosen value.
- [ ] Record the provisional `B` in `configs/pilot.json`.
- [ ] Do not freeze final `B` until all pilot gates pass.


## Stage 1 positive-transfer gate

- [ ] XOR materially helps parity-like tasks.
- [ ] MUX materially helps selection-like tasks.
- [ ] MAJ materially helps threshold-like tasks.
- [ ] At least one effect occurs in a nontrivial difficulty bin.
- [ ] The advantage is not solely a single pathological target.


## Stage 1 abstraction-debt gate

- [ ] At least one realistic irrelevant library increases charged cost somewhere, or
- [ ] At least one irrelevant library reduces solve rate under the calibrated budget.


> [!failure] If Positive Transfer Fails
> Do not begin automatic mining.
>
> Investigate:
>
> - [ ] enumeration order;
>
> - [ ] abstraction call cost;
>
> - [ ] benchmark generators;
>
> - [ ] symmetry rules;
>
> - [ ] budget calibration;
>
> - [ ] whether planted motifs occur in useful internal positions.
>

> [!failure] If Abstraction Debt Fails
> Choose one explicitly documented response:
>
> - [ ] narrow the project to positive transfer and library efficiency;
>
> - [ ] test a larger but still plausible library;
>
> - [ ] tighten the budget;
>
> - [ ] revise operator order;
>
> - [ ] move the debt test to five inputs.
>
>
> Do not claim abstraction debt if it cannot be induced intentionally.

---

# 12. Performance and Backend Decision (RESOLVED — ported to Rust)

> [!success] Decision taken
> This gate was resolved decisively and early: the Python reference enumerator
> was too slow to make the projected core run (§23) plausible, so the **whole
> system was ported to Rust**, not just its inner loop. §12.3's "Add Rust when"
> conditions were met; §12.4's Python micro-optimizations were never needed and
> are moot.
>
> What survives as live work from this section is the *measurement*, which still
> has to be done against the Rust implementation before committing to the core
> run: §12.1 (pricing cost by library size) and §12.2 (projected core runtime).
> `examples/mine_scale.rs` is the equivalent probe for the miner.
>
> §12.5's demand — that a faster backend reproduce the reference enumerator's
> ranks, representatives, and candidate counters *exactly* — is now enforced by
> `tests/python_parity.rs`, which freezes values captured from the Python
> reference. That contract stands regardless of what backend is added later.

## 12.1 Benchmark representative libraries

Measure median pricing time for:

- [ ] zero learned abstractions;
- [ ] eight learned abstractions;
- [ ] sixteen learned abstractions;
- [ ] twenty learned abstractions.
- [ ] Include unary, binary, and ternary operators.
- [ ] Record logical candidate counts separately from wall-clock time.
- [ ] Record peak memory.
- [ ] Record time by:
    - [ ] cost level;
    - [ ] operator;
    - [ ] arity;
    - [ ] child-cost partition.


## 12.2 Estimate full core runtime

Estimate:

```text
streams
× policy/checkpoint library states
× median pricing time
+ mining time
+ serialization and analysis overhead
```

- [ ] Estimate for 12 streams.
- [ ] Estimate for 20 streams.
- [ ] Account for FLAT pricing reuse.
- [ ] Account for ORACLE regime-specific libraries.
- [ ] Estimate likely cache hits.
- [ ] Include conservative overhead.
- [ ] Compare with the 12-hour target.


## 12.3 Decide whether Rust is needed — DECIDED: yes

- [x] Estimated core runtime exceeded the resource target in Python.
- [x] Profiling showed the exact candidate-generation loop dominating.
- [x] Vectorization could not meet the target without altering ordering.


## 12.4 Optimize Python before rewriting — MOOT

- [x] Superseded by the port. The optimizations that did carry over are in
      `enumerator.rs` and `pricing.rs`: precomputed child-cost partitions,
      compact representative storage, stable chunking, and a library pricing
      cache keyed on the operator signature only.
- [ ] Parallelize independent pricing jobs, never logical ordering. (Still open,
      and still the only form of parallelism the contract permits.)


## 12.5 Production enumerator conformance

- [x] Create the Rust crate.
- [x] Implement the same operator metadata.
- [x] Implement the same cost partitions.
- [x] Implement the same candidate ordering.
- [x] Implement identical rank counting.
- [x] Freeze fixtures generated by the Python reference (`tests/python_parity.rs`).
- [x] Compare:
    - [x] discovery ranks;
    - [x] costs;
    - [x] representative encodings;
    - [x] candidate aggregate counts.
- [x] Do not accept a merely semantically equivalent but differently ordered backend.


## Backend gate

- [ ] Projected core runtime is at most approximately 12 hours on the intended machine, or
- [ ] A documented revised resource plan exists.
- [x] Production and reference discovery tables match exactly on all fixtures
      (`tests/python_parity.rs`, 6 frozen cases).


---

# 13. Implement Abstraction Identity and Normalization

> [!success] Largely done in the port
> Concept ids, operator truth tables, symmetry groups, and the frozen operator
> order live in `operators.rs`; the abstraction→operator bridge
> (`operator_truth_table`, `learned_operator`) and normalization live in
> `ast.rs`; dependency closure and cycle detection live in `abstraction.rs`
> (`assert_library_acyclic`). Realization ids (§13.4) are represented as
> `SearchLibrary` lineage metadata and are deliberately excluded from the pricing
> key. What remains open is *removal* handling (§13.6), which no policy needs
> until §19.

## 13.1 Normalize abstraction definitions

- [x] Build abstraction definitions directly as project ASTs (no external parse step).
- [ ] Normalize formal parameter numbering.
- [ ] Normalize commutative primitive child order where declared.
- [ ] Normalize learned abstraction calls to canonical argument order.
- [ ] Remove unreachable metadata.
- [ ] Reject malformed definitions.
- [ ] Ensure all parameters are in range.


## 13.2 Compute operator semantics

- [ ] Evaluate an abstraction over every assignment to its formal parameters.
- [ ] Produce its arity-specific operator truth table.
- [ ] Verify arity:
    - [ ] one;
    - [ ] two;
    - [ ] three.
- [ ] Reject arity zero.
- [ ] Reject arity greater than three.


## 13.3 Implement concept IDs

- [ ] Enumerate all formal-parameter permutations.
- [ ] Permute the operator truth table under each argument permutation.
- [ ] Select the canonical truth table representation.
- [ ] Hash:


```text
(arity, canonical_operator_truth_table)
```

- [ ] Store the permutation mapping required to rewrite calls.
- [ ] Ensure semantically equivalent operators with renamed parameters share one concept ID.


## 13.4 Implement realization IDs

- [ ] Normalize the definition AST.
- [ ] Express referenced abstractions using concept IDs.
- [ ] Hash the normalized realization.
- [ ] Permit multiple realization IDs for one concept ID.
- [ ] Preserve realization lineage for analysis.


## 13.5 Compute argument symmetries

- [ ] Test all argument permutations.
- [ ] Identify permutations that preserve operator semantics.
- [ ] Store the complete symmetry group.
- [ ] Verify:
    - [ ] AND has swap symmetry;
    - [ ] OR has swap symmetry;
    - [ ] XOR-like operators have expected symmetry;
    - [ ] MUX generally does not have full argument symmetry;
    - [ ] MAJ has full permutation symmetry.


## 13.6 Implement dependency closure

- [ ] Construct the abstraction dependency graph.
- [ ] Detect cycles.
- [ ] Topologically sort abstractions.
- [ ] Verify every dependency is active.
- [ ] When a dependency is removed:
    - [ ] expand it in dependents;
    - [ ] renormalize dependents;
    - [ ] recompute semantics;
    - [ ] recompute concept ID;
    - [ ] recompute realization ID;
    - [ ] reapply validity filters.
- [ ] Reject dangling references.


## Identity completion gate

- [ ] Semantic duplicates share concept IDs.
- [ ] Different implementations may share a concept ID.
- [ ] Realization lineage remains recoverable.
- [ ] Call argument rewriting into canonical order is correct.
- [ ] Every active library is dependency-closed.


---

# 14. Implement Candidate Validity Filters

For every abstraction the miner proposes.

> [!warning] Split across two layers
> `mine.rs` enforces what it can see: arity bounds, all-parameters-used (by
> construction of the frontier), positive net utility, never re-learning a
> primitive, and concept-id deduplication. The remaining filters need the
> per-task corpus structure the miner is not given — occurrence in ≥3 distinct
> task solutions, below-root occurrence in ≥2, the expanded-body size cap, and
> the whole-program-root rejection — and must be enforced by the **policy layer**
> (§19) on the miner's output. Specification §9.3 marks each filter
> **(miner)** or **(policy)**; keep the two documents in agreement.

## 14.1 Corpus occurrence requirements

- [ ] Count occurrences across distinct task solutions.
- [ ] Require occurrence in at least three distinct task solutions.
- [ ] Count below-root occurrences.
- [ ] Require below-root occurrence in at least two distinct task solutions.
- [ ] Avoid counting repeated occurrences in one program as multiple task-level supports.


## 14.2 Compression requirement

- [ ] Compute description length before rewriting.
- [ ] Compute description length after:
    - [ ] charging the definition once;
    - [ ] charging abstraction calls;
    - [ ] accounting for all rewritten programs.
- [ ] Require positive net gain.
- [ ] Record `Utility::net` alongside the project-side compression number.
- [ ] Document the exact project-side compression formula.


## 14.3 Structural requirements

- [ ] Require arity one through three.
- [ ] Require every formal parameter to be used.
- [ ] Require at least two recursively expanded operator nodes.
- [ ] Reject expanded bodies larger than the configured maximum.
- [ ] Set initial maximum expanded operator count to 20.
- [ ] Make the threshold configurable.


## 14.4 Semantic exclusions

Reject abstractions semantically equivalent to:

- [ ] constant false;
- [ ] constant true;
- [ ] any projection;
- [ ] `NOT`;
- [ ] `AND`;
- [ ] `OR`;
- [ ] an already active abstraction;
- [ ] another accepted candidate from the same mining step.


## 14.5 Whole-program and false-pattern checks

- [ ] Reject abstractions that only replace whole program roots.
- [ ] Add negative fixtures designed to appear reusable but lack below-root reuse.
- [ ] Add positive fixtures containing genuine reusable internal fragments.
- [ ] Ensure filters do not accidentally reject XOR-like, MUX-like, or MAJ-like candidates.


## Filter completion gate

- [ ] All thresholds are configuration values.
- [ ] All policies use the same threshold values.
- [ ] Rejection reasons are logged.
- [ ] Positive and negative fixtures behave as expected.


---

# 15. The Abstraction Miner (`mine.rs`)

> [!note] Replaces "Complete the Production Stitch Adapter"
> There is no adapter, no serialization round trip, and no external process.
> The miner works directly on `Node`/`Abstraction`. Specification §9 is the
> design document; this section is the task list.

## 15.1 Corpus intake

- [x] Take the corpus as project ASTs — no serialization, no currying to undo.
- [x] Accept a seed library so later mining nests on earlier abstractions
      (`mine_with_seed`).
- [x] Validate every corpus program as a legal base program before proposing
      anything (`MineError::InvalidCorpusProgram`).
- [ ] Preserve the task-to-program mapping through mining, so the policy layer can
      apply the per-task occurrence filters of §14.1. **The miner does not see task
      structure today** — this is the interface change §19 will need.
- [x] Keep concept and realization metadata outside the miner
      (`SearchLibrary`'s lineage metadata, `abstraction.rs`).


## 15.2 Run the miner

- [x] One iteration proposes every *frontier* of every corpus subtree — antichains
      cutting each root-to-leaf path exactly once, so every candidate leaf is a hole
      and the body is a pure function of its parameters.
- [x] Shortlist by a cheap over-estimate, score survivors by actually rewriting the
      corpus, commit the single best.
- [x] Iterations nest: a later abstraction may call an earlier one.
- [x] Configuration (`MineConfig`):
    - [x] maximum arity three;
    - [x] iteration count;
    - [x] hole budget (defaults to `2 × max_arity`);
    - [x] shortlist size;
    - [x] minimum net utility.
- [x] No seed parameter: ties break on `(arity, definition cost, normalized text)`,
      so two runs over one corpus produce byte-identical libraries. The
      "miner nondeterminism" seed of spec §13.4 does not exist.
- [ ] Record runtime and peak memory per invocation as secondary metadata.
- [ ] Record failure status without aborting the experiment (§19.9 — a failed
      mining step must leave the previous library in place, never silently
      substitute one).


## 15.3 Mining output

- [x] Return the abstraction definitions, the rewritten corpus, and the utility of
      each committed abstraction.
- [x] Return the dependency structure implicitly through nesting (definitions
      reference earlier concept ids).
- [ ] Map rewritten programs back to task IDs (see §15.1).


## 15.4 Validate output

For every mining invocation:

- [x] Evaluate every original and rewritten program.
- [x] Expand learned calls and compare target truth tables
      (`MineError::NotEquivalent`).
- [x] Verify the rewrite expands back to the original AST
      (`MineError::RewriteNotFaithful`).
- [x] Verify corpus size is preserved (`MineError::CorpusSizeMismatch`).
- [x] Normalize every abstraction and key it by concept id.
- [ ] Apply the §14 validity filters the miner cannot see (corpus-occurrence
      thresholds, expanded-body size cap) at the policy layer.
- [x] Enforce dependency closure (`assert_library_acyclic`, `abstraction.rs`).
- [ ] Record accepted and rejected candidates with exact rejection reasons.


> The equivalence checks above are hard errors, not dropped candidates: seeing one
> means `mine.rs` has a bug. The miner refuses to return a library that changed a
> program's meaning.

## 15.5 Define mining result schemas

Include:

- [ ] input corpus identifiers;
- [ ] miner configuration (`MineConfig`) and the crate commit;
- [ ] proposed candidates;
- [ ] accepted candidates;
- [ ] rejected candidates and reasons;
- [ ] net utility per accepted abstraction;
- [ ] rewritten corpus;
- [ ] dependency graph;
- [ ] runtime;
- [ ] memory;
- [ ] invocation status.


## Miner completion gate

- [x] Arbitrary solved-program corpora can be mined (`tests/mining.rs`).
- [x] Every rewrite is semantically verified.
- [x] Accepted candidates are normalized and dependency-closed.
- [x] Mining is deterministic: identical corpora give identical libraries.
- [ ] Failures produce explicit structured records.


---

# 16. Stage 2 — Stationary Automatic-Learning Gate

## 16.1 Build stationary P streams

- [ ] Generate several parity-like-only pilot streams.
- [ ] Keep targets disjoint from the miner's test fixtures.
- [ ] Match task difficulty.
- [ ] Use the provisional search budget.
- [ ] Use checkpoints every 25 attempted tasks.


## 16.2 Implement the simplest bounded learning loop

- [ ] Start with the base DSL.
- [ ] Price the current library.
- [ ] Solve one 25-task block.
- [ ] Save representative ASTs for solved tasks.
- [ ] Mine all solved history.
- [ ] Select at most eight valid abstractions.
- [ ] Activate the new library only for the next block.
- [ ] Repeat.


## 16.3 Compare three conditions

- [ ] `FLAT`
- [ ] `ORACLE` using XOR-like operator
- [ ] one bounded compression-selected learned library


## 16.4 Check actual synthesizer syntax

- [ ] Examine solved representative programs.
- [ ] Determine whether parity-like substructure occurs syntactically.
- [ ] Compare hidden generator motifs with discovered solution syntax.
- [ ] Measure occurrence counts of mined patterns.
- [ ] Determine whether semantic identities erase the expected syntactic motif.
- [ ] Record examples where a hidden motif is solved using an unrelated identity.


## Stage 2 acceptance gate

- [ ] The miner extracts at least one valid abstraction from prior solved programs.
- [ ] The abstraction appears in later held-out solutions.
- [ ] It provides positive measured leverage on later parity-like tasks.
- [ ] The learned library improves median charged cost or solve rate relative to FLAT.
- [ ] Every rewrite remains exactly equivalent.
- [ ] The gap to ORACLE is measured.


> [!failure] Stop or Revise
> If manual XOR helps but mining does not:
>
> - [ ] Inspect the actual representative syntax.
>
> - [ ] Inspect corpus serialization.
>
> - [ ] Inspect occurrence thresholds.
>
> - [ ] Inspect whether semantic deduplication selects solutions that hide the motif.
>
> - [ ] Inspect the miner's utility function and `MineConfig`.
>
>
> Do not attempt additional continual policies until automatic learning succeeds in the stationary case.

---

# 17. Implement Benchmark Manifests

## 17.1 Define manifest schemas

Each task record must include:

```text
stream_id
task_index
target_truth_table
regime
base_mincost
complexity_bin
generator_seed
hidden_program_hash
```

Additionally consider:

- [ ] task ID;
- [ ] exact base discovery rank;
- [ ] essential-input mask;
- [ ] benchmark schema version;
- [ ] pool source hash.


## 17.2 Create the main curriculum

For each stream:

```text
P(100) → S(100) → T(100) → P′(100) → MIX(100)
```

- [ ] Exactly 500 tasks.
- [ ] Exactly 100 tasks per regime.
- [ ] Exactly 20 checkpoints at `K = 25`.
- [ ] Difficulty profile matched across regimes.
- [ ] `P′` disjoint from initial `P`.
- [ ] No duplicate truth tables in a stream unless explicitly intended.
- [ ] MIX appears last.
- [ ] Regime labels exist in the manifest but are unavailable to policy code.


## 17.3 Generate independent streams

- [ ] Generate at least 12 streams.
- [ ] Prefer 20 if runtime permits.
- [ ] Use independent benchmark seeds.
- [ ] Verify matching separately for each stream.
- [ ] Hash each stream.
- [ ] Hash the full manifest collection.


## 17.4 Separate audit files

- [ ] Store hidden programs outside the main runner manifest.
- [ ] Reference hidden programs only by hash in the main manifest.
- [ ] Ensure the runner never loads hidden audit programs.
- [ ] Add a test that policy and runner modules cannot access audit paths.


## 17.5 Freeze pilot manifests

Before final freezing:

- [ ] Run integrity checks.
- [ ] Verify counts.
- [ ] Verify complexity matching.
- [ ] Verify no duplicate task IDs.
- [ ] Verify P/P′ disjointness.
- [ ] Verify hidden hashes resolve.
- [ ] Verify exact base-mincost lookups.
- [ ] Save a signed or hashed pilot manifest.


---

# 18. Implement Policy-Independent Experiment History

## 18.1 Define task result records

Store:

- [ ] target truth table;
- [ ] solved status;
- [ ] discovery rank;
- [ ] charged cost;
- [ ] representative AST reference;
- [ ] used abstraction concepts;
- [ ] used abstraction realizations;
- [ ] language cost;
- [ ] expanded cost;
- [ ] policy;
- [ ] checkpoint;
- [ ] regime;
- [ ] stream ID;
- [ ] task index.


## 18.2 Define policy history

- [ ] Include only tasks solved before the current checkpoint.
- [ ] Preserve attempted-task positions.
- [ ] Preserve representative AST as discovered under that policy.
- [ ] Keep unsolved task records without solution programs.
- [ ] Support queries for:
    - [ ] all solved history;
    - [ ] solved tasks in recent attempted-task window;
    - [ ] solved tasks selected by replay reservoir;
    - [ ] solved tasks from first P block.


## 18.3 Prevent leakage

- [ ] History API exposes no future task rows.
- [ ] History API exposes no hidden program.
- [ ] Policy API exposes no regime label.
- [ ] Policy API exposes no future manifest length beyond generic configuration.
- [ ] Add deliberate leakage tests.


---

# 19. Implement the Seven Core Conditions

## 19.1 Shared policy interface

```rust
pub trait Policy {
    fn initial_library(&self) -> SearchLibrary;

    fn library_for_next_block(
        &mut self,
        history: &PolicyHistory,
        checkpoint: u32,
    ) -> PolicyUpdate;
}
```

Every policy update should return:

- [ ] next library;
- [ ] mining corpus IDs;
- [ ] mining result;
- [ ] selection decision;
- [ ] transition events;
- [ ] failure status;
- [ ] update runtime.


## 19.2 `FLAT`

- [ ] Return the base DSL permanently.
- [ ] Never invoke the miner.
- [ ] Price the base language once per cost model and budget.
- [ ] Reuse its discovery table across all streams where valid.
- [ ] Assert zero learned abstractions.


## 19.3 `ORACLE`

- [ ] Use XOR-like operator for P and P′.
- [ ] Use MUX for S.
- [ ] Use MAJ for T.
- [ ] Use XOR, MUX, and MAJ for MIX.
- [ ] Do not present ORACLE as a learner.
- [ ] Restrict forbidden regime-label access to this diagnostic policy.
- [ ] Keep ORACLE implementation physically separated from learned policies.
- [ ] Add tests that only ORACLE can read regime metadata.


## 19.4 `FROZEN-C`

During the first P block:

- [ ] At each checkpoint, mine all solved P tasks so far.
- [ ] Build a bounded compression-selected library.
- [ ] Enforce maximum active size `N = 8`.


After task 100:

- [ ] Freeze the active library permanently.
- [ ] Never mine again.
- [ ] Never add or remove concepts.
- [ ] Verify library hash remains unchanged.


## 19.5 `APPEND-C`

At each checkpoint:

- [ ] Mine all solved history.
- [ ] Filter valid candidates.
- [ ] Sort by deterministic miner net utility (`Utility::net`).
- [ ] Select at most one new concept.
- [ ] Reject concepts already in the active library.
- [ ] Add the selected concept dependency-closed.
- [ ] Never remove an abstraction.
- [ ] Enforce maximum one addition per checkpoint.
- [ ] Permit growth to at most 20 learned concepts in the main stream.


## 19.6 `HISTORY-C`

At each checkpoint:

- [ ] Mine all solved history.
- [ ] Perform iterative mining (`MineConfig::iterations`).
- [ ] Select a dependency-closed library of at most `N = 8`.
- [ ] Permit old abstractions to be removed.
- [ ] Permit previously removed semantic concepts to reappear.
- [ ] Record concept and realization changes.


## 19.7 `WINDOW-C`

At each checkpoint:

- [ ] Define the last `W = 100` attempted-task positions.
- [ ] Include only solved programs inside that attempted-position window.
- [ ] Mine and select at most `N = 8` abstractions.
- [ ] Exclude older solutions even if the number of solved window tasks is small.
- [ ] Record corpus-size variation.


## 19.8 `REPLAY-C`

Maintain:

- [ ] recent attempted-task window `W = 100`;
- [ ] deterministic reservoir of `R = 50` older solved tasks.


At each solved task older than the recent window:

- [ ] Update reservoir sampling state.
- [ ] Use a fixed per-stream, per-policy seed.
- [ ] Keep reservoir bounded.
- [ ] Record membership changes.


At each checkpoint:

- [ ] Combine recent solved programs with reservoir programs.
- [ ] Avoid duplicate task inclusion.
- [ ] Mine and select at most `N = 8` abstractions.
- [ ] Record recent versus replay corpus counts.


## 19.9 Policy failure behavior

If mining or selection fails:

- [ ] Preserve the prior valid library.
- [ ] Record failure type.
- [ ] Record exception or subprocess output.
- [ ] Record which checkpoint failed.
- [ ] Continue the experiment.
- [ ] Do not silently substitute another candidate.
- [ ] Do not retroactively rerun only the failed condition with changed settings.


## Policy-unit-test gate

- [ ] No task influences the library used to solve itself.
- [ ] All updates occur at the same attempted-task indices.
- [ ] FROZEN-C never changes after task 100.
- [ ] APPEND-C never deletes concepts.
- [ ] APPEND-C adds at most one concept per checkpoint.
- [ ] HISTORY-C never exceeds `N`.
- [ ] HISTORY-C uses all solved history.
- [ ] WINDOW-C never uses positions older than `W`.
- [ ] REPLAY-C reservoir is deterministic and bounded.
- [ ] No learned policy reads regime labels.
- [ ] No learned policy reads future rows.


---

# 20. Implement the Continual Experiment Runner

## 20.1 Block execution

For each stream and policy:

- [ ] Initialize empty history.
- [ ] Initialize policy library.
- [ ] Divide the stream into 25-task blocks.
- [ ] Before each block:
    - [ ] validate the library;
    - [ ] compute or retrieve its pricing table;
    - [ ] record pricing meta-cost.
- [ ] For each task:
    - [ ] look up target truth table;
    - [ ] record solved status;
    - [ ] record discovery rank;
    - [ ] charge rank if solved;
    - [ ] charge `B` if unsolved;
    - [ ] save representative program if solved;
    - [ ] save used abstractions;
    - [ ] append the task result to policy history.
- [ ] After the block:
    - [ ] construct the permitted mining corpus;
    - [ ] update reservoir state where applicable;
    - [ ] mine candidates;
    - [ ] select next library;
    - [ ] validate next library;
    - [ ] record transition.
- [ ] Activate the new library only for the following block.


## 20.2 Run integrity

- [ ] Write results incrementally.
- [ ] Use atomic output writes.
- [ ] Make runs resumable at checkpoint boundaries.
- [ ] On resume, verify:
    - [ ] config hash;
    - [ ] code commit policy;
    - [ ] benchmark hash;
    - [ ] previous checkpoint integrity.
- [ ] Never partially overwrite a completed run.
- [ ] Record completion status.


## 20.3 Hard resource ceilings

- [ ] Define maximum pricing runtime.
- [ ] Define maximum memory.
- [ ] Define maximum mining runtime.
- [ ] Define maximum output size where necessary.
- [ ] Treat ceiling exceedance as an explicit policy failure.
- [ ] During final runs, preserve failure events rather than modifying policy behavior.


## 20.4 Output structure

For each run, write:

```text
runs/<run_id>/
├── config.json           # the experiment config and the run record together
├── manifest.json
├── task_metrics.jsonl
├── library_events.jsonl  # includes every policy failure; see below
├── abstractions.jsonl
├── checkpoint_costs.jsonl
├── pricing_index.json
└── logs/
```

Written by `runner::write_run_artifacts`. Three deviations from the original
plan, all deliberate:

- **JSONL, not Parquet.** §14.1 caps dependencies at `sha2` + `thiserror`, and
  the canonical JSON writer already exists in `schemas.rs`. Byte-level output
  is frozen rather than at the mercy of a Parquet crate bump.
- **No `policy_failures` file.** A failure is a *value* on the library event
  (`LibraryOutcome::{Preserved, NoLibrary}`), not a parallel table. Rule 5 is
  that a failed update is never silently replaced; giving failures their own
  file would make a failed checkpoint absent from the main one.
- **No `run_metadata.json`.** Every row carries the run id, config hash, code
  commit, and manifest hash through the single `RunProvenance::stamp`, so a new
  row type cannot quietly omit its provenance.

`checkpoint_costs.jsonl` is the §24.7 meta-cost row: selection wall clock,
peak RSS, candidates proposed/shortlisted/exactly scored, and pricing time.
An existing run directory is never overwritten.

## Runner completion gate

- [ ] One policy can execute one complete 500-task stream.
- [ ] Runs can resume safely.
- [ ] Every task and checkpoint output is attributable to a config and code version.
- [ ] Failure behavior is explicit and reproducible.


---

# 21. Small End-to-End Pilot

## 21.1 Use a reduced configuration

Suggested pilot:

- [ ] one stream;
- [ ] 10–25 tasks per regime;
- [ ] checkpoint every 5 or 10 tasks;
- [ ] reduced pool;
- [ ] all seven policies;
- [ ] same core semantics and ordering;
- [ ] no final statistical claims.


## 21.2 Validate the entire data flow

- [ ] Manifest loads.
- [ ] Each policy starts correctly.
- [ ] Pricing tables are generated or cached.
- [ ] Tasks are evaluated.
- [ ] Representative ASTs are stored.
- [ ] Mining corpora are assembled correctly.
- [ ] Mining updates occur.
- [ ] Library transitions are stored.
- [ ] Metrics tables load.
- [ ] Figures can be generated.
- [ ] A failed policy update is handled correctly.
- [ ] Run resumption works.


## 21.3 Inspect pilot artifacts manually

- [ ] Inspect several solved programs.
- [ ] Inspect several learned abstractions.
- [ ] Inspect concept IDs.
- [ ] Inspect realization IDs.
- [ ] Inspect dependency expansion.
- [ ] Inspect policy-specific histories.
- [ ] Inspect window membership.
- [ ] Inspect reservoir membership.
- [ ] Inspect charged-cost calculations.
- [ ] Inspect cumulative regret calculations.


## 21.4 Check comparability

- [ ] Every policy sees identical task order.
- [ ] Every policy updates at identical checkpoints.
- [ ] FLAT lookup is identical across policies and streams.
- [ ] Policy-specific differences arise only from solutions and library updates.
- [ ] Unsolved tasks do not enter mining corpora.
- [ ] ORACLE is clearly marked as diagnostic.


## End-to-end pilot gate

- [ ] All seven conditions finish.
- [ ] Outputs are complete.
- [ ] No information leakage occurs.
- [ ] Analysis scripts regenerate basic pilot plots.
- [ ] Runtime projection can be updated from real measurements.


---

# 22. Freeze the Experimental Contract

> [!danger] Freeze Before Final Runs
> Once final results begin, do not alter these choices based on observed policy performance.

## 22.1 Freeze core domain

- [ ] Four Boolean inputs.
- [ ] Base DSL.
- [ ] Truth-table bit order.
- [ ] Primary operator costs.
- [ ] Symmetry rules.
- [ ] Enumeration ordering.
- [ ] Semantic-deduplication behavior.
- [ ] Logical candidate-rank definition.


## 22.2 Freeze learning parameters

- [ ] `N = 8`
- [ ] `K = 25`
- [ ] `W = 100`
- [ ] `R = 50`
- [ ] `M = 1`
- [ ] maximum abstraction arity `3`
- [ ] maximum expanded body size `20`
- [ ] validity thresholds
- [ ] miner commit
- [ ] `MineConfig` settings


## 22.3 Freeze benchmark choices

- [ ] Exact easy/middle/hard bin boundaries.
- [ ] Final budget `B`.
- [ ] Main task order.
- [ ] Stream count.
- [ ] All main stream manifests.
- [ ] Random controls.
- [ ] Pool and manifest hashes.


## 22.4 Freeze statistical design

Primary contrasts:

- [ ] `HISTORY-C` versus `APPEND-C` on full-stream cumulative charged cost.
- [ ] `REPLAY-C` versus `WINDOW-C` in P′.
- [ ] `APPEND-C` versus `FLAT` on the first ten tasks after S and T shifts.
- [ ] Best learned policy versus `FLAT` on solve rate and cumulative charged cost.
- [ ] Compression score versus next-block leverage.


Freeze:

- [ ] stream as replication unit;
- [ ] bootstrap method;
- [ ] confidence-interval level;
- [ ] handling of failed policy checkpoints;
- [ ] treatment of budget-censored tasks;
- [ ] Holm correction if formal multiple tests are used.


## 22.5 Write preregistration

- [ ] State research questions.
- [ ] State hypotheses.
- [ ] State non-claims.
- [ ] State conditions.
- [ ] State benchmark construction.
- [ ] State task budget.
- [ ] State primary metrics.
- [ ] State primary contrasts.
- [ ] State exclusion and failure rules.
- [ ] State robustness runs.
- [ ] State completion criteria.
- [ ] Commit the preregistration.
- [ ] Record its commit hash in final run configurations.


---

# 23. Stage 3 — Run the Core Experiment

## 23.1 Perform a final dry run

- [ ] Use final code and configuration.
- [ ] Use a non-final stream.
- [ ] Verify all outputs.
- [ ] Verify runtime and disk projections.
- [ ] Verify cache isolation.
- [ ] Verify deterministic rerun hashes.


## 23.2 Run all conditions

For each of at least 12 streams:

- [ ] `FLAT`
- [ ] `ORACLE`
- [ ] `FROZEN-C`
- [ ] `APPEND-C`
- [ ] `HISTORY-C`
- [ ] `WINDOW-C`
- [ ] `REPLAY-C`


## 23.3 Monitor without modifying design

During runs:

- [ ] Monitor completion status.
- [ ] Monitor disk use.
- [ ] Monitor resource-ceiling failures.
- [ ] Record crashes.
- [ ] Resume only from verified checkpoint state.
- [ ] Do not change hyperparameters in response to emerging results.
- [ ] Do not regenerate unfavorable streams.
- [ ] Do not remove failed policy runs.


## 23.4 Validate completed outputs

- [ ] Every stream contains 500 task rows per policy.
- [ ] Every policy contains 20 checkpoint transitions.
- [ ] Every row contains required hashes.
- [ ] Every solved task has a representative.
- [ ] Every representative has matching semantics.
- [ ] Every library transition is dependency-closed.
- [ ] Every failure event is recorded.
- [ ] No task appears in its own solving library’s corpus.
- [ ] Manifest order is identical across policies.


## Core-run completion gate

- [ ] At least 12 complete stream replications exist.
- [ ] All seven conditions have aligned task records.
- [ ] Primary data tables pass validation.
- [ ] No unresolved integrity failure remains.


---

# 24. Implement Core Metrics

## 24.1 Charged search cost

For each policy and task:

```text
charged_cost =
    discovery_rank, if solved within B
    B, otherwise
```

- [x] Implement exactly.
- [x] Store solved status separately.
- [x] Never interpret `B` as estimated eventual rank.


## 24.2 Solve rate

- [x] Calculate by:
    - [x] policy;
    - [x] regime;
    - [x] complexity bin;
    - [x] stream.
- [x] Calculate paired solve outcomes against FLAT.
- [x] Preserve raw numerator and denominator.


## 24.3 Transfer gain

Implement:

```text
G(p,t) =
    log(FLAT_charged_cost(t) + 1)
    - log(policy_charged_cost(t) + 1)
```

- [x] Positive value means transfer benefit.
- [x] Negative value means abstraction debt.
- [x] Report all-task gain.
- [x] Report gain restricted to tasks solved by both conditions.
- [x] Report median and interquartile range.


## 24.4 Cumulative regret

Implement:

```text
R_p(T) =
    Σ(policy_charged_cost(t) - FLAT_charged_cost(t))
```

- [x] Negative means less search than FLAT.
- [x] Calculate full-stream regret.
- [x] Calculate within-regime regret.
- [x] Produce task-indexed cumulative curves.


## 24.5 Adaptation metrics

At every regime boundary:

- [x] Initial shift penalty:
    - [x] median transfer gain over first ten tasks.
- [x] New-regime steady state:
    - [x] median transfer gain over final 25 tasks.
- [x] Recovery time:
    - [x] 20-task rolling median;
    - [x] within 0.1 log-cost units of final-block median;
    - [x] maintained for two consecutive windows.
- [x] Adaptation cost:
    - [x] cumulative regret within the regime.
- [x] Label steady-state metric as offline analysis.


## 24.6 Library dynamics

At each checkpoint:

- [x] Active concept count.
- [x] Active concept IDs.
- [x] Active realization IDs.
- [x] Jaccard turnover.
- [x] Creation time.
- [x] Death time.
- [x] Reappearance time.
- [x] Lifetime.
- [x] Age at death.
- [x] Arity.
- [x] Expanded definition size.
- [x] Dependency depth.
- [x] Descendant count.
- [x] Compression score at promotion.
- [x] Corpus support count.
- [x] Later unseen-task use count.
- [x] Search weight.


## 24.7 Meta-cost

Record:

- [x] Mining runtime per checkpoint.
- [x] Mining peak memory.
- [x] candidates or iterations examined.
- [x] pricing runtime per library.
- [x] pricing calls.
- [x] cache hits.
- [x] production enumerator runtime.
- [x] total wall-clock time.
- [x] resource-ceiling failures.


> **Implemented in `src/metrics.rs`** (Phase 5.1). It is a pure function of a
> finished run's rows — no enumerator, policy, or manifest in reach — so every
> number above is recomputable from `runs/<run_id>/` alone.
>
> Two things worth knowing before reading a table built from it:
>
> - `RunIndex::new` refuses to pair conditions whose task sequences disagree, so
>   a mispaired comparison is a `MetricsError`, not a plausible number. A run
>   with no `FLAT` condition has no baseline and is rejected outright.
> - `MetaCost::pricing_seconds` is charged to whichever condition first
>   enumerated a given vocabulary. A policy that selected a library an earlier
>   policy had already priced therefore looks free; `pricing_cache_hits` sits
>   beside it so that is visible. `selection_seconds` and the candidate counts
>   are never shared.
>
> §24.5's steady state is exposed as `steady_state_offline`, so the "uses future
> observations" warning reaches every call site rather than living in a doc.

---

# 25. Statistical Analysis

## 25.1 Aggregate at stream level

- [ ] Treat each stream as one independent replication.
- [ ] Calculate task-level metrics first.
- [ ] Aggregate required contrasts within each stream.
- [ ] Never claim that thousands of tasks are thousands of independent experiments.


## 25.2 Paired stream bootstrap

- [ ] Resample streams with replacement.
- [ ] Preserve the paired policies within each sampled stream.
- [ ] Calculate percentile confidence intervals.
- [ ] Fix and record the bootstrap seed.
- [ ] Use enough bootstrap draws for stable intervals.


## 25.3 Hierarchical bootstrap for detailed plots

- [ ] Resample streams.
- [ ] Retain each selected stream’s complete task sequence.
- [ ] Preserve within-stream temporal dependence.
- [ ] Use for regime-by-bin and time-series uncertainty bands.


## 25.4 Solve outcomes

- [ ] Calculate paired solve-rate differences.
- [ ] Optionally calculate McNemar-style summaries.
- [ ] Keep stream-level uncertainty primary.
- [ ] Do not present task-level p-values as though tasks were independent.


## 25.5 Multiple comparisons

- [ ] Emphasize effect sizes.
- [ ] Emphasize confidence intervals.
- [ ] If formal tests are reported:
    - [ ] apply Holm correction to preregistered primary contrasts;
    - [ ] separate exploratory tests clearly.


## Statistical completion gate

- [ ] Every primary contrast has a stream-level estimate.
- [ ] Every estimate has uncertainty.
- [ ] Bootstrap procedures preserve stream dependence.
- [ ] Analysis scripts are deterministic under saved seeds.


---

# 26. Produce the Required Core Figures and Tables

## 26.1 Primary multi-panel figure

Create panels for:

- [ ] Rolling median transfer gain relative to FLAT.
- [ ] Cumulative regret relative to FLAT.
- [ ] Active library size and turnover.
- [ ] REPLAY-C concept timeline.


Include:

- [ ] P boundary;
- [ ] S boundary;
- [ ] T boundary;
- [ ] P′ boundary;
- [ ] MIX boundary;
- [ ] stream-level uncertainty bands;
- [ ] clear indication that ORACLE is diagnostic.


## 26.2 Policy comparison table

For every policy, report:

- [ ] solve rate by regime;
- [ ] median transfer gain by regime;
- [ ] cumulative charged cost;
- [ ] cumulative regret;
- [ ] initial shift penalties;
- [ ] recovery times;
- [ ] active library size;
- [ ] turnover;
- [ ] mining runtime;
- [ ] pricing runtime;
- [ ] failure counts.


## 26.3 Additional diagnostic plots

- [ ] Charged-cost distribution by policy and regime.
- [ ] Transfer gain by complexity bin.
- [ ] Paired solved/unsolved comparisons against FLAT.
- [ ] Library-size trajectory.
- [ ] Jaccard-turnover trajectory.
- [ ] Pricing runtime by active library size.
- [ ] Mining runtime by corpus size.
- [ ] Candidate count by operator arity.


## 26.4 Make outputs reproducible

- [ ] Figures are generated only from saved result tables.
- [ ] Tables are generated only from saved result tables.
- [ ] No synthesis occurs during analysis.
- [ ] Every figure script records source hashes.
- [ ] Every output can be regenerated with one documented command.


---

# 27. Stage 5 — Compression Versus Forward Leverage

This stage occurs after the completed core run.

## 27.1 Collect promoted concepts

- [ ] Deduplicate by concept ID.
- [ ] Preserve all realization IDs.
- [ ] Record promotion checkpoint and policy.
- [ ] Record original compression score.
- [ ] Record mining corpus.


## 27.2 Individual concept pricing

For every unique promoted concept, price:

```text
base DSL
base DSL + concept A
```

- [ ] Use the primary budget.
- [ ] Use the primary cost model.
- [ ] Cache by semantic concept ID and weight.
- [ ] Record pricing meta-cost.


## 27.3 Evaluate individual leverage

Measure gain on:

- [ ] the corpus available when learned;
- [ ] held-out same-regime tasks;
- [ ] the next 25 chronological tasks;
- [ ] each later regime;
- [ ] RANDOM controls where useful.


## 27.4 Contextual leave-one-out analysis

For a preregistered small sample:

- [ ] Start from the actual active library.
- [ ] Price full library.
- [ ] Remove one concept.
- [ ] Restore dependency closure through expansion.
- [ ] Reprice.
- [ ] Measure marginal leverage.
- [ ] Record interaction effects.


## 27.5 Correlation analysis

- [ ] Correlate miner net utility with next-block leverage.
- [ ] Correlate compression with same-regime holdout leverage.
- [ ] Correlate compression with later-regime leverage.
- [ ] Use Spearman rank correlation.
- [ ] Bootstrap confidence intervals at an appropriate grouping level.
- [ ] Do not reduce interpretation to one p-value.


## 27.6 Compression/leverage figure

- [ ] X-axis: retrospective compression score.
- [ ] Y-axis: forward leverage.
- [ ] Separate next-block and same-regime panels or encodings.
- [ ] Indicate motif regime at creation.
- [ ] Indicate arity.
- [ ] Label only:
    - [ ] highest-leverage abstractions;
    - [ ] strongest false-positive compression abstractions;
    - [ ] strongest low-compression/high-leverage abstractions.


---

# 28. Validate Recursive Abstraction Events

A promoted abstraction is not automatically evidence of useful hierarchy.

For each possible event:

- [ ] Confirm it was mined from at least three earlier task solutions.
- [ ] Confirm it is used outside its mining corpus.
- [ ] Confirm positive measured leverage on at least one held-out group.
- [ ] Check whether it becomes a dependency of a later abstraction.
- [ ] Require the later abstraction to satisfy the same held-out-utility criteria.


## 28.1 Produce recursive-reuse output

When validated events exist:

- [ ] Select the most useful lineage.
- [ ] Plot dependency DAG.
- [ ] Annotate creation checkpoint.
- [ ] Annotate later use count.
- [ ] Annotate measured leverage.
- [ ] Distinguish concepts from realizations.


When no validated events exist:

- [ ] Report zero validated events.
- [ ] Do not replace the result with a graph of merely nested macros.


---

# 29. Write the Core Result Before Extensions

**Done — `docs/core_result.md`**, written from `runs/stage3-core-12s` before any
Stage 4 arm was run.

## 29.1 Report the preregistered comparisons

- [x] `HISTORY-C` versus `APPEND-C`. −11,193,304 [−15,115,807, −6,831,104]; supported.
- [x] `REPLAY-C` versus `WINDOW-C` in P′. +1,313,639 [+329,143, +2,490,121]; **reversed**.
- [x] `APPEND-C` versus `FLAT` immediately after S and T shifts. S: −102,852
      [−403,705, +239,638], **null**. T: +669,013 [+386,248, +932,071]; supported.
- [x] Best learned policy versus `FLAT`. `WINDOW-C`, selected by the frozen rule:
      −15,650,538 [−20,565,217, −10,049,269] cost and +3.53 pp
      [+0.47, +6.67] solve rate; supported, and labelled a same-sample
      selected-best comparison everywhere it appears.
- [x] Compression score versus next-block leverage. ρ = −0.300
      [−0.377, −0.228]; **reversed**.


## 29.2 Report negative results honestly

Explicitly discuss when:

- [x] no learned policy beats FLAT — *did not occur*; four of five beat it on
      cost and the prespecified best beats it on both endpoints. Stated as not
      applying rather than quietly omitted (core_result §5.1).
- [x] APPEND-C does not incur debt — *partially*; demonstrated at the T shift,
      **not** demonstrated at the S shift (§5.2).
- [x] WINDOW-C does not adapt faster — *occurred*; its shift penalties are
      indistinguishable from HISTORY-C's and REPLAY-C's (§5.3).
- [x] replay does not help returning regimes — *occurred*; contrast 2 reversed
      (§5.4).
- [x] the miner does not recover oracle-like concepts — *partially*; XOR 12/12
      streams, MUX 6/12 but never during S and with 0.000 forward leverage, MAJ
      0/12 (§5.5, exploratory).
- [x] recursive reuse does not occur — *did not occur*; 427 of 493 promotions
      validate, 131 are dependencies of another validated event (§5.6).
- [x] compression predicts leverage strongly — *did not occur*; it predicts
      negatively (§5.7).
- [x] only unrealistic junk libraries create pollution — *did not occur*;
      `APPEND-C` pollutes with no adversarial input (§5.8).


## 29.3 Separate conclusions

- [x] Claims supported by the primary experiment. core_result §8.1.
- [x] Secondary findings. §8.2.
- [x] Exploratory findings. §8.3, including the post-hoc motif-recovery check.
- [x] Implementation observations. §8.4.
- [x] Speculative implications. §8.5, flagged as speculation.
- [x] Explicit non-claims. §8.6, carried forward from preregistration §3.


## Core write-up gate

- [x] Core findings are written before robustness extensions. No Stage 4 arm has
      been run.
- [x] Conclusions match the scale of the experiment. `n = 12` streams, not 6,000
      tasks; the selected-best caveat is restated at every occurrence; per-regime
      differences are point estimates labelled secondary because the frozen
      analysis code produces no intervals for them.
- [x] Failed hypotheses are not hidden. Two reversals and one null are in the
      same table, in the same tone, as the four supported contrasts.
- [x] Meta-cost is reported alongside task-search cost, with the shared-pricing
      disclosure and the note that seconds and logical candidate rank are not
      commensurable (core_result §6).


---

# 30. Stage 4 — Robustness Runs

Run one design change at a time. Do not run an uncontrolled Cartesian product.

## 30.1 Library bound `N = 16` ☑

Run `stage4-n16`. See `docs/robustness_report.md` §6.

- [x] Keep all other core settings fixed. Generated from `core.json` with exactly
      one field changed, checked mechanically.
- [x] Rerun headline comparisons. All four task contrasts keep their sign and
      significance; contrast 5 attenuates to -0.185 and still excludes zero.
- [x] Compare transfer and pollution. `HISTORY-C` gains most (58.33% -> 60.28%,
      mean active 4.16 -> 6.60) and becomes the arm's best learned policy, so
      `N = 8` was mildly constraining rather than generous.
- [x] Compare pricing and mining meta-cost. `HISTORY-C` selection 51.8 s -> 74.7 s
      and 70 -> 115 libraries priced; `APPEND-C` 64.4 s -> 82.0 s.
- [x] Determine whether conclusions depend on an eight-concept bound. They do not;
      the *ranking* among learned policies does.
- [x] **Recorded before the arm was read:** `N` is not purely a bound.
      `policies::AppendC` uses `library_bound` as the miner iteration count while
      its active set stays unbounded, so the arm asks two questions at once.


## 30.2 Macro cost sensitivity ☑

**RESOLVED — λ is now wired as a single cost model; the three arms are rerun.**
See `docs/robustness_report.md` §8. History preserved: the first pass was void
because `cost_model_lambda` was not wired into the search machine —
`ast::abstraction_weight` implemented the spec formula and was unit-tested, but
had no callers, so every `SearchLibrary` was built through `ast::learned_operator`
with `weight = 1` and all three arms came out byte-identical to core in all seven
conditions (verified not to be an invocation error; void runs preserved under
`runs/stage4-lambda*-void-prewiring/`). λ now reaches the greedy-MDL objective
and every priced library via `ast::learned_operator_lambda`, and λ = 0 reproduces
`stage3-core-12s` byte-for-byte as the regression that certifies the wiring.

Run:

- [x] `lambda = 0.25`  (`runs/stage4-lambda025`)
- [x] `lambda = 0.5`   (`runs/stage4-lambda050`)
- [x] `lambda = 1.0`   (`runs/stage4-lambda100`)


For each:

- [x] Recompute abstraction search weights. Lambda is threaded to the
      `SearchLibrary` construction sites via `ast::learned_operator_lambda`
      (`policies.rs`, `mine.rs`, `leverage.rs`, `analysis.rs`).
- [x] Reprice relevant libraries. Because the miner scores candidates with the
      λ-weighted `language_cost`, changing operator weights changes *what is
      mined*, not only what search costs.
- [x] Rerun headline comparisons — pricing macros less generously makes the
      learners better (best-vs-FLAT +3.53 pp → +13.57 pp at λ = 1) while ORACLE
      degrades; the `T` collapse dissolves by λ = 1.
- [x] Explain that `lambda = 1` does not necessarily make macro representation
      identical to full tree expansion (report §8).
- [x] Validation confirmed: at `lambda = 0` the formula reduces to the constant
      weight, and a full 12-stream λ = 0 rerun matched all 42,000 core rows.


## 30.3 Alternative regime orders ☑

**RESOLVED — code change made and one arm run behind a recorded human gate.**
`BenchmarkConfig::regime_order` makes the curriculum order configurable
(`aud manifest --regime-order`; omitted from the hash at the default, so the
frozen core manifest and every other arm stay byte-unchanged). The `P,T,S,P′,MIX`
arm (S/T swapped) was frozen with `--inspected-by`/`--note` after the pool audit
— identical to the core pool (`06bf7931…`) — was reviewed by a human, and run as
`stage4-regime-tswap`. See `docs/robustness_report.md` §9. It exposed and fixed a
latent defect: `ORACLE` hardcoded the curriculum schedule and now reads the
manifest order (`PolicyContext::regime_schedule`), a no-op for curriculum manifests.

- [x] Preregister several alternative orders. (One S/T-swap arm declared in
      `docs/robustness_plan.md`; the others remain optional future arms.)
- [x] Preserve a returning regime. (P′ returns to P as in core.)
- [x] Preserve MIX as the final regime.
- [x] Keep streams separate from the main estimate. (Reported beside core §8.1,
      never merged into it.)
- [x] Examine order sensitivity rather than averaging everything together —
      every core conclusion survives the swap (contrasts 1/3-T/4 robust, 3-S
      null, 2 significant, ρ = −0.255, T collapse 5/5).


## 30.4 Checkpoint sensitivity ☑

Runs `stage4-k10`, `stage4-k50`. See `docs/robustness_report.md` §5 and §7.

Run:

- [x] `K = 10`
- [x] `K = 50`


Keep other parameters fixed.

- [x] Compare adaptation speed. `K = 10` is the best arm in Stage 4: `WINDOW-C`
      63.85% solve, -20,687,868 vs FLAT, +6.85 pp. The frozen `K = 25` is too
      slow to adapt.
- [x] Compare mining frequency cost. `K = 10` roughly triples selection time
      (`APPEND-C` 150.8 s vs 64.4 s); `K = 50` more than halves it
      (`WINDOW-C` 9.7 s vs 22.9 s) and still beats core on cost.
- [x] Compare library turnover. `K = 10` churns hardest (`WINDOW-C` 58 deaths /
      30 reappearances vs core 36 / 7); `K = 50` has the highest Jaccard
      turnover per checkpoint (0.271) with the fewest checkpoints.
- [x] Compare policy failure rates. Zero failures in both arms, as everywhere in
      Stage 4.
- [x] **`K = 50` is the one arm that breaks findings:** contrast 5 goes null
      (rho = +0.011) and contrast 3-S reverses significantly (-474,413).


## 30.5 Window and replay sensitivity ☑

Runs `stage4-w50`, `stage4-w200`, `stage4-r25`, `stage4-r100`. Values declared in
`docs/robustness_plan.md` before running: one halving and one doubling of each
core value, since preregistration §13 says only "alternate W/R sizes".

Change one at a time:

- [x] window size — `W = 50` nearly matches the best arm (63.35% solve,
      -19,061,157 vs FLAT); `W = 200` is indistinguishable from core.
- [x] replay reservoir size — `R = 25` and `R = 100`. **`R = 100` makes
      `REPLAY-C` the prespecified best learned policy** and collapses contrast 2
      to +289,723 with the interval including zero.
- [x] Keep total corpus interpretation clear. Only `WINDOW-C`/`REPLAY-C` read
      `W`, and only `REPLAY-C` reads `R`; the untouched conditions reproduced the
      core run task-for-task in all four arms, which is the control.
- [x] Compare stability and plasticity. Plasticity dominates: shorter window and
      more frequent rebuilds both help, and the replay penalty shrinks
      monotonically as `R` grows toward `W`. **Contrast 2 is not robust.**


## 30.6 Optional five-input headline replication ☑ EXTENSION IMPLEMENTED

The frozen four-input domain remains `u16` end to end. The executable extension
is deliberately separate (`src/five_input.rs` and
`docs/five_input_extension.md`): it uses `u32` semantics and target-specific
sparse exact ledgers rather than a fictional `2^32` base-complexity artifact.
`ExperimentConfig` now accepts exactly four inputs, preventing the old
misleading five-input config sweep.

Only after core and higher-priority robustness work:

- [x] Define exact five-input semantics.
- [x] Use a target-specific sparse exact price ledger.
- [x] Restrict to `WINDOW-C` versus `FLAT`.
- [x] Require separate pilot-selected bins and a manifest inspection gate.
- [x] Treat results as an extension, not a replacement.


---

# 31. Optional Stage 6 — Leverage-Selected Policy

> [!warning] Do Not Implement Unless Pricing Is Fast Enough
> This policy may require many distinct library-pricing calls.

## 31.1 Define `REPLAY-L`

At each checkpoint:

- [ ] Obtain at most `Q = 24` valid miner-derived candidates.
- [ ] Price `base + candidate` for each.
- [ ] Score candidates only on historical probe tasks.
- [ ] Select a dependency-closed set of at most `N`.
- [ ] Initially use individual leverage scores.
- [ ] Permit at most `2N` local-swap pricing calls.
- [ ] Record every pricing call.
- [ ] Never use future tasks.
- [ ] Never use regime labels.


## 31.2 Compare with `REPLAY-C`

- [ ] Future charged search cost.
- [ ] Returning-regime performance.
- [ ] Library turnover.
- [ ] Compression scores.
- [ ] Forward leverage.
- [ ] Total meta-cost.


## Optional-policy gate

- [ ] Total pricing workload is computationally feasible.
- [ ] Selection remains strictly historical.
- [ ] Meta-cost is fully disclosed.
- [ ] Results are labeled as post-core extension.


---

# 32. Reproducibility Bundle

## 32.1 Release code and environments

- [ ] Source code.
- [ ] Dependency lockfile.
- [ ] Rust toolchain version.
- [ ] `Cargo.lock`.
- [ ] Rust toolchain version when used.
- [ ] Build and installation instructions.


## 32.2 Release experimental inputs

- [ ] Frozen configs.
- [ ] Frozen benchmark manifests.
- [ ] Pool-generation configuration.
- [ ] Exact enumeration contract.
- [ ] All random seeds.
- [ ] Manifest hashes.
- [ ] Preregistration.


## 32.3 Release results

- [ ] Task-level result table.
- [ ] Checkpoint-level library-event table.
- [ ] Abstraction definitions.
- [ ] Failure-event table.
- [ ] Meta-cost table.
- [ ] Aggregate statistical tables.
- [ ] Concept leverage results.


## 32.4 Release analysis code

- [ ] One command regenerates figures.
- [ ] One command regenerates tables.
- [ ] Analysis does not rerun synthesis.
- [ ] Notebook is optional, not the sole executable analysis.
- [ ] Static scripts reproduce all reported values.


## 32.5 Final clean-room test

In a new environment:

- [ ] Install dependencies.
- [ ] Run unit tests.
- [ ] Load saved results.
- [ ] Regenerate all tables.
- [ ] Regenerate all figures.
- [ ] Verify reported numbers.
- [ ] Verify artifact hashes.


---

# 33. Final Definition of Done

The project is complete only when every item below is satisfied.

- [ ] Exact Boolean semantics pass exhaustive tests.
- [ ] Reference enumerator passes deterministic-order tests.
- [ ] Discovery-table lookup matches target-specific enumeration exactly.
- [ ] Base minimal-cost table covers all 65,536 functions.
- [ ] Structured and random benchmark pools are difficulty matched.
- [ ] At least 12 frozen main streams exist.
- [ ] Manual useful abstractions pass or explicitly fail the transfer gate.
- [ ] Irrelevant abstractions pass or explicitly fail the debt gate.
- [ ] Mined rewrites round-trip semantically.
- [ ] Stationary automatic learning passes or has a documented negative result.
- [ ] All seven core conditions run on identical streams.
- [ ] All checkpoint positions are aligned.
- [ ] No self-task or future-task leakage occurs.
- [ ] Primary statistical contrasts are complete.
- [ ] Stream-level confidence intervals are reported.
- [ ] Meta-cost and policy failures are reported.
- [ ] Compression-versus-leverage analysis is complete.
- [ ] Recursive abstraction events are validated rather than merely counted.
- [ ] Every figure and table regenerates from saved data.
- [ ] Conclusions remain bounded to the exact experimental domain.


---

# 34. Condensed Critical Path

Use this section as the high-level progress tracker.

- [x] **1. Mining feasibility** *(Stitch spike, then the native miner)*
    - [x] Parse input.
    - [x] Extract abstractions.
    - [x] Rewrite programs.
    - [x] Verify exact semantics.
- [x] **2. Boolean machinery**
    - [x] `u16` truth tables.
    - [x] AST.
    - [x] costs.
    - [x] operator application.
- [x] **3. Reference enumerator**
    - [x] deterministic cost order;
    - [x] logical candidate rank;
    - [x] semantic deduplication;
    - [x] symmetry pruning.
- [x] **4. Discovery pricing**
    - [x] discovery tables;
    - [x] target lookup;
    - [x] cache;
    - [x] equivalence tests.
- [x] **5. Exact base complexity**
    - [x] discover all 65,536 functions;
    - [x] freeze minimal costs.
- [ ] **6. Benchmark generators**
    - [ ] P;
    - [ ] S;
    - [ ] T;
    - [ ] P′;
    - [ ] MIX;
    - [ ] RANDOM.
- [ ] **7. Manual leverage/debt gate**
    - [ ] XOR;
    - [ ] MUX;
    - [ ] MAJ;
    - [ ] junk libraries;
    - [ ] budget calibration.
- [x] **8. Performance decision**
    - [x] benchmark the reference implementation;
    - [x] port to Rust (done — §12).
- [ ] **9. Miner integration**
    - [x] normalization;
    - [x] concept IDs;
    - [x] realization IDs (lineage metadata);
    - [ ] policy-layer filters;
    - [x] dependency closure.
- [ ] **10. Stationary learning gate**
    - [ ] learned abstraction;
    - [ ] unseen use;
    - [ ] measured benefit.
- [ ] **11. Policies**
    - [ ] FLAT;
    - [ ] ORACLE;
    - [ ] FROZEN-C;
    - [ ] APPEND-C;
    - [ ] HISTORY-C;
    - [ ] WINDOW-C;
    - [ ] REPLAY-C.
- [ ] **12. End-to-end pilot**
    - [ ] one stream;
    - [ ] all policies;
    - [ ] complete outputs.
- [ ] **13. Freeze experiment**
    - [ ] budget;
    - [ ] bins;
    - [ ] manifests;
    - [ ] settings;
    - [ ] preregistration.
- [ ] **14. Core run**
    - [ ] 12 or more streams;
    - [ ] seven conditions;
    - [ ] no design changes.
- [ ] **15. Core analysis**
    - [ ] costs;
    - [ ] gains;
    - [ ] regret;
    - [ ] adaptation;
    - [ ] library dynamics;
    - [ ] statistics.
- [x] **16. Write core result** — `docs/core_result.md`
- [x] **17. Robustness** — `docs/robustness_report.md`; eleven valid arms.
      §30.1/30.4/30.5 done; §30.2 (λ) now wired and rerun; §30.3 (regime order)
      run behind a recorded human gate; §30.6 (five inputs) done as a separate
      `u32` extension, not a sweep — `docs/five_input_extension_result.md`.
- [◐] **18. Optional extensions** — reproducibility bundle assembled
      (`docs/reproducibility_bundle.md`); REPLAY-L (§16 Stage 6) remains optional
      future research.


---

# 35. Current Work Log

## Current phase

- [x] Stage 0B — exact machinery: **complete and green in Rust**
      (semantics, AST, operators, enumerator, pricing, base complexity, miner,
      schemas, RNG).
- [ ] Stage 0C — infrastructure: CLI, docs, configs, task generation.


## Current task

- [x] Port the reference docs and move configs to JSON.
- [ ] Structured task generation (§9).


## Current blocker

- [ ] None recorded.


## Next concrete action

- [ ] Generate the structured task pools in `taskgen.rs` (§9).


## Decisions pending

- [ ] The task budget `B` (§11.5) — calibrated, not guessed.
- [ ] Difficulty bin boundaries (§10.1), from the frozen base-complexity distribution.


## Notes

- [ ] Keep the first implementation deliberately simple.
- [ ] Favor auditable determinism over premature speed.
- [ ] Do not begin policy implementation until manual leverage and stationary automatic learning have both been demonstrated.
- [ ] `AGENTS.md` is the day-to-day status file; this checklist is the plan of record.
