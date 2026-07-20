"""Operators — the base primitives plus the unified operator interface (§5).

This module has two layers:

* :class:`PrimitiveOperator` — the three *base-DSL primitives* ``NOT`` / ``AND``
  / ``OR`` with a fixed global identity and ordering.  This is what the program
  AST (:mod:`aud.ast`) references as ``PrimitiveCall.operator``; it knows only a
  primitive's name, arity, and how it applies to argument truth tables / scalars.

* :class:`Operator` — the *unified, search-facing* operator metadata (checklist
  §5.1, spec 14.2).  A single immutable type that describes **both** primitives
  and learned abstractions through one common interface: concept id, display
  name, arity, the operator's own arity-specific truth table, search weight, and
  the argument-permutation symmetry group.  The enumerator, pricing, and library
  bookkeeping consume :class:`Operator`, never the raw enum.

Operator truth tables (checklist §5.2)
--------------------------------------
An operator of arity ``k`` is itself a Boolean function of ``k`` Boolean
arguments, so its *own* truth table has ``2 ** k`` entries — **not** to be
confused with a four-variable *target* truth table (16 bits, :mod:`aud.semantics`).

======  ==============  ==================  =========================
arity   assignments     op-tt bit width     distinct operators
======  ==============  ==================  =========================
1       ``2``           ``2`` bits          ``4``   (``2 ** (2**1)``)
2       ``4``           ``4`` bits          ``16``  (``2 ** (2**2)``)
3       ``8``           ``8`` bits          ``256`` (``2 ** (2**3)``)
======  ==============  ==================  =========================

Operator-truth-table convention (FROZEN)
----------------------------------------
For arity ``k`` there are ``2 ** k`` parameter assignments indexed ``0 .. 2**k-1``.
Mirroring the four-input convention in :mod:`aud.semantics`, parameter ``#0`` is
the **most significant** bit of the assignment index and ``#(k-1)`` the least::

    #i = (index >> (k - 1 - i)) & 1

Bit ``j`` of the operator truth table is the operator's output on assignment
``j``.  From this, the primitives' operator truth tables are fixed constants:
``NOT = 0b01`` (``1``), ``AND = 0b1000`` (``8``), ``OR = 0b1110`` (``14``).

Learned operators are built from an :class:`aud.ast.Abstraction` *body* via
:func:`aud.ast.learned_operator` / :func:`aud.ast.operator_truth_table` (that
direction lives in :mod:`aud.ast` because it needs the body evaluator; keeping
it there avoids an import cycle).  Everything that operates purely on truth
tables — application, symmetry, canonicalization, concept ids — lives here.
"""

from __future__ import annotations

import hashlib
import itertools
import json
from dataclasses import dataclass
from enum import Enum

from aud.semantics import MASK_16, NUM_ASSIGNMENTS, TruthTable, tt_and, tt_not, tt_or

# ---------------------------------------------------------------------------
# Arity bounds (kept in sync with aud.ast.MIN/MAX_ABSTRACTION_ARITY; defined
# here because aud.ast imports this module, not the other way round).
# ---------------------------------------------------------------------------

MIN_OPERATOR_ARITY: int = 1
MAX_OPERATOR_ARITY: int = 3


# ---------------------------------------------------------------------------
# 5.1  Base-DSL primitives
# ---------------------------------------------------------------------------


