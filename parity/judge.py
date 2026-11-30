"""Functions for the oracle-side judge.

The judge answers what a v1 side's interpreter makes of an input.

usage: <a v1 venv's python> -P judge.py < requests > answers

Reads one JSON request per line and prints one JSON answer per line. A
classifier of the registry asks it two things about an input of a command:
whether the interpreter's own library raises on it, and whether it lies
outside the set of inputs every engine supports (``SPEC.md``, Registry). The
answer comes from the interpreter the side runs, so it holds for that side's
``re``, ``json`` and ``zoneinfo`` and for the environment the side runs under.

- ``kind: regex`` with ``pattern`` and ``flags`` (letters of ``imsx``):
  ``error`` and ``outside``.
- ``kind: zone`` with ``key``, an IANA name: ``outside``.
- ``kind: settings`` with ``data``, the base64 of a settings file's bytes:
  ``error``, ``fields``, ``outside``, and ``pattern``, the ``regex`` answer
  for its ``naming.pattern``.

``error`` is the text of what the library raised, or null. ``outside``
names each reason the input is outside the supported set, and is empty for
an input inside it. ``fields`` names the fields of a settings file that are
outside it.

Run with ``-P`` so the script's folder stays off ``sys.path``.
"""

from __future__ import annotations

import base64
import importlib
import json
import os
import re
import sys
import unicodedata
import warnings
import zoneinfo
from collections.abc import Callable
from typing import Any

__all__ = []

# the parser of `re` and the node names of its parse tree
_constants: Any = importlib.import_module('re._constants')
_parser: Any = importlib.import_module('re._parser')
# the flag letters a request may carry, and the inline flags inside the set
_FLAGS = {
    'i': re.IGNORECASE,
    'm': re.MULTILINE,
    's': re.DOTALL,
    'x': re.VERBOSE,
}
# NOTE: a str pattern always carries the Unicode flag, so `(?u)` changes
#   nothing and the parse tree cannot show it
_INSIDE = re.IGNORECASE | re.MULTILINE | re.DOTALL | re.VERBOSE | re.UNICODE
# the parse-tree nodes inside the set that hold no pattern of their own
_PLAIN = (
    _constants.LITERAL,
    _constants.NOT_LITERAL,
    _constants.ANY,
    _constants.FAILURE,
)
_ANCHORS = (
    _constants.AT_BEGINNING,
    _constants.AT_BEGINNING_STRING,
    _constants.AT_BOUNDARY,
    _constants.AT_NON_BOUNDARY,
    _constants.AT_END,
    _constants.AT_END_STRING,
)
_CATEGORIES = (
    _constants.CATEGORY_DIGIT,
    _constants.CATEGORY_NOT_DIGIT,
    _constants.CATEGORY_SPACE,
    _constants.CATEGORY_NOT_SPACE,
    _constants.CATEGORY_WORD,
    _constants.CATEGORY_NOT_WORD,
)
#: how deep groups may nest in a pattern a second engine compiles, and in one
#: its parser reads to the end, as the Rust gateway's constants of the same
#: names hold them
NESTING_LIMIT = 20
PARSE_LIMIT = 100
# the reason a pattern nested deeper than that is outside the set
_DEEP = 'groups nested too deep'
# the reason a pattern that names a character is outside the set
_NAMED = 'named character'
# the functions of the parser that read one level of a pattern when
# `_parse` calls them
_LEVELS = ('_parse_sub', '_parse')


def regex(pattern: str, flags: str = '') -> dict[str, Any]:
    """Return what ``re`` makes of ``pattern`` under the flag letters ``flags``.

    ``error`` is the text ``re.compile`` raises with, and ``outside`` the
    constructs of a pattern that compiles which lie outside the supported
    set. Nesting is judged by depth alone, as far as the parser reads: groups
    nested deeper than a second engine compiles put a pattern that compiles
    outside the set, and groups nested deeper than its parser reads put any
    pattern outside it, so where Python's own stack runs out, a few hundred
    levels down, is no part of the verdict. A named character the parser
    reads puts any pattern outside the set (:func:`_named`).
    """
    bits = 0
    for letter in flags:
        bits |= _FLAGS[letter]
    error = None
    outside: list[str] = []
    try:
        re.compile(pattern, bits)
    except (re.error, ValueError, RecursionError, OverflowError) as e:
        error = f'{e}'
    if error is None:
        parsed = _parser.parse(pattern, bits)
        if parsed.state.flags & re.ASCII:
            outside.append('flag a')
        ignorecase = bool(parsed.state.flags & re.IGNORECASE)
        outside.extend(_constructs(parsed, ignorecase=ignorecase))
    if _named(pattern, bits):
        outside.append(_NAMED)
    depth = _depth(pattern, bits)
    if (depth > PARSE_LIMIT) or ((depth > NESTING_LIMIT) and (error is None)):
        outside.append(_DEEP)
    return {
        'error': error,
        'outside': sorted(set(outside)),
    }


