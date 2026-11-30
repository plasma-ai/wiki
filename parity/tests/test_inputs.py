"""Test the ``parity.inputs`` module."""

from __future__ import annotations

import importlib
import random
import re
import unicodedata
import warnings
from typing import Any

import pytest

from parity import inputs, judge

__all__ = [
    'test_one_seed_draws_one_sequence',
    'test_line_holds_no_newline',
    'test_text_meets_what_the_page_format_compares_with',
    'test_known_values_are_drawn_changed',
    'test_marks_are_text_a_normal_form_changes',
    'test_patterns_reach_the_set_and_what_lies_outside_it',
    'test_deep_patterns_nest_either_side_of_each_limit',
    'test_texts_are_lines_and_page_names',
    'test_yaml_meets_the_limits_of_libyaml',
    'test_held_names_the_text_an_engine_cannot_hold',
]

# how many values a test draws, and how many patterns one that looks for each
# construct outside the set draws: each of those is drawn about once in a
# thousand patterns
_DRAWS = 2_000
_PATTERNS = 10_000
# the parser of `re` and the node names of its parse tree
_constants: Any = importlib.import_module('re._constants')
_parser: Any = importlib.import_module('re._parser')


@pytest.mark.parametrize(
    'kind',
    [
        inputs.LINE,
        inputs.TEXT,
        inputs.MARKS,
        inputs.BLOCK,
        inputs.INDEX,
        inputs.YAML,
        inputs.PATTERN,
        inputs.FLAGS,
        inputs.SUBJECT,
        inputs.REPLACEMENT,
        inputs.TEXTS,
    ],
    ids=lambda kind: kind.name,
)
def test_one_seed_draws_one_sequence(kind: inputs.Kind) -> None:
    """A kind draws the same values from the same seed, and others from another.

    Every value is a text an engine can hold, so a drawn case is never one
    the differential leaves out.
    """
    known = ['---\nname: a\n---', 'b']
    drawn = [
        [kind.draw(generator, known) for _ in range(_DRAWS)]
        for generator in (
            random.Random('1/f'),
            random.Random('1/f'),
            random.Random('2/f'),
        )
    ]
    assert drawn[0] == drawn[1]
    assert drawn[0] != drawn[2]
    assert all(inputs.held(value) for value in drawn[0])


def test_line_holds_no_newline() -> None:
    """A line holds no newline, whatever it is drawn from, and a text may.

    The other ends of a line that Python knows stay in both: the engine
    splits a page at the newline alone.
    """
    generator = random.Random('0/f')
    known = ['first\nsecond', '\n']
    lines = [inputs.line(generator, known) for _ in range(_DRAWS)]
    texts = [inputs.text(generator, known) for _ in range(_DRAWS)]
    assert not any('\n' in value for value in lines)
    assert any('\n' in value for value in texts)
    assert any('\r' in value for value in lines)
    assert any(chr(0x2028) in value for value in lines)


def test_text_meets_what_the_page_format_compares_with() -> None:
    """Drawn texts hold the values a format function tests for by themselves.

    The empty text, the label of a parent link and the placeholder of a
    description are each drawn whole, and a text of several lines may open
    with its line break.
    """
    generator = random.Random('0/f')
    lines = {inputs.line(generator, ()) for _ in range(_DRAWS * 5)}
    assert {'', '..', '...', '---', '***'} <= lines
    texts = [inputs.text(generator, ()) for _ in range(_DRAWS)]
    assert any(value.startswith('\n') for value in texts)


def test_known_values_are_drawn_changed() -> None:
    """About half the draws change a value the parameter is known to take.

    A changed value keeps a part of the known one, so the cases stay near
    the texts real calls hold, and it is not the known value itself, which
    the recorded call already is.
    """
    generator = random.Random('0/f')
    known = ['---\nname: zebra crossing\n---']
    drawn = [inputs.text(generator, known) for _ in range(_DRAWS)]
    near = [value for value in drawn if ('zebra' in value) or ('crossing' in value)]
    assert _DRAWS * 0.3 < len(near) < _DRAWS * 0.6
    assert sum(value == known[0] for value in near) < len(near) * 0.2


def test_marks_are_text_a_normal_form_changes() -> None:
    """Most drawn mark sequences are not in the normal form already.

    A sequence a normal form leaves alone tests nothing of the form, and a
    sequence that only composes does not test the order of its marks: the
    draws hold both kinds of work.
    """
    generator = random.Random('0/f')
    drawn = [inputs.marks(generator, ()) for _ in range(_DRAWS)]
    changed = [value for value in drawn if unicodedata.normalize('NFC', value) != value]
    assert len(changed) > _DRAWS * 0.5
    reordered = [
        value
        for value in changed
        if len(unicodedata.normalize('NFC', value)) == len(value)
    ]
    assert reordered


