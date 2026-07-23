# Experiment Design Contract

This document records **frozen** conventions that must not change once benchmark
generation has begun. Any change here invalidates previously generated
benchmarks and truth tables and requires a version bump plus regeneration.

> [!important] The contract is executable
> Every convention below is asserted in `tests/experiment_contract.rs`. That
> file is the enforcement; this one is the explanation. If a convention here
> cannot be stated as a test, it is not frozen — it is a hope.
>
> This document was verified against the Rust implementation on 2026-07-20 during
> the port from Python. Each convention was re-checked in the code rather than
> carried over on trust: the truth-table encoding, the operator interface, the
> operator truth-table convention, concept identity, the operator order, and the
> pricing hash all survived the port unchanged. The only drift found was
> descriptive — see "Changed in the port" at the end.

Frozen version strings (`schemas.rs`):

| Constant | Value | Bump when |
|---|---|---|
| `DSL_VERSION` | `0.1.0` | the base language or cost model changes |
| `ENUMERATION_ORDER_VERSION` | `1.0.0` | anything in "Reference enumeration order" changes |
| `SCHEMA_VERSION` | `1.1.0` | a persisted artifact's field layout changes |

## Truth-table convention (Stage 0B — FROZEN)

Each task is a Boolean function `f: {0,1}^4 -> {0,1}`. There are exactly 65,536
such functions. Each is represented exactly as a 16-bit truth table (`u16`,
`semantics::TruthTable`), one bit per input assignment. All Boolean operations
are bitwise; because the representation is a `u16` the results are inherently
16-bit and no masking is needed (`MASK_16 = 0xFFFF` is retained for range checks
on values arriving from wider types).

### Assignment order

There are 16 input assignments, indexed `0..15`. The **index is the
assignment**: writing the index as a 4-bit binary string `b3 b2 b1 b0` (most
significant bit first), the variables are read left-to-right so that

```text
x0 = (i >> 3) & 1   // most significant bit of the index
x1 = (i >> 2) & 1
x2 = (i >> 1) & 1
x3 = (i >> 0) & 1   // least significant bit of the index
```

equivalently `i = x0*8 + x1*4 + x2*2 + x3`. This is the plain lexicographic
order of the assignment tuples `(x0, x1, x2, x3)`:

```text
i=0  -> 0000        i=8  -> 1000
i=1  -> 0001        i=9  -> 1001
i=2  -> 0010        i=10 -> 1010
i=3  -> 0011        i=11 -> 1011
i=4  -> 0100        i=12 -> 1100
i=5  -> 0101        i=13 -> 1101
i=6  -> 0110        i=14 -> 1110
i=7  -> 0111        i=15 -> 1111
```

### Bit assignment

Bit `i` of a truth table holds the function's value on assignment `i`. Hence:

- **bit 0** ↔ assignment `0000` (`x0=x1=x2=x3=0`);
- **bit 15** ↔ assignment `1111` (`x0=x1=x2=x3=1`).

### Frozen variable truth tables

| Variable | Truth table | Set when                     |
|----------|-------------|------------------------------|
| `x0`     | `0xFF00`    | index bit 3 set (i in 8..15) |
| `x1`     | `0xF0F0`    | index bit 2 set              |
| `x2`     | `0xCCCC`    | index bit 1 set              |
| `x3`     | `0xAAAA`    | index bit 0 set (i odd)      |

### Serialization

Truth tables serialize to a stable canonical hex string: a `0x` prefix followed
by exactly 4 uppercase hex digits (e.g. `0xAAAA`, `0x000F`). This form is
byte-stable across runs and platforms. Deserialization accepts any base-16
spelling (case-insensitive, optional prefix, surrounding whitespace) but must
round-trip the canonical form — `semantics::{serialize_truth_table,
deserialize_truth_table}`.

### Diagnostic operators (not part of the base DSL)

The base DSL is exactly `x0..x3`, `NOT`, `AND`, `OR`. The following operators
exist only for testing and the oracle experiment and are **never** part of the
synthesis language:

- `tt_xor(a, b)` = `(a AND NOT b) OR (NOT a AND b)`;
- `tt_mux(select, if_true, if_false)` — where `select` is 1 the result is
  `if_true`, otherwise `if_false` (argument order frozen);
- `tt_maj(a, b, c)` — 1 where at least two of `a, b, c` are 1.

The canonical implementation of all of the above lives in `src/semantics.rs`.

## Operators (Stage 0B — FROZEN)

The canonical implementation lives in `src/operators.rs`, with the
abstraction-body bridge (`operator_truth_table`, `learned_operator`) in
`src/ast.rs`.

### Operator interface

