"""The program AST for the exact search machine (checklist section 4).

An AST is an immutable tree built from four node variants:

* :class:`Variable` — a Boolean input ``x0..x3``;
* :class:`Parameter` — a formal argument ``#0..#k-1`` (abstraction bodies only);
* :class:`PrimitiveCall` — a base primitive (``NOT`` / ``AND`` / ``OR``) applied
  to children;
* :class:`AbstractionCall` — a learned abstraction, referenced by *concept id*,
  applied to children.

Nodes are frozen dataclasses: immutable, hashable, and value-comparable.  Child
order is explicit (a tuple).  Serialization is via :func:`to_text` /
:func:`parse`, which round-trip exactly.

A :class:`Abstraction` is a learned operator *definition*: a ``concept_id``, an
``arity`` (1–3), and a ``body`` AST over parameters ``#0..#arity-1`` (and,
optionally, base variables and earlier abstractions).  Operations that must
resolve abstraction calls — expansion, expanded cost, dependency analysis —
take a *library* mapping concept id → :class:`Abstraction`.  A library used for
these operations must be dependency-closed (no dangling references) and acyclic.

Two cost concepts are kept strictly separate (spec 4.4):

* **language cost** — cost in the active vocabulary; every call is one node.
  Drives enumeration.
* **expanded tree cost** — cost after recursively inlining every learned call;
  measures base-language structure.
"""

from __future__ import annotations

import math
from collections.abc import Iterator, Mapping, Sequence
from dataclasses import dataclass

from aud.operators import (
    PRIMITIVE_BY_NAME,
    Operator,
    PrimitiveOperator,
    compute_symmetry_permutations,
)
from aud.semantics import NUM_INPUTS, VARS, TruthTable

# ---------------------------------------------------------------------------
# Constants
# ---------------------------------------------------------------------------

MIN_ABSTRACTION_ARITY: int = 1
MAX_ABSTRACTION_ARITY: int = 3

#: Weighted-abstraction-cost lambdas (spec 4.4).  NOT active in the core run.
WEIGHT_LAMBDAS: tuple[float, ...] = (0.25, 0.5, 1.0)


# ---------------------------------------------------------------------------
# 4.1  Node variants
# ---------------------------------------------------------------------------


@dataclass(frozen=True, slots=True)
class Variable:
    """A Boolean input variable ``x{index}`` with ``0 <= index < 4``."""

    index: int


@dataclass(frozen=True, slots=True)
class Parameter:
    """A formal abstraction parameter ``#{index}`` (abstraction bodies only)."""

    index: int


@dataclass(frozen=True, slots=True)
class PrimitiveCall:
    """A base primitive applied to ``children`` (arity must match)."""

    operator: PrimitiveOperator
    children: tuple[Node, ...]


@dataclass(frozen=True, slots=True)
class AbstractionCall:
    """A learned abstraction (by ``concept_id``) applied to ``children``."""

    concept_id: str
    children: tuple[Node, ...]


#: Any AST node.
Node = Variable | Parameter | PrimitiveCall | AbstractionCall

#: A learned-abstraction library: concept id -> definition.
Library = Mapping[str, "Abstraction"]


@dataclass(frozen=True, slots=True)
class Abstraction:
    """A learned-operator definition: ``concept_id``, ``arity``, ``body``."""

    concept_id: str
    arity: int
    body: Node


# ---------------------------------------------------------------------------
# Errors
# ---------------------------------------------------------------------------


class InvalidASTError(ValueError):
    """Raised when an AST or abstraction violates a structural invariant."""


class CyclicDependencyError(InvalidASTError):
    """Raised when an abstraction library contains a dependency cycle."""


# ---------------------------------------------------------------------------
# 4.3  Structural traversal
# ---------------------------------------------------------------------------


def children_of(node: Node) -> tuple[Node, ...]:
    """Return the direct children of *node* (empty for leaves)."""
    if isinstance(node, PrimitiveCall | AbstractionCall):
        return node.children
    return ()