class PrimitiveOperator(Enum):
    """A base-DSL primitive.

    The member *value* is the display name used in serialization, so
    ``PrimitiveOperator("AND")`` round-trips a serialized head symbol.  Member
    definition order (``NOT``, ``AND``, ``OR``) is the frozen global primitive
    order.
    """

    NOT = "NOT"
    AND = "AND"
    OR = "OR"

    @property
    def display_name(self) -> str:
        """Human/serialization-facing name (identical to the enum value)."""
        return self.value

    @property
    def arity(self) -> int:
        """Number of arguments the primitive takes."""
        return 1 if self is PrimitiveOperator.NOT else 2

    @property
    def commutative(self) -> bool:
        """True for symmetric primitives (``AND``, ``OR``); ``NOT`` is unary."""
        return self in (PrimitiveOperator.AND, PrimitiveOperator.OR)

    @property
    def order_index(self) -> int:
        """Position in the frozen primitive order (``NOT`` < ``AND`` < ``OR``)."""
        return _ORDER.index(self)

    def apply_truth_table(self, args: tuple[TruthTable, ...]) -> TruthTable:
        """Apply the primitive to argument truth tables (16-bit, masked)."""
        if len(args) != self.arity:
            raise ValueError(f"{self.display_name} expects {self.arity} args, got {len(args)}")
        if self is PrimitiveOperator.NOT:
            return tt_not(args[0])
        if self is PrimitiveOperator.AND:
            return tt_and(args[0], args[1])
        return tt_or(args[0], args[1])

    def apply_scalar(self, args: tuple[int, ...]) -> int:
        """Apply the primitive to scalar Boolean args (``0``/``1``)."""
        if len(args) != self.arity:
            raise ValueError(f"{self.display_name} expects {self.arity} args, got {len(args)}")
        if self is PrimitiveOperator.NOT:
            return 1 - (args[0] & 1)
        if self is PrimitiveOperator.AND:
            return args[0] & args[1]
        return args[0] | args[1]


#: Frozen deterministic primitive order.  Enumeration and pricing rely on this.
PRIMITIVE_ORDER: tuple[PrimitiveOperator, ...] = (
    PrimitiveOperator.NOT,
    PrimitiveOperator.AND,
    PrimitiveOperator.OR,
)

_ORDER = PRIMITIVE_ORDER

#: Lookup by display name, for parsing serialized programs.
PRIMITIVE_BY_NAME: dict[str, PrimitiveOperator] = {op.value: op for op in PRIMITIVE_ORDER}


# ---------------------------------------------------------------------------
# 5.2  Operator truth tables — sizing, assignments, validity
# ---------------------------------------------------------------------------


def operator_num_assignments(arity: int) -> int:
    """Number of parameter assignments for an operator of *arity* (``2 ** arity``)."""
    return 1 << arity


def operator_truth_table_bits(arity: int) -> int:
    """Bit width of an *arity*-operator's own truth table (``2 ** arity``)."""
    return 1 << arity


def operator_truth_table_mask(arity: int) -> int:
    """Mask keeping an operator truth table within its ``2 ** arity`` bits."""
    return (1 << (1 << arity)) - 1


def is_valid_operator_truth_table(truth_table: object, arity: int) -> bool:
    """True iff *truth_table* is an int in range for an operator of *arity*."""
    return (
        isinstance(truth_table, int)
        and not isinstance(truth_table, bool)
        and 0 <= truth_table <= operator_truth_table_mask(arity)
    )


def operator_param_assignment(index: int, arity: int) -> tuple[int, ...]:
    """Decode assignment *index* into ``(#0, ..., #(arity-1))`` Boolean values.

    Parameter ``#0`` is the most significant bit of *index* (see module docstring).
    """
    if not 0 <= index < operator_num_assignments(arity):
        raise ValueError(f"operator assignment index out of range: {index!r} (arity {arity})")
    return tuple((index >> (arity - 1 - i)) & 1 for i in range(arity))


def operator_assignment_index(params: tuple[int, ...]) -> int:
    """Encode parameter values ``(#0, ...)`` back to their assignment index."""
    k = len(params)
    return sum((p & 1) << (k - 1 - i) for i, p in enumerate(params))


# ---------------------------------------------------------------------------
# 5.2  Applying operator semantics to argument truth tables
# ---------------------------------------------------------------------------


