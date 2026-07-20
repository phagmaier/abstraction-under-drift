---
title: Abstraction Under Drift
type: implementation-spec
tags:
  - program-synthesis
  - abstraction-learning
  - continual-learning
  - library-learning
  - dreamcoder
  - boolean-logic
  - representational-debt
  - rust
created: 2026-07-18
updated: 2026-07-19
status: draft
cssclasses:
  - academic
  - wide-table
---

## Final Implementation Specification

> [!info] Document Info
> This is a controlled continual program-synthesis experiment spec.
>
> **Revised for the Rust implementation (2026-07-19).** The original spec assumed a Python system with [Stitch](https://github.com/mlb2251/stitch) as the abstraction miner. The system is now a single Rust crate, and abstraction mining is performed by a native greedy-MDL miner (`src/mine.rs`) rather than by Stitch. The scientific design — domain, cost model, search order, policies, metrics, statistics, and gates — is unchanged. Sections 9, 14, 15, 16, 17, and 21 have been rewritten; §§5.5, 10, 12.9, 13.4, 19, and 20 have targeted amendments.

**A controlled continual program-synthesis experiment on transfer, representational debt, and abstraction-library maintenance under distribution shift**

---

## 1. Executive decision

Build a small, exact Boolean program synthesizer whose active language can acquire reusable parameterized abstractions. Expose that synthesizer to a non-stationary stream of Boolean-function tasks. Compare fixed, frozen, accumulating, bounded-history, recent-window, and replay-based abstraction libraries under exactly the same task streams and search procedure.

The project is not primarily about discovering XOR, proving open-ended intelligence, or recreating DreamCoder. Its empirical object is narrower and stronger:

> [!question] Core Research Question
> **How does changing the vocabulary in which search occurs alter future search effort, and what library-maintenance policy best manages the tradeoff between useful compression and search-space pollution?**

The first implementation should use four Boolean inputs and exact truth-table semantics. It should use cost-ordered bottom-up enumeration, semantic deduplication, and a discovery-index table that prices every target reachable under a given library in one deterministic enumeration run. Abstractions are mined from prior solution programs by a small, deterministic greedy-MDL miner operating directly on the project AST.

> [!note] Miner change from the original spec
> The original plan was to call [Stitch](https://github.com/mlb2251/stitch) rather than write a miner. In practice the integration cost dominated the benefit: programs had to be flattened to prefix s-expressions, Stitch returns *curried* applications (`(AND (fn_0 #0 x0))`) that must be un-curried before they can be evaluated, and the whole path pinned the project to Python 3.12 and one external package's release cadence. The domain here is four-input Boolean logic with programs of a few dozen nodes — far below the scale Stitch's top-down search exists to handle. A ~450-line native miner (§9) recovers the same behavior (iterative, nesting abstractions with measured compression utility) with no serialization round trip and exact determinism.
>
> This is a change of *tooling*, not of claim. The project still does not contribute a new abstraction-learning algorithm; the miner is deliberately the simplest thing that produces valid, semantics-preserving, nesting abstractions, and its quality is measured against `ORACLE` exactly as planned.

The core project ends after a preregistered comparison of five learned-library policies, a fixed baseline, and an oracle diagnostic. Direct leverage-based abstraction selection, five-input replication, richer DSLs, and prospective modeling are extensions. They must not be allowed to delay the core experiment.

### 1.1 Implementation status

| Component | Spec § | State |
|---|---|---|
| Reproducibility metadata, canonical JSON, hashing (`schemas.rs`) | 14 | done |
| Exact semantics (`semantics.rs`) | 4.1 | done |
| Program AST, costs, expansion (`ast.rs`) | 4.4 | done |
| Operators, symmetry, concept ids (`operators.rs`) | 5.4, 9.4 | done |
| Search library container (`abstraction.rs`) | 6 | done |
| Deterministic reference enumerator (`enumerator.rs`) | 5 | done |
| Discovery-index pricing + cache (`pricing.rs`) | 6 | done |
| Exact base complexity (`mincost.rs`) | 7 | done; artifacts not yet generated |
| Abstraction miner + policy-layer filtering/closure (`mine.rs`, `policies.rs`) | 9 | done |
| Task generators | 8.2 | not started |
| Benchmark manifests | 8.6 | not started |
| Policies | 10 | not started |
| Continual runner | 11 | not started |
| Metrics and statistics | 12, 13 | not started |

---

## 2. Scientific claim and scope

### 2.1 Primary question

Under a changing sequence of structured program-synthesis tasks, when does a learned abstraction library reduce cumulative search effort relative to fixed primitives, and when does it increase it?

### 2.2 Secondary questions

1. Does a bounded library selected from full history outperform append-only accumulation?
2. Does selecting from recent experience improve adaptation after a regime shift?
3. Does replay preserve abstractions that become useful when an old regime returns?
4. Does retrospective compression score predict actual forward search leverage?
5. Do abstractions that were learned from earlier solutions become useful components of later solutions or later abstractions?

### 2.3 Hypotheses

> [!tip] **H1 — Positive transfer.** 
> After learning within a structured regime, at least one learned-library policy will reduce future search effort on held-out tasks from that regime relative to `FLAT`.

> [!tip] **H2 — Abstraction debt.** 
> After a distribution shift, an append-only library can impose greater search effort than `FLAT` because obsolete operators still compete in the enumeration order.

> [!tip] **H3 — Bounded selection helps.** 
> A bounded library reselected from all history can have lower cumulative search cost than an append-only library. This isolates the effect of bounding and reselection from the effect of forgetting old data.

> [!tip] **H4 — Recency and replay have distinct effects.** 
> A recent-window library should adapt quickly after a shift, while a recent-plus-replay library should perform better when an old regime returns.

> [!tip] **H5 — Compression and leverage are not identical.** 
> An abstraction's retrospective compression score will not perfectly predict its reduction of search effort on subsequent tasks.

> [!example] **Exploratory hypothesis — Recursive reuse.** 
> Some learned abstractions will be used on unseen tasks and later become dependencies of further useful abstractions.

### 2.4 Explicit non-claims

> [!warning] Explicit Non-Claims
> The project will not claim:

> - artificial general intelligence or open-ended evolution;
> - a literal implementation of Turchin's metasystem transitions;
> - discovery of arbitrary algorithms;
> - asymptotic complexity-class improvements;
> - that useful abstraction emerges in arbitrary environments;
> - that compression is intelligence;
> - novelty from abstraction mining itself.

The tasks deliberately contain planted recurring structure. That is the controlled independent variable, not evidence of universal emergence.

---

## 3. Relation to prior work

[DreamCoder](https://www.neurosymbolic.org/papers/EllisWNSMHCST21.pdf) established a wake-sleep architecture in which program search and learned symbolic libraries bootstrap one another. [Stitch](https://github.com/mlb2251/stitch) provides a substantially faster corpus-guided method for extracting parameterized abstractions and supports iterative extraction in which later abstractions can build on earlier ones. This project's miner (§9) is a deliberately simpler member of that family: same objective (corpus description length), same iterative nesting, but exhaustive frontier proposal instead of top-down search with bounds, which is tractable only because the corpus is small and the language is tiny. Recent work on [prospective compression](https://arxiv.org/abs/2605.09985) studies online abstraction learning under changing latent task-generating processes and argues that retrospective compression alone may be inadequate.

This project therefore does not ask whether library learning is possible. Its niche is a controlled measurement of the *computational consequences* of maintaining a learned library through repeated distribution shifts:

- positive and negative transfer;
- boundedness versus accumulation;
- recency versus replay;
- library turnover and reappearance;
- compression score versus measured search leverage;
- recursive reuse under an exact, fully auditable search process.

---

## 4. Experimental domain

### 4.1 Semantic universe

Each task is a Boolean function

$$

f:\{0,1\}^4 \rightarrow \{0,1\}.

$$

There are exactly $2^{2^4}=65{,}536$ such functions. Represent each function as a `uint16`, with one bit for each input assignment in a fixed lexicographic order.

The four variable truth tables are generated once and tested against a documented bit-order convention. Boolean operations are implemented as bitwise operations masked to 16 bits.

### 4.2 Base DSL

The initial language is:

```text
x0 | x1 | x2 | x3
NOT(expr)
AND(expr, expr)
OR(expr, expr)
```

Do not include constants, XOR, implication, equivalence, MUX, majority, or conditionals in the base language. `AND` and `OR` are commutative; `NOT` is unary.

The base DSL is functionally complete, so every four-input Boolean function is reachable.

### 4.3 Learned operators

A learned abstraction is a parameterized Boolean expression over one to three formal arguments:

```text
A(#0, #1, ...)
```

Version one permits arity 1, 2, or 3 only. Arity zero is a disguised constant and is rejected. Arity above three is rejected because unrestricted k-ary enumeration is the clearest path to an unusable search explosion.

An abstraction is callable as a new operator in subsequent searches. Its definition may use base primitives and active earlier abstractions. Its semantics are exact: evaluate its definition over all assignments to its formal parameters and store its operator truth table.

### 4.4 Programs and costs

Every retained program stores:

```text
ProgramRep
    semantics: uint16
    ast: Node
    language_cost: int
    expanded_tree_cost: int
    discovery_rank: uint64
    used_abstraction_ids: small list
```

Track two different size concepts:

- **Language cost:** cost in the currently active vocabulary; this controls enumeration.
- **Expanded tree cost:** cost after recursively replacing every learned call with its definition; this measures the base-language structure represented by the abstraction.

Do not describe abstraction as deleting complexity. It changes how complexity is represented and searched.

---

## 5. The exact search machine

The experiment is only meaningful if "search cost" denotes one precisely specified abstract machine rather than whatever a particular implementation happens to do.

### 5.1 Cost model

In the primary experiment:

```text
cost(variable)                = 1
cost(NOT(a))                  = 1 + cost(a)
cost(AND(a,b))                = 1 + cost(a) + cost(b)
cost(OR(a,b))                 = 1 + cost(a) + cost(b)
cost(A(a1,...,ak))            = 1 + sum(cost(ai))
```

Thus every primitive or learned operator call costs one language node. This is intentionally favorable to abstraction: a learned multi-node pattern can become one search decision. It is also what makes vocabulary pollution possible, because every abstraction adds another operator whose candidate applications are considered.

This is a model of search under a reusable macro vocabulary, not a claim that all operators have equal physical execution cost.

### 5.2 Cost sensitivity

After the primary experiment, rerun headline comparisons with a definition-size penalty:

$$

w_A(\lambda)=1+\left\lceil \lambda\,(o_A-1)\right\rceil,

$$

where $o_A$ is the number of operator nodes in the abstraction's recursively base-expanded definition and $\lambda\in\{0.25,0.5,1.0\}$. Then:

$$

C(A(a_1,\ldots,a_k))=w_A(\lambda)+\sum_i C(a_i).

$$

This measures whether results survive less generous macro pricing. Do not claim that $\lambda=1$ makes abstractions mathematically inert: repeated parameters and macro argument sharing can still make the representation differ from a fully expanded tree.

### 5.3 Bottom-up enumeration

Enumerate expressions in increasing language cost. For each cost level:

1. Enumerate operators in a fixed global order.
2. Enumerate ordered child-cost partitions whose sum matches the required cost.
3. Enumerate child representatives in stable discovery order.
4. Compute the candidate semantics.
5. Increment the logical candidate counter before semantic deduplication.
6. If the semantics has never been retained, store this first representative.

Only the first representative of each semantic truth table is retained. Because costs are additive and operators are pure, replacing a child with a cheaper representative of identical semantics cannot worsen a parent. Semantic dynamic programming therefore preserves a minimal-cost representative for every reached function.

### 5.4 Symmetry handling

For `AND` and `OR`, enumerate only canonical child orderings.

For each learned operator of arity at most three, compute its argument-permutation symmetry group from its operator truth table. Enumerate only the lexicographically least argument tuple in each symmetry orbit. This prevents a symmetric learned XOR-like operator from being unfairly charged for all permutations while base `AND` and `OR` receive commutativity pruning.

Do not perform algebraic rewrites beyond these declared symmetries. The experiment measures a particular search language, so undocumented optimizer rules would change the object being measured.

### 5.5 Logical candidate rank

The primary search-effort unit is:

> **the number of logical candidate applications considered before a target semantic class is first retained.**

This includes candidates that are later discarded as semantic duplicates. That inclusion is essential: redundant derivations are the mechanism by which a polluted vocabulary can hurt.

The rank must not depend on vector chunk size, thread scheduling, hash-map iteration order, or wall-clock execution. `src/enumerator.rs` is the executable definition of this ordering; any optimized backend added later must reproduce its ranks, representatives, and candidate counters exactly. In practice this means ordered containers (`BTreeMap`/`BTreeSet`) on every path that feeds ordering or hashing, and `HashMap` only where iteration order provably cannot escape.

### 5.6 Budget

Let `B` be the maximum logical candidate rank allowed for a fresh task search. A task is solved under library $L$ if its target is discovered at rank at most `B`.

Choose `B` once using separate pilot task pools, after exact base complexity is available. The target is a binding budget: `FLAT` should solve approximately 60–85% of the middle difficulty bin, with neither universal failure nor universal success. Freeze `B` before generating final evaluation manifests.

---

## 6. Discovery-index tables

Bottom-up enumeration is target-independent. For a fixed language, cost model, tie-breaking rule, and budget, every target sees the same candidate sequence. Only the stopping point differs.

Therefore price a library once:

```text
price_library(L, B):
    enumerate candidates under L up to B
    for each newly reached truth table tt:
        discovery[tt] = current_logical_rank
        representative[tt] = retained AST
    return discovery, representative
```

Then a fresh search for task `t` is exactly:

```text
rank = discovery[target_tt]
solved = rank is present and rank <= B
```

This is not persistent cross-task search memory. It is a batched exact representation of what independent fresh searches under the same static library would do.

### 6.1 Cache key

Cache a priced library by a cryptographic hash over:

- semantic identities of its operators;
- canonical operator order;
- each operator's search weight;
- base DSL version;
- enumeration-order version;
- budget `B`.

The dependency realization of an abstraction need not enter the pricing key when its callable semantics and search weight are unchanged. Keep realization metadata separately for lineage analysis.

### 6.2 Important limitation

Discovery tables make evaluation across many tasks cheap; they do not make evaluating thousands of different candidate libraries free. Any policy that searches over libraries must account for the number and runtime of library-pricing calls it performs.

---

## 7. Exact base complexity

Run the `FLAT` enumerator beyond the task budget until all 65,536 truth tables have been discovered. Store:

```text
base_mincost[tt]
base_discovery_rank[tt]
base_representative[tt]
```

`base_mincost` is the exact minimal AST-node cost in the base DSL under the declared grammar and symmetry rules. It is used to:

- stratify task difficulty;
- match regimes by difficulty;
- define the random control;
- measure expanded complexity;
- audit generated tasks.

If full coverage is unexpectedly intractable, do not silently substitute hidden-generator size. Either optimize the enumerator or define a clearly labeled best-known complexity table and weaken the claim of exact matching.

---

## 8. Benchmark construction

### 8.1 General rule

The solver receives only a target truth table. Hidden generator programs, motif labels, regime labels, and future tasks are unavailable to search and library selection.

The hidden generator program is not treated as the correct solution. Boolean identities may allow a very different minimal representative. Store hidden programs only for benchmark audit.

### 8.2 Structured regimes

Build large deduplicated target pools using grammars biased toward internal motifs:

**P — parity-like.** Hidden programs contain internal `XOR(u,v)` or nested parity structure.

**S — selection-like.** Hidden programs contain internal `MUX(s,a,b)` structure.

**T — threshold-like.** Hidden programs contain internal `MAJ(a,b,c)` or carry-like structure.

**P′ — return.** Fresh targets from the parity-like generator, disjoint from the earlier P block.

**MIX — composition.** Hidden programs contain at least two motif families in genuine composition, such as MUX whose branches include parity and majority structures.

Generator constraints:

- the named motif may not be the root of the entire hidden program;
- bare XOR, MUX, MAJ, their simple input permutations, constants, and projections are excluded as targets;
- every target must depend essentially on at least three of the four inputs; prefer all four;
- duplicate truth tables are removed;
- targets outside selected base-complexity bins are rejected;
- the pool must contain at least ten times as many targets per bin as one stream requires;
- manually inspect a sample, but do not hand-select evaluation targets for desirable results.

### 8.3 RANDOM control

For each structured stream, sample random truth tables from the same exact `base_mincost` histogram, excluding targets already in that stream and trivial functions. This control is "unstructured by construction" only in the sense that targets are sampled semantically rather than from a recurring motif grammar; it does not prove that a random Boolean function contains no compressible substructure.

### 8.4 Complexity bins

Do not hard-code bins before seeing the exact four-input cost distribution. Use the pilot pools to choose three contiguous bins—easy, middle, hard—with adequate representation in every structured regime. Record the final boundaries in the frozen benchmark manifest.

Every regime block in a stream must have the same target count and, as closely as possible, the same count in each complexity bin. Matching should occur at the exact cost-value level when pool sizes allow it.

### 8.5 Main curriculum

The primary stream is:

```text
P(100) -> S(100) -> T(100) -> P'(100) -> MIX(100)
```

Total: 500 attempted tasks and 20 library checkpoints when `K=25`.

Generate at least 12 independent main-order streams. The stream, not the individual task, is the primary replication unit.

After the core run, test order sensitivity with several preregistered alternative orders. Do not mix these into the main estimate. Preserve a returning regime and finish with MIX so that stability and recursive composition remain testable.

### 8.6 Frozen manifests

Generate benchmark manifests before running learned policies. Each task record contains:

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

Keep the hidden program itself in a separate audit file not loaded by the experiment runner.

---

## 9. Abstraction mining

### 9.1 The native miner

Mining is performed by `src/mine.rs`, operating directly on `Node` and `Abstraction`. There is no serialization boundary, no external process, and no dependency to pin.

One mining **iteration** is:

1. **Propose.** For every subtree of every corpus program, enumerate the *frontiers* of that subtree — antichains cutting every root-to-leaf path exactly once — of size `1..=max_holes`. Replacing each frontier node with a formal parameter yields a candidate body, in both the one-parameter-per-hole form and the form where equal arguments share a parameter. Forms within `max_arity` are kept.
2. **Score.** Rank candidates by a cheap analytic estimate, keep the top `shortlist`, then score those exactly by *actually rewriting the corpus* and measuring the language-cost reduction.
3. **Commit.** Take the single best candidate, add it to the library, rewrite the corpus, repeat.

Mining stops early when no candidate reaches `min_utility`. Because later iterations see a corpus that already contains calls to earlier abstractions, abstractions nest — the iterative extraction the design requires.

**Why every candidate leaf must be a hole.** A frontier cuts every root-to-leaf path, so a candidate body's leaves are all parameters and it never mentions a base variable. This is a hard requirement, not an artifact: a mined abstraction earns its place only by becoming a search operator, and an operator's truth table must be a pure function of its formal parameters. A body containing a free `x2` has no such table.

**Utility is measured, not predicted.** Replacing one occurrence of a body `b` of arity `k` saves `cost(b) - k - 1` regardless of what fills the holes, which tempts a score of `occurrences × saving − definition_cost`. That over-counts: occurrences overlap and a top-down rewrite realizes only some of them. The estimate is used *only* to shortlist; committed utility is real corpus cost before minus after. Report `corpus_saving`, `definition_cost`, and `net` separately — a large-saving/large-body abstraction is a different phenomenon from a small cheap one at equal `net`.

**Determinism.** Candidates are keyed in a `BTreeMap` by normalized text; ties break on `(arity asc, definition cost asc, normalized text asc)`. Two runs over the same corpus produce byte-identical libraries. Consequently the "miner nondeterminism" seed listed in §13.4 does not exist.

Maximum abstraction arity is three. The frontier budget defaults to `2 × max_arity`, because a frontier may be wider than the arity it yields once equal arguments collapse: XOR as `AND(OR(#0,#1), NOT(AND(#0,#1)))` is arity 2 but needs a four-node frontier. Proposal is exponential in the hole budget, so that is the first knob to lower if mining a large corpus becomes slow.

Wherever the rest of this document says "Stitch compression score", read `Utility::net`. Wherever it says "Stitch iterations", read `MineConfig::iterations`. Wherever it says "Stitch fails", read `MineError`.

### 9.2 Mining corpus

Only programs from tasks solved before the current checkpoint may enter the miner. A task that consumes the full budget without a solution contributes no program.

The representative program is the first target-solving AST retained by the active library's discovery table. This creates an endogenous learning loop: a policy's current representation affects which solution syntax it discovers and therefore what it can mine next. That feedback is part of the system, but it must be acknowledged when interpreting policy differences.

For controlled analysis of compression versus selection objective, also create an offline shared-corpus experiment using the same base-expanded historical solutions for every selector. This secondary experiment separates selector quality from policy-induced differences in the programs available to mine.

### 9.3 Candidate validity filters

Normalize every proposed abstraction, then require the following. Items marked **(miner)** are enforced inside `mine.rs` today; items marked **(policy)** require the per-task corpus structure the miner does not see and must be enforced by the policy layer when it is built.

- occurrence in at least three distinct task solutions — **(policy)**;
- occurrence below the root in at least two distinct task solutions — **(policy)**;
- positive net corpus description-length gain after charging its definition once — **(miner)**, `min_utility`;
- normalized arity between one and three — **(miner)**;
- every formal parameter is used — **(miner)**, by construction of the frontier;
- recursively expanded body contains at least two operator nodes — **(policy)**;
- recursively expanded body does not exceed a configurable maximum, initially 20 operator nodes — **(policy)**;
- semantics is not a projection, constant, `NOT`, `AND`, or `OR` already present in the base DSL — **(miner)**, primitives are never re-learned;
- semantic novelty relative to active abstractions and other accepted candidates — **(miner)**, candidates are deduplicated by concept id.

Thresholds are configuration values and must be reported. Do not tune them separately for different policies.

### 9.4 Semantic concept identity

Syntax is not a stable identity for Boolean abstractions. Assign each abstraction two identities:

**Concept ID.** Hash of `(arity, canonical operator truth table)`, canonicalized over all formal-parameter permutations. Semantically equivalent operators with renamed or permuted parameters share a concept ID.

**Realization ID.** Hash of the normalized definition AST over base primitives and referenced concept IDs. Different hierarchical implementations of the same concept may have different realization IDs.

Use concept IDs for deduplication, survival, death, and reappearance. Use realization IDs for dependency-depth and lineage analysis.

When canonicalizing a concept under argument permutation, retain the mapping needed to rewrite calls into the canonical argument order.

### 9.5 Dependency closure

An active library must be dependency-closed. If abstraction `B` calls `A`, either `A` is active or `B` is rewritten with `A` expanded before activation. Never leave dangling library references.

The miner's iterative output is naturally ordered by dependency: an abstraction can only reference one committed in an earlier iteration. Preserve that order. When filtering removes an earlier abstraction, expand it inside dependent candidates, renormalize those candidates, and revalidate their scores and identities. `SearchLibrary::validate` enforces acyclicity and closure and must be called before any library is priced.

---

## 10. Library policies

All policies see identical task manifests, checkpoint positions, search budgets, base DSL, miner version, and mining hyperparameters. A checkpoint occurs every `K=25` **attempted tasks**, not every 25 solved tasks. Using attempted tasks keeps update opportunities aligned even when solve rates differ.

Primary bound: `N=8` active learned abstractions. Robustness bound: `N=16`.

### 10.1 FLAT

Never learn or activate abstractions. Price the base DSL once. This is the permanent fixed-representation control.

### 10.2 ORACLE

Use a handcrafted regime-aware diagnostic library:

```text
P or P' : XOR-like operator
S       : MUX
T       : MAJ
MIX     : XOR, MUX, MAJ
```

ORACLE uses forbidden regime knowledge and is not a learner. It estimates whether the benchmark contains exploitable representational leverage and how far the miner is from a simple human-chosen vocabulary.

### 10.3 FROZEN-C

During the first P block, rebuild a compression-selected bounded library at each checkpoint from all solved P tasks so far. After task 100, freeze the active library permanently.

Purpose: measure representational lock-in and transfer of yesterday's vocabulary.

### 10.4 APPEND-C

At each checkpoint, mine all solved history and append at most `M=1` new valid concept with the greatest net mining utility. Never remove an abstraction. Over 20 checkpoints, the library can grow to at most 20 learned concepts.

Purpose: test naive cumulative library growth while keeping growth deterministic and computationally bounded enough to run.

### 10.5 HISTORY-C

At each checkpoint, rebuild a dependency-closed library of at most `N` abstractions from all solved history, using iterative mining (§9).

Purpose: compare with APPEND-C to isolate the effect of a bounded, reselected active vocabulary without discarding historical data.

### 10.6 WINDOW-C

At each checkpoint, rebuild at most `N` abstractions from solutions found among the most recent `W=100` attempted tasks.

Purpose: test aggressive recency and fast forgetting.

### 10.7 REPLAY-C

At each checkpoint, rebuild at most `N` abstractions from:

- solutions found among the most recent `W=100` attempted tasks; plus
- `R=50` older solved tasks maintained by deterministic reservoir sampling.

Purpose: test selective memory. The recent window supplies plasticity; the reservoir supplies stability.

The reservoir seed is fixed per stream. Reservoir membership is updated only from tasks actually solved by that policy.

### 10.8 Why the full condition set is needed

The comparisons answer different causal questions:

| Contrast | Main interpretation |
|---|---|
| learned policy vs FLAT | whether learned representation helps at all |
| FROZEN-C vs adapting policies | cost of representational lock-in |
| HISTORY-C vs APPEND-C | bounded reselection vs accumulation, with full history in both |
| WINDOW-C vs HISTORY-C | recency versus full historical compression |
| REPLAY-C vs WINDOW-C | value of replay when an old regime returns |
| learned policy vs ORACLE | miner/selection gap versus domain's available leverage |

Without HISTORY-C, an APPEND-versus-ADAPTIVE result would confound library size, reselection, and training corpus.

---

## 11. Continual experiment protocol

For each stream and policy:

```text
history = empty
library = initial policy library

for checkpoint block of 25 attempted tasks:
    price current library once to budget B

    for each task in the block:
        look up target in discovery table
        charge its exact rank if solved, otherwise charge B
        if solved:
            record retained representative AST
            record abstractions used
            add solution to policy history

    update policy corpus using history available so far
    mine/select next active library
    validate and record library transition
```

The new library becomes active only for the next block. No task may influence the library used to solve itself.

Checkpoint timing, attempted tasks, and target order are identical across policies. Search caches do not transfer between libraries or streams; only a cached exact price for an identical library configuration may be reused as a computational optimization.

Record policy failures explicitly. If mining returns a `MineError`, a candidate is invalid, or a library cannot be priced within the configured hard resource ceiling, do not silently substitute another library. Preserve the prior valid library for that checkpoint and record the failure event.

---

## 12. Metrics

### 12.1 Per-task operational cost

Define charged search cost:

$$

C^*_{p,t}=
\begin{cases}
\text{discovery rank}, & \text{if solved by }B\\
B, & \text{otherwise.}
\end{cases}

$$

This is the actual logical work consumed by the fixed-budget procedure. It is not an estimate of an unsolved target's eventual rank.

### 12.2 Solve rate

Report solve rate by policy, regime, and exact base-complexity bin. Also report paired solve outcomes against FLAT.

### 12.3 Transfer gain and debt

For a task:

$$

G_{p,t}=\log(C^*_{\text{FLAT},t}+1)-\log(C^*_{p,t}+1).

$$

- `G > 0`: learned library helped.
- `G < 0`: learned library imposed abstraction debt.

Report median, interquartile range, and stream-level confidence intervals. Separately report gains on the subset solved by both conditions so that budget censoring is visible rather than hidden.

### 12.4 Cumulative regret

$$

R_p(T)=\sum_{t=1}^{T}\left(C^*_{p,t}-C^*_{\text{FLAT},t}\right).

$$

Negative regret means the policy used less search than FLAT. Plot cumulative regret across the stream and report totals by regime.

### 12.5 Adaptation metrics

At each regime boundary record:

- **initial shift penalty:** median `G` over the first ten tasks after the shift;
- **new-regime steady state:** median `G` over the final 25 tasks of the regime;
- **recovery time:** earliest task offset where a 20-task rolling median reaches within 0.1 log-cost units of that regime's final-block median for two consecutive windows;
- **adaptation cost:** cumulative regret within the regime.

The steady-state definition uses future observations and is therefore an offline analysis measure, not an online signal available to the policy.

### 12.6 Library dynamics

At every checkpoint record:

- active concept count;
- concept IDs and realization IDs;
- Jaccard turnover from the previous library;
- creation, death, and reappearance times;
- concept lifetime and age at death;
- operator arity and expanded definition size;
- dependency depth and descendants;
- compression score at promotion;
- number of prior corpus tasks containing the pattern;
- use count on later unseen tasks;
- search weight under each cost model.

### 12.7 Compression versus leverage

For every promoted concept, perform a post-hoc individual pricing experiment once:

```text
base DSL
vs
base DSL + concept A
```

Measure its gain on:

- the corpus available when it was learned;
- held-out tasks from the same regime;
- the next 25 chronological tasks;
- each later regime.

This individual leverage measure ignores interactions with other abstractions but is cheap, interpretable, and comparable across concepts. For a smaller preregistered sample of headline abstractions, also compute leave-one-out marginal leverage within the actual active library.

Correlate retrospective mining utility (`Utility::net`) with forward leverage using Spearman rank correlation. Report scatterplots and confidence intervals; do not reduce the conclusion to a p-value.

### 12.8 Validated recursive abstraction event

Count an abstraction as a validated event only if it:

1. was mined from at least three earlier task solutions;
2. is used in a solution to a task outside its mining corpus;
3. provides positive measured leverage on at least one held-out task group; and
4. optionally becomes a dependency of a later abstraction satisfying conditions 1–3.

Report raw promotions separately. Dependency depth without held-out utility is not evidence of meaningful hierarchy.

### 12.9 Meta-cost

Representation quality and the cost of choosing a representation are separate outcomes. Record:

- mining wall-clock time and peak memory per checkpoint;
- number of candidates proposed, shortlisted, and exactly scored per iteration;
- number and wall-clock time of library-pricing calls;
- production enumerator wall-clock time;
- total experiment wall-clock time.

The primary scientific metric remains logical task-search cost, because it is deterministic and implementation-independent. But a library policy that requires enormous meta-search must not be described as computationally superior without disclosing that overhead.

---

## 13. Statistical design

### 13.1 Unit of replication

The stream is the independent replication unit. Tasks within a stream share the same evolving library and are not independent samples.

Run at least 12 independently generated main-order streams. If runtime permits, use 20. Do not inflate apparent sample size by treating 6,000 tasks as 6,000 independent experiments.

### 13.2 Primary contrasts

Freeze these before examining final results:

1. `HISTORY-C` vs `APPEND-C`: cumulative charged cost over the full stream.
2. `REPLAY-C` vs `WINDOW-C`: charged cost in P′.
3. `APPEND-C` vs `FLAT`: initial ten-task penalty after S and T shifts.
4. Best learned policy vs `FLAT`: solve rate and cumulative charged cost on structured streams.
5. Spearman correlation between promotion compression score and next-block leverage.

Other contrasts are secondary or exploratory.

### 13.3 Estimation

For each stream, calculate the relevant aggregate first. Report paired differences and percentile bootstrap confidence intervals by resampling streams with replacement. For regime-by-bin plots, use a hierarchical bootstrap that resamples streams and retains each resampled stream's complete task sequence.

Use paired solve-rate differences or McNemar-style paired summaries for task outcomes, while keeping stream-level intervals primary. If formal null-hypothesis tests are reported for multiple primary contrasts, apply a Holm correction; effect sizes and intervals remain more important.

### 13.4 Seeds and determinism

Separate seeds for:

- benchmark generation;
- task sampling;
- reservoir sampling;
- analysis bootstrap.

Persist every seed in the run manifest. The enumerator itself must be deterministic.

---

## 14. Implementation architecture

The system is a single Rust crate. Everything — semantics, search, pricing, mining, orchestration, metrics, and artifact writing — lives in it. There is no second language in the pipeline.

The original plan was Python-first with an optional Rust enumerator behind a runtime gate. That gate was resolved early and decisively: the Python reference enumerator was too slow to make the projected core run (§17) plausible, so the whole system was ported rather than just its inner loop. The Python code survives at `src/aud/` as a **conformance archive only** — it is not built, tested, imported, or shipped. Its sole remaining job is to justify the frozen expected values in `tests/python_parity.rs`.

### 14.1 Dependencies

```toml
[dependencies]
sha2 = "0.11.0"
thiserror = "2.0.19"
```

That is the complete list, and it should stay that way. JSON parsing and canonical serialization, content hashing, RFC3339 timestamps, and SVG histogram output are hand-rolled in `schemas.rs` and `mincost.rs`.

This is not minimalism for its own sake. Every experiment artifact is content-addressed by a hash over its canonical serialization; a dependency that changes key ordering, float formatting, or separator conventions in a patch release silently invalidates every stored hash in the project. Owning ~200 lines of JSON writer is cheaper than owning that risk. Specifically:

- **do not** add `serde`/`serde_json` — canonical output is the point;
- **do not** add a plotting crate for one histogram;
- `rayon` may be considered only for parallelising *independent* library pricings or streams, never the logical ordering inside one price computation.

Rust edition 2024. No nightly features.

### 14.2 Repository layout

```text
aud/
  Cargo.toml
  AGENTS.md
  Abstraction Under Drift.md      # this document
  src/
    lib.rs
    main.rs                       # CLI entry point (currently a stub)
    errors.rs                     # one thiserror enum per module
    schemas.rs                    # ConfigValue, canonical JSON, hashing, RunRecord
    semantics.rs                  # u16 truth tables and bitwise ops
    ast.rs                        # Node, Abstraction, costs, expansion, parse/print
    operators.rs                  # Operator, symmetry, concept ids, frozen order
    abstraction.rs                # SearchLibrary
    enumerator.rs                 # the canonical deterministic search order
    pricing.rs                    # PricedLibrary, price_library, PricingCache
    mincost.rs                    # exact base complexity + read-only artifacts
    mine.rs                       # greedy-MDL abstraction miner
    taskgen.rs                    # TODO — structured regime generators (§8.2)
    benchmark.rs                  # TODO — pools, bins, frozen manifests (§8.6)
    policies.rs                   # TODO — the seven conditions (§10)
    runner.rs                     # TODO — continual protocol (§11)
    metrics.rs                    # TODO — §12
    stats.rs                      # TODO — §13
    aud/                          # ARCHIVE: abandoned Python prototype
  tests/
    python_parity.rs              # frozen cross-implementation contract
    mining.rs                     # miner ↔ enumerator ↔ pricing integration
  examples/
    mine_scale.rs                 # miner timing probe
  configs/                        # TODO — pilot / core / robustness (JSON)
  benchmarks/
    base_complexity/              # generated, read-only
    manifests/
    audit_hidden_programs/
  runs/
    <run_id>/
      config.json
      manifest.json
      task_metrics.jsonl
      library_events.jsonl
      abstractions.jsonl
      pricing_index.json
      logs/
  docs/
    preregistration.md
    experiment_contract.md
```

Unit tests live in `#[cfg(test)] mod tests` beside the code they test, as is idiomatic; `tests/` is reserved for cross-module contracts. Configs are JSON rather than YAML, because `schemas::parse_json` already exists and a YAML parser would be a third dependency.

### 14.3 Core interfaces

```rust
pub struct Operator {                  // operators.rs
    concept_id: String,
    display_name: String,
    arity: u32,
    truth_table: OperatorTruthTable,   // u8: 2^arity bits
    weight: u32,
    symmetry_permutations: Vec<Vec<u8>>,
}

pub struct SearchLibrary {             // abstraction.rs
    operators: Vec<Operator>,          // priced
    abstractions: AbstractionLibrary,  // definitions, for expansion/validation
    realization_metadata: Metadata,    // NOT priced
    lineage_metadata: Metadata,        // NOT priced
}

pub struct PricedLibrary {             // pricing.rs
    library_hash: String,
    discovery_rank: Vec<u64>,          // 65_536 entries, UNSEEN_RANK sentinel
    representative_ref: Vec<u32>,      // index into representative_asts
    minimal_cost: Vec<u64>,
    representative_asts: Vec<Node>,
}

pub fn price_library(
    library: &SearchLibrary,
    budget: u64,
    cost_model: &CostModel,
) -> Result<PricedLibrary, PricingError>;

pub fn mine(corpus: &[Node], config: &MineConfig) -> Result<MiningResult, MineError>;

pub trait Policy {                     // TODO
    fn library_for_next_block(&mut self, history: &History, checkpoint: usize)
        -> Result<SearchLibrary, PolicyError>;
}
```

`PricedLibrary`'s fields are private with accessor methods, and `SearchLibrary` is constructed through `new` plus `with_*` builders, so neither can be mutated after pricing. This is the type-level replacement for the Python side's frozen dataclasses and `MappingProxyType` wrapping — an invariant the compiler enforces rather than a convention reviewers must police.

### 14.4 Storage

Truth-table arrays are small; AST stores and candidate logs are not. Store only retained representatives, never every duplicate candidate. Persist aggregate candidate counts by cost/operator/partition for audit.

All tabular output is JSONL written through `ConfigValue`, which sorts map keys and fixes separators, so every file is byte-reproducible and content-hashable. Generated base-complexity artifacts are written atomically and then chmod'd to `0o444`: they are an input to everything downstream and must not be edited in place.

Every output row must include `run_id`, `stream_id`, `policy`, `checkpoint`, configuration hash, code commit hash (`schemas::git_commit_hash`), and benchmark manifest hash.

---


## 15. Correctness and validation tests

Unit tests live in `#[cfg(test)] mod tests` next to the code under test; `tests/` holds only cross-module contracts. Run `cargo test`; use `cargo test --release` when exercising the full-universe paths. The current suite is 124 tests.

### 15.1 Semantic tests

- verify the four variable truth tables against all 16 assignments;
- exhaustively compare bitwise `NOT`, `AND`, and `OR` with scalar evaluation;
- verify known XOR, MUX, and MAJ definitions;
- verify abstraction substitution for random argument truth tables;
- verify normalization and parameter-permutation canonicalization.

### 15.2 Enumerator tests

- compare initial discovery order with a tiny hand-enumerated two-variable DSL;
- confirm retained costs never decrease after finalization;
- confirm `base_mincost` matches brute force on small cost limits;
- confirm different chunk sizes produce identical discovery arrays;
- confirm repeated runs produce identical hashes;
- confirm the frozen expected values in `tests/python_parity.rs` still hold;
- confirm symmetry pruning changes candidate count but not reached semantics or minimal cost.

### 15.3 Discovery-table equivalence

For random target sets and libraries, compare:

1. a target-specific fresh enumerator that stops at the target; and
2. lookup in the full discovery table.

Ranks and representative ASTs must match exactly.

### 15.4 Abstraction tests

- calls evaluate identically to recursively expanded definitions;
- semantic duplicates receive the same concept ID;
- different realizations can share a concept ID;
- dependency closure is enforced;
- removing a dependency and expanding it preserves semantics;
- whole-program cache filters reject designed counterexamples;
- valid reusable fragments pass designed positive examples.

### 15.5 Miner tests

- every proposed body has only parameters at its leaves, so no mined operator can reference a free variable;
- substituting the bound arguments back reconstructs the original subtree;
- nested occurrences are both rewritten;
- equal arguments collapse onto one parameter, distinct ones do not;
- rewritten corpora are semantically identical to the originals (`assert_semantic_equivalence`);
- concept ids are content-addressed by semantics, so two syntactic routes to the same operator collide;
- base primitives are never re-learned;
- an incompressible corpus learns nothing rather than committing a negative-utility abstraction;
- mining twice over one corpus yields byte-identical libraries;
- a mined library is accepted by the enumerator and prices reproducibly.

### 15.6 Policy tests

- no task enters the library used to solve itself;
- updates occur at identical attempted-task indices for every policy;
- FROZEN-C never changes after task 100;
- APPEND-C never deletes a concept and adds at most one per checkpoint;
- HISTORY-C never exceeds N and uses all solved history;
- WINDOW-C never uses tasks older than W attempted positions;
- REPLAY-C reservoir updates are deterministic and bounded;
- no policy reads regime labels or future manifest rows.

---

## 16. Build stages, gates, and stop conditions

### Stage 0A — Miner feasibility ✅ passed

Before writing the continual system, prove the miner can extract arity 1–3 abstractions from a hand-built corpus, rewrite programs using them, expose usable utility information, and produce abstractions that reference earlier ones.

**Accept:** semantic round-trip succeeds on a hand-built corpus and all required metadata can be recovered.

**Outcome:** passed twice. First as a Stitch spike in Python (`src/aud/stitch_adapter.py`), which succeeded but exposed the currying and dependency costs recorded in §1. Then natively in `src/mine.rs`, which is what the project now uses. `assert_semantic_equivalence` checks the round trip and `tests/mining.rs` covers the integration with the enumerator and pricing.

### Stage 0B — Exact machinery ⏳ mostly done

Implement semantics, ASTs, reference enumerator, discovery tables, exact `base_mincost`, and benchmark pool generation.

**Accept:** all correctness tests pass; all 65,536 functions are reached; deterministic hashes are stable; adequate structured pools exist in at least three matched bins.

**Status:** semantics, AST, operators, enumerator, pricing, and the `mincost` pipeline are complete and green. Two items remain before this gate closes: a CLI entry point that can actually run the base-complexity computation and persist its artifacts (`mincost::run_cli` is implemented but not yet reachable from `main`), and benchmark pool generation (`taskgen`).

**Stop/revise:** if exact coverage or adequate pool diversity fails, fix the domain or generator before policy code.

### Stage 1 — Manual representational-leverage gate

Price:

- base only;
- base + XOR;
- base + MUX;
- base + MAJ;
- base + 8 semantically distinct, deliberately irrelevant operators;
- base + 16 irrelevant operators.

Evaluate them on held-out P, S, T, MIX, and RANDOM pools matched by base complexity.

**Accept positive-transfer gate:** XOR materially helps P, MUX materially helps S, and MAJ materially helps T relative to FLAT on at least one nontrivial bin.

**Accept debt gate:** at least one realistic irrelevant library produces measurable negative transfer or solve-rate loss somewhere under the calibrated budget.

**If positive transfer fails:** the search order, cost model, or task generator is not expressing the intended phenomenon. Do not proceed to automatic mining.

**If debt fails:** continue only with a revised claim focused on positive transfer and library efficiency, or deliberately alter one factor—larger active libraries, tighter budget, five inputs, or operator cost/order—and rerun the gate. Do not claim to test abstraction debt in a configuration where it cannot be induced on purpose.

### Stage 2 — Stationary automatic-learning gate

Run FLAT, ORACLE, and one bounded compression library on stationary P streams.

**Accept:** the miner produces at least one valid abstraction from prior solutions; the abstraction is used on later held-out P tasks; the learned library improves median charged search cost or solve rate relative to FLAT; and all rewrites remain semantically exact.

The gap to ORACLE diagnoses miner quality.

**Stop/revise:** if manual XOR helps but mined abstractions do not, debug solution-corpus syntax and miner integration. The planted hidden motif may not recur in the synthesizer's actual representatives; changing policies will not solve that problem.

### Stage 3 — Core continual experiment

Run 12+ frozen streams through:

```text
FLAT
ORACLE
FROZEN-C
APPEND-C
HISTORY-C
WINDOW-C
REPLAY-C
```

Use `N=8`, `K=25`, `W=100`, `R=50`, `M=1`, and the frozen primary cost model.

This stage is the minimum complete project. Produce all primary estimates and figures before adding a new algorithm.

### Stage 4 — Robustness

In priority order:

1. `N=16`;
2. macro weight sensitivity $\lambda\in\{0.25,0.5,1.0\}$;
3. alternative regime orders;
4. alternate checkpoint sizes `K in {10, 50}`;
5. alternate window/replay sizes;
6. optional five-input replication of only the headline contrast.

Do not run a full Cartesian product. Change one design factor at a time around the frozen primary configuration.

### Stage 5 — Compression-versus-leverage analysis

Price each unique promoted concept individually and a small sample contextually. Analyze past compression, same-regime holdout leverage, next-block leverage, and later-regime leverage.

This is analysis of concepts produced by the completed core experiment, not a prerequisite for it.

### Stage 6 — Optional leverage-selected policy

Only attempt this if a production price computation is fast enough.

At each checkpoint:

1. obtain at most `Q=24` valid mined candidates;
2. price `base + candidate` for each candidate;
3. score on a probe set containing historical tasks only;
4. take the best dependency-closed `N`, initially using individual leverage;
5. allow at most `2N` extra local-swap pricing calls to model interactions;
6. record all pricing calls as meta-cost.

Call this `REPLAY-L`. Compare it with `REPLAY-C` on future tasks. Never use future tasks or regime labels for selection.

Do not implement the second document's unrestricted `N × candidates × checkpoints` greedy scheme unless pricing is demonstrated to be fast enough for the complete planned run. Discovery tables reduce repeated task solving, but thousands of distinct library pricings can still dominate the project.

---

## 17. Performance and resource gates

After Stage 1, measure median time to price representative libraries of size 0, 8, 16, and 20. Estimate total core runtime as:

```text
number of streams
× number of policy/checkpoint library states
× measured median pricing time
+ mining time
```

Target a complete core experiment in at most 12 wall-clock hours on the intended machine, excluding benchmark generation. If the projection exceeds that, escalate in this order:

1. profile candidate generation by arity and cost level;
2. reuse `PricingCache` so identical library configurations are priced once;
3. lower the miner's hole budget (`MineConfig::max_holes`), whose proposal step is exponential in it, and its `shortlist`, whose exact scoring rewrites the corpus once per candidate;
4. optimize the enumerator's inner loop while keeping `tests/python_parity.rs` green — the frozen ordering is the contract, not the implementation;
5. parallelize independent streams and pricings only, never the logical ordering inside one price computation;
6. only then consider reducing stream count, never below 10 without reporting the loss of precision.

"Rewrite it in Rust" is no longer on this list; that step was already taken (§14). Always benchmark in `--release` — the full-universe enumeration is roughly an order of magnitude slower in a debug build, and a debug timing will produce a badly pessimistic projection.

Add a hard per-library resource ceiling. A library that exceeds it is a policy failure and consumes the task budget for that block; it is not silently removed from the results. During pilot development, such failures should trigger optimization or arity/library-size revision before the final manifest is frozen.

---

## 18. Required outputs

### 18.1 Primary figure

A multi-panel time-series figure:

1. rolling median transfer gain relative to FLAT across all 500 tasks;
2. cumulative regret relative to FLAT;
3. active library size and turnover;
4. a concept timeline for REPLAY-C showing entry, survival, death, and reappearance.

Mark P, S, T, P′, and MIX boundaries. Use stream-level uncertainty bands.

### 18.2 Policy comparison table

For every policy report:

- solve rate by regime;
- median transfer gain by regime;
- cumulative charged cost;
- initial shift penalties;
- recovery times;
- library size and turnover;
- mining and pricing meta-cost.

### 18.3 Compression/leverage figure

Scatter retrospective compression score against next-block and same-regime holdout leverage. Color by motif regime at creation and shape by arity. Label only a small number of high-leverage or strongly misleading abstractions.

### 18.4 Recursive reuse figure

If validated events exist, display the dependency DAG for the most useful lineage, annotated with creation checkpoint, later usage, and measured leverage. If none exist, report zero; do not substitute a graph of unvalidated nested macros.

### 18.5 Reproducibility bundle

Release:

- source code and pinned dependencies;
- frozen configs and benchmark manifests;
- exact enumeration contract;
- all seeds and hashes;
- task-level and checkpoint-level result tables;
- scripts that regenerate every reported figure and table;
- a short preregistration written before Stage 3.

---

## 19. How to interpret outcomes

**APPEND-C improves continually.** In this domain and library-size range, accumulation's representational benefit exceeds pollution. The bounded-ecology hypothesis is not supported.

**APPEND-C helps within regimes but incurs post-shift debt.** The core intuition is supported: a formerly useful vocabulary can become a liability when the environment changes.

**HISTORY-C beats APPEND-C.** Bounded reselection is useful even without forgetting historical data; active vocabulary size or stale operator retention is the likely mechanism.

**WINDOW-C beats HISTORY-C after shifts but loses badly on P′.** Recency increases plasticity at the cost of catastrophic representational forgetting.

**REPLAY-C beats WINDOW-C on P′ while remaining competitive after new shifts.** Replay improves the stability/plasticity tradeoff.

**Compression weakly predicts future leverage.** Retrospective corpus compression is misaligned with the downstream search objective, motivating leverage-aware or prospective selection.

**No learned policy beats FLAT.** Language expansion and redundant derivations cancel the benefit of shorter representations under this search machine. This is a valid negative result, not a cue to add neural guidance until a positive result appears.

**Manual operators help but mined ones do not.** The domain contains leverage, but the actual solved-program corpus or miner fails to recover it. That is a miner/corpus result, not evidence against abstractions generally.

**Debt can only be induced with absurd junk libraries.** The project should bound its conclusion: representational pollution is negligible at realistic four-input library sizes.

---

## 20. Definition of done

The project is complete when all of the following are true:

1. The exact Boolean semantics and reference enumerator pass all correctness tests.
2. Discovery-table lookup exactly matches target-specific fresh enumeration.
3. The base minimal-cost table covers all 65,536 functions.
4. Frozen, difficulty-matched benchmark manifests exist for 12 or more streams.
5. Manual useful and irrelevant libraries have passed or explicitly failed the preregistered leverage/debt gates.
6. Mined abstractions round-trip semantically and pass the stationary-learning gate.
7. All seven core conditions have run on identical task streams with aligned checkpoints.
8. Primary contrasts, confidence intervals, meta-costs, and failure events are reported.
9. Compression-versus-forward-leverage analysis is complete.
10. All figures and tables regenerate from saved results without rerunning synthesis.
11. Conclusions are stated at the scale the experiment supports.

The final defensible claim should have this form:

> Within an exact four-input Boolean synthesis domain, under fixed search budgets, matched task complexity, and repeated controlled distribution shifts, abstraction policy X changed cumulative logical search effort by Y relative to fixed primitives; negative transfer of magnitude Z did or did not emerge; replay did or did not improve return-regime performance; and retrospective compression predicted future leverage to degree R.

That result is bounded, falsifiable, and worth having. The philosophical motivation remains that intelligent adaptation may require changing the representation in which search occurs. The implemented project does not assume that thesis is true; it builds a machine small and exact enough to find out where it is true, where it fails, and why.

---

## 21. Recommended order of implementation

Items 1–5 are complete. Implement the rest in this order and do not skip ahead:

```text
 1. exact u16 semantics and AST                          DONE
 2. operators, concept identity, frozen operator order    DONE
 3. deterministic reference enumerator                    DONE
 4. discovery-index pricing and exact base mincost        DONE
 5. abstraction miner                                     DONE
 6. CLI entry point; generate and freeze base-complexity artifacts
 7. benchmark pools and frozen pilot manifests
 8. manual XOR/MUX/MAJ/junk leverage gate  (Stage 1)
 9. stationary automatic-learning loop     (Stage 2)
10. policy implementations and policy-unit tests
11. small end-to-end pilot with one stream
12. freeze preregistration, configs, bins, and budget
13. run the core experiment                (Stage 3)
14. analyze and write the core result
15. robustness runs                        (Stage 4)
16. optional leverage-selected policy or five-input extension
```

Note the reordering relative to the original plan: what was step 7, "production enumerator only if runtime projection requires it", is gone. That decision was made — the answer was yes, and the whole system is Rust (§14). Do not re-open it.

The most important discipline is to let each gate decide whether the next layer of machinery is justified. The project becomes interesting through clean causal comparisons and exact measurements, not through adding more mechanisms.

---

## References

- Ellis et al., [*DreamCoder: Bootstrapping Inductive Program Synthesis with Wake-Sleep Library Learning*](https://www.neurosymbolic.org/papers/EllisWNSMHCST21.pdf), PLDI 2021.
- Bowers et al., [*Top-Down Synthesis for Library Learning*](https://mlb2251.github.io/stitch.pdf), POPL 2023; [official Stitch implementation](https://github.com/mlb2251/stitch). Not a dependency of this project — see §1 and §9 for why the miner is native — but the objective and the iterative-nesting design come from here.
- Hernandez Cano et al., [*Prospective Compression in Human Abstraction Learning*](https://arxiv.org/abs/2605.09985), arXiv:2605.09985, 2026.
