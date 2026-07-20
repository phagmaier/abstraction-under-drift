"""Exact Boolean semantics for the 4-input universe (Stage 0B).

Every task in this experiment is a Boolean function ``f: {0,1}^4 -> {0,1}``.
There are exactly ``2 ** 16 == 65536`` such functions.  Each is represented
*exactly* as a 16-bit truth table packed into a Python ``int`` (``TruthTable``),
one bit per input assignment.  All Boolean operations are bitwise and masked to
16 bits (:data:`MASK_16`).

Truth-table convention (FROZEN — do not change after benchmark generation)
--------------------------------------------------------------------------
There are 16 input assignments, indexed ``0..15``.  The index *is* the
assignment: writing the index as a 4-bit binary string ``b3 b2 b1 b0`` (most
significant bit first), the variables are read left-to-right::

    index i  ->  (x0, x1, x2, x3)  with
        x0 = (i >> 3) & 1   # most significant bit of the index
        x1 = (i >> 2) & 1
        x2 = (i >> 1) & 1
        x3 = (i >> 0) & 1   # least significant bit of the index

Equivalently the assignment index is ``i = x0*8 + x1*4 + x2*2 + x3``.  This is
the plain lexicographic order of the assignment tuples ``(x0, x1, x2, x3)``::

    i=0  -> 0000        i=8  -> 1000
    i=1  -> 0001        i=9  -> 1001
    i=2  -> 0010        i=10 -> 1010
    i=3  -> 0011        i=11 -> 1011
    i=4  -> 0100        i=12 -> 1100
    i=5  -> 0101        i=13 -> 1101
    i=6  -> 0110        i=14 -> 1110
    i=7  -> 0111        i=15 -> 1111

Bit ``i`` of a :data:`TruthTable` holds the function's value on assignment
``i``.  Therefore:

* **bit 0** corresponds to assignment ``0000`` (``x0=x1=x2=x3=0``);
* **bit 15** corresponds to assignment ``1111`` (``x0=x1=x2=x3=1``).

From this convention the variable truth tables are fixed constants:

============  ========  ================================
Variable      Hex       Set when
============  ========  ================================
``x0``        ``0xFF00``  index bit 3 is set (i in 8..15)
``x1``        ``0xF0F0``  index bit 2 is set
``x2``        ``0xCCCC``  index bit 1 is set
``x3``        ``0xAAAA``  index bit 0 is set (i odd)
============  ========  ================================

XOR, MUX, and MAJ below are *diagnostic* operators.  They are **not** part of
the base DSL (which is exactly ``x0..x3``, ``NOT``, ``AND``, ``OR``); they exist
only for testing and the oracle experiment.
"""

from __future__ import annotations

from collections.abc import Callable

# ---------------------------------------------------------------------------
# 3.2  Truth-table primitives
# ---------------------------------------------------------------------------

TruthTable = int
"""A 4-input Boolean function, packed as a 16-bit truth table in a Python int.

Always in the closed range ``0x0000 .. 0xFFFF``.  Bit ``i`` is the function's
value on input assignment ``i`` (see the module docstring for the convention).
"""

MASK_16: int = 0xFFFF
"""Mask applied after every operation to keep results in 16 bits."""

NUM_INPUTS: int = 4
"""Number of Boolean inputs ``x0..x3``."""

NUM_ASSIGNMENTS: int = 1 << NUM_INPUTS
"""Number of input assignments (``16``)."""


def assignment_for_index(index: int) -> tuple[int, int, int, int]:
    """Return ``(x0, x1, x2, x3)`` for assignment *index* (``0..15``).

    ``x0`` is the most significant bit of the 4-bit index, ``x3`` the least.
    """
    if not 0 <= index < NUM_ASSIGNMENTS:
        raise ValueError(f"assignment index out of range: {index!r}")
    return (
        (index >> 3) & 1,
        (index >> 2) & 1,
        (index >> 1) & 1,
        (index >> 0) & 1,
    )


def index_for_assignment(x0: int, x1: int, x2: int, x3: int) -> int:
    """Inverse of :func:`assignment_for_index`: pack an assignment to its index."""
    return (x0 << 3) | (x1 << 2) | (x2 << 1) | (x3 << 0)


def _variable_truth_table(var_index: int) -> TruthTable:
    """Build the truth table for variable ``x{var_index}`` from the convention."""
    shift = NUM_INPUTS - 1 - var_index
    tt = 0
    for i in range(NUM_ASSIGNMENTS):
        tt |= ((i >> shift) & 1) << i
    return tt & MASK_16