def zone(key: str) -> dict[str, Any]:
    """Return whether the zone ``key`` has no file on ``zoneinfo``'s search path.

    The interpreter can load such a zone from the ``tzdata`` package; an
    engine that reads zone files alone cannot.
    """
    for folder in zoneinfo.TZPATH:
        if os.path.isfile(os.path.join(folder, key)):
            return {'outside': []}
    return {'outside': ['no zone file on the search path']}


def settings(data: bytes) -> dict[str, Any]:
    """Return what the interpreter makes of the bytes of a settings file.

    ``error`` is the text ``json.loads`` raises with; bytes that are not
    UTF-8 never reach it. ``fields`` names those of the two fields an
    engine supports a fixed set of that lie outside it: ``naming.pattern``
    and ``timestamp.timezone``. ``outside`` holds each field's reasons.
    ``pattern`` is the :func:`regex` answer for ``naming.pattern``, or null
    without one.
    """
    result: dict[str, Any] = {
        'error': None,
        'fields': [],
        'outside': [],
        'pattern': None,
    }
    try:
        text = data.decode('utf-8')
    except UnicodeDecodeError:
        return result
    # translate newlines as the engine's read of the file does
    text = text.replace('\r\n', '\n').replace('\r', '\n')
    try:
        value = json.loads(text)
    except (ValueError, RecursionError) as e:
        result['error'] = f'{e}'
        return result
    naming = value.get('naming') if isinstance(value, dict) else None
    stamps = value.get('timestamp') if isinstance(value, dict) else None
    # gather each field's reasons
    reasons: dict[str, list[str]] = {}
    if isinstance(naming, dict) and isinstance(naming.get('pattern'), str):
        result['pattern'] = regex(naming['pattern'])
        reasons['naming.pattern'] = result['pattern']['outside']
    if isinstance(stamps, dict):
        if isinstance(stamps.get('timezone'), str) and stamps['timezone']:
            reasons['timestamp.timezone'] = zone(stamps['timezone'])['outside']
    result['fields'] = [field for field, found in reasons.items() if found]
    result['outside'] = [
        f'{field}: {reason}' for field, found in reasons.items() for reason in found
    ]
    return result


def answer(request: dict[str, Any]) -> dict[str, Any]:
    """Return the answer to one request."""
    kind = request['kind']
    if kind == 'regex':
        return regex(request['pattern'], request.get('flags', ''))
    if kind == 'zone':
        return zone(request['key'])
    if kind == 'settings':
        return settings(base64.b64decode(request['data']))
    raise ValueError(f'Invalid kind: {kind!r}')


def main() -> None:
    """Answer every request on stdin."""
    for line in sys.stdin:
        print(json.dumps(answer(json.loads(line))))


# ------ helper functions


