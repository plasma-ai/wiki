"""Test the ``parity.inputs`` module."""

from __future__ import annotations

import importlib
import random
import re
import textwrap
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
    'test_quoted_texts_meet_every_escape_of_repr',
    'test_margins_and_strips_meet_what_dedent_and_strip_tell_apart',
    'test_words_meet_the_case_and_name_rules',
    'test_bytes_meet_every_way_utf8_does_not_decode',
    'test_error_numbers_lie_within_and_past_the_table',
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
        inputs.QUOTED,
        inputs.CHARS,
        inputs.WORD,
        inputs.MARGINED,
        inputs.BYTES,
        inputs.ERRNO,
        inputs.TABSIZE,
        inputs.POSITION,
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


def test_quoted_texts_meet_every_escape_of_repr() -> None:
    """Drawn texts make ``repr`` choose each quote and write each escape.

    A text with a single quote and no double one is written in double
    quotes, one with both escapes its single quotes, and a character that
    is not printable is escaped by ``x``, ``u`` or ``U`` for its width. An
    escaped backslash is taken out first, so it is not read as the start of
    an escape.
    """
    generator = random.Random('0/f')
    drawn = [
        repr(inputs.quoted(generator, ())).replace('\\\\', '') for _ in range(_DRAWS)
    ]
    assert any(value.startswith('"') for value in drawn)
    assert any("\\'" in value for value in drawn)
    for escape in ('\\x', '\\u', '\\U'):
        assert any(escape in value for value in drawn)


def test_margins_and_strips_meet_what_dedent_and_strip_tell_apart() -> None:
    """Drawn margins are both removed and kept, and strips take each form.

    Some lines are white space other than spaces and tabs, which ``dedent``
    empties but does not count as a margin. A strip is given ``None``, no
    characters, or a set of them.
    """
    generator = random.Random('0/f')
    drawn = [inputs.margined(generator, ()) for _ in range(_DRAWS)]
    changed = [value for value in drawn if textwrap.dedent(value) != value]
    assert 0 < len(changed) < len(drawn)
    lines = [line for value in drawn for line in value.split('\n')]
    assert any(line.isspace() and line.strip(' \t') for line in lines)
    chars = [inputs.chars(generator, ()) for _ in range(_DRAWS)]
    assert None in chars
    assert '' in chars
    assert any(value for value in chars)


def test_words_meet_the_case_and_name_rules() -> None:
    """Drawn words lower a capital sigma both ways and answer each predicate both ways.

    A capital sigma lowers to the final form where it ends a word and to the
    small one elsewhere, and some words fold otherwise than they lower.
    """
    generator = random.Random('0/f')
    drawn = [inputs.word(generator, ()) for _ in range(_DRAWS)]
    sigmas = [
        value.lower()
        for value in drawn
        if ('\u03a3' in value) and not ({'\u03c2', '\u03c3'} & set(value))
    ]
    assert any('\u03c2' in value for value in sigmas)
    assert any('\u03c3' in value for value in sigmas)
    for predicate in (str.isalpha, str.isalnum, str.isidentifier, str.isprintable):
        assert {predicate(value) for value in drawn} == {True, False}
    assert any(value.lower() != value.casefold() for value in drawn)


def test_bytes_meet_every_way_utf8_does_not_decode() -> None:
    """Drawn bytes decode, and fail to decode for each reason over each length.

    A sequence that is not continued or ends early fails over one, two or
    three bytes. Some bytes that decode end a line with a carriage return,
    alone or before a newline, which a read writes as a newline.
    """
    generator = random.Random('0/f')
    failed: set[tuple[str, int]] = set()
    decoded = []
    for _ in range(_DRAWS):
        data = bytes(inputs.utf8(generator, ()))
        try:
            decoded.append(data.decode('utf-8'))
        except UnicodeDecodeError as error:
            failed.add((error.reason, error.end - error.start))
    assert decoded
    assert ('invalid start byte', 1) in failed
    for reason in ('invalid continuation byte', 'unexpected end of data'):
        assert {(reason, 1), (reason, 2), (reason, 3)} <= failed
    assert any('\r\n' in value for value in decoded)
    assert any(re.search('\r(?!\n)', value) for value in decoded)


def test_error_numbers_lie_within_and_past_the_table() -> None:
    """Drawn error numbers lie within the table of each system, past it, and outside both.

    The numbers to 107 have a message on every system the differential runs
    on; those past it have one on some systems only.
    """
    generator = random.Random('0/f')
    drawn = {inputs.errno(generator, ()) for _ in range(_DRAWS)}
    assert any(1 <= value <= 107 for value in drawn)
    assert any(108 <= value <= 140 for value in drawn)
    assert any((value < 1) or (value > 140) for value in drawn)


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