def apply_operator_truth_table(
    truth_table: TruthTable,
    arity: int,
    args: tuple[TruthTable, ...],
) -> TruthTable:
    """Apply an operator's own truth table to *arity* argument truth tables.

    Works uniformly for arity 1–3.  For each of the 16 four-input assignments,
    the argument bits at that assignment select one entry of *truth_table*; that
    bit becomes the result's bit at the same assignment.  The result is the
    16-bit truth table of ``op(args[0], ..., args[k-1])`` and must agree with
    directly evaluating the abstraction body over the same argument truth tables
    (see :func:`aud.ast.operator_truth_table`).
    """
    if len(args) != arity:
        raise ValueError(f"operator of arity {arity} expects {arity} args, got {len(args)}")
    result = 0
    for i in range(NUM_ASSIGNMENTS):
        idx = 0
        for m in range(arity):
            idx |= ((args[m] >> i) & 1) << (arity - 1 - m)
        if (truth_table >> idx) & 1:
            result |= 1 << i
    return result & MASK_16


def apply_unary_operator(truth_table: TruthTable, a: TruthTable) -> TruthTable:
    """Apply a unary operator truth table to one argument truth table."""
    return apply_operator_truth_table(truth_table, 1, (a,))


def apply_binary_operator(truth_table: TruthTable, a: TruthTable, b: TruthTable) -> TruthTable:
    """Apply a binary operator truth table to two argument truth tables."""
    return apply_operator_truth_table(truth_table, 2, (a, b))


def apply_ternary_operator(
    truth_table: TruthTable, a: TruthTable, b: TruthTable, c: TruthTable
) -> TruthTable:
    """Apply a ternary operator truth table to three argument truth tables."""
    return apply_operator_truth_table(truth_table, 3, (a, b, c))


# ---------------------------------------------------------------------------
# 5.4  Symmetry group and canonicalization (over argument permutations)
# ---------------------------------------------------------------------------


def permute_operator_truth_table(
    truth_table: TruthTable, arity: int, perm: tuple[int, ...]
) -> TruthTable:
    """Return the truth table of ``op`` with its arguments permuted by *perm*.

    ``perm`` is a permutation of ``range(arity)``: the permuted operator feeds
    ``params[perm[i]]`` into original argument position ``i``.  Equivalently,
    ``op_perm(p0, ..., p_{k-1}) = op(p_{perm[0]}, ..., p_{perm[k-1]})``.
    """
    result = 0
    for j in range(operator_num_assignments(arity)):
        params = operator_param_assignment(j, arity)
        source = tuple(params[perm[i]] for i in range(arity))
        if (truth_table >> operator_assignment_index(source)) & 1:
            result |= 1 << j
    return result


def compute_symmetry_permutations(
    truth_table: TruthTable, arity: int
) -> tuple[tuple[int, ...], ...]:
    """Argument-permutation symmetry group of an operator (checklist §5.4).

    Returns every permutation of ``range(arity)`` that leaves *truth_table*
    invariant, sorted deterministically.  Always includes the identity, so the
    result is non-empty.  A commutative binary operator yields
    ``((0, 1), (1, 0))``; an asymmetric one yields ``((0, 1),)``.
    """
    invariant = [
        perm
        for perm in itertools.permutations(range(arity))
        if permute_operator_truth_table(truth_table, arity, perm) == truth_table
    ]
    return tuple(sorted(invariant))


def canonical_operator_truth_table(truth_table: TruthTable, arity: int) -> TruthTable:
    """Least truth table over all argument permutations (concept-id canonical form).

    Two operators that differ only by a permutation of their formal parameters
    share this canonical truth table, hence share a concept id (spec 9.4).
    """
    return min(
        permute_operator_truth_table(truth_table, arity, perm)
        for perm in itertools.permutations(range(arity))
    )


# ---------------------------------------------------------------------------
# 5.1 / 9.4  Concept identity
# ---------------------------------------------------------------------------

#: Hex length of the content hash embedded in a learned concept id.
CONCEPT_ID_HASH_LEN: int = 16