def _constructs(parsed: Any, *, ignorecase: bool) -> list[str]:
    """Return the constructs of a parsed pattern outside the supported set.

    The set is literals and escapes, ``.``, character classes, the digit,
    word and space classes with their negations, the anchors, capturing,
    non-capturing and named groups, alternation, greedy and lazy
    quantifiers, lookahead, lookbehind and backreferences. A backreference
    that is compared without case is outside it, and so is a repeat of two
    rounds or more of what can match the empty text.
    """
    result: list[str] = []
    for op, value in parsed:
        if op in _PLAIN:
            continue
        if op is _constants.IN:
            result.extend(_members(value))
        elif op is _constants.AT:
            if value not in _ANCHORS:
                result.append(f'{value}')
        elif op is _constants.BRANCH:
            for branch in value[1]:
                result.extend(_constructs(branch, ignorecase=ignorecase))
        elif op is _constants.SUBPATTERN:
            (_, added, removed, inner) = value
            if (added | removed) & ~_INSIDE:
                result.append('flag a')
            folded = (ignorecase or bool(added & re.IGNORECASE)) and not (
                removed & re.IGNORECASE
            )
            result.extend(_constructs(inner, ignorecase=folded))
        elif op in (_constants.MAX_REPEAT, _constants.MIN_REPEAT):
            # NOTE: `re` ends a repeat after a round that matched nothing and
            #   keeps that round's groups, and no other engine does
            if (value[1] >= 2) and (value[2].getwidth()[0] == 0):
                result.append('repeat of what can match the empty text')
            result.extend(_constructs(value[2], ignorecase=ignorecase))
        elif op is _constants.POSSESSIVE_REPEAT:
            result.append('possessive quantifier')
            result.extend(_constructs(value[2], ignorecase=ignorecase))
        elif op is _constants.ATOMIC_GROUP:
            result.append('atomic group')
            result.extend(_constructs(value, ignorecase=ignorecase))
        elif op in (_constants.ASSERT, _constants.ASSERT_NOT):
            result.extend(_constructs(value[1], ignorecase=ignorecase))
        elif op is _constants.GROUPREF:
            if ignorecase:
                result.append('backreference under flag i')
        elif op is _constants.GROUPREF_EXISTS:
            result.append('conditional group')
            for branch in value[1:]:
                if branch is not None:
                    result.extend(_constructs(branch, ignorecase=ignorecase))
        else:
            result.append(f'{op}')
    return result


def _depth(pattern: str, bits: int) -> int:
    """Return how deep the groups of ``pattern`` nest, as far as its parse reaches.

    The parser reads a level, a group, a lookaround or a branch of a
    conditional, by a call from ``_parse``, so a call of the parser is as
    deep as the calls of ``_parse`` under way. A parse that fails nests as
    deep as it reached: the counted calls take frames of their own, so a
    deep one ends sooner than ``re.compile`` does, and still hundreds of
    levels down.
    """
    reached = 0
    under_way = 0
    originals = {name: getattr(_parser, name) for name in _LEVELS}

    def counted(name: str) -> Callable[..., Any]:
        def call(*args: Any, **kwargs: Any) -> Any:
            nonlocal reached, under_way
            reached = max(reached, under_way)
            reads = name == '_parse'
            under_way += reads
            try:
                return originals[name](*args, **kwargs)
            finally:
                under_way -= reads

        return call

    for name in _LEVELS:
        setattr(_parser, name, counted(name))
    try:
        # the warnings are the compile's, which the parse repeats
        with warnings.catch_warnings():
            warnings.simplefilter('ignore', FutureWarning)
            _parser.parse(pattern, bits)
    except (re.error, ValueError, RecursionError, OverflowError):
        pass
    finally:
        for name, function in originals.items():
            setattr(_parser, name, function)
    return reached


def _named(pattern: str, bits: int) -> bool:
    r"""Return whether the parser of ``pattern`` reads a named character, ``\N{...}``.

    The parser looks a name up as it reads the escape, so a parse with the
    lookup wrapped sees each named character it reaches, and none in a
    comment, a comment group or behind an escaped backslash. A second
    engine holds no table of names, so it cannot tell which error Python
    gives once the parser has read a name, nor which warnings: Python stops
    at a name it does not hold and reads on past one it holds. So a pattern
    whose parser reads a name is outside the set whatever ``re`` makes of
    it, as a pattern nested past what a second engine's parser reads is.
    """
    looked_up = False
    lookup = unicodedata.lookup

    def counted(name: str) -> str:
        nonlocal looked_up
        looked_up = True
        return lookup(name)

    # NOTE: the parser imports the module as it reads a named character, so
    #   it calls the lookup the module holds then
    unicodedata.lookup = counted
    try:
        with warnings.catch_warnings():
            warnings.simplefilter('ignore', FutureWarning)
            _parser.parse(pattern, bits)
    except (re.error, ValueError, RecursionError, OverflowError):
        pass
    finally:
        unicodedata.lookup = lookup
    return looked_up


def _members(items: Any) -> list[str]:
    """Return the members of a character class outside the supported set."""
    result = []
    for op, value in items:
        if (op is _constants.CATEGORY) and (value not in _CATEGORIES):
            result.append(f'{value}')
        elif op not in (
            _constants.NEGATE,
            _constants.LITERAL,
            _constants.RANGE,
            _constants.CATEGORY,
        ):
            result.append(f'{op}')
    return result


if __name__ == '__main__':
    main()