def iter_nodes(node: Node) -> Iterator[Node]:
    """Yield every node in the tree in pre-order (self, then children)."""
    yield node
    for child in children_of(node):
        yield from iter_nodes(child)


def count_operator_nodes(node: Node) -> int:
    """Count primitive- and abstraction-call nodes (i.e. non-leaf nodes)."""
    return sum(1 for n in iter_nodes(node) if isinstance(n, PrimitiveCall | AbstractionCall))


def collect_parameters(node: Node) -> frozenset[int]:
    """Return the set of formal-parameter indices referenced in *node*."""
    return frozenset(n.index for n in iter_nodes(node) if isinstance(n, Parameter))


def direct_abstractions(node: Node) -> tuple[str, ...]:
    """Return the concept ids called *directly* in *node*, sorted and unique."""
    seen = {n.concept_id for n in iter_nodes(node) if isinstance(n, AbstractionCall)}
    return tuple(sorted(seen))


def collect_used_abstractions(node: Node) -> tuple[str, ...]:
    """Alias for :func:`direct_abstractions` (concept ids used in this AST)."""
    return direct_abstractions(node)


def collect_dependencies(node: Node, library: Library) -> frozenset[str]:
    """Return the transitive closure of concept ids *node* depends on."""
    result: set[str] = set()
    stack = list(direct_abstractions(node))
    while stack:
        cid = stack.pop()
        if cid in result:
            continue
        if cid not in library:
            raise InvalidASTError(f"dangling abstraction reference: {cid!r}")
        result.add(cid)
        stack.extend(direct_abstractions(library[cid].body))
    return frozenset(result)


# ---------------------------------------------------------------------------
# 4.3  Evaluation
# ---------------------------------------------------------------------------


def evaluate_truth_table(
    node: Node,
    library: Library | None = None,
    params: Sequence[TruthTable] = (),
) -> TruthTable:
    """Evaluate *node* to its 16-bit truth table.

    ``params`` binds formal parameters to argument truth tables (used while
    resolving an abstraction body).  ``library`` resolves abstraction calls.
    """
    if isinstance(node, Variable):
        return VARS[node.index]
    if isinstance(node, Parameter):
        return params[node.index]
    if isinstance(node, PrimitiveCall):
        args = tuple(evaluate_truth_table(c, library, params) for c in node.children)
        return node.operator.apply_truth_table(args)
    # AbstractionCall
    if library is None or node.concept_id not in library:
        raise InvalidASTError(f"dangling abstraction reference: {node.concept_id!r}")
    arg_tts = tuple(evaluate_truth_table(c, library, params) for c in node.children)
    return evaluate_truth_table(library[node.concept_id].body, library, arg_tts)


def evaluate_scalar(
    node: Node,
    assignment: tuple[int, int, int, int],
    library: Library | None = None,
    params: Sequence[int] = (),
) -> int:
    """Evaluate *node* on a single input ``assignment`` to a ``0``/``1`` bit."""
    if isinstance(node, Variable):
        return assignment[node.index]
    if isinstance(node, Parameter):
        return params[node.index]
    if isinstance(node, PrimitiveCall):
        args = tuple(evaluate_scalar(c, assignment, library, params) for c in node.children)
        return node.operator.apply_scalar(args)
    # AbstractionCall
    if library is None or node.concept_id not in library:
        raise InvalidASTError(f"dangling abstraction reference: {node.concept_id!r}")
    arg_bits = tuple(evaluate_scalar(c, assignment, library, params) for c in node.children)
    return evaluate_scalar(library[node.concept_id].body, assignment, library, arg_bits)


# ---------------------------------------------------------------------------
# 4.3  Substitution and expansion
# ---------------------------------------------------------------------------


def substitute(node: Node, args: Sequence[Node]) -> Node:
    """Replace every ``Parameter(i)`` in *node* with ``args[i]``."""
    if isinstance(node, Variable):
        return node
    if isinstance(node, Parameter):
        return args[node.index]
    if isinstance(node, PrimitiveCall):
        return PrimitiveCall(node.operator, tuple(substitute(c, args) for c in node.children))
    return AbstractionCall(node.concept_id, tuple(substitute(c, args) for c in node.children))