def compute_concept_id(arity: int, truth_table: TruthTable) -> str:
    """Semantic concept id of a learned operator (spec 9.4).

    The id is the hash of ``(arity, canonical operator truth table)`` where the
    truth table is canonicalized over all formal-parameter permutations.  Two
    abstractions with permutation-equivalent semantics therefore get the same
    concept id.  Primitives do **not** use this scheme — they keep their fixed
    global identities (``"NOT"`` / ``"AND"`` / ``"OR"``).
    """
    if not MIN_OPERATOR_ARITY <= arity <= MAX_OPERATOR_ARITY:
        raise ValueError(
            f"operator arity {arity} outside {MIN_OPERATOR_ARITY}..{MAX_OPERATOR_ARITY}"
        )
    if not is_valid_operator_truth_table(truth_table, arity):
        raise ValueError(f"invalid operator truth table {truth_table!r} for arity {arity}")
    canonical = canonical_operator_truth_table(truth_table, arity)
    digest = hashlib.sha256(f"{arity}:{canonical}".encode()).hexdigest()
    return f"c{arity}_{digest[:CONCEPT_ID_HASH_LEN]}"


# ---------------------------------------------------------------------------
# 5.1  Unified operator interface
# ---------------------------------------------------------------------------


@dataclass(frozen=True, slots=True)
class Operator:
    """Immutable, search-facing metadata for one operator (spec 14.2).

    A single common interface for **both** base primitives and learned
    abstractions.  ``truth_table`` is the operator's *own* arity-specific truth
    table (``2 ** arity`` bits), never a four-variable target table.  ``weight``
    is the search cost of one call (``1`` in the core run; the robustness run
    substitutes definition-size weights).  ``symmetry_permutations`` is the
    argument-permutation group used by the enumerator to prune symmetric
    argument orderings.  ``is_primitive`` distinguishes base primitives (fixed
    global identities) from learned operators (content-addressed concept ids).
    """

    concept_id: str
    display_name: str
    arity: int
    truth_table: int
    weight: int
    symmetry_permutations: tuple[tuple[int, ...], ...]
    is_primitive: bool

    def __post_init__(self) -> None:
        if not MIN_OPERATOR_ARITY <= self.arity <= MAX_OPERATOR_ARITY:
            raise ValueError(
                f"operator arity {self.arity} outside {MIN_OPERATOR_ARITY}..{MAX_OPERATOR_ARITY}"
            )
        if not is_valid_operator_truth_table(self.truth_table, self.arity):
            raise ValueError(
                f"invalid operator truth table {self.truth_table!r} for arity {self.arity}"
            )

    @property
    def is_commutative(self) -> bool:
        """True iff the argument-permutation group is larger than the identity."""
        return len(self.symmetry_permutations) > 1

    @classmethod
    def for_primitive(cls, primitive: PrimitiveOperator) -> Operator:
        """Build the unified operator for a base primitive.

        The concept id is the primitive's fixed display name (its frozen global
        identity), the weight is ``1``, and the symmetry group is derived from
        the primitive's own truth table (so ``AND`` / ``OR`` come out commutative
        and ``NOT`` does not).
        """
        arity = primitive.arity
        truth_table = _primitive_operator_truth_table(primitive)
        return cls(
            concept_id=primitive.display_name,
            display_name=primitive.display_name,
            arity=arity,
            truth_table=truth_table,
            weight=1,
            symmetry_permutations=compute_symmetry_permutations(truth_table, arity),
            is_primitive=True,
        )

    def apply_truth_table(self, args: tuple[TruthTable, ...]) -> TruthTable:
        """Apply this operator to argument truth tables (16-bit result)."""
        return apply_operator_truth_table(self.truth_table, self.arity, args)

    def to_dict(self) -> dict[str, object]:
        """Serialize operator metadata to a JSON-friendly dict (§5 gate)."""
        return {
            "concept_id": self.concept_id,
            "display_name": self.display_name,
            "arity": self.arity,
            "truth_table": self.truth_table,
            "weight": self.weight,
            "symmetry_permutations": [list(p) for p in self.symmetry_permutations],
            "is_primitive": self.is_primitive,
        }

    @classmethod
    def from_dict(cls, data: dict[str, object]) -> Operator:
        """Inverse of :meth:`to_dict` (exact round trip)."""
        perms = tuple(
            tuple(int(i) for i in p)
            for p in data["symmetry_permutations"]  # type: ignore[union-attr]
        )
        return cls(
            concept_id=str(data["concept_id"]),
            display_name=str(data["display_name"]),
            arity=int(data["arity"]),  # type: ignore[arg-type]
            truth_table=int(data["truth_table"]),  # type: ignore[arg-type]
            weight=int(data["weight"]),  # type: ignore[arg-type]
            symmetry_permutations=perms,
            is_primitive=bool(data["is_primitive"]),
        )


