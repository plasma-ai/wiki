"""Test the ``wiki.util.json`` module."""

from __future__ import annotations

import json

import pytest

from wiki.util.json import strict_loads

__all__ = ['test_strict_loads_counts_no_bracket_inside_a_string']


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
    value = prefix + '[' * 200
    text = json.dumps({'x': value})
    assert strict_loads(text) == {'x': value}