def expand(node: Node, library: Library | None = None) -> Node:
    """Recursively inline every abstraction call into base primitives.

    The result contains only :class:`Variable`, :class:`Parameter` and
    :class:`PrimitiveCall` nodes.  Assumes *library* is acyclic (validate first).
    """
    if isinstance(node, Variable | Parameter):
        return node
    if isinstance(node, PrimitiveCall):
        return PrimitiveCall(node.operator, tuple(expand(c, library) for c in node.children))
    # AbstractionCall
    if library is None or node.concept_id not in library:
        raise InvalidASTError(f"dangling abstraction reference: {node.concept_id!r}")
    expanded_children = tuple(expand(c, library) for c in node.children)
    expanded_body = expand(library[node.concept_id].body, library)
    return substitute(expanded_body, expanded_children)


# ---------------------------------------------------------------------------
# 4.3  Dependency depth
# ---------------------------------------------------------------------------


def _abstraction_depth(concept_id: str, library: Library, visiting: frozenset[str]) -> int:
    if concept_id in visiting:
        raise CyclicDependencyError(f"cyclic abstraction dependency at {concept_id!r}")
    if concept_id not in library:
        raise InvalidASTError(f"dangling abstraction reference: {concept_id!r}")
    deps = direct_abstractions(library[concept_id].body)
    inner = visiting | {concept_id}
    return 1 + max((_abstraction_depth(d, library, inner) for d in deps), default=0)


def dependency_depth(node: Node, library: Library) -> int:
    """Return the maximum abstraction-nesting depth reachable from *node*.

    A base program (no abstraction calls) has depth ``0``.  Calling an
    abstraction whose body is pure primitives gives depth ``1``; calling one
    that itself calls another gives depth ``2``; and so on.  Raises
    :class:`CyclicDependencyError` if the library has a cycle.
    """
    deps = direct_abstractions(node)
    return max((_abstraction_depth(d, library, frozenset()) for d in deps), default=0)


# ---------------------------------------------------------------------------
# 4.4  Costs
# ---------------------------------------------------------------------------


def language_cost(node: Node, weights: Mapping[str, int] | None = None) -> int:
    """Language cost of *node* in the active vocabulary (spec 5.1).

    ``variable`` / ``parameter`` cost 1; every call costs its operator weight
    plus the sum of its children's costs.  Without *weights* every call weighs
    1 (the core-run model).  With *weights* an abstraction call uses
    ``weights[concept_id]`` (defaulting to 1); primitives always weigh 1.
    """
    if isinstance(node, Variable | Parameter):
        return 1
    if isinstance(node, PrimitiveCall):
        return 1 + sum(language_cost(c, weights) for c in node.children)
    # AbstractionCall
    w = 1 if weights is None else weights.get(node.concept_id, 1)
    return w + sum(language_cost(c, weights) for c in node.children)


def expanded_tree_cost(node: Node, library: Library | None = None) -> int:
    """Language cost of the fully expanded (base-language) tree (spec 4.4)."""
    return language_cost(expand(node, library))


def expanded_operator_node_count(abstraction: Abstraction, library: Library | None = None) -> int:
    """Number of operator nodes in *abstraction*'s fully expanded body."""
    return count_operator_nodes(expand(abstraction.body, library))


def abstraction_weight(abstraction: Abstraction, lam: float, library: Library | None = None) -> int:
    """Optional weighted search cost of an abstraction (spec 4.4).

    ``weight(A, lambda) = 1 + ceil(lambda * (expanded_operator_nodes(A) - 1))``.
    Not activated in the initial core run.
    """
    nodes = expanded_operator_node_count(abstraction, library)
    return 1 + math.ceil(lam * (nodes - 1))


# ---------------------------------------------------------------------------
# 5.1 / 5.2  Learned operators (bridge from an abstraction body to aud.operators)
# ---------------------------------------------------------------------------