X0: TruthTable = _variable_truth_table(0)  # 0xFF00
X1: TruthTable = _variable_truth_table(1)  # 0xF0F0
X2: TruthTable = _variable_truth_table(2)  # 0xCCCC
X3: TruthTable = _variable_truth_table(3)  # 0xAAAA

VARS: tuple[TruthTable, TruthTable, TruthTable, TruthTable] = (X0, X1, X2, X3)
"""Variable truth tables indexed by variable number: ``VARS[k]`` is ``x{k}``."""


def variable(var_index: int) -> TruthTable:
    """Return the truth table for variable ``x{var_index}`` (``0..3``)."""
    if not 0 <= var_index < NUM_INPUTS:
        raise ValueError(f"variable index out of range: {var_index!r}")
    return VARS[var_index]


# ---------------------------------------------------------------------------
# 3.2  Bitwise Boolean operations (all masked to 16 bits)
# ---------------------------------------------------------------------------


def tt_not(a: TruthTable) -> TruthTable:
    """Bitwise NOT, masked to 16 bits."""
    return (~a) & MASK_16


def tt_and(a: TruthTable, b: TruthTable) -> TruthTable:
    """Bitwise AND, masked to 16 bits."""
    return (a & b) & MASK_16


def tt_or(a: TruthTable, b: TruthTable) -> TruthTable:
    """Bitwise OR, masked to 16 bits."""
    return (a | b) & MASK_16


# ---------------------------------------------------------------------------
# 3.2  Scalar evaluation and construction
# ---------------------------------------------------------------------------


def eval_scalar(tt: TruthTable, x0: int, x1: int, x2: int, x3: int) -> int:
    """Evaluate truth table *tt* on a single assignment; return ``0`` or ``1``."""
    index = index_for_assignment(x0, x1, x2, x3)
    return (tt >> index) & 1


def truth_table_from_function(fn: Callable[[int, int, int, int], object]) -> TruthTable:
    """Build a truth table by evaluating scalar Boolean function *fn* everywhere.

    *fn* receives ``(x0, x1, x2, x3)`` as 0/1 ints; its return value is coerced
    with ``bool``.
    """
    tt = 0
    for i in range(NUM_ASSIGNMENTS):
        x0, x1, x2, x3 = assignment_for_index(i)
        if fn(x0, x1, x2, x3):
            tt |= 1 << i
    return tt & MASK_16


# ---------------------------------------------------------------------------
# 3.3  Diagnostic operators (NOT part of the base DSL)
# ---------------------------------------------------------------------------


def tt_xor(a: TruthTable, b: TruthTable) -> TruthTable:
    """Diagnostic XOR, masked to 16 bits."""
    return (a ^ b) & MASK_16


def tt_mux(select: TruthTable, if_true: TruthTable, if_false: TruthTable) -> TruthTable:
    """Diagnostic 2:1 multiplexer.

    Argument order is FROZEN as ``MUX(select, if_true, if_false)``: where
    *select* is 1 the result is *if_true*, otherwise *if_false*.
    """
    return tt_or(tt_and(select, if_true), tt_and(tt_not(select), if_false))


def tt_maj(a: TruthTable, b: TruthTable, c: TruthTable) -> TruthTable:
    """Diagnostic majority-of-three: 1 where at least two of a, b, c are 1."""
    return tt_or(tt_or(tt_and(a, b), tt_and(a, c)), tt_and(b, c))


# ---------------------------------------------------------------------------
# 3.4  Validity and serialization
# ---------------------------------------------------------------------------


def is_valid_truth_table(tt: object) -> bool:
    """True iff *tt* is an int in the closed range ``0x0000 .. 0xFFFF``."""
    return isinstance(tt, int) and not isinstance(tt, bool) and 0 <= tt <= MASK_16


def serialize_truth_table(tt: TruthTable) -> str:
    """Serialize a truth table to a stable canonical hex string, e.g. ``"0xAAAA"``.

    The format is fixed (``0x`` prefix, exactly 4 uppercase hex digits) so that
    serialized manifests are byte-stable across runs and platforms.
    """
    if not is_valid_truth_table(tt):
        raise ValueError(f"not a valid truth table: {tt!r}")
    return f"0x{tt:04X}"


def deserialize_truth_table(s: str) -> TruthTable:
    """Inverse of :func:`serialize_truth_table`; accepts any base-16 spelling."""
    tt = int(s, 16)
    if not 0 <= tt <= MASK_16:
        raise ValueError(f"deserialized value out of 16-bit range: {s!r}")
    return tt