Every operator — base primitive or learned abstraction — is described by one
immutable `Operator` type: `concept_id`, `display_name`, `arity`, `truth_table`
(the operator's *own* arity-specific table), `weight` (search cost of one call),
`symmetry_permutations` (the argument-permutation group), and `is_primitive`.
Fields are private and set once at construction, which validates arity bounds
and truth-table range.

### Operator truth-table convention

An operator of arity `k` is a Boolean function of its `k` formal parameters, so
its own truth table has `2 ** k` entries — **never** confuse it with a
four-variable *target* truth table (16 bits). Widths: arity 1 → 2 bits (4
possible operators), arity 2 → 4 bits (16), arity 3 → 8 bits (256). The type is
`OperatorTruthTable = u8`.

Parameter assignments are indexed `0 .. 2**k - 1`. Mirroring the four-input
convention, parameter `#0` is the **most significant** bit of the assignment
index and `#(k-1)` the least: `#i = (index >> (k-1-i)) & 1`. Bit `j` of the
operator truth table is the operator's output on assignment `j`. Hence the
primitives' fixed operator truth tables are `NOT = 0b01`, `AND = 0b1000`,
`OR = 0b1110`.

### Concept identity

Primitives keep fixed global identities: `concept_id ∈ {"NOT", "AND", "OR"}`.
A learned operator's concept id is

```text
c{arity}_{first 16 lowercase hex chars of sha256("{arity}:{canonical_tt}")}
```

where `canonical_tt` is the operator truth table minimized over all
formal-parameter permutations, rendered as a decimal integer in the hashed
preimage. Permutation-equivalent abstractions therefore share a concept id
(spec §9.4). Arity is part of the preimage, so one bit pattern at two arities
gives two distinct concepts.

Concept identity is *semantic*. A **realization** — the particular normalized
body that implements a concept — is stored beside the concept id on its
`Abstraction` definition and may also be copied into `SearchLibrary` lineage
metadata. One concept may have many realizations.

### Fixed operator order (enumeration contract)

Operators are enumerated in this frozen order:

1. **Primitives first**, in their frozen order: `NOT` < `AND` < `OR`.
2. **Learned operators after all primitives**, sorted by **ascending
   `concept_id`** (a content-addressed, stable key).

This ordering is applied by `sort_operators` and is deterministic regardless of
the order operators are supplied in. It must not depend on hash-map iteration,
threading, or promotion history.

### Library pricing hash

The operator portion of the library pricing cache key (spec §6.2) is
`library_pricing_signature`: the operators in the frozen canonical order above,
each serialized as `(arity, concept_id, is_primitive, truth_table, weight)` with
keys in alphabetical order. Because the operators are sorted first, the
**operator order is included in the pricing hash**.

`pricing::library_hash` folds that signature together with the base DSL version,
the enumeration-order version, the budget `B`, and the cost-model id, then takes
the SHA-256 of the canonical compact JSON of the whole payload.

Excluded from the key, and required to stay excluded: display names, abstraction
bodies, realization ids, policy ownership, and lineage. None of them can change
what the enumerator does when operator semantics and weights are fixed, and
excluding them is what lets two policies that reach the same vocabulary by
different routes share one priced enumeration.

> The signature is emitted by hand, with `", "` and `": "` separators, while the
> hashed payload is re-serialized compactly. That asymmetry is inherited from the
> Python implementation's `json.dumps` defaults and is load-bearing: a JSON
> library's compact separators would silently change every pricing hash.

## Reference enumeration order (Stage 0B — FROZEN)

The canonical implementation lives in `src/enumerator.rs`. The frozen
`ENUMERATION_ORDER_VERSION = "1.0.0"` means:

1. Terminal variables are logical candidates at language cost 1 and receive
   ranks before operator applications, in `x0`, `x1`, `x2`, `x3` order.
2. Language costs increase monotonically. Within a cost, operators use the
   fixed order above.
3. For each operator, positive ordered child-cost partitions are visited in
   lexicographic order. Representatives within each partition remain in their
   original discovery order.
4. Symmetry canonicalization compares tuples of child discovery ranks. Only the
   lexicographically least tuple in each declared permutation-symmetry orbit is
   a logical candidate. Symmetry-pruned tuples receive no rank.
5. A logical candidate receives its rank before semantic deduplication. Duplicate
   semantics therefore consume budget. The first representative of each target
   truth table is retained permanently.
6. Stable chunking may batch argument tuples but may not change any of the order
   above. Hash-map insertion order, tracing, and parallelism may not affect
   results.

The deterministic hard resource ceiling, when configured, is measured in the
same logical candidate applications as the search budget but returns a distinct
failure status. Full semantic coverage takes priority immediately when the
65,536th target truth table is retained.

Determinism here is structural, not incidental: any map or set on a path that
feeds ordering or hashing is a `BTreeMap`/`BTreeSet`. `HashMap` appears only
where iteration order cannot escape.

## Seeds (§13.4 — FROZEN once a benchmark is generated)

`rng.rs` derives one independent stream per purpose from the run's master seed:

```text
stream_seed = splitmix64(master_seed ^ fnv1a64(purpose))
```

with purposes `benchmark_generation`, `task_sampling`, `reservoir`, and
`bootstrap`. The generator is SplitMix64-seeded xoshiro256\*\*, and
`next_below` uses rejection sampling — never modulo — so task sampling is
unbiased. Renaming a purpose changes its stream; adding one does not disturb the
others.

There is no miner seed: `mine.rs` is deterministic by construction.

Run schema `1.1.0` replaces the old anonymous seed list with a purpose-keyed
map. Each value is a 16-digit lowercase hexadecimal `u64`. The run record
contains the benchmark master and every concrete benchmark-generation,
task-sampling, and RANDOM-control substream; the experiment master; the
reservoir root and every per-stream reservoir seed; and the analysis-bootstrap
seed. The copied benchmark manifest also retains every task's generator seed.
This is intentionally redundant: a replay can audit exact values without
having to infer purpose strings from generator internals.

## Changed in the port

None of the frozen conventions changed. Three descriptive details did:

- **The reference implementation moved.** `src/aud/*.py` → `src/*.rs`;
  `reference_enumerator.py` → `enumerator.rs`. The Python code is a conformance
  archive, and `tests/python_parity.rs` freezes values captured from it — a diff
  there means the port drifted, not that a test needs updating.
- **`MASK_16` is no longer applied to results.** Python `int` is unbounded so
  every Boolean operation had to mask; `u16` is bounded by construction. Same
  results, one fewer place to forget.
- **"process hash seed" is gone** from the enumeration-order list. It was a
  Python-specific hazard (`PYTHONHASHSEED` randomizing `str` hashing). The Rust
  equivalent — `HashMap`'s per-process `RandomState` — is excluded by the
  `BTreeMap` rule above.