def _primitive_operator_truth_table(primitive: PrimitiveOperator) -> int:
    """Compute a primitive's own arity-specific operator truth table."""
    arity = primitive.arity
    truth_table = 0
    for j in range(operator_num_assignments(arity)):
        params = operator_param_assignment(j, arity)
        if primitive.apply_scalar(params):
            truth_table |= 1 << j
    return truth_table


# ---------------------------------------------------------------------------
# 5.1  Fixed primitive operator identities
# ---------------------------------------------------------------------------

#: The three base primitives as unified operators, in frozen primitive order.
PRIMITIVE_OPERATORS: tuple[Operator, ...] = tuple(
    Operator.for_primitive(p) for p in PRIMITIVE_ORDER
)

#: Primitive operators keyed by their fixed concept id (``"NOT"`` / ...).
PRIMITIVE_OPERATOR_BY_ID: dict[str, Operator] = {op.concept_id: op for op in PRIMITIVE_OPERATORS}

#: Rank of each primitive concept id in the frozen primitive order.
_PRIMITIVE_RANK: dict[str, int] = {op.concept_id: i for i, op in enumerate(PRIMITIVE_OPERATORS)}


# ---------------------------------------------------------------------------
# 5.3  Fixed operator order + pricing signature
# ---------------------------------------------------------------------------


def operator_sort_key(operator: Operator) -> tuple[int, int, str]:
    """Deterministic sort key implementing the frozen operator order (§5.3).

    Primitives sort first, in their frozen order (``NOT`` < ``AND`` < ``OR``).
    Learned operators sort after all primitives, by ascending concept id (a
    content-addressed, stable key).  The tuple's leading ``0``/``1`` group flag
    keeps primitive ranks and learned concept ids from ever being compared to
    each other.
    """
    if operator.is_primitive:
        return (0, _PRIMITIVE_RANK[operator.concept_id], "")
    return (1, 0, operator.concept_id)


def sort_operators(operators: tuple[Operator, ...]) -> tuple[Operator, ...]:
    """Return *operators* in the frozen canonical order (see :func:`operator_sort_key`)."""
    return tuple(sorted(operators, key=operator_sort_key))


def library_pricing_signature(operators: tuple[Operator, ...]) -> str:
    """Canonical serialization of an operator library for the pricing hash (§5.3, spec 6.2).

    Captures, in canonical operator order, each operator's semantic identity
    (concept id + arity + own truth table) and search weight — the operator
    portion of the library pricing cache key.  :mod:`aud.pricing` folds this in
    with the base DSL version, enumeration-order version, and budget.  Because
    the operators are sorted first, the signature includes the operator order.
    """
    ordered = sort_operators(operators)
    payload = [
        {
            "concept_id": op.concept_id,
            "arity": op.arity,
            "truth_table": op.truth_table,
            "weight": op.weight,
            "is_primitive": op.is_primitive,
        }
        for op in ordered
    ]
    return json.dumps(payload, sort_keys=True, ensure_ascii=False)


def operator_order_hash(operators: tuple[Operator, ...]) -> str:
    """SHA-256 of :func:`library_pricing_signature` — the operator-order price key."""
    return hashlib.sha256(library_pricing_signature(operators).encode("utf-8")).hexdigest()
