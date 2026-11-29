"""Test the ``wiki.util.json`` module."""

from __future__ import annotations

import json

import pytest

from wiki.util.json import strict_loads

__all__ = [
    'test_strict_loads_counts_no_bracket_inside_a_string',
    'test_strict_loads_keeps_the_syntax_error_of_an_unterminated_string',
]

# more brackets than the nesting limit allows, so a count that read the ones
# inside a string would refuse the text
_BRACKETS = 200


@pytest.mark.parametrize(
    argnames='prefix',
    argvalues=['', '"', '\\'],
    ids=['plain', 'after-escaped-quote', 'after-escaped-backslash'],
)
def test_strict_loads_counts_no_bracket_inside_a_string(prefix: str) -> None:
    """Brackets inside a string open no nesting, however many there are.

    A string value holding far more ``[`` than the nesting limit allows
    is accepted and read back unchanged, including after an escaped quote
    (which does not end the string) and after an escaped backslash (whose
    closing quote does).
    """
    value = prefix + '[' * _BRACKETS
    text = json.dumps({'x': value})
    assert strict_loads(text) == {'x': value}


def test_strict_loads_keeps_the_syntax_error_of_an_unterminated_string() -> None:
    """An unterminated string is a plain syntax error, whatever brackets it holds.

    The nesting count reads a string that runs to the end of the text as
    one string, so its brackets open nothing and the parser's own
    ``json.JSONDecodeError`` reaches the caller.
    """
    text = '{"x": "' + '[' * _BRACKETS
    with pytest.raises(json.JSONDecodeError, match=r'^Unterminated string'):
        strict_loads(text)
