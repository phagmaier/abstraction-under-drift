"""Stitch integration layer (Stage 0A — feasibility spike).

This module wraps the pinned :mod:`stitch_core` package and implements the
*temporary Stitch-facing syntax* (checklist section 2.2), corpus mining, and a
curried-aware semantic round trip (section 2.5).  It is deliberately
self-contained: the exact search machine (``ast.py`` / ``semantics.py``) is
built in Stage 0B, so nothing here depends on it.  The Boolean-expression
representation used below is a spike-scoped stand-in whose only job is to prove
that Stitch can ingest our DSL and that rewritten programs remain semantically
equivalent.  Stage 0B replaces the internal ``BaseTree`` with the real AST while
keeping this module's serialization contract stable.

Pinned Stitch version: see :data:`STITCH_CORE_VERSION`.

--------------------------------------------------------------------------------
2.2  Temporary Stitch-facing syntax
--------------------------------------------------------------------------------
Base DSL primitives are serialized as prefix s-expressions (the native Stitch
format).  The full grammar is::

    variable  x_i          ->  "x0", "x1", "x2", "x3"
    NOT(a)                 ->  "(NOT <a>)"
    AND(a, b)              ->  "(AND <a> <b>)"
    OR(a, b)               ->  "(OR <a> <b>)"
    formal parameter #i    ->  "#0", "#1", "#2"        (abstraction bodies only)
    learned call fn_j      ->  "(fn_j <a> <b> ...)"

Application is **curried** (the DreamCoder / lambda-calculus convention Stitch
inherits): ``(AND a b)`` is ``((AND a) b)``, so Stitch may emit *partially
applied* operators such as ``(AND (fn_0 #0 x0))`` inside an abstraction body,
where the missing argument is supplied by the enclosing call.  The evaluator in
this module threads a pending-argument stack to reduce such terms correctly.

Argument order is positional and preserved: the j-th child of a call fills the
j-th formal parameter ``#(j)`` (arguments are 0-indexed, matching Stitch).
"""

from __future__ import annotations

from dataclasses import dataclass, field
from importlib.metadata import version as _pkg_version

import stitch_core

#: A parsed s-expression: an atom, or a (possibly nested) list of s-expressions.
SExpr = str | list["SExpr"]

# ---------------------------------------------------------------------------
# Version pin (section 2.1)
# ---------------------------------------------------------------------------

STITCH_CORE_VERSION: str = "0.1.29"
"""The exact ``stitch_core`` version this integration was validated against.

Installed via ``uv add stitch_core`` on CPython 3.12 (Stitch ships cp312
manylinux wheels; there is no cp313+ wheel and the sdist does not build, so the
project is pinned to Python 3.12).  See ``docs/stitch_integration_report.md``.
"""


def installed_stitch_version() -> str:
    """Return the ``stitch_core`` version actually importable in this env."""
    return _pkg_version("stitch_core")


# ---------------------------------------------------------------------------
# 2.2  Base-DSL serialization (Stitch-facing s-expression builders)
# ---------------------------------------------------------------------------

#: Arity of every base primitive, keyed by its s-expression head symbol.
PRIM_ARITY: dict[str, int] = {"NOT": 1, "AND": 2, "OR": 2}


def parse_sexpr(text: str) -> SExpr:
    """Parse a prefix s-expression into nested lists of atom strings.

    ``"(OR (AND x0 (NOT x1)) x2)"`` becomes
    ``["OR", ["AND", "x0", ["NOT", "x1"]], "x2"]``.

    We deliberately do **not** use :func:`stitch_core.parse`: that parser treats
    ``#`` as a DreamCoder inline-abstraction marker (expecting ``#(...)``) and
    asserts on our formal parameters ``#0``, ``#1``.  This parser treats every
    ``#i`` as an ordinary atom, so it handles both programs and abstraction
    bodies uniformly.
    """
    tokens = text.replace("(", " ( ").replace(")", " ) ").split()
    pos = 0

    def parse_at() -> SExpr:
        nonlocal pos
        if pos >= len(tokens):
            raise ValueError(f"unexpected end of s-expression: {text!r}")
        tok = tokens[pos]
        pos += 1
        if tok == "(":
            items: list[SExpr] = []
            while pos < len(tokens) and tokens[pos] != ")":
                items.append(parse_at())
            if pos >= len(tokens):
                raise ValueError(f"unbalanced parentheses: {text!r}")
            pos += 1  # consume ")"
            return items
        if tok == ")":
            raise ValueError(f"unexpected ')': {text!r}")
        return tok

    node = parse_at()
    if pos != len(tokens):
        raise ValueError(f"trailing tokens in s-expression: {text!r}")
    return node


def var(i: int) -> str:
    """Serialize Boolean input variable ``x_i`` (``i`` in ``0..num_inputs-1``)."""
    if i < 0:
        raise ValueError(f"variable index must be non-negative, got {i}")
    return f"x{i}"