def test_patterns_reach_the_set_and_what_lies_outside_it() -> None:
    """Drawn patterns hold every kind of node, and some do not compile.

    Each node the supported set names is drawn, so is a construct outside
    it, and so is a pattern ``re`` rejects, whose error an engine must give
    too. Some are v1's own patterns, changed. Some name a character, which
    an engine with no table of names refuses, and some of those name one
    ``re`` does not hold.
    """
    generator = random.Random('0/f')
    drawn = [inputs.pattern(generator, ()) for _ in range(_PATTERNS)]
    nodes: set[str] = set()
    rejected = 0
    for value in drawn:
        try:
            with warnings.catch_warnings():
                warnings.simplefilter('ignore', FutureWarning)
                nodes |= _nodes(_parser.parse(value))
        except (re.error, OverflowError):
            rejected += 1
    inside = {
        'LITERAL', 'NOT_LITERAL', 'ANY', 'IN', 'AT', 'BRANCH', 'SUBPATTERN',
        'MAX_REPEAT', 'MIN_REPEAT', 'ASSERT', 'ASSERT_NOT', 'GROUPREF',
    }  # fmt: skip
    outside = {'POSSESSIVE_REPEAT', 'ATOMIC_GROUP', 'GROUPREF_EXISTS'}
    assert (inside | outside) <= nodes
    assert _PATTERNS * 0.05 < rejected < _PATTERNS * 0.5
    literals = set(inputs._literals())
    assert sum(
        any(value in literal for literal in literals) for value in drawn if value
    )
    named = [value for value in drawn if '\\N{' in value]
    assert named
    assert any('\\N{PARITY NO SUCH NAME}' in value for value in named)


def test_deep_patterns_nest_either_side_of_each_limit() -> None:
    """Patterns drawn deep nest at and one level past each nesting limit.

    The limits are those the judge holds: the deepest a second engine
    compiles and the deepest its parser reads, so the differential meets
    both sides of each line the judge draws.
    """
    generator = random.Random('0/f')
    depths = {judge._depth(inputs._deep(generator), 0) for _ in range(_DRAWS // 10)}
    for limit in (judge.NESTING_LIMIT, judge.PARSE_LIMIT):
        assert {limit, limit + 1} <= depths


def test_texts_are_lines_and_page_names() -> None:
    """The texts of a verdict hold lines of a page and page names, and no newline.

    ``wiki match`` asks a pattern about one line at a time, and a page name
    holds none either.
    """
    generator = random.Random('0/f')
    drawn = [text for _ in range(_DRAWS) for text in inputs.texts(generator, ())]
    assert not any('\n' in text for text in drawn)
    assert {'page', 'Lemma'} <= {word for text in drawn for word in text.split()}


def test_yaml_meets_the_limits_of_libyaml() -> None:
    """Drawn YAML texts hold keys on both sides of the limit of a simple key.

    The limit is 1,024 code points of any width in UTF-8, so the long keys
    are drawn with characters past ASCII, both just within the limit and
    just past it. Tags and directive prefixes are drawn with escapes that
    spell no UTF-8, and a directive opens some texts, where it is read.
    """
    generator = random.Random('0/yaml_events')
    drawn = [inputs.yaml(generator, ()) for _ in range(_DRAWS)]
    keys = [
        len(key)
        for value in drawn
        for key in re.findall('[a\xe9\u4e2d\U0001f600]{250,}', value)
        if not key.isascii()
    ]
    assert any(1_016 <= length <= 1_024 for length in keys)
    assert any(1_024 < length <= 1_032 for length in keys)
    assert any('%C0%80' in value for value in drawn)
    assert any(value.startswith('%TAG') for value in drawn)


def test_held_names_the_text_an_engine_cannot_hold() -> None:
    """A text with half a surrogate pair is not held, wherever a value has it.

    A whole pair is one character, which Python holds as one code point,
    and every other code point is held.
    """
    lone = chr(0xDC00)
    assert inputs.held(
        {'text': ['a', chr(0x1F600), chr(0xD7FF), chr(0xE000)], 'count': 1}
    )
    assert not inputs.held(lone)
    assert not inputs.held({'lines': ['a', f'b{lone}']})
    assert not inputs.held({'~': 'map', 'items': [[lone, 1]]})
    assert not inputs.held({lone: 1})


# ------ helper functions


def _nodes(parsed: Any) -> set[str]:
    """Return the names of the nodes of a parse tree, and of every tree inside it."""
    names = set()
    for op, value in parsed:
        names.add(f'{op}')
        values = value if isinstance(value, (list, tuple)) else [value]
        for item in values:
            if isinstance(item, _parser.SubPattern):
                names |= _nodes(item)
            elif isinstance(item, list):
                names |= {
                    name
                    for branch in item
                    if isinstance(branch, _parser.SubPattern)
                    for name in _nodes(branch)
                }
    return names
