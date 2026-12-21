"""Functions for JSON text."""

from __future__ import annotations

import json
import math
import re
from collections.abc import Iterator
from typing import Any, Optional

__all__ = []

# the nesting strict_loads refuses, counted in arrays and objects open at once:
# the default bound of a strict reader such as serde_json, which refuses a
# 128th open level, so a text accepted here is one such a reader accepts too
_DEPTH_LIMIT = 128
# what the nesting count steps over: a string, closed or running to the end
# of the text, whose brackets open nothing, or one bracket
_NESTING_TOKEN = re.compile(r'"[^"\\]*(?:\\.[^"\\]*)*"?|[\[\]{}]', re.DOTALL)
# a surrogate code point, which no string of a JSON text holds unpaired
_SURROGATE = re.compile('[\ud800-\udfff]')
# the deepest nesting bounded_loads reads, counted in arrays and objects open at
# once (unlike _DEPTH_LIMIT, the first level refused): a fixed bound, well short
# of where any interpreter's stack runs out
_BOUNDED_DEPTH_LIMIT = 512
# a surrogate's escape, or a surrogate itself: no string of a text without one
# holds a surrogate
_SURROGATE_SOURCE = re.compile(r'\\u[dD][89a-fA-F]|[\ud800-\udfff]')


def strict_loads(text: str, /) -> Any:
    r"""Parse ``text`` as JSON, refusing what the JSON grammar does not hold.

    ``json.loads`` reads more than the JSON grammar holds: the constants
    ``NaN``, ``Infinity`` and ``-Infinity``, a number past the range of a
    double (read as infinity, or as an integer no other reader keeps), a
    lone surrogate escape, an object that names a key twice (the last
    value wins), and nesting as deep as the interpreter's stack allows.
    Each is refused with a ``ValueError`` that words the cause, so an
    accepted text is one every strict reader accepts and reads alike.
    Nesting is counted on the text before it is parsed, so the verdict
    never depends on the interpreter's stack. A plain syntax error stays
    the ``json.JSONDecodeError`` (a ``ValueError``) ``json.loads`` raises.

    >>> strict_loads('{"a": [1, 2.5, "x"]}')
    {'a': [1, 2.5, 'x']}
    >>> strict_loads('{"a": NaN}')  # doctest: +ELLIPSIS
    Traceback (most recent call last):
    ...
    ValueError: NaN is not a JSON number
    >>> strict_loads('{"a": 1e400}')  # doctest: +ELLIPSIS
    Traceback (most recent call last):
    ...
    ValueError: number too large to represent
    >>> strict_loads('{"a": "\\ud800"}')  # doctest: +ELLIPSIS
    Traceback (most recent call last):
    ...
    ValueError: lone surrogate '\ud800' in a string
    >>> strict_loads('{"a": {"b": 1, "b": 2}}')  # doctest: +ELLIPSIS
    Traceback (most recent call last):
    ...
    ValueError: duplicate key 'b'
    >>> strict_loads('[' * 128 + ']' * 128)  # doctest: +ELLIPSIS
    Traceback (most recent call last):
    ...
    ValueError: nested more than 127 levels deep
    """
    # count the nesting on the text
    depth = 0
    for match in _NESTING_TOKEN.finditer(text):
        token = match.group()
        if token in ('[', '{'):
            depth += 1
            if depth >= _DEPTH_LIMIT:
                raise ValueError(f'nested more than {_DEPTH_LIMIT - 1} levels deep')
        elif token in (']', '}'):
            depth -= 1
    # parse, refusing each constant, number and object as the parser meets it
    result = json.loads(
        text,
        parse_constant=_refuse_constant,
        parse_float=_parse_float,
        parse_int=_parse_int,
        object_pairs_hook=_parse_object,
    )
    # refuse a surrogate no escape paired
    for string in _strings(result):
        if surrogate := _SURROGATE.search(string):
            raise ValueError(f'lone surrogate {surrogate.group()!r} in a string')
    return result