def param(i: int) -> str:
    """Serialize formal abstraction parameter ``#i`` (0-indexed)."""
    if i < 0:
        raise ValueError(f"parameter index must be non-negative, got {i}")
    return f"#{i}"


def not_(a: str) -> str:
    """Serialize ``NOT(a)``."""
    return f"(NOT {a})"


def and_(a: str, b: str) -> str:
    """Serialize ``AND(a, b)``."""
    return f"(AND {a} {b})"


def or_(a: str, b: str) -> str:
    """Serialize ``OR(a, b)``."""
    return f"(OR {a} {b})"


def call(name: str, *args: str) -> str:
    """Serialize a learned-abstraction call ``name(arg0, arg1, ...)``."""
    if not args:
        raise ValueError("abstraction call must have at least one argument")
    return f"({name} {' '.join(args)})"


# ---------------------------------------------------------------------------
# Structured mining result (section 2.4 metadata recovery)
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class AbstractionDef:
    """A learned abstraction recovered from Stitch, with parsed body cached.

    ``body`` is the raw Stitch s-expression over base primitives, formal
    parameters ``#i`` and (for iterative extraction) earlier abstraction names.
    ``arity`` is the number of formal parameters.  ``utility`` /
    ``num_uses`` / ``compression_ratio`` come straight from Stitch's JSON.
    """

    name: str
    arity: int
    body: str
    utility: int
    num_uses: int
    compression_ratio: float
    #: Parsed s-expression of ``body`` (nested lists / strings), cached.
    body_parsed: SExpr = field(compare=False, repr=False, default="")


@dataclass(frozen=True)
class MiningResult:
    """Everything the spike needs to recover from a ``compress()`` run."""

    abstractions: list[AbstractionDef]
    rewritten: list[str]
    original_cost: int
    final_cost: int
    compression_ratio: float
    #: The raw ``stitch_core`` JSON, retained for auditing / debugging.
    raw: dict = field(compare=False, repr=False, default_factory=dict)

    def by_name(self) -> dict[str, AbstractionDef]:
        """Index abstractions by their Stitch name (``fn_0``, ``fn_1``, ...)."""
        return {a.name: a for a in self.abstractions}


def mine(
    programs: list[str],
    *,
    max_arity: int = 3,
    iterations: int = 3,
    threads: int = 1,
    silent: bool = True,
) -> MiningResult:
    """Run Stitch abstraction learning over ``programs`` (section 2.4).

    ``max_arity`` bounds the arity of learned abstractions (the project caps
    this at 3; higher-arity patterns are simply not proposed).  ``threads`` does
    not change the mined abstractions (verified deterministic), only speed.
    Iterative extraction is native: later iterations may learn abstractions that
    reference earlier ones.
    """
    result = stitch_core.compress(
        programs,
        iterations=iterations,
        max_arity=max_arity,
        threads=threads,
        silent=silent,
    )
    j = result.json
    abstractions: list[AbstractionDef] = []
    for a in j["abstractions"]:
        abstractions.append(
            AbstractionDef(
                name=a["name"],
                arity=a["arity"],
                body=a["body"],
                utility=a["utility"],
                num_uses=a["num_uses"],
                compression_ratio=a["compression_ratio"],
                body_parsed=parse_sexpr(a["body"]),
            )
        )
    return MiningResult(
        abstractions=abstractions,
        rewritten=list(result.rewritten),
        original_cost=j["original_cost"],
        final_cost=j["final_cost"],
        compression_ratio=j["compression_ratio"],
        raw=j,
    )


# ---------------------------------------------------------------------------
# 2.5  Curried-aware semantic round trip
# ---------------------------------------------------------------------------
#
# A ``BaseTree`` is a fully-expanded base-DSL expression with no learned calls
# and no formal parameters, represented as nested tuples:
#
#     ("var", i)                 Boolean input x_i
#     ("NOT", child)
#     ("AND", left, right)
#     ("OR",  left, right)
#
# This spike-local representation is intentionally trivial; Stage 0B swaps it
# for the real AST while keeping the parse/expand/evaluate contract intact.

BaseTree = tuple


def _flatten_spine(node: SExpr) -> tuple[str, list[SExpr]]:
    """Flatten a curried application spine to ``(head_symbol, arg_nodes)``.

    Stitch's :func:`parse` groups the arguments written inside one pair of
    parentheses into a single list, but application is curried, so a head may
    itself be a nested list (e.g. ``[["f", a], b]``).  This walks the left
    spine and concatenates all arguments in application order.
    """
    if isinstance(node, str):
        return node, []
    head, rest = node[0], list(node[1:])
    if isinstance(head, str):
        return head, rest
    inner_head, inner_args = _flatten_spine(head)
    return inner_head, inner_args + rest