def _evaluate_operator_body(node: Node, params: Sequence[int], library: Library | None) -> int:
    """Evaluate an abstraction *body* on a scalar parameter assignment.

    Like :func:`evaluate_scalar`, but the operator's own truth table is a pure
    function of its formal parameters, so a free base :class:`Variable` in the
    body is rejected rather than silently read from a four-input assignment.
    """
    if isinstance(node, Parameter):
        return params[node.index]
    if isinstance(node, Variable):
        raise InvalidASTError(
            f"operator body must be a pure function of its parameters; found free variable "
            f"x{node.index}"
        )
    if isinstance(node, PrimitiveCall):
        args = tuple(_evaluate_operator_body(c, params, library) for c in node.children)
        return node.operator.apply_scalar(args)
    # AbstractionCall
    if library is None or node.concept_id not in library:
        raise InvalidASTError(f"dangling abstraction reference: {node.concept_id!r}")
    arg_bits = tuple(_evaluate_operator_body(c, params, library) for c in node.children)
    return _evaluate_operator_body(library[node.concept_id].body, arg_bits, library)


def operator_truth_table(abstraction: Abstraction, library: Library | None = None) -> int:
    """Return *abstraction*'s own arity-specific operator truth table (§5.2).

    This is the abstraction viewed as a Boolean function of its ``arity`` formal
    parameters: a ``2 ** arity``-bit integer, **not** a four-variable target
    table.  Bit ``j`` is the body's output on parameter assignment ``j`` under
    the frozen operator-truth-table convention (``#0`` is the most significant
    bit of ``j``; see :mod:`aud.operators`).  Nested abstraction calls resolve
    through *library*.
    """
    arity = abstraction.arity
    truth_table = 0
    for j in range(1 << arity):
        params = tuple((j >> (arity - 1 - i)) & 1 for i in range(arity))
        if _evaluate_operator_body(abstraction.body, params, library):
            truth_table |= 1 << j
    return truth_table


def learned_operator(
    abstraction: Abstraction,
    library: Library | None = None,
    *,
    weight: int = 1,
    display_name: str | None = None,
) -> Operator:
    """Build the unified :class:`~aud.operators.Operator` for a learned abstraction.

    The operator's own truth table is computed from the body via
    :func:`operator_truth_table` and its symmetry group is derived from that
    table, giving primitives and learned operators one common interface.  The
    operator keeps the abstraction's ``concept_id`` (the identity used for calls
    and deduplication).  ``weight`` is ``1`` in the core run.
    """
    truth_table = operator_truth_table(abstraction, library)
    return Operator(
        concept_id=abstraction.concept_id,
        display_name=display_name or abstraction.concept_id,
        arity=abstraction.arity,
        truth_table=truth_table,
        weight=weight,
        symmetry_permutations=compute_symmetry_permutations(truth_table, abstraction.arity),
        is_primitive=False,
    )


# ---------------------------------------------------------------------------
# 4.5  Invariants
# ---------------------------------------------------------------------------


def validate_node(node: Node, library: Library | None = None, *, arity: int | None = None) -> None:
    """Validate structural invariants of *node* (spec 4.5).

    ``arity`` is the enclosing abstraction's arity when validating an
    abstraction *body*; pass ``None`` (the default) for a base program, in which
    case any :class:`Parameter` is rejected.  Every :class:`AbstractionCall`
    must resolve in *library* with matching arity (no dangling references).
    """
    for n in iter_nodes(node):
        if isinstance(n, Variable):
            if not 0 <= n.index < NUM_INPUTS:
                raise InvalidASTError(f"variable index out of range: x{n.index}")
        elif isinstance(n, Parameter):
            if arity is None:
                raise InvalidASTError("base program may not contain formal parameters")
            if not 0 <= n.index < arity:
                raise InvalidASTError(f"parameter #{n.index} out of arity range 0..{arity - 1}")
        elif isinstance(n, PrimitiveCall):
            if len(n.children) != n.operator.arity:
                raise InvalidASTError(
                    f"{n.operator.display_name} expects {n.operator.arity} args, "
                    f"got {len(n.children)}"
                )
        else:  # AbstractionCall
            if library is None or n.concept_id not in library:
                raise InvalidASTError(f"dangling abstraction reference: {n.concept_id!r}")
            expected = library[n.concept_id].arity
            if len(n.children) != expected:
                raise InvalidASTError(
                    f"abstraction {n.concept_id!r} expects {expected} args, got {len(n.children)}"
                )