def bounded_loads(text: str, /) -> Any:
    r"""Parse ``text`` as ``json.loads`` does, within a fixed depth and with no lone surrogate.

    ``json.loads`` reads a lone surrogate escape, and nests as deep as the
    interpreter's stack allows before it raises a ``RecursionError``. A
    text nested past a fixed bound, or holding a lone surrogate, is
    refused here with the ``json.JSONDecodeError`` a syntax error raises,
    so the verdict never depends on the interpreter's stack and a caller
    that reads nothing from a broken text reads nothing from these. Each
    refusal comes where the parser meets it: the nesting at the bracket
    that opens one level too many, after any error before it (an integer
    past the interpreter's digit limit among them), and a lone surrogate
    at the end of the text, once the whole text has parsed. An object
    that names a key twice keeps the later value: nesting in the dropped
    one counts, since nesting is counted on the text, and a surrogate in
    it does not, since surrogates are looked for in the parsed value.

    >>> bounded_loads('{"a": [1, 2.5, "x"]}')
    {'a': [1, 2.5, 'x']}
    >>> bounded_loads('[' * 513 + ']' * 513)  # doctest: +ELLIPSIS
    Traceback (most recent call last):
    ...
    json.decoder.JSONDecodeError: nested more than 512 levels deep: ...(char 512)
    >>> bounded_loads('{"a": "\\ud800"}')  # doctest: +ELLIPSIS
    Traceback (most recent call last):
    ...
    json.decoder.JSONDecodeError: lone surrogate '\ud800' in a string: ...(char 15)
    """
    try:
        result = json.loads(text)
    except json.JSONDecodeError:
        raise
    except (ValueError, RecursionError):
        # an integer past the digit limit, or nesting past the stack: the
        # nesting fails the text instead where its breach comes first, which
        # a parse of the text before the breach tells
        breach = _nesting_breach(text)
        if breach is None:
            raise
        try:
            json.loads(text[:breach])
        except json.JSONDecodeError:
            pass
        raise _too_deep_error(text, breach) from None
    # refuse nesting past the bound, which the parser meets before a surrogate
    breach = _nesting_breach(text)
    if breach is not None:
        raise _too_deep_error(text, breach)
    # refuse a surrogate no escape paired, the first in text order
    if _SURROGATE_SOURCE.search(text):
        for string in _strings(result):
            if surrogate := _SURROGATE.search(string):
                raise json.JSONDecodeError(
                    f'lone surrogate {surrogate.group()!r} in a string', text, len(text)
                )
    return result


# ------ helper functions


def _refuse_constant(name: str, /) -> float:
    """Refuse ``NaN``, ``Infinity`` or ``-Infinity``, which JSON does not hold."""
    raise ValueError(f'{name} is not a JSON number')


def _parse_float(literal: str, /) -> float:
    """Parse a number literal, refusing one past the range of a double."""
    result = float(literal)
    if math.isinf(result):
        raise ValueError('number too large to represent')
    return result


def _parse_int(literal: str, /) -> int:
    """Parse an integer literal, refusing one past the range of a double."""
    # NOTE: the range check comes first -- past the interpreter's digit limit
    #   int() raises an error of its own, which depends on how it is configured
    _parse_float(literal)
    return int(literal)


def _parse_object(pairs: list[tuple[str, Any]], /) -> dict[str, Any]:
    """Build an object from its pairs, refusing a key named twice."""
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f'duplicate key {key!r}')
        result[key] = value
    return result


def _strings(value: Any, /) -> Iterator[str]:
    """Yield every string of a parsed JSON value, keys included, in text order."""
    if isinstance(value, str):
        yield value
    elif isinstance(value, dict):
        for key, item in value.items():
            yield key
            yield from _strings(item)
    elif isinstance(value, list):
        for item in value:
            yield from _strings(item)


def _nesting_breach(text: str, /) -> Optional[int]:
    """Return the offset of the bracket that opens one level past the bound, if any.

    The count is the one :func:`strict_loads` takes, which on a text that
    parses up to the bracket is the parser's own.
    """
    depth = 0
    for match in _NESTING_TOKEN.finditer(text):
        token = match.group()
        if token in ('[', '{'):
            depth += 1
            if depth > _BOUNDED_DEPTH_LIMIT:
                return match.start()
        elif token in (']', '}'):
            depth -= 1
    return None


def _too_deep_error(text: str, breach: int, /) -> json.JSONDecodeError:
    """Build the refusal of a text nested past the bound at offset ``breach``."""
    return json.JSONDecodeError(
        f'nested more than {_BOUNDED_DEPTH_LIMIT} levels deep', text, breach
    )