def _expand(
    node: SExpr,
    env: list[BaseTree],
    abstractions: dict[str, AbstractionDef],
    stack: list[BaseTree],
) -> BaseTree:
    """Reduce ``node`` to a fully-expanded :data:`BaseTree`.

    ``env`` binds formal parameters ``#i`` to already-expanded argument trees
    (used while inlining an abstraction body).  ``stack`` holds pending curried
    arguments applied to ``node`` from the left — this is what makes partial
    applications such as ``(AND (fn_0 #0 x0))`` reduce correctly.
    """
    head, arg_nodes = _flatten_spine(node)
    # Evaluate this node's own arguments (each with an empty pending stack),
    # then append the incoming pending arguments in application order.
    arg_stack = [_expand(a, env, abstractions, []) for a in arg_nodes] + stack

    if head.startswith("#"):
        base = env[int(head[1:])]
        if arg_stack:
            raise ValueError(f"parameter {head} applied to arguments (non-Boolean use)")
        return base

    if head.startswith("x"):
        if arg_stack:
            raise ValueError(f"variable {head} applied to arguments (non-Boolean use)")
        return ("var", int(head[1:]))

    if head in PRIM_ARITY:
        k = PRIM_ARITY[head]
        if len(arg_stack) != k:
            raise ValueError(f"{head} expects {k} args, got {len(arg_stack)}")
        return (head, *arg_stack)

    if head in abstractions:
        a = abstractions[head]
        if len(arg_stack) < a.arity:
            raise ValueError(f"{head} expects >= {a.arity} args, got {len(arg_stack)}")
        new_env = arg_stack[: a.arity]
        extra = arg_stack[a.arity :]
        return _expand(a.body_parsed, new_env, abstractions, extra)

    raise ValueError(f"unknown symbol {head!r} in s-expression")


def expand(program: str, abstractions: dict[str, AbstractionDef] | None = None) -> BaseTree:
    """Parse and fully expand a Stitch program into a base-DSL :data:`BaseTree`.

    All learned calls in ``abstractions`` are inlined recursively; the result
    contains only ``var`` / ``NOT`` / ``AND`` / ``OR`` nodes.
    """
    parsed = parse_sexpr(program)
    return _expand(parsed, [], abstractions or {}, [])


def evaluate(tree: BaseTree, assignment: tuple[bool, ...]) -> bool:
    """Evaluate a :data:`BaseTree` under a Boolean ``assignment`` of inputs."""
    tag = tree[0]
    if tag == "var":
        return assignment[tree[1]]
    if tag == "NOT":
        return not evaluate(tree[1], assignment)
    if tag == "AND":
        return evaluate(tree[1], assignment) and evaluate(tree[2], assignment)
    if tag == "OR":
        return evaluate(tree[1], assignment) or evaluate(tree[2], assignment)
    raise ValueError(f"unknown base-tree tag {tag!r}")


def truth_table(
    program: str,
    num_inputs: int,
    abstractions: dict[str, AbstractionDef] | None = None,
) -> int:
    """Compute the truth table of ``program`` as an integer over ``num_inputs``.

    Bit ``k`` of the result is the program's output on the assignment whose
    variable ``x_i`` equals bit ``i`` of ``k``.  For ``num_inputs == 4`` this is
    the ``uint16`` truth table used throughout the experiment.
    """
    tree = expand(program, abstractions)
    table = 0
    for k in range(1 << num_inputs):
        assignment = tuple(bool((k >> i) & 1) for i in range(num_inputs))
        if evaluate(tree, assignment):
            table |= 1 << k
    return table


def language_cost(program: str) -> int:
    """Cost of ``program`` under the project cost model (each symbol = 1 node).

    Matches ``cost(var)=1`` and ``cost(op(a...))=1+sum(cost(a))``: the total is
    simply the number of atoms in the parsed s-expression.  A learned call
    counts as a single node, so this measures compression the way the enumerator
    experiences it (a spike-level stand-in for the real pricing in Stage 0B).
    """

    def count(node: SExpr) -> int:
        if isinstance(node, str):
            return 1
        return sum(count(child) for child in node)

    return count(parse_sexpr(program))


def assert_semantic_equivalence(
    originals: list[str],
    rewritten: list[str],
    abstractions: list[AbstractionDef],
    num_inputs: int,
) -> None:
    """Assert original and rewritten programs agree on all Boolean inputs.

    Raises :class:`AssertionError` on the first mismatching program, quoting the
    differing truth tables.  This is the core of the section 2.5 round trip.
    """
    if len(originals) != len(rewritten):
        raise AssertionError(
            f"program count mismatch: {len(originals)} originals vs {len(rewritten)} rewritten"
        )
    abs_map = {a.name: a for a in abstractions}
    for idx, (orig, rw) in enumerate(zip(originals, rewritten, strict=True)):
        orig_tt = truth_table(orig, num_inputs)
        rw_tt = truth_table(rw, num_inputs, abs_map)
        if orig_tt != rw_tt:
            raise AssertionError(
                f"program {idx} not equivalent:\n  original : {orig}\n  rewritten: {rw}\n"
                f"  tt(original)={orig_tt:#x} tt(rewritten)={rw_tt:#x}"
            )