def validate_abstraction(abstraction: Abstraction, library: Library) -> None:
    """Validate an abstraction *definition* (spec 4.5).

    Checks arity bounds (1–3), that the body only references parameters in
    range, that all referenced abstractions resolve, and that adding this
    definition introduces no dependency cycle.  *library* should contain every
    abstraction this one may reference (and may already contain ``abstraction``).
    """
    if not MIN_ABSTRACTION_ARITY <= abstraction.arity <= MAX_ABSTRACTION_ARITY:
        raise InvalidASTError(
            f"abstraction arity {abstraction.arity} outside "
            f"{MIN_ABSTRACTION_ARITY}..{MAX_ABSTRACTION_ARITY}"
        )
    # Validate the body against the library *including this abstraction*, so a
    # recursive self-reference is caught below as a cycle rather than reported
    # as a dangling reference.
    closed: dict[str, Abstraction] = dict(library)
    closed[abstraction.concept_id] = abstraction
    validate_node(abstraction.body, closed, arity=abstraction.arity)
    # Cycle detection: resolve the definition's own dependency depth.
    _abstraction_depth(abstraction.concept_id, closed, frozenset())


def assert_library_acyclic(library: Library) -> None:
    """Raise :class:`CyclicDependencyError` if *library* contains any cycle."""
    for cid in library:
        _abstraction_depth(cid, library, frozenset())


# ---------------------------------------------------------------------------
# 4.3  Serialization: to_text / parse / normalized / pretty
# ---------------------------------------------------------------------------


def to_text(node: Node) -> str:
    """Serialize *node* to a stable, exactly-parseable string.

    ``x{i}`` for variables, ``#{i}`` for parameters, ``OP(a, b)`` for
    primitives, and ``@concept(a, b)`` for abstraction calls.  Child order is
    preserved, so :func:`parse` reconstructs the identical tree.
    """
    if isinstance(node, Variable):
        return f"x{node.index}"
    if isinstance(node, Parameter):
        return f"#{node.index}"
    if isinstance(node, PrimitiveCall):
        inner = ", ".join(to_text(c) for c in node.children)
        return f"{node.operator.display_name}({inner})"
    inner = ", ".join(to_text(c) for c in node.children)
    return f"@{node.concept_id}({inner})"


def to_normalized_text(node: Node) -> str:
    """Serialize to a canonical form: commutative primitive children are sorted.

    Used as the structural key for realization identity.  Two ASTs that differ
    only in the argument order of ``AND`` / ``OR`` produce the same string.
    Abstraction-call argument order is preserved (commutativity of a learned
    operator is not decidable structurally).
    """
    if isinstance(node, Variable):
        return f"x{node.index}"
    if isinstance(node, Parameter):
        return f"#{node.index}"
    if isinstance(node, PrimitiveCall):
        parts = [to_normalized_text(c) for c in node.children]
        if node.operator.commutative:
            parts = sorted(parts)
        return f"{node.operator.display_name}({', '.join(parts)})"
    parts = [to_normalized_text(c) for c in node.children]
    return f"@{node.concept_id}({', '.join(parts)})"


def pretty(node: Node, _indent: int = 0) -> str:
    """Return a multi-line, indented rendering of *node* for human inspection."""
    pad = "  " * _indent
    if isinstance(node, Variable):
        return f"{pad}x{node.index}"
    if isinstance(node, Parameter):
        return f"{pad}#{node.index}"
    head = node.operator.display_name if isinstance(node, PrimitiveCall) else f"@{node.concept_id}"
    lines = [f"{pad}{head}("]
    lines.extend(pretty(c, _indent + 1) for c in node.children)
    lines.append(f"{pad})")
    return "\n".join(lines)


