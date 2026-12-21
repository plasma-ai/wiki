"""Test the ``wiki.util.json`` module."""

from __future__ import annotations

import json

import pytest

from wiki.util.json import bounded_loads, strict_loads

__all__ = [
    'test_strict_loads_reads_nesting_up_to_the_limit',
    'test_strict_loads_counts_no_bracket_inside_a_string',
    'test_strict_loads_keeps_the_syntax_error_of_an_unterminated_string',
    'test_bounded_loads_fails_on_what_the_parser_meets_first',
    'test_bounded_loads_refuses_a_surrogate_no_escape_pairs',
]

# the deepest nesting a strict reader such as serde_json accepts, one level
# short of the 128 strict_loads refuses
_DEEPEST = 127
# arrays nested one level past the bound bounded_loads reads to
_PAST_THE_BOUND = '[' * 513
# an integer of more digits than Python's int reads from a text by default
_MANY_DIGITS = '1' * 5_000
# more brackets than the nesting limit allows, so a count that read the ones
# inside a string would refuse the text
_BRACKETS = 200


def test_strict_loads_reads_nesting_up_to_the_limit() -> None:
    """Arrays nested as deep as a strict reader accepts are read."""
    text = '[' * _DEEPEST + ']' * _DEEPEST
    read_back = json.dumps(strict_loads(text), separators=(',', ':'))
    assert read_back == text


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


@pytest.mark.parametrize(
    argnames=('text', 'error', 'message'),
    argvalues=[
        (_PAST_THE_BOUND + _MANY_DIGITS, json.JSONDecodeError, 'nested more than 512'),
        ('[' + _MANY_DIGITS + ', ' + _PAST_THE_BOUND, ValueError, 'Exceeds the limit'),
        ('[1 2, ' + _PAST_THE_BOUND, json.JSONDecodeError, "Expecting ','"),
        (
            _PAST_THE_BOUND + '"\\ud800"' + ']' * 513,
            json.JSONDecodeError,
            'nested more than 512',
        ),
        (
            '["\\ud800", ' + _MANY_DIGITS + ']',
            ValueError,
            'Exceeds the limit',
        ),
    ],
    ids=[
        'nesting-before-digits',
        'digits-before-nesting',
        'syntax-before-nesting',
        'nesting-before-surrogate',
        'digits-after-surrogate',
    ],
)
def test_bounded_loads_fails_on_what_the_parser_meets_first(
    text: str,
    error: type[Exception],
    message: str,
) -> None:
    """A text past a bound fails on the error the parser meets first.

    Nesting past the bound is met at its bracket, in text order with a
    syntax error or an integer past the digit limit; a lone surrogate is
    met only once the whole text has parsed.
    """
    with pytest.raises(error, match=f'^{message}'):
        bounded_loads(text)


@pytest.mark.parametrize(
    argnames=('string', 'lone'),
    argvalues=[
        ('"\\ud83d\\ude00"', False),
        ('"\\uD83D\\uDE00"', False),
        ('"\\ud800"', True),
        ('"\\udc00"', True),
        ('"\\ud800\\ud800\\udc00"', True),
        ('"\\\\ud83d\\ude00"', True),
    ],
    ids=[
        'pair',
        'pair-in-capitals',
        'high-alone',
        'low-alone',
        'high-before-a-pair',
        'low-after-an-escaped-backslash',
    ],
)
def test_bounded_loads_refuses_a_surrogate_no_escape_pairs(
    string: str,
    lone: bool,
) -> None:
    """A string is refused for a surrogate escape that no escape beside it pairs.

    A backslash an escape holds opens no escape of its own, so the text
    after it pairs nothing.
    """
    text = '{"x": ' + string + '}'
    if lone:
        with pytest.raises(json.JSONDecodeError, match=r'^lone surrogate'):
            bounded_loads(text)
    else:
        assert bounded_loads(text) == json.loads(text)