class _Parser:
    """Recursive-descent parser for the :func:`to_text` grammar."""

    def __init__(self, text: str) -> None:
        self._s = text
        self._i = 0

    def _skip_ws(self) -> None:
        while self._i < len(self._s) and self._s[self._i].isspace():
            self._i += 1

    def _peek(self) -> str:
        self._skip_ws()
        if self._i >= len(self._s):
            raise InvalidASTError(f"unexpected end of input: {self._s!r}")
        return self._s[self._i]

    def _expect(self, ch: str) -> None:
        self._skip_ws()
        if self._i >= len(self._s) or self._s[self._i] != ch:
            raise InvalidASTError(f"expected {ch!r} at position {self._i} in {self._s!r}")
        self._i += 1

    def _read_ident(self) -> str:
        self._skip_ws()
        start = self._i
        while self._i < len(self._s) and (self._s[self._i].isalnum() or self._s[self._i] == "_"):
            self._i += 1
        if self._i == start:
            raise InvalidASTError(f"expected identifier at position {start} in {self._s!r}")
        return self._s[start : self._i]

    def _read_int(self) -> int:
        self._skip_ws()
        start = self._i
        while self._i < len(self._s) and self._s[self._i].isdigit():
            self._i += 1
        if self._i == start:
            raise InvalidASTError(f"expected integer at position {start} in {self._s!r}")
        return int(self._s[start : self._i])

    def _parse_args(self) -> tuple[Node, ...]:
        self._expect("(")
        args: list[Node] = []
        if self._peek() != ")":
            args.append(self.parse_node())
            while self._peek() == ",":
                self._expect(",")
                args.append(self.parse_node())
        self._expect(")")
        return tuple(args)

    def parse_node(self) -> Node:
        ch = self._peek()
        if ch == "#":
            self._expect("#")
            return Parameter(self._read_int())
        if ch == "@":
            self._expect("@")
            concept_id = self._read_ident()
            return AbstractionCall(concept_id, self._parse_args())
        ident = self._read_ident()
        if ident in PRIMITIVE_BY_NAME:
            return PrimitiveCall(PRIMITIVE_BY_NAME[ident], self._parse_args())
        if ident[0] == "x" and ident[1:].isdigit():
            return Variable(int(ident[1:]))
        raise InvalidASTError(f"unknown symbol {ident!r} in {self._s!r}")

    def parse(self) -> Node:
        node = self.parse_node()
        self._skip_ws()
        if self._i != len(self._s):
            raise InvalidASTError(f"trailing input at position {self._i} in {self._s!r}")
        return node


def parse(text: str) -> Node:
    """Parse a :func:`to_text` string back into an AST (exact inverse)."""
    return _Parser(text).parse()


# ---------------------------------------------------------------------------
# 4.2  Program metadata
# ---------------------------------------------------------------------------


@dataclass(frozen=True, slots=True)
class ProgramRep:
    """A retained program and its cached metadata (spec 4.4).

    ``used_abstraction_ids`` is stored directly as a sorted, interned tuple (the
    transitive closure of the abstractions the program depends on).
    """

    semantics: TruthTable
    ast: Node
    language_cost: int
    expanded_tree_cost: int
    discovery_rank: int
    used_abstraction_ids: tuple[str, ...]


def make_program_rep(
    node: Node,
    discovery_rank: int,
    library: Library | None = None,
    *,
    validate: bool = True,
) -> ProgramRep:
    """Build a :class:`ProgramRep` for a *base* program, computing its metadata."""
    lib: Library = library or {}
    if validate:
        validate_node(node, lib)
    return ProgramRep(
        semantics=evaluate_truth_table(node, lib),
        ast=node,
        language_cost=language_cost(node),
        expanded_tree_cost=expanded_tree_cost(node, lib),
        discovery_rank=discovery_rank,
        used_abstraction_ids=tuple(sorted(collect_dependencies(node, lib))),
    )
