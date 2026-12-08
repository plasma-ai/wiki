"""Test the ``parity.inputs`` module."""

from __future__ import annotations

import collections
import datetime as dt
import difflib
import errno
import fractions
import importlib
import itertools
import json
import math
import os
import pathlib
import random
import re
import sys
import textwrap
import unicodedata
import warnings
from typing import Any

import pytest

from parity import formatmap, inputs, judge, kinds, probe, tzif

__all__ = [
    'test_one_seed_draws_one_sequence',
    'test_line_holds_no_newline',
    'test_text_meets_what_the_page_format_compares_with',
    'test_known_values_are_drawn_changed',
    'test_marks_are_text_a_normal_form_changes',
    'test_patterns_reach_the_set_and_what_lies_outside_it',
    'test_deep_patterns_nest_either_side_of_each_limit',
    'test_texts_are_lines_and_page_names',
    'test_texts_hold_what_a_line_filter_takes',
    'test_every_pattern_of_the_format_map_is_reached',
    'test_pattern_is_put_to_what_it_looks_at_around_a_match',
    'test_field_of_a_key_is_one_its_key_line_opens',
    'test_yaml_meets_the_limits_of_libyaml',
    'test_quoted_texts_meet_every_escape_of_repr',
    'test_margins_and_strips_meet_what_dedent_and_strip_tell_apart',
    'test_words_meet_the_case_and_name_rules',
    'test_bytes_meet_every_way_utf8_does_not_decode',
    'test_error_numbers_lie_within_and_past_the_table',
    'test_stamp_formats_meet_what_strptime_reads_otherwise',
    'test_instants_meet_the_edges_of_datetime',
    'test_zones_meet_keys_that_hold_no_zone',
    'test_drawn_zone_files_meet_every_class_and_name_themselves',
    'test_zone_data_is_a_drawn_file_whole_or_with_faults',
    'test_stamps_read_and_fail_for_each_reason',
    'test_held_names_the_text_an_engine_cannot_hold',
    'test_doubles_meet_every_form_of_their_text',
    'test_counts_end_in_50_at_every_scale_and_meet_each_tiers_edges',
    'test_json_texts_meet_each_refusal_and_each_syntax_error',
    'test_plain_json_texts_read_into_no_lone_surrogate',
    'test_line_sequences_meet_popular_lines_and_changed_copies',
    'test_paths_meet_what_pathlib_and_normpath_read_otherwise',
    'test_starts_share_a_beginning_with_their_path',
    'test_trees_meet_loops_missing_names_and_another_case',
    'test_block_lines_meet_what_the_line_grammar_reads_on_one_line',
    'test_fields_meet_key_lines_with_no_colon_and_bodies_of_every_line',
    'test_quoted_values_and_their_starts_are_mostly_at_a_quote',
    'test_lines_of_a_block_end_a_document_before_the_fence',
    'test_block_is_cut_into_its_lines_values_and_fields',
    'test_scalars_meet_each_limit_of_the_loader',
    'test_blocks_meet_what_a_strict_reader_finds_in_one',
    'test_bodies_nest_either_side_of_the_deepest_v1_reads',
    'test_most_bodies_of_parts_hold_none_a_strict_reader_rejects',
    'test_fielded_blocks_take_fields_and_end_their_document_early',
    'test_key_of_a_block_is_most_often_one_it_holds',
    'test_read_blocks_meet_what_the_readers_of_a_field_tell_apart',
    'test_lines_and_keys_of_a_page_are_drawn_beside_its_block',
    'test_repair_draws_one_sequence_from_one_seed_and_v1s_answers',
    'test_repair_meets_each_form_of_a_written_block',
    'test_swallowed_quote_opens_where_a_value_starts',
    'test_stamps_meet_clocks_formats_backslashes_and_misread_scalars',
    'test_stamped_blocks_meet_each_field_a_writer_of_a_stamp_tells_apart',
    'test_repaired_blocks_meet_each_field_a_repair_tells_apart',
    'test_key_before_a_missing_stamp_is_most_often_the_one_v1_pairs_it_with',
    'test_descriptions_meet_each_form_a_new_block_writes',
    'test_indexes_meet_escaped_rows_delimiters_and_the_unit_separator',
    'test_parts_of_an_index_meet_what_their_readers_and_writers_tell_apart',
    'test_index_is_cut_into_its_lines_body_descriptions_and_rows',
    'test_markdown_meets_what_the_masks_and_the_scans_tell_apart',
    'test_unmasked_text_keeps_the_lines_of_its_masked_one',
    'test_notices_are_of_every_kind_with_the_fields_of_their_kind',
    'test_settings_files_meet_each_block_each_refusal_and_unknown_keys',
    'test_policy_names_are_cut_to_the_subject_of_a_pattern',
]

# how many values a test draws, and how many patterns one that looks for each
# construct outside the set draws: each of those is drawn about once in a
# thousand patterns
_DRAWS = 2_000
_PATTERNS = 10_000
# the last instant a transition comes at for v1's judge, 400 years before
# the last instant a strict reader holds; and the last instant a first
# transition is too early at for 64-bit arithmetic
_LATE = 240_779_426_400
_EARLY = -(2**63) + 253_402_300_799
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
        inputs.USER_FLAGS,
        inputs.TEXTS,
        inputs.PASSAGE,
        inputs.KEY,
        inputs.KEY_OR_NONE,
        inputs.BOOLEAN,
        inputs.QUOTED,
        inputs.CHARS,
        inputs.WORD,
        inputs.MARGINED,
        inputs.BYTES,
        inputs.ERRNO,
        inputs.TABSIZE,
        inputs.POSITION,
        inputs.DOUBLE,
        inputs.COUNT,
        inputs.STRICT_JSON,
        inputs.PLAIN_JSON,
        inputs.INDENT,
        inputs.FLAG,
        inputs.STAMP_FORMAT,
        inputs.INSTANT,
        inputs.ZONE,
        inputs.LINES,
        inputs.PATH,
        inputs.ABSOLUTE,
        inputs.SUFFIX,
        inputs.TREE,
        inputs.BLOCK_LINE,
        inputs.QUOTED_VALUE,
        inputs.KEY_LINE,
        inputs.FIELD_BODY,
        inputs.FIELD,
        inputs.BLOCK_LINES,
        inputs.BODY,
        inputs.DEPTH,
        inputs.QUOTE,
        inputs.NULLS,
        inputs.SCALAR,
        inputs.FIELDED,
        inputs.WRITTEN,
        inputs.READ,
        inputs.INDEX_LINE,
        inputs.INDEX_BODY,
        inputs.DESC,
        inputs.LINKS,
        inputs.DELIMITER,
        inputs.PAGE,
        inputs.FILE_LINES,
        inputs.MARKDOWN,
        inputs.LINTED_FILE,
        inputs.LINTED_PATH,
        inputs.REFUSAL,
        inputs.LINT_FORMAT,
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
    ``re`` does not hold. Some open with a group that sets flags for the
    whole pattern, each of the four the supported set names among them.
    Some repeat a group that holds a repeat alone.
    """
    generator = random.Random('0/f')
    drawn = [inputs.pattern(generator, ()) for _ in range(_PATTERNS)]
    nodes: set[str] = set()
    rejected = 0
    nested = 0
    for value in drawn:
        try:
            with warnings.catch_warnings():
                warnings.simplefilter('ignore', FutureWarning)
                parsed = _parser.parse(value)
        except (re.error, OverflowError):
            rejected += 1
            continue
        nodes |= _nodes(parsed)
        nested += _repeats_a_repeat(parsed)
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
    opening = [re.match(r'\(\?([imsxa]+)\)', value) for value in drawn]
    opened = {letter for found in opening if found for letter in found[1]}
    assert set('imsx') <= opened
    assert nested > _PATTERNS * 0.03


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


def test_texts_hold_what_a_line_filter_takes() -> None:
    """The texts drawn beside a pattern hold a walk of it, which reads past what it asserts.

    A second engine's line filter is the pattern with its boundaries and
    lookarounds left out, so it takes each such text of a pattern with no
    anchor, and the pattern itself takes some of them and refuses others. A pattern ``re`` does not compile is put to
    texts all the same, and one with a repeat inside a repeat to shorter
    ones, which Python's engine ends at once.
    """
    generator = random.Random('0/f')
    pattern = '(?<!x)ab(?=c)'
    drawn = [
        text for _ in range(_DRAWS) for text in inputs.texts(generator, (), pattern)
    ]
    walked = [text for text in drawn if 'ab' in text]
    assert len(walked) > len(drawn) // 4
    found = [re.search(pattern, text) is not None for text in walked]
    assert any(found)
    assert not all(found)
    assert any(inputs.texts(generator, (), '(') for _ in range(_DRAWS))
    for nested_pattern in ('(a+)+b', '(?>(a+)+)b', '(a)?(?(1)(b+)+|c)', '(a+)++b'):
        nested = [
            text
            for _ in range(_DRAWS)
            for text in inputs.texts(generator, (), nested_pattern)
        ]
        assert max(len(text) for text in nested) == inputs._NESTED_LENGTH


@pytest.mark.parametrize(
    ('pattern', 'length'),
    [
        (r'(?s)(?P<n1>(b+||#*)+)+(?x:)\[{1}', inputs._EMPTY_LENGTH),
        ('(a*#)\n)*b', inputs._EMPTY_LENGTH),
        ('(?:a+)+b', inputs._NESTED_LENGTH),
        ('a+b', inputs._SUBJECT_LENGTH),
    ],
    ids=['repeats-empty', 'nests-under-x', 'nests', 'plain'],
)
def test_subject_is_short_where_its_pattern_nests_repeats(
    pattern: str,
    length: int,
) -> None:
    """The text a pattern runs over is cut where the pattern nests repeats, under no flag or ``x``.

    Python takes seconds over the first pattern, a drawn one, on a text of
    six characters, and ten times as long for each character more; under
    ``x`` the second reads as ``(a*)*b``, as the rest of its first line is a
    comment. A nest whose group cannot match the empty text is cut less.
    """
    generator = random.Random('0/f')
    drawn = [inputs.subject(generator, (), pattern) for _ in range(_DRAWS)]
    assert max(len(text) for text in drawn) == length


def test_every_pattern_of_the_format_map_is_reached() -> None:
    """The texts a pattern of v1 is put to hold a match of it, for every such pattern.

    A drawn passage alone seldom holds what a pattern looks for, so two
    draws in five plant a text the pattern takes, from a walk of its parse.
    Each pattern the format map states whole is found in a fair share of
    its draws, and a line and a text of several lines are both drawn.
    """
    known = ['---\nname: a\ntitle: "B"\n---', '[[a|b]]: text\n# H']
    reached = {}
    for name, stated in probe.patterns(formatmap.load()).items():
        if stated.built:
            continue
        generator = random.Random(f'0/{name}')
        kind = inputs.reaching(stated.pattern.text, stated.flags)
        with warnings.catch_warnings():
            warnings.simplefilter('ignore', FutureWarning)
            flags = sum(inputs._FLAG_BITS[letter] for letter in stated.flags)
            compiled = re.compile(stated.pattern.text, flags)
        drawn = [kind.draw(generator, known) for _ in range(_DRAWS // 4)]
        assert all(inputs.held(value) for value in drawn)
        assert any('\n' in value for value in drawn)
        reached[name] = sum(compiled.search(value) is not None for value in drawn)
    assert len(reached) > 50
    seldom = {name: count for name, count in reached.items() if count < _DRAWS // 80}
    assert seldom == {}


def test_pattern_is_put_to_what_it_looks_at_around_a_match() -> None:
    """The texts of a pattern hold what a lookaround of it refuses, beside a match.

    A walk of a pattern reads past its lookarounds, so runs of the
    characters the pattern names are drawn too: a bracket before an escaped
    wikilink, which the look-behind refuses, and a backtick on a line below
    a fence of backticks, which the lookahead reads as far as. The runs
    also hold the characters a scan likeliest takes for a blank or a line
    break: a carriage return on a line between two of a code span, and a
    tab before a fence.
    """
    stated = probe.patterns(formatmap.load())
    generator = random.Random('0/f')
    wikilink = inputs.reaching(stated['ESCAPED_WIKILINK'].pattern.text)
    drawn = [wikilink.draw(generator, ()) for _ in range(_DRAWS)]
    assert any('[\\[[' in value for value in drawn)
    fence = inputs.reaching(stated['FENCE_OPEN'].pattern.text)
    drawn = [fence.draw(generator, ()) for _ in range(_DRAWS)]
    below = [value.partition('\n')[2] for value in drawn if value.startswith('```')]
    assert any('`' in rest for rest in below)
    assert any(rest and ('`' not in rest) for rest in below)
    assert any(re.match(r'\t+[ \t]*`{3}', value) for value in drawn)
    span = inputs.reaching(stated['CODE_SPAN'].pattern.text)
    drawn = [span.draw(generator, ()) for _ in range(_DRAWS)]
    blank = re.compile(r'`[^\n]*\n[ \t]*[\r\x0b\xa0\u3000][ \t]*\n')
    assert any(blank.search(value) for value in drawn)


def test_field_of_a_key_is_one_its_key_line_opens() -> None:
    """A drawn field opens with its key as a block spells one, whatever the key holds.

    The keys hold the characters a pattern gives a meaning to and letters
    past ASCII. Most drawn fields open with a line the grammar of a key
    line takes for the key, and some with one it does not. The keys of a
    text are read back from it without their quotes.
    """
    generator = random.Random('0/f')
    drawn = [inputs.key(generator, ['title']) for _ in range(_DRAWS)]
    assert {'title', 'a.b', 'k*', '[k]', 'a\\b', '', 'cl\xe9'} <= set(drawn)
    found = 0
    for key in drawn:
        spelled = re.escape(key)
        key_line = rf'^(?:[&!]\S*[ \t]+)*(?:"{spelled}"|\'{spelled}\'|{spelled})[ \t]*:(?=[ \t]|$)'
        field = inputs.field(generator, key)
        assert field.endswith('\n')
        found += re.search(key_line, field, re.MULTILINE) is not None
    assert _DRAWS * 0.5 < found < _DRAWS
    text = '---\n"na me": x\n title : y\nplain\n: z\n\'k\':\n---'
    assert inputs.keys(text) == ['na me', 'title', 'k']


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


def test_stamp_formats_meet_what_strptime_reads_otherwise() -> None:
    """Drawn formats hold each directive and name one twice, or a number after ``%z``.

    Their literal text holds what ``re`` takes for syntax, white space past
    ASCII and an apostrophe, which ``strptime`` reads as patterns of their
    own, and a default format is among them.
    """
    generator = random.Random('0/f')
    drawn = [inputs.stamp_format(generator, ()) for _ in range(_DRAWS)]
    for directive in ('%Y', '%m', '%d', '%H', '%M', '%S', '%z', '%%'):
        assert any(directive in format for format in drawn)
    assert any(re.search(r'(%[YmdHMSz]).*\1', format) for format in drawn)
    assert any(re.search(r'%z(?:[0-9]|%[YmdHMS])', format) for format in drawn)
    for literal in ('(', '\\', "'", '\u3000'):
        assert any(literal in format for format in drawn)
    assert '%Y-%m-%dT%H:%M:%SZ' in drawn


def test_instants_meet_the_edges_of_datetime() -> None:
    """Drawn instants hold the first and the last second ``datetime`` holds, and past them.

    They also hold v1's own instants, and years of fewer than four digits.
    """
    generator = random.Random('0/f')
    drawn = {inputs.instant(generator, ()) for _ in range(_DRAWS * 5)}
    first = int(dt.datetime(1, 1, 1, tzinfo=dt.UTC).timestamp())
    last = int(dt.datetime(9999, 12, 31, 23, 59, 59, tzinfo=dt.UTC).timestamp())
    assert {first - 1, first, last, last + 1} <= drawn
    assert {1_700_950_496, 1_702_462_354} <= drawn
    assert any(first < value < first + 999 * 365 * 86_400 for value in drawn)


def test_zones_meet_keys_that_hold_no_zone() -> None:
    """Drawn zones are UTC, keys of the database, and keys that name no zone.

    A key that names none is one of the database in another case, a file of
    the database that holds no zone, or one ``zoneinfo`` refuses.
    """
    generator = random.Random('0/f')
    drawn = {inputs.zone(generator, ()) for _ in range(_DRAWS)}
    keys = set(inputs.zone_keys())
    cased = {key.lower() for key in keys} | {key.upper() for key in keys}
    assert None in drawn
    assert drawn & keys
    assert (drawn & cased) - keys
    assert {'zone.tab', '../_/UTC', ''} & drawn


def test_drawn_zone_files_meet_every_class_and_name_themselves() -> None:
    """Drawn zone keys name files of every class, and clean ones, each written again from its key.

    A key whose classes are not those of its file, and a key of the
    database, name no drawn file.
    """
    generator = random.Random('0/f')
    keys = [tzif.draw(generator) for _ in range(_DRAWS * 5)]
    files = [tzif.read(key) for key in keys]
    met = {name for file in files if file is not None for name in file.classes}
    assert met == set(tzif.CLASSES)
    assert any((file is not None) and not file.classes for file in files)
    for key, file in zip(keys[:50], files):
        assert file is not None
        assert file.data.startswith(b'TZif')
        assert tzif.read(key) == file
        _, classes, number = key.split('/')
        assert classes == ('+'.join(file.classes) or tzif.CLEAN)
        assert tzif.read(f'{tzif.FOLDER}/other/{number}') is None
    assert tzif.read('Europe/Paris') is None
    drawn = [inputs.zone(generator, ()) for _ in range(_DRAWS)]
    assert any(tzif.read(key) is not None for key in drawn)


def test_zone_data_is_a_drawn_file_whole_or_with_faults() -> None:
    """The bytes drawn for the judge of a zone file are a drawn file's, whole or with faults, or no TZif data.

    Most open with the magic of TZif data. The faults among them reach
    data cut inside its first header, and a count of either header past
    what a signed 32-bit number holds; and some files stand past the
    margins of two checks at once: a first transition at the 64-bit bound
    with a last one past 9599-12-30T22:00:00Z, transitions out of order
    past that instant, and a rule of a zero-based day and of ``J59``. The
    others are the start of the magic and no more, or nothing.
    """
    generator = random.Random('0/refusal')
    drawn = [bytes(inputs.zone_data(generator, ())) for _ in range(_DRAWS)]
    magic = [data for data in drawn if data.startswith(b'TZif')]
    later = [(data, data.find(b'TZif', 4)) for data in magic]
    first = [_zone_counts(data, 0) for data in magic]
    second = [_zone_counts(data, header) for data, header in later if header > 0]
    assert _DRAWS * 0.85 < len(magic) < _DRAWS
    assert {b'', b'TZ', b'TZif'} <= set(drawn)
    assert any(4 < len(data) < 44 for data in magic)
    assert any(max(counts, default=0) >= 2**31 for counts in first)
    assert any(max(counts, default=0) >= 2**31 for counts in second)
    parts = [_zone_parts(data) for data in magic]
    spans = [(times[0], times[-1]) for times, _ in parts if times]
    assert any((first <= _EARLY) and (last > _LATE) for first, last in spans)
    assert any((times != sorted(times)) and (times[-1] > _LATE) for times, _ in parts)
    assert any(re.search(rb',(J59,[0-9]|[0-9]+,J59)', footer) for _, footer in parts)


def test_stamps_read_and_fail_for_each_reason() -> None:
    """A stamp drawn beside its format reads, and fails for each reason ``strptime`` has.

    Some that read hold an offset and digits of another script; others
    match nothing, leave text over, use the colons of an offset unlike, or
    state a date, a time or an offset ``datetime`` does not hold.
    """
    generator = random.Random('0/f')
    kinds = inputs.PARAMETERS['strptime']
    read = failed = 0
    reasons: set[str] = set()
    for _ in range(_DRAWS * 2):
        args = probe._drawn(generator, kinds, {'data_string': [], 'format': []}, {})
        with warnings.catch_warnings():
            warnings.simplefilter('ignore', DeprecationWarning)
            try:
                moment = dt.datetime.strptime(args['data_string'], args['format'])
            except re.error:
                reasons.add('twice')
                continue
            except ValueError as error:
                failed += 1
                reasons.add(f'{error}'.split(' ')[0])
                continue
        read += 1
        if moment.utcoffset() is not None:
            reasons.add('aware')
        if any(char.isdecimal() and not char.isascii() for char in args['data_string']):
            reasons.add('script')
    assert read > _DRAWS // 5
    assert failed > _DRAWS // 5
    assert {
        'twice',
        'offset',
        'script',
        'time',
        'unconverted',
        'Inconsistent',
    } <= reasons
    assert {'year', 'second', 'offset', 'day'} <= reasons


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


def _repeats_a_repeat(parsed: Any) -> bool:
    """Return whether a parse tree repeats a group that holds a repeat alone."""
    repeats = (_parser.MAX_REPEAT, _parser.MIN_REPEAT)
    for op, value in parsed:
        values = value if isinstance(value, (list, tuple)) else [value]
        if op in repeats:
            item = value[2]
            while (len(item) == 1) and (item[0][0] == _parser.SUBPATTERN):
                item = item[0][1][3]
            if (len(item) == 1) and (item[0][0] in repeats):
                return True
        for inner in values:
            if isinstance(inner, _parser.SubPattern) and _repeats_a_repeat(inner):
                return True
            if isinstance(inner, list) and any(
                _repeats_a_repeat(branch)
                for branch in inner
                if isinstance(branch, _parser.SubPattern)
            ):
                return True
    return False


def _zone_counts(data: bytes, header: int) -> list[int]:
    """Return the counts the header at ``header`` of TZif data ends in, as far as the data holds them."""
    fields = data[header + 20 : header + 44]
    places = range(0, len(fields), 4)
    return [int.from_bytes(fields[at : at + 4], 'big') for at in places]


def _zone_parts(data: bytes) -> tuple[list[int], bytes]:
    """Return the transitions of the second block of TZif data, and the data after the block."""
    header = data.find(b'TZif', 4)
    if header < 0:
        return [], b''
    counts = _zone_counts(data, header)
    if len(counts) < 6:
        return [], b''
    ut, standard, leaps, times, types, chars = counts
    start = header + 44
    instants = data[start : start + 8 * times]
    places = range(0, len(instants) - 7, 8)
    found = [int.from_bytes(instants[at : at + 8], 'big', signed=True) for at in places]
    size = 9 * times + 6 * types + chars + 12 * leaps + standard + ut
    return found, data[start + size :]


def test_doubles_meet_every_form_of_their_text() -> None:
    """Drawn doubles are written in the positional form and the exponent form.

    They hold both zeros, both infinities, a NaN, subnormals, and ties of one
    decimal, which the one-decimal form rounds to even.
    """
    generator = random.Random('0/f')
    drawn = [float.fromhex(inputs.double(generator, ())) for _ in range(_DRAWS)]
    texts = {repr(value) for value in drawn}
    assert {'0.0', '-0.0', 'inf', '-inf', 'nan'} <= texts
    assert any('e' in text for text in texts)
    assert any(('e' not in text) and ('.' in text) for text in texts)
    finite = [value for value in drawn if math.isfinite(value)]
    assert any(0 < abs(value) < sys.float_info.min for value in finite)
    assert any((fractions.Fraction(value) * 10).denominator == 2 for value in finite)


def test_counts_end_in_50_at_every_scale_and_meet_each_tiers_edges() -> None:
    """Drawn counts end in 50 at every length a count of 64 bits has.

    They meet each tier's size, the counts whose quotient rounds to 1,000
    and so take the next tier or the cut below the top tier's roll-over,
    one either side of each, and the last count of 64 bits.
    """
    generator = random.Random('0/f')
    drawn = {inputs.count(generator, ()) for _ in range(_DRAWS)}
    lengths = {len(str(value)) for value in drawn if value % 100 == 50}
    assert set(range(2, 21)) <= lengths
    for size in (1_000, 1_000_000, 1_000_000_000, 1_000_000_000_000):
        rounding = size * 999_950 // 1_000
        assert {size - 1, size, rounding - 1, rounding} <= drawn
    assert 2**64 - 1 in drawn


def test_json_texts_meet_each_refusal_and_each_syntax_error() -> None:
    """Drawn texts for the strict reader are read and broken in every way it tells apart.

    Python's reader reads some, and raises each of its syntax errors on
    others. Among the texts it reads are the constants, numbers past a
    double's range, an object that names a key twice, a string with a lone
    surrogate, and nesting either side of the strict reader's limit of 128.
    """
    generator = random.Random('0/f')
    problems: set[str] = set()
    met: set[str] = set()
    depths: set[int] = set()
    for _ in range(_DRAWS):
        text = inputs.strict_json(generator, ())
        depths.add(_depth(text))
        try:
            value = json.loads(
                text,
                parse_constant=lambda name: met.add('constant'),
                parse_float=lambda literal: _number(literal, float, met),
                parse_int=lambda literal: _number(literal, int, met),
                object_pairs_hook=lambda pairs: (
                    met.add('twice')
                    if len({key for key, _ in pairs}) < len(pairs)
                    else dict(pairs)
                ),
            )
        except json.JSONDecodeError as error:
            problems.add(error.msg)
            continue
        if not inputs.held(value):
            met.add('lone')
    assert problems >= {
        'Expecting value',
        'Extra data',
        "Expecting ',' delimiter",
        "Expecting ':' delimiter",
        'Expecting property name enclosed in double quotes',
        'Unterminated string starting at',
        'Invalid control character at',
        'Invalid \\escape',
        'Invalid \\uXXXX escape',
        'Illegal trailing comma before end of array',
    }
    assert met == {'constant', 'too large', 'twice', 'lone'}
    assert {127, 128} <= depths


def test_plain_json_texts_read_into_no_lone_surrogate() -> None:
    """Drawn texts for ``json.loads`` read into no string a second engine cannot hold."""
    generator = random.Random('0/f')
    for _ in range(_DRAWS):
        text = inputs.plain_json(generator, ())
        try:
            value = json.loads(text)
        except ValueError:
            continue
        assert inputs.held(value)


def _number(literal: str, parse: Any, met: set[str]) -> Any:
    """Return a number literal as ``parse`` reads it, noting one past a double's range."""
    if math.isinf(float(literal)):
        met.add('too large')
        return None
    return parse(literal)


def _depth(text: str) -> int:
    """Return how many arrays and objects a JSON text opens at most at once.

    The brackets inside a string, closed or not, open nothing.
    """
    deepest = depth = 0
    for token in re.findall(r'"[^"\\]*(?:\\.[^"\\]*)*"?|[\[\]{}]', text, re.DOTALL):
        if token in ('[', '{'):
            depth += 1
            deepest = max(deepest, depth)
        elif token in (']', '}'):
            depth -= 1
    return deepest


def test_line_sequences_meet_popular_lines_and_changed_copies() -> None:
    """Drawn pairs of sequences meet each case a diff reads otherwise.

    Each side is empty in some pair; the second is the first unchanged, the
    first with a line given other white space alone, and a sequence of its
    own; it is 199, 200, 299 and 300 lines long, long enough that a line
    repeats more than one percent of the time and is left out of the
    matcher's index, and 300 lines or more with a line held exactly as often
    as that limit allows; and a diff of a pair holds several hunks.
    """
    kinds = inputs.PARAMETERS['unified_diff']
    known: dict[str, list[Any]] = {'a': [], 'b': []}
    pairs = [
        (case.args['a'], case.args['b'])
        for case in probe._generated('unified_diff', kinds, known, count=_DRAWS, seed=0)
    ]
    assert any(not a for a, _ in pairs)
    assert any(not b for _, b in pairs)
    assert any(a and (a == b) for a, b in pairs)
    assert any(
        (len(a) == len(b))
        and (sum(x != y for x, y in zip(a, b)) == 1)
        and any((x != y) and (x.split() == y.split()) for x, y in zip(a, b))
        for a, b in pairs
    )
    assert any(not set(a) & set(b) for a, b in pairs if a and b)
    assert {199, 200, 299, 300} <= {len(b) for _, b in pairs}
    assert any(
        (len(b) >= 200) and (max(collections.Counter(b).values()) > len(b) // 100 + 1)
        for _, b in pairs
    )
    assert any(
        (len(b) >= 300) and ((len(b) // 100 + 1) in collections.Counter(b).values())
        for _, b in pairs
    )
    assert any(
        sum(line.startswith('@@') for line in difflib.unified_diff(a, b)) > 1
        for a, b in pairs
    )


def test_paths_meet_what_pathlib_and_normpath_read_otherwise() -> None:
    """Drawn paths hold what ``pathlib`` and ``normpath`` read otherwise than Rust's paths.

    They open with one separator, two and three, and with a ``.`` part;
    they hold doubled separators, ``.`` and ``..`` parts and a separator at
    the end; their names open with dots, are past ASCII in both normal forms
    and hold a NUL; and some are longer than a path or a name may be.
    """
    generator = random.Random('0/f')
    drawn = [inputs.path(generator, ()) for _ in range(_DRAWS)]
    anchors = {path[: len(path) - len(path.lstrip('/'))] for path in drawn}
    assert {'', '/', '//', '///'} <= anchors
    assert any(path.startswith('./') for path in drawn)
    for piece in ('//', '/./', '/../', '..md', '\xe9', 'e\u0301', '\x00'):
        assert any(piece in path for path in drawn), piece
    assert any(path.endswith('/') for path in drawn)
    assert any(len(path) > 1_024 for path in drawn)
    assert any(len(max(path.split('/'), key=len)) > 255 for path in drawn)
    assert all(inputs.absolute(generator, ()).startswith('/') for _ in range(_DRAWS))


def test_starts_share_a_beginning_with_their_path() -> None:
    """A path is read from one that shares a beginning with it, or from one that does not.

    Beside an absolute path each is absolute, and some lead to the path in
    no step, some climb out of it and some come down into it; beside a
    relative one the path is now and then relative to it and now and then
    not, at times only for a part in another case.
    """
    generator = random.Random('0/f')
    kinds = inputs.PARAMETERS['os_path_relpath']
    steps: set[str] = set()
    for _ in range(_DRAWS):
        args = probe._drawn(generator, kinds, {'path': [], 'start': []}, {})
        assert args['start'].startswith('/')
        relative = os.path.relpath(args['path'], args['start'])
        steps.add('.' if relative == '.' else relative.split('/')[0] == '..')
    assert steps == {'.', True, False}
    kinds = inputs.PARAMETERS['pathlib_relative_to']
    verdicts = set()
    for _ in range(_DRAWS):
        args = probe._drawn(generator, kinds, {'path': [], 'other': []}, {})
        parsed = pathlib.PurePosixPath(args['path'])
        verdict = parsed.is_relative_to(args['other'])
        folded = pathlib.PurePosixPath(args['path'].lower())
        if (not verdict) and folded.is_relative_to(args['other'].lower()):
            verdict = 'case'
        verdicts.add(verdict)
    assert verdicts == {True, False, 'case'}


def test_names_are_drawn_from_the_tree_on_disk_and_changed_as_typed(
    tmp_path: pathlib.Path,
) -> None:
    """A name of an entry is drawn from the tree below the root it is drawn beside.

    The root is one the pool holds. A typed name is an entry of the tree,
    a link and a dot folder's among them but never git's own folder or
    what it holds, as it is or changed in each of the ways a user types one: a
    case, a form, a separator at its end or before it, ``..``, ``.md`` added
    or taken off, its last name alone, the root's folder name before it, a
    missing name and the root's path before it; or a name of no entry. A
    walked path is an entry as the walk spells it, or the root; a link
    target is most often an entry with ``.md`` taken off.
    """
    root = tmp_path / 'w'
    for relative in (
        'team/eng/oncall.md',
        'caf\xe9.md',
        '.hidden/page.md',
        '.git/HEAD',
    ):
        (root / relative).parent.mkdir(parents=True, exist_ok=True)
        (root / relative).write_bytes(b'')
    (root / 'link').symlink_to('team')
    entries = {
        'team', 'team/eng', 'team/eng/oncall.md', 'caf\xe9.md', '.hidden',
        '.hidden/page.md', 'link',
    }  # fmt: skip
    generator = random.Random('0/names')
    known = {'root': [f'{root}'], 'name': [], 'path': [], 'target': []}
    names = []
    for _ in range(_DRAWS):
        args = probe._drawn(generator, inputs.PARAMETERS['resolve_path'], known, {})
        assert args['root'] == f'{root}'
        names.append(args['name'])
    assert entries <= set(names)
    assert not any(name.startswith('.git') for name in names)
    changes = {
        'case': lambda name: name in {'TEAM/eng', 'team/ENG', 'Team'},
        'form': lambda name: (
            unicodedata.is_normalized('NFD', name) and ('e\u0301' in name)
        ),
        'end': lambda name: name.endswith('/') and (name.rstrip('/') in entries),
        'here': lambda name: name.startswith('./'),
        'climb': lambda name: '..' in name.split('/'),
        'added': lambda name: name.endswith('.md.md') or name == 'team.md',
        'dropped': lambda name: name in {'team/eng/oncall', 'caf\xe9'},
        'leaf': lambda name: name == 'oncall.md',
        'rooted': lambda name: name.startswith('w/'),
        'missing': lambda name: name.endswith('no such entry'),
        'absolute': lambda name: name.startswith(f'{root}/'),
        'odd': lambda name: name in {'', ' ', '..', '/'},
    }
    for change, holds in changes.items():
        assert any(holds(name) for name in names), change
    kinds = inputs.PARAMETERS['path_to_name']
    paths = {probe._drawn(generator, kinds, known, {})['path'] for _ in range(_DRAWS)}
    assert paths == entries | {''}
    kinds = inputs.PARAMETERS['target_page']
    drawn = [probe._drawn(generator, kinds, known, {}) for _ in range(_DRAWS)]
    targets = [args['target'] for args in drawn]
    assert targets.count('team/eng/oncall') > targets.count('team/eng/oncall.md')


def test_link_texts_reach_the_folders_the_settings_name(
    tmp_path: pathlib.Path,
) -> None:
    """A link's text is drawn from the folders the root's settings name and from the tree below the root.

    It names a folder of ``links.external``, an entry below one, a folder
    no setting names, or an entry below the root, now and then through
    ``./`` or the root's own folder, spelled from the file system's root,
    with ``.md`` taken off, or naming nothing. A root whose settings name
    no folder is given texts of its own tree alone.
    """
    root = tmp_path / 'w'
    (root / '.wiki').mkdir(parents=True)
    settings = {'links': {'external': ['../guest/', '../absent']}}
    (root / '.wiki' / 'settings.json').write_text(json.dumps(settings))
    (root / 'page.md').write_bytes(b'')
    (tmp_path / 'guest' / 'area').mkdir(parents=True)
    (tmp_path / 'guest' / 'area' / 'note.md').write_bytes(b'')
    generator = random.Random('0/links')
    kinds = inputs.PARAMETERS['external_target']
    known = {'root': [f'{root}'], 'target': []}
    targets = [
        probe._drawn(generator, kinds, known, {})['target'] for _ in range(_DRAWS)
    ]
    reaches = {
        'folder': lambda target: target in {'../guest', '../absent'},
        'below': lambda target: target == '../guest/area/note',
        'elsewhere': lambda target: target.endswith('elsewhere/page'),
        'tree': lambda target: target == 'page',
        'here': lambda target: target.startswith('./'),
        'above': lambda target: target.startswith('../w/'),
        'absolute': lambda target: target.startswith(f'{tmp_path}/'),
        'odd': lambda target: target in {'', '..', 'a\x00b'},
    }
    for reach, holds in reaches.items():
        assert any(holds(target) for target in targets), reach
    (root / '.wiki' / 'settings.json').write_text('{')
    inputs._link_folders.cache_clear()
    known = {'root': [f'{root}/'], 'target': []}
    targets = {
        probe._drawn(generator, kinds, known, {})['target'] for _ in range(_DRAWS)
    }
    assert not any('guest' in target for target in targets)


def test_linked_prose_reaches_each_class_the_link_checks_read(
    tmp_path: pathlib.Path,
) -> None:
    """The prose of the link checks reaches each class of link and of place a link sits in.

    Its file is a markdown file of the tree whose text reads as UTF-8, or
    the root's index where the tree holds none. Its prose is the file's
    own, or lines whose links take an anchor, a display text, a table's
    escaped pipe, white space at either end and an embed's ``!``, with junk
    and a repeated target among them, each in prose, a code span, a
    comment, indented code, a fence or a ``no-lint`` region. One seed draws
    one sequence.
    """
    root = tmp_path / 'w'
    (root / '.wiki').mkdir(parents=True)
    settings = {'links': {'external': ['../guest']}}
    (root / '.wiki' / 'settings.json').write_text(json.dumps(settings))
    (root / 'sub').mkdir()
    for name in ('_index.md', 'page.md', 'sub/_index.md', 'notes.txt'):
        (root / name).write_bytes(b'')
    (root / 'latin.md').write_bytes(b'\xff')
    (tmp_path / 'guest' / 'area').mkdir(parents=True)
    (tmp_path / 'guest' / 'area' / 'note.md').write_bytes(b'')
    kinds = inputs.PARAMETERS['lint_stale_links']
    known = {'root': [], 'path': [], 'content': [], 'strict': []}

    def drawn(seed: str) -> list[dict[str, Any]]:
        generator = random.Random(seed)
        given = {'root': f'{root}'}
        return [probe._drawn(generator, kinds, known, given) for _ in range(_DRAWS)]

    cases = drawn('0/linked')
    assert cases == drawn('0/linked')
    assert {case['path'] for case in cases} == {'_index.md', 'page.md', 'sub/_index.md'}
    contents = [case['content'] for case in cases]
    texts = [content for content in contents if content is not None]

    def repeats(text: str) -> bool:
        targets = re.findall(r'\[\[([^\]|]+)', text)
        return len(targets) > len(set(targets))

    reaches = {
        'anchor': lambda text: re.search(r'\[\[[^\]|#\s][^\]|]*#', text),
        'display': lambda text: re.search(r'[^\\]\|shown\]\]', text),
        'escaped pipe': lambda text: '\\|shown]]' in text,
        'padding': lambda text: re.search(r'\[\[[ \t]+[^\s\]]', text),
        'embed': lambda text: '![[' in text,
        'junk': lambda text: any(junk in text for junk in inputs._LINK_JUNK),
        'repeat': repeats,
        'code span': lambda text: re.search(r'`!?\[\[', text),
        'comment': lambda text: re.search(r'<!-- !?\[\[', text),
        'indented code': lambda text: re.search(r'\n    !?\[\[', text),
        'fence': lambda text: re.search(r'```\n!?\[\[', text),
        'no-lint': lambda text: '<!-- start: no-lint -->\n' in text,
    }
    assert None in contents
    for reach, holds in reaches.items():
        assert any(holds(text) for text in texts), reach
    empty = tmp_path / 'empty'
    (empty / '.wiki').mkdir(parents=True)
    generator = random.Random('0/linked')
    given = {'root': f'{empty}'}
    paths = {probe._drawn(generator, kinds, known, given)['path'] for _ in range(10)}
    assert paths == {'_index.md'}


def test_trees_meet_loops_missing_names_and_another_case(
    tmp_path: pathlib.Path,
) -> None:
    """A path below a drawn tree resolves past each way a part may fail to be read.

    Some resolve to what is there; others meet a missing name, a file where
    a folder should be, a loop of links or a name longer than a file system
    holds, and some hold a NUL, which ``realpath`` refuses. Some name what
    is there in another case or normal form than the tree's.
    """
    generator = random.Random('0/f')
    kinds = inputs.PARAMETERS['os_path_realpath']
    reasons: set[Any] = set()
    for at in range(_DRAWS):
        args = probe._drawn(generator, kinds, {'tree': [], 'path': []}, {})
        root = tmp_path / f'{at}'
        root.mkdir()
        for kind, entry, *target in args['tree']:
            built = root / entry
            if kind == 'dir':
                built.mkdir()
            elif kind == 'file':
                built.write_bytes(b'')
            else:
                link = target[0]
                built.symlink_to(f'{root}{link}' if link.startswith('/') else link)
        joined = f'{root}/{args["path"]}'
        try:
            os.path.realpath(joined, strict=True)
            reasons.add('read')
        except ValueError:
            reasons.add('nul')
        except OSError as error:
            reasons.add(error.errno)
        parts = set(args['path'].split('/'))
        if parts & {'A', 'B', 'C.MD', '\xc9', 'e\u0301', 'd D'}:
            reasons.add('respelt')
    assert {
        'read',
        'nul',
        'respelt',
        errno.ENOENT,
        errno.ENOTDIR,
        errno.ELOOP,
        errno.ENAMETOOLONG,
    } <= reasons


def test_globs_meet_each_form_v1_translates_and_paths_a_walk_spells() -> None:
    """Drawn globs meet each form v1 translates, and their paths are ones a walk spells.

    A glob holds a ``**`` segment, a negated class, a reversed range, the
    ``[^`` form and a ``[`` with no ``]``, and opens and ends with white
    space and with a separator. A path drawn beside a glob opens or ends
    with a separator now and then, and holds a newline. A list of patterns
    is now and then empty, lists a pattern twice or holds one with no
    wildcard, and no path drawn beside it but the root's empty one holds an
    empty, ``.`` or ``..`` part, which v1 would read as another path.
    """
    generator = random.Random('0/f')
    drawn = [inputs.glob(generator, ()) for _ in range(_DRAWS)]
    assert any('**' in value.split('/') for value in drawn)
    for piece in ('[!', '[^', '[z-a', '[b-a'):
        assert any(piece in value for value in drawn), piece
    assert any(re.search(r'\[[^\]]*$', value) for value in drawn)
    for ends in ((' ', '\t'), ('/',)):
        assert any(value.startswith(ends) for value in drawn), ends
        assert any(value.endswith(ends) for value in drawn), ends
    paths = [inputs.root_path(generator, (), pattern) for pattern in drawn]
    assert any(path.startswith('/') for path in paths)
    assert any(path.endswith('/') for path in paths)
    assert any('\n' in path for path in paths)
    lists = [inputs.globs(generator, ()) for _ in range(_DRAWS)]
    assert any(not patterns for patterns in lists)
    assert any(len(set(patterns)) < len(patterns) for patterns in lists)
    listed = [pattern for patterns in lists for pattern in patterns]
    assert any(not re.search(r'[*?[]', pattern) for pattern in listed)
    for patterns in lists:
        for path in inputs.root_paths(generator, (), patterns):
            assert (not path) or not (set(path.split('/')) & {'', '.', '..'}), path


def test_block_lines_meet_what_the_line_grammar_reads_on_one_line() -> None:
    """Drawn lines of a block meet what the line grammar reads, and meet it together.

    A quote opens a value at the start of a line and after a colon, a quoted
    scalar holds a doubled quote or an escaped one, flow brackets nest, a
    comment follows text, and an anchor or a tag opens a value. Many lines
    hold a quote, a bracket and a comment at once, and none a newline.
    """
    generator = random.Random('0/f')
    drawn = [inputs.block_line(generator, ()) for _ in range(_DRAWS)]
    assert not any('\n' in value for value in drawn)
    reached = (
        r'^[\'"]',
        r': [\'"]',
        r"\w''\w",
        r'\\"',
        r'[\[{][^\]}]*[\[{]',
        r'\S[ \t]+#',
        r'(?:^|\s)[&!]\S',
    )
    for pattern in reached:
        assert any(re.search(pattern, value) for value in drawn), pattern
    together = [
        value
        for value in drawn
        if all(re.search(part, value) for part in (r'[\'"]', r'[\[{]', r'\s#'))
    ]
    assert len(together) > _DRAWS * 0.05


def test_fields_meet_key_lines_with_no_colon_and_bodies_of_every_line() -> None:
    """Drawn key lines mostly hold a colon, and drawn bodies hold every line a field continues with.

    A key line with no colon is one v1 indexes past the parts of. A body is
    empty, ends with no newline as one at a block's end does, and holds
    comments at column 0 and indented, indented text and items.
    """
    generator = random.Random('0/f')
    key_lines = [inputs.key_line(generator, ()) for _ in range(_DRAWS)]
    colons = sum(':' in value for value in key_lines)
    assert _DRAWS * 0.8 < colons < _DRAWS
    bodies = [inputs.field_body(generator, ()) for _ in range(_DRAWS)]
    assert '' in bodies
    assert any(body and not body.endswith('\n') for body in bodies)
    for pattern in (r'^#', r'^[ \t]+#', r'^[ \t]+[^\s#]', r'^- '):
        assert any(re.search(pattern, body, re.MULTILINE) for body in bodies), pattern
    fields = [inputs.field_text(generator, ()) for _ in range(_DRAWS)]
    assert all('\n' in value for value in fields)


def test_quoted_values_and_their_starts_are_mostly_at_a_quote() -> None:
    """A drawn value mostly opens with a quote, and a drawn start is mostly at one.

    Seldom a value is empty and a start is the end of its value, where v1
    indexes past the text. A double-quoted value ends in a quote after an
    odd run of backslashes, which escapes it, and after an even run, which
    does not.
    """
    generator = random.Random('0/f')
    values = [inputs.quoted_value(generator, ()) for _ in range(_DRAWS)]
    assert '' in values
    assert sum(value[:1] in ('"', "'") for value in values) > _DRAWS * 0.8
    double = [value for value in values if value.startswith('"')]
    for run in (r'(?:\\\\)*\\', r'(?:\\\\)+'):
        ending = rf'(?<!\\){run}"[ \t]*(?:#.*)?$'
        assert any(re.search(ending, value) for value in double), run
    lines = [inputs.block_line(generator, ()) for _ in range(_DRAWS)]
    starts = [(value, inputs.quote_start(generator, (), value)) for value in lines]
    at_quote = sum(
        (start < len(value)) and (value[start] in '"\'') for value, start in starts
    )
    assert at_quote > _DRAWS * 0.5
    assert any(start == len(value) for value, start in starts)


def test_lines_of_a_block_end_a_document_before_the_fence() -> None:
    """Drawn lines of a block put the end of a document and comments before the closing fence.

    A known block takes such lines too, and a block now and then has no
    closing fence. Now and then a block opens with the end of a document or
    a comment, and only comments stand between it and the last line.
    """
    generator = random.Random('0/f')
    known = [['---', 'a: b', '---']]
    drawn = [inputs.block_lines(generator, known) for _ in range(_DRAWS)]
    assert any((lines[-1] == '---') and ('...' in lines[1:-1]) for lines in drawn)
    assert any(
        (lines[-1] == '---') and ('...' in lines) and (lines[-2] == '# c')
        for lines in drawn
    )
    assert any(('a: b' in lines) and (len(lines) > 3) for lines in drawn)
    assert any(lines[-1] != '---' for lines in drawn)
    for first in (r'\.\.\.', r'[ \t]*#'):
        assert any(
            (len(lines) > 1)
            and re.match(first, lines[0])
            and all(re.match(r'[ \t]*#', line) for line in lines[1:-1])
            for lines in drawn
        ), first


def test_block_is_cut_into_its_lines_values_and_fields() -> None:
    """A block is cut into its lines, the values a quote opens, and its fields.

    A field opens at a column-0 line that holds a colon and is no comment
    and no item, and runs to the next or to the closing fence.
    """
    block = '---\n"t k": \'a\' # c\n  more\n# note\ntags: [a,\n  "b"]\n- x\n  "q"\n---'
    assert inputs.cut_lines(block) == block.split('\n')
    assert inputs.cut_block(block) == [block.split('\n')]
    assert inputs.cut_quoted(block) == ['"t k": \'a\' # c', "'a' # c", '"b"]', '"q"']
    assert inputs.cut_key_lines(block) == ['"t k": \'a\' # c', 'tags: [a,']
    bodies = ['  more\n# note\n', '  "b"]\n- x\n  "q"\n']
    assert inputs.cut_bodies(block) == bodies
    assert inputs.cut_fields(block) == [
        '"t k": \'a\' # c\n  more\n# note\n',
        'tags: [a,\n  "b"]\n- x\n  "q"\n',
    ]


def test_scalars_meet_each_limit_of_the_loader() -> None:
    """Drawn values meet both sides of each limit of the loader, and each way a writer quotes.

    The resolver's first character decides a line break alone, the null
    words before a line break and the empty text, so each run draws them. A
    sexagesimal float is past a double at 174 colons, where a writer quotes
    it, and a run of decimal digits past an integer at 4,301, so both sides
    of each are drawn. A value is quoted with escapes or doubled quotes, and
    opens or ends with white space.
    """
    generator = random.Random('0/quote')
    drawn = [inputs.scalar(generator, ()) for _ in range(5 * _DRAWS)]
    assert {'\n', '~\n', 'null\n', ''} <= set(drawn)
    colons = {
        value.count(':')
        for value in drawn
        if re.fullmatch(r'[-+]?[0-9]+(?::[0-5]?[0-9])+\.[0-9]*', value)
    }
    assert {173, 174} <= colons
    runs = {len(run) for value in drawn for run in re.findall('[0-9]{4000,}', value)}
    assert {4_300, 4_301} <= runs
    assert any(re.fullmatch(r'"[^"]*\\U[0-9A-F]{8}[^"]*"', value) for value in drawn)
    assert any(value.startswith("'") and ("''" in value[1:-1]) for value in drawn)
    assert any(value != value.strip() for value in drawn)


def test_blocks_meet_what_a_strict_reader_finds_in_one() -> None:
    """Drawn blocks hold what a strict reader composes and finds, between fences of every form.

    A block names a key twice at column 0, takes an alias for a key, opens
    a key with a collection, merges a mapping, states an anchor twice,
    holds a second document, a tag that does not decode and a character a
    reader refuses, and puts two keys on one line of the file. Its fences
    are plain most often, and some blocks have none, one after a byte
    order mark, or a body that a second mark opens. A known block is
    changed, and takes a part of the grammar now and then.
    """
    generator = random.Random('0/_compose_block')
    drawn = [inputs.block(generator, ()) for _ in range(5 * _DRAWS)]
    reached = (
        r'(?m)^(\w+): .*\n(?:.*\n)*?\1: ',
        r'(?m)^&(a\d+) .*\n(?:.*\n)*?\*\1 ?:',
        r'(?m)^\[\w+\]: ',
        r'(?m)^<<: \*a\d+$',
        r'(?m)&(a\d+) (?:.*\n)+?.*&\1 ',
        r'(?m)^\.\.\.\n\w+: ',
        '%C0%80',
        '\x01',
        r'(?m)^\w+: v\x85\w+: w$',
        r'\A---\n(?:.*\n)*---\Z',
        r'\A\ufeff---\n',
        r'\A---\n\ufeff\ufeff\w',
        r'\A(?!\ufeff*---)',
        r'(?m)^\w+: \|\n  lit\n',
        r'(?m)^\? \w+\n: ',
    )
    for pattern in reached:
        assert any(re.search(pattern, value) for value in drawn), pattern
    fenced = sum(1 for value in drawn if re.fullmatch(r'---\n(?s:.*)---', value))
    assert fenced > len(drawn) // 4
    known = ['---\nname: zzz\n---']
    changed = [inputs.block(generator, known) for _ in range(_DRAWS)]
    kept = sum(1 for value in changed if 'zz' in value)
    assert _DRAWS // 5 < kept < _DRAWS // 2
    assert any(('zz' in value) and (value.count('\n') > 4) for value in changed)


def test_bodies_nest_either_side_of_the_deepest_v1_reads() -> None:
    """Drawn bodies nest to the deepest level v1 reads and past it, in each form that nests.

    v1 counts every collection from the root, so a nest opens the levels
    either side of the bound below the root and below one level more. It
    is of brackets on one line, across two and one to a line, of the
    indicators of items and of explicit keys and of indentation alone,
    under each kind of key and item, behind an anchor on the line above,
    in a second document and across a line break of the parser's own;
    inside a quoted scalar, a block scalar and a comment and behind a
    no-break space, which v1 does not count; behind a tag directive that
    is no UTF-8, at the stream's start and after a document's end, which
    v1 counts past; and behind a tag that is no UTF-8, where v1's count
    ends, a tag on the collection at the bound or next to it and the
    root's through such a directive among them. A nest of two
    halves often splits at the bound, and some open every level at column
    0 behind a byte order mark or two. A body ends with a newline, as the
    one v1 hands its reader does, but for a few.
    """
    generator = random.Random('0/_nested_too_deep')
    drawn = [inputs.body(generator, ()) for _ in range(50 * _DRAWS)]
    for opened in ('[', '{a: ', '- ', '? '):
        runs = {
            len(run) // len(opened)
            for value in drawn
            for run in re.findall(f'(?:{re.escape(opened)})+', value)
        }
        assert {100, 101, 102} <= runs, opened
    indented = {
        value.count(':\n')
        for value in drawn
        if re.search(r'(?m)^a0:\n a1:\n  a2:\n(?: +a\d:\n)+ +x?$', value)
    }
    assert {100, 101, 102} <= indented
    reached = (
        r'(?m)^k: \[+\n  \[+x',
        r'(?m)^k:\n(?:  \[\n){99,}  x',
        r'(?m)^k:\r\n(?:  \{a: \r\n){99,}  x',
        r'(?m)^k:\n  &a [\[{]',
        r'(?m)^k: \[* &a\n  \[',
        r'(?m)^k: \[{100} &a\n  \[',
        r'(?m)^k: (?:\{a: ){100}\n  !t\n  \{',
        r'\A(?:\[\n){102,}x',
        r'\A\ufeff(?:\[\n){102,}x',
        r'\A\ufeff\ufeff(?:\{a: \n){102,}x',
        r'(?m)^k: (?:\{a: )*\n  !t\n  \{',
        r'(?m)^k:\n- a: v\n  l: \[{99,}',
        r'(?m)^k:\n- a: v\n  l:\n(?:    \[\n){99,}',
        r'(?m)^k:\n-\n  \[{99,}',
        r'(?m)^\? k\n: (?:- ){99,}x',
        r'(?m)^\? \[{99,}x',
        r'(?m)^a:b: [\[{]',
        r'(?m)^"a\\"b": [\[{]',
        r"(?m)^'a''b': [\[{]",
        r'(?m)^\{a: b\}:\n  [\[{]',
        r'(?m)^\{"a\}": b\}: [\[{]',
        r'(?m)^a: 1\n---\nk: [\[{]',
        r'(?m)^--- \{k: [\[{]',
        r'(?m)^k: b\t#c\nj: [\[{]',
        r'(?m)^k:\n-\x85(?:- ){99,}x',
        r'(?m)^k:\n(?:- )*\u2028(?:- )*x',
        r'(?m)^k: "\[{99,}"$',
        r'(?m)^k: "a\n\[{99,} b"$',
        r'(?m)^k: \|\n  \[{99,}$',
        r'(?m)^# \[{99,}$',
        r'(?m)^k: a:\xa0\[{99,}$',
        r'(?m)^a\xa0#b: [\[{]',
        r'(?m)^%TAG !e! tag:%C0%80\n--- \{k: [\[{]',
        r'(?m)^a: 1\n\.\.\.\n%TAG !e! tag:%ED%A0%80\n--- \{k: [\[{]',
        r'(?m)^%TAG !e! tag:%C0%80\n--- !e!x \{k: [\[{]',
        r'(?m)^a: !<%C0%80> x\nk: [\[{]',
        r'(?m)^k: \[{100}!<%C0%80> \[',
        r'(?m)^k: (?:\{a: ){100}!<%C0%80> \{',
        r'(?m)^k: \[*!<%FF> \[',
        r'(?m)^ {29}a\d:\n {30}- \[{60,}x',
    )
    for pattern in reached:
        assert any(re.search(pattern, value) for value in drawn), pattern
    ended = sum(1 for value in drawn if value.endswith('\n'))
    assert len(drawn) * 9 // 10 < ended < len(drawn)
    block = '---\na: b\n  c\n\n---'
    assert inputs.cut_body(block) == ['a: b\n  c\n\n']
    assert inputs.cut_body('---') == ['']


def test_most_bodies_of_parts_hold_none_a_strict_reader_rejects() -> None:
    """A part a strict reader composes is none of those it rejects, and anchors are stated once.

    A part a reader rejects ends the reading of its block, so a body is
    composed whole, and its findings are those of its keys, only where it
    holds none: each kind of part is drawn from the ones a reader composes
    or from the ones it rejects, and no part is of both. A part states an
    anchor no part before it states, and an alias names one of those where
    there is one.
    """
    kinds = (
        (inputs._BLOCK_SOUND, inputs._BLOCK_FAULTY),
        (inputs._BLOCK_SPELLINGS, inputs._BLOCK_MISSPELLINGS),
        (inputs._BLOCK_GROUPS, inputs._BLOCK_CLASHES),
        (inputs._BLOCK_BETWEEN, inputs._BLOCK_BREAKS),
    )
    for composed, rejected in kinds:
        assert not set(composed) & set(rejected)
    generator = random.Random('0/parts')
    drawn = [inputs._block_parts(generator, 6) for _ in range(_DRAWS)]
    assert all(value.count('\n') >= 6 for value in drawn)
    for value in drawn:
        stated = dict.fromkeys(re.findall(r'&a(\d+)\b', value))
        assert list(stated) == [f'{number}' for number in range(len(stated))], value
    aliased = [value for value in drawn if re.search(r'\*a\d+', value)]
    assert len(aliased) > _DRAWS // 4
    unnamed = sum(1 for value in drawn if '*none' in value)
    assert 0 < unnamed < _DRAWS // 4


def test_fielded_blocks_take_fields_and_end_their_document_early() -> None:
    """A block a reader of one field is given holds the fields that reader tells apart.

    Among them a key line behind node properties, a value of a comment
    alone, a sequence item below a key line, and a document that ends above
    the closing fence, with a comment after the end.
    """
    generator = random.Random('0/f')
    drawn = [inputs.fielded(generator, ()) for _ in range(_DRAWS)]
    lines = [line for value in drawn for line in value.split('\n')]
    assert any(re.match(r'(?:&a|!t) \S+:', line) for line in lines)
    assert any(re.match(r'\S+:\s*# c$', line) for line in lines)
    assert any(re.search(r'\n\S+:[^\n]*\n- item\n', value) for value in drawn)
    assert any(re.search(r'\n\.\.\.[^\n]*\n#[^\n]*\n[^\n]*$', value) for value in drawn)


def test_key_of_a_block_is_most_often_one_it_holds() -> None:
    """A key drawn beside a block is most often one it holds, read without its properties and quotes.

    The others are keys of the grammar of a block, those a repair writes
    among them, or keys drawn as a pattern's are.
    """
    generator = random.Random('0/f')
    block = '---\n&a "name": x\n!t \'desc\': y\nplain\n---'
    drawn = [inputs.block_key(generator, ['k*'], block) for _ in range(_DRAWS)]
    held = sum(key in ('name', 'desc') for key in drawn)
    assert _DRAWS * 0.6 < held < _DRAWS * 0.9
    assert {'created', 'updated', 'k*'} <= set(drawn)
    assert '&a "name"' not in drawn


def test_read_blocks_meet_what_the_readers_of_a_field_tell_apart() -> None:
    """A block the readers of its fields are given holds the values each reader tells apart.

    Among them an escape that decodes to a control, a plain value a comment
    cuts, the plain and the quoted `null`, a body two byte order marks open
    with a comment line between two fields, and a block that ends with the
    header of a block scalar and no closing fence.
    """
    generator = random.Random('0/f')
    drawn = [inputs.read_block(generator, ()) for _ in range(5 * _DRAWS)]
    lines = [line for value in drawn for line in value.split('\n')]
    assert any(re.fullmatch(r'\w+: "[^"]*\\[tfx0][^"]*"', line) for line in lines)
    assert any(re.fullmatch(r'desc: \S+ # c', line) for line in lines)
    assert {'title: null', "title: 'null'"} <= set(lines)
    assert any(
        re.match(r'---\n\ufeff\ufeff\w+: [^\n]*\n(?:  )?# c\n\w+:', value)
        for value in drawn
    )
    assert any(re.search(r'\n\w+: [|>][^\n]*$', value) for value in drawn)


def test_lines_and_keys_of_a_page_are_drawn_beside_its_block() -> None:
    """The lines of a file hold those of its block, now and then cut short, and the keys of a line or a block are those it holds.

    A key of a line is now and then none or the empty text, and is else
    most often what the line holds before its first colon, without node
    properties and quotes.
    """
    generator = random.Random('0/f')
    block = '---\n&a "name": x\ndesc: y\n---'
    pages = [inputs.page_lines(generator, (), block) for _ in range(_DRAWS)]
    assert any(page[:4] == block.split('\n') and len(page) > 4 for page in pages)
    assert any(len(page) < 3 for page in pages)
    fields = [inputs.field_keys(generator, (), block) for _ in range(_DRAWS)]
    assert [] in fields
    assert ['desc'] in fields
    assert any('name' in keys for keys in fields)
    keys = [inputs.line_key(generator, ['k*'], '&a "name": x') for _ in range(_DRAWS)]
    assert {None, '', 'name', 'k*'} <= set(keys)
    assert '&a "name"' not in keys


def _drive(
    generator: random.Random,
    known: dict[str, list[str]],
    given: dict[str, str],
    answer: Any,
) -> tuple[list[inputs.Asked], dict[str, Any]]:
    """Return what one draw of the repair asks v1, and the case it draws, with ``answer`` standing for v1."""
    drawing = inputs.repair(generator, known, given)
    asked = []
    sent = None
    while True:
        try:
            question = drawing.send(sent)
        except StopIteration as stop:
            return asked, stop.value
        asked.append(question)
        sent = answer(question)


def _repaired(question: inputs.Asked) -> dict[str, Any]:
    """Answer a question of a drawn repair as v1 would in form: a block with a mark of the call."""
    return {'returned': f'{question.args["frontmatter"]}\n# {question.name}'}


def test_repair_draws_one_sequence_from_one_seed_and_v1s_answers() -> None:
    """A repair draws the same cases from one seed and the same answers, and others from another.

    A case names its block as read and its block as written. A block a pool
    gives is kept as it is, and written as a planner writes it: v1's repair
    under the planner's options, restamped, and no more.
    """
    known = {'before': ['---\nname: a\n---'], 'after': ['---\nb: c\n---']}
    runs = []
    for seed in ('1/f', '1/f', '2/f'):
        generator = random.Random(seed)
        runs.append([_drive(generator, known, {}, _repaired) for _ in range(200)])
    assert runs[0] == runs[1]
    assert runs[0] != runs[2]
    for _, case in runs[0]:
        assert list(case) == ['before', 'after']
        assert inputs.held(case)
    given = {'before': '---\nname: corpus\n---'}
    generator = random.Random('1/f')
    for _ in range(50):
        asked, case = _drive(generator, known, given, _repaired)
        assert case['before'] == given['before']
        assert [question.name for question in asked] == [
            'repair_frontmatter',
            'restamp_updated',
        ]
        args = asked[0].args
        assert (args['title'], args['category'], args['order']) == (True, True, True)
        written = f'{given["before"]}\n# repair_frontmatter\n# restamp_updated'
        assert case['after'] == written


def test_repair_meets_each_form_of_a_written_block() -> None:
    """A written block is v1's repair, restamped or not, a changed copy of it, the block as read or another.

    v1 is asked for the repair under the options a planner gives most often
    and others now and then, and for the stamp after it; where v1 raises on
    the repair, the written block is the one read. Some blocks as read fold
    the lines below a value of a key the tool owns into a quote, some hold a
    title or a category with no value, and some are blocks no planner
    repairs, which end in such a value.
    """
    known = {'before': ['---\nname: a\n---'], 'after': ['---\nb: c\n---']}
    generator = random.Random('0/f')
    forms = collections.Counter()
    for _ in range(_DRAWS):
        asked, case = _drive(generator, known, {}, _repaired)
        names = [question.name for question in asked]
        assert names in (
            [],
            ['repair_frontmatter'],
            ['repair_frontmatter', 'restamp_updated'],
        )
        if asked:
            args = asked[0].args
            assert args['frontmatter'] == case['before']
            options = (args['title'], args['category'], args['order'])
            forms['planned' if all(options) else 'other options'] += 1
        written = case['after']
        if written == case['before']:
            forms['as read'] += 1
        elif not asked:
            forms['another'] += 1
        elif written.endswith('# restamp_updated'):
            forms['restamped'] += 1
        elif written.endswith('# repair_frontmatter'):
            forms['repaired'] += 1
        else:
            forms['changed'] += 1
        before = case['before']
        if re.search(
            r'^(?:name|created|updated): ["\'][^\n"\']*$', before, re.MULTILINE
        ):
            forms['folded'] += 1
        if re.search(
            r'\n  (?:name|created|updated): ([\'"])v\1\n', before
        ) or re.search(r'\n(?:name|created|updated): ([\'"])v\1$', before):
            forms['unplanned'] += 1
        if re.search(r'^(?:title|category):(?: null)?$', before, re.MULTILINE):
            forms['unset'] += 1
    assert set(forms) == {
        'planned', 'other options', 'as read', 'another', 'restamped', 'repaired',
        'changed', 'folded', 'unplanned', 'unset',
    }  # fmt: skip
    assert forms['planned'] > forms['other options']
    raised = {'raised': 'IndexError', 'text': 'list index out of range'}
    for _ in range(50):
        asked, case = _drive(generator, known, {}, lambda question: raised)
        if asked:
            assert case['after'] == case['before']


def _applied(
    generator: random.Random,
    given: dict[str, str],
) -> tuple[list[inputs.Asked], dict[str, Any]]:
    """Return what one draw of a write of one file asks v1, and the case it draws, with v1's plan of a page standing as the page with a line put below it."""
    known = {'baseline': (), 'planned': (), 'disk': (), 'now': ()}
    drawing = inputs.applied(generator, known, given)
    asked = []
    sent = None
    while True:
        try:
            question = drawing.send(sent)
        except StopIteration as stop:
            return asked, stop.value
        asked.append(question)
        sent = {'returned': ['now', f'{question.args["text"]}planned\n', [], []]}


def test_a_write_of_one_file_meets_each_state_of_the_file() -> None:
    """A write of one file draws one sequence from one seed, and the file it meets holds each text a writer tells apart.

    A page a pool gives is the planned text, and the text read and the text
    the file holds are the page with its stamp cut to its key. A drawn case
    plans v1's plan of the text read, or reads a changed copy of the planned
    text, the text itself or no file; neither holds a carriage return. The
    file holds the text read, the planned text, either with carriage
    returns, another text or nothing. A planned text a write meets over the
    text read now and then holds an ``updated`` value its stamp drops: an
    alias, or a quote or a bracket left open over a blank line.
    """
    runs = []
    for seed in ('1/f', '1/f', '2/f'):
        generator = random.Random(seed)
        runs.append([_applied(generator, {}) for _ in range(200)])
    assert runs[0] == runs[1]
    assert runs[0] != runs[2]
    page = '---\nname: a\nupdated: 2026-01-02T03:04:05Z\n---\n\nupdated: kept\n'
    generator = random.Random('1/f')
    asked, case = _applied(generator, {'planned': page})
    read = '---\nname: a\nupdated:\n---\n\nupdated: kept\n'
    assert asked == []
    assert [case['baseline'], case['planned'], case['disk']] == [read, page, read]
    forms = collections.Counter()
    for _ in range(_DRAWS):
        asked, case = _applied(generator, {})
        assert list(case) == ['baseline', 'planned', 'disk', 'now']
        baseline, planned, disk = case['baseline'], case['planned'], case['disk']
        assert '\r' not in (baseline or '') + planned
        if asked:
            assert [question.name for question in asked] == ['plan_page']
            assert planned == f'{baseline}planned\n'
            forms['planned by v1'] += 1
        forms['no file read' if baseline is None else 'a file read'] += 1
        if disk is None:
            forms['no file'] += 1
        elif disk == baseline:
            forms['as read'] += 1
        elif disk == planned:
            forms['as planned'] += 1
        elif (disk == baseline.replace('\n', '\r\n')) if baseline else False:
            forms['as read with carriage returns'] += 1
        elif disk == planned.replace('\n', '\r\n'):
            forms['as planned with carriage returns'] += 1
        else:
            forms['another'] += 1
        if (disk == baseline) and (baseline != planned):
            if re.search(r'^updated: \*', planned, re.MULTILINE):
                forms['an alias stamped'] += 1
            if re.search(r'^updated: ["\'[{].*\n(?:.+\n)*\n', planned, re.MULTILINE):
                forms['an open value over a blank line stamped'] += 1
    met = {
        'planned by v1', 'no file read', 'a file read', 'no file', 'as read',
        'as planned', 'as read with carriage returns',
        'as planned with carriage returns', 'another', 'an alias stamped',
        'an open value over a blank line stamped',
    }  # fmt: skip
    assert set(forms) == met


def test_swallowed_quote_opens_where_a_value_starts() -> None:
    """A swallowing quote opens the value of a key line and closes at the end of a later line, or never.

    Now and then node properties stand before the quote, an item, a key line
    or a comment goes right below the key line, the quote closing on it or
    later, and a comment shaped as a key right below the line the quote
    closes on. Where keys are named, the key line is one of theirs; a text with
    no such line is kept as it is.
    """
    generator = random.Random('0/f')
    text = '---\nname: a\ndesc: b\nnote: c\n---'
    drawn = [inputs._swallowed(generator, text, ('name',)) for _ in range(_DRAWS)]
    opened = {value.split('\n')[1] for value in drawn}
    assert {'name: "a', "name: 'a", 'name: !t "a', "name: !!str &q 'a"} <= opened
    assert all(re.fullmatch(r'name: (?:[&!]\S* )*["\']a', line) for line in opened)
    assert any(value.split('\n')[3].endswith(('"', "'")) for value in drawn)
    assert any(value.split('\n')[2] in ('- item', '#k: v') for value in drawn)
    assert any(value.split('\n')[2] in ('- item"', "- item'") for value in drawn)
    assert any(re.search('["\']\n#k: v\n', value) for value in drawn)
    assert any(value.count('"') + value.count("'") == 1 for value in drawn)
    assert inputs._swallowed(generator, text, ('created',)) == text


def test_stamps_meet_clocks_formats_backslashes_and_misread_scalars() -> None:
    """A stamp a writer is given is a clock's, one a format renders, one with a backslash, or one a plain scalar misreads.

    A rendered stamp is written at an offset from UTC now and then.
    """
    generator = random.Random('0/n')
    drawn = [inputs.now(generator, ()) for _ in range(_DRAWS)]
    assert set(inputs._STAMPS) <= set(drawn)
    assert any(
        re.fullmatch(r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d[+-](?!0000)\d{4}', stamp)
        for stamp in drawn
    )
    assert any('\\' in stamp for stamp in drawn)
    assert {'null', 'true', '~'} & set(drawn)
    assert any(stamp.startswith(('#', '[', '{', '&', '!', '- ')) for stamp in drawn)


def test_stamped_blocks_meet_each_field_a_writer_of_a_stamp_tells_apart() -> None:
    """A block a writer of a stamp is given holds the fields that writer tells apart.

    Among them a stamp's field with no value, an empty quoted value, a
    comment alone, an anchor over nothing, a value continued below its key
    line and a comment line below it, a key line that ends with a carriage
    return, a block every line of which ends with one, and one whose last
    line is the key line of a stamp, with no closing fence.
    """
    generator = random.Random('0/s')
    drawn = [inputs.stamped(generator, ()) for _ in range(_DRAWS)]
    lines = [line for value in drawn for line in value.split('\n')]
    stamps = [
        line
        for line in lines
        if re.match(r'(?:[&!]\S*\s*)*(?:created|updated)\s*:', line)
    ]
    assert any(re.fullmatch(r'(?:created|updated): ?', line) for line in stamps)
    assert any(line.endswith(": ''") for line in stamps)
    assert any(line.endswith(': # c') for line in stamps)
    assert any(line.endswith(': &a') for line in stamps)
    assert any(line.endswith('\r') and not line.startswith('---') for line in stamps)
    assert any(
        re.search(r'\n(?:created|updated): [^\n]*\n  03:04\n', value) for value in drawn
    )
    assert any(
        re.search(r'\n(?:created|updated):[^\n]*\n  # c\n', value) for value in drawn
    )
    assert any(value.count('\r\n') == value.count('\n') > 2 for value in drawn)
    assert any(
        re.search(r'\n(?:\S+ )?(?:created|updated)\s*:[^\n]*$', value)
        for value in drawn
    )


def test_key_before_a_missing_stamp_is_most_often_the_one_v1_pairs_it_with() -> None:
    """A missing ``created`` goes before ``updated`` most often, and any other key at the end of the block.

    The rest are none, a stamp's key or a key of a block.
    """
    generator = random.Random('0/b')
    created = [inputs.stamp_before(generator, (), 'created') for _ in range(_DRAWS)]
    updated = [inputs.stamp_before(generator, (), 'updated') for _ in range(_DRAWS)]
    assert _DRAWS * 0.6 < created.count('updated') < _DRAWS * 0.9
    assert _DRAWS * 0.7 < updated.count(None) < _DRAWS * 0.95
    assert None in created
    assert {'created', 'name'} <= set(updated)


def test_descriptions_meet_each_form_a_new_block_writes() -> None:
    """A description of a new page is the placeholder, one line, or lines a literal block scalar takes.

    Among the lines are a first line of content after a blank one, one that
    opens with a space and one with a tab, lines that end in white space,
    and lines that hold a character only a double-quoted scalar escapes.
    """
    generator = random.Random('0/d')
    drawn = [inputs.block_desc(generator, ()) for _ in range(_DRAWS)]
    several = [desc for desc in drawn if '\n' in desc]
    firsts = [
        next((line for line in desc.split('\n') if line.strip()), '')
        for desc in several
    ]
    assert '...' in drawn
    assert any(first.startswith(' ') for first in firsts)
    assert any(first.startswith('\t') for first in firsts)
    assert any(not desc.split('\n')[0].strip() for desc in several)
    assert any(re.search(r'[ \t]\n', desc) for desc in several)
    assert any(re.search(r'[\x01\x85\u2028]', desc) for desc in several)


def test_indexes_meet_escaped_rows_delimiters_and_the_unit_separator() -> None:
    """Drawn indexes meet what a reader of an index tells apart.

    A block opens behind a byte order mark and is left open, rows have a
    description or none and a category before a label, a formatter's escapes
    open a row both ways and escape an underscore, a unit separator stands
    around a row and after its colon, a description goes on below a row and
    across blank lines, a heading stands above the rows, and the delimiter
    stands bare, with white space after it, indented, as a thematic break, or
    not at all. A known index takes drawn lines and keeps its own.
    """
    generator = random.Random('0/f')
    drawn = [inputs.index(generator, ()) for _ in range(_DRAWS)]
    reached = (
        r'\A\ufeff+---\n',
        r'\A---\n(?:(?!---).*\n)*(?!---).*\Z',
        r'^\[\[[^\]\n]*\|[^\]\n]*\]\]: \S',
        r'^\[\[[^\]\n]*\|[^\]\n]*\]\]$',
        r'^\[\[[^\]\n]*\|\[cat\] ',
        r'^\\\[\\\[',
        r'^\\\[\[',
        r'\\_',
        r'^\x1f\S|\]\]\x1f|\]\]:\x1f',
        r'^\[\[.*\n[^\n\[#*]\S.*$',
        r'^\[\[.*\n[ \t\x1f\u3000]*\n.*\S',
        r'^# \S',
        r'^\*\*\*$',
        r'^\*\*\*[ \t\x1f\x85]+$',
        r'^ \*\*\*$',
        r'^(?:---|___|\* \* \*)$',
    )
    for pattern in reached:
        assert any(re.search(pattern, value, re.MULTILINE) for value in drawn), pattern
    assert any('***' not in value for value in drawn)
    assert any('\r\n' in value for value in drawn)
    known = ['---\nname: zebra\n---\n\n# Z\n\n[[a|b]]: c\n\n***\n']
    changed = [inputs.index(generator, known) for _ in range(_DRAWS)]
    kept = [value for value in changed if 'zebra' in value]
    assert _DRAWS * 0.3 < len(kept) < _DRAWS * 0.5
    assert all(value != known[0] for value in kept)


def test_repaired_blocks_meet_each_field_a_repair_tells_apart() -> None:
    """A block a repair is given holds the fields the repair tells apart.

    Among them a name it writes again with a tail comment and comment lines
    below it, a description with no value behind node properties, an unset
    title with indented comment lines below it, a title or a category named
    twice in a row, blank lines and a line a byte order mark opens between
    fields, a value a quote goes on with at column 0, and a document that
    ends above the closing fence.
    """
    generator = random.Random('0/r')
    drawn = [inputs.repaired(generator, ()) for _ in range(_DRAWS)]
    assert any('\nname: a # t\n  # c\n' in value for value in drawn)
    assert any('\ndesc: &d !!str # c\n' in value for value in drawn)
    assert any('\ntitle: null # t\n  # c\n    # deeper\n' in value for value in drawn)
    assert any(
        re.search(r'\n((?:title|category):[^\n]*)\n\1\n', value) for value in drawn
    )
    assert any(
        re.search(r'\n\n(?:name|desc|title|category):', value) for value in drawn
    )
    assert any('\n\ufeff' in value for value in drawn)
    assert any('\ndesc: "a\nk: v"' in value for value in drawn)
    assert any(
        re.search(r'\n\.\.\.[^\n]*(?:\n#[^\n]*)*\n[^\n]*$', value) for value in drawn
    )


def test_parts_of_an_index_meet_what_their_readers_and_writers_tell_apart() -> None:
    """Drawn parts of an index meet what the readers and the writers of one tell apart.

    A line is a row, escaped or out of form, a delimiter or a blank line. A
    body opens with rows and goes on with a thematic break, the delimiter or
    prose, and some open with prose; a line below a row opens with a thematic
    break and goes on, which continues the row's description. A description goes on with lines a
    reader would take for a delimiter or a row, escaped or not, with white
    space around them. The rows a writer is given hold a parent link, an
    empty description, one that opens with a line break and one of several
    lines. A delimiter is most often v1's. A page opens with a block or not,
    and the lines of a file are a page's.
    """
    generator = random.Random('0/f')
    lines = [inputs.index_line(generator, ()) for _ in range(_DRAWS)]
    assert not any('\n' in value for value in lines)
    for pattern in (r'^\[\[', r'^\\\[', r'^\[\\\[', r'^\*\*\*', r'^\s*$'):
        assert any(re.search(pattern, value) for value in lines), pattern
    bodies = [inputs.index_body(generator, ()) for _ in range(_DRAWS)]
    assert any(body and body[0].startswith('[[') for body in bodies)
    assert any(body and not body[0].startswith(('[', '\\')) for body in bodies)
    for ending in ('***', '---', '___'):
        assert any(ending in body for body in bodies), ending
    below_rows = [
        below
        for body in bodies
        for row, below in itertools.pairwise(body)
        if row.startswith('[[')
    ]
    thematic = re.compile(r'\*{3,}|-{3,}|_{3,}')
    assert any(
        thematic.match(line) and not thematic.fullmatch(line) for line in below_rows
    )
    descriptions = [inputs.desc(generator, ()) for _ in range(_DRAWS)]
    for pattern in (
        r'\n\s*\*\*\*\s*(?:\n|$)',
        r'\n\s*\[\[',
        r'\n\s*\\\[',
        r'\n[\x1f\u3000 \t]',
    ):
        assert any(re.search(pattern, value) for value in descriptions), pattern
    rows = [
        row['items']
        for value in (inputs.links(generator, ()) for _ in range(_DRAWS))
        for row in value
    ]
    assert any(label == '..' for _, label, _ in rows)
    assert any(desc == '' for _, _, desc in rows)
    assert any(desc.startswith('\n') for _, _, desc in rows)
    assert any('\n' in desc[1:] for _, _, desc in rows)
    delimiters = collections.Counter(
        inputs.delimiter(generator, ()) for _ in range(_DRAWS)
    )
    assert delimiters['***'] > _DRAWS * 0.5
    assert len(delimiters) > 3
    pages = [inputs.page(generator, ()) for _ in range(_DRAWS)]
    assert any(value.startswith('---\n') for value in pages)
    assert any(not value.startswith(('-', '\ufeff', ' ')) for value in pages)
    files = [inputs.file_lines(generator, ()) for _ in range(_DRAWS)]
    assert all(isinstance(value, list) for value in files)


def test_index_is_cut_into_its_lines_body_descriptions_and_rows() -> None:
    """An index is cut into its lines, the lines below its block and heading, its descriptions and its rows.

    A description takes the lines below its row, up to the delimiter, and a
    row is a tuple in its marked form.
    """
    index = '---\nname: a\n---\n\n# A\n\n[[a|b]]: c\nmore\n\n[[d|e]]\n***\n\nuser\n[[f|g]]: h'
    assert inputs.cut_lines(index) == index.split('\n')
    assert inputs.cut_file(index) == [index.split('\n')]
    body = ['[[a|b]]: c', 'more', '', '[[d|e]]', '***', '', 'user', '[[f|g]]: h']
    assert inputs.cut_index_body(index) == [body]
    assert inputs.cut_index_body('prose\n[[a|b]]') == [['prose', '[[a|b]]']]
    assert inputs.cut_descs(index) == ['c\nmore', '']
    assert inputs.cut_links(index) == [
        [
            {'~': 'tuple', 'items': ['a', 'b', 'c\nmore']},
            {'~': 'tuple', 'items': ['d', 'e', '']},
        ]
    ]


def test_markdown_meets_what_the_masks_and_the_scans_tell_apart() -> None:
    """Drawn pages meet what the masks, the first heading and the scans of lint tell apart.

    A fence is of backticks or tildes, three or more long, indented and too
    far indented, with text after it; a code span is of one to three
    backticks and runs across a line; a comment is closed, left open and
    runs across lines; a region is well formed and its directives are out of
    form, a nested start spoils a region and a well-formed one of its
    directive follows, and a page leaves open a start of a directive after
    a later start of another; a list item stands under prose and indented code under an item;
    a tab indents; a wikilink is escaped; a line ends in a hyphen; a control
    character stands in a line; and a heading stands in a fence and out of
    one. A known page takes drawn lines and keeps its own.
    """
    generator = random.Random('0/f')
    drawn = [inputs.markdown(generator, ()) for _ in range(_DRAWS)]
    reached = (
        r'^```$',
        r'^~~~~+$',
        r'^ {1,3}```',
        r'^ {4,}```',
        r'^```[^`\n]',
        r'^``` a`',
        r'(?<!`)`[^`\n]+`(?!`)',
        r'(?<!`)``[^`]',
        r'```x```',
        r'`a\nb`',
        r'<!-- c -->',
        r'<!-- open',
        r'<!-- a\nb -->',
        r'^<!-- start: no-lint -->\n(?:.*\n)*?<!-- end: no-lint -->$',
        r'<!-- start:no-lint -->',
        r'^<!-- start: (\S+) -->\n<!-- end: \1 -->\n<!-- start: \1 -->\n.*\n<!-- end: \1 -->$',
        r'<!-- end: (\S+) -->(?:.*\n)*<!-- start: (?!\1 )\S+ -->\n<!-- start: \1 -->$',
        r'^[a-zA-Z].*\n- item$',
        r'^- item\n(?:\s*\n)?    \S',
        r'^\t',
        r'\\\[\\\[',
        r'\w-$',
        r'-\n(?:and|or|nor) ',
        r'[\x00-\x08\x0b-\x1f\x7f]',
        r'^# Title$',
        r'^(?:```|~~~)$\n(?:(?!```|~~~).*\n)*?# \S',
    )
    for pattern in reached:
        assert any(re.search(pattern, value, re.MULTILINE) for value in drawn), pattern
    assert any('\r\n' in value for value in drawn)
    assert any(value.endswith('\n') for value in drawn)
    assert any(('`' not in value) and ('~~~' not in value) for value in drawn)
    known = ['zebra\n- item\n\n    code']
    changed = [inputs.markdown(generator, known) for _ in range(_DRAWS)]
    kept = [value for value in changed if 'zebra' in value]
    assert _DRAWS * 0.2 < len(kept) < _DRAWS * 0.4
    assert all(value != known[0] for value in kept)


def test_unmasked_text_keeps_the_lines_of_its_masked_one() -> None:
    """The raw text drawn beside a masked one has its lines, some with a code span before them or in place of a blank line, and now and then one fewer."""
    generator = random.Random('0/f')
    masked = 'prose\n- item\n\n- more\n\nend'
    drawn = [inputs.unmasked(generator, (), masked) for _ in range(_DRAWS)]
    lines = masked.split('\n')
    counts = collections.Counter(len(value.split('\n')) for value in drawn)
    assert set(counts) == {len(lines), len(lines) - 1}
    assert counts[len(lines) - 1] < _DRAWS * 0.1
    assert any(value.split('\n')[1].startswith('`') for value in drawn)
    assert any(value.split('\n')[2] in ('```', '`path/to/a`') for value in drawn)
    for value in drawn:
        for raw, line in zip(value.split('\n'), lines, strict=False):
            assert raw.endswith(line) or not line.strip(), (raw, line)


def test_linted_files_meet_what_the_checks_of_one_file_tell_apart() -> None:
    """Drawn files, with the planned text and the format drawn beside each, meet what lint's checks of one file tell apart.

    A file of carriage returns is planned as its text read with newlines,
    so it differs in its line endings alone; a stamp reads in a format of
    dates alone and another does not; a long desc is 500 code points long
    and 501; and each whole block of another shape is drawn.
    """
    generator = random.Random('0/f')
    drawn = []
    for _ in range(_DRAWS * 5):
        text = inputs.linted_file(generator, ())
        planned = inputs.planned_text(generator, (), text)
        format = inputs.lint_format(generator, ())
        drawn.append((text, planned, format))
    endings = [
        planned == text.replace('\r\n', '\n')
        for text, planned, _ in drawn
        if '\r\n' in text
    ]
    assert any(endings)
    read: set[bool] = set()
    for text, _, format in drawn:
        if format != inputs._DATE_FORMAT:
            continue
        for value in re.findall(r'^(?:created|updated): (\d[^\s#]*)$', text, re.M):
            try:
                dt.datetime.strptime(value, format)
            except ValueError:
                read.add(False)
            else:
                read.add(True)
    assert read == {True, False}
    texts = [text for text, _, _ in drawn]
    for length in (500, 501):
        long = rf'^desc: [^\n]{{{length - 1}}}\.$'
        assert any(re.search(long, text, re.M) for text in texts), length
    for block in inputs._LINT_BLOCKS:
        assert any(block in text for text in texts), block


def test_notices_are_of_every_kind_with_the_fields_of_their_kind() -> None:
    """A drawn notice is of a kind the kind list names, with the fields of its kind.

    Every kind is drawn, the resolver's among them. A notice holds every
    field of its event in the event's order, but for an optional one, which
    is now set, now empty, ``None`` or left out, and a reason with v1's
    default, which is now left out.
    """
    generator = random.Random('0/f')
    row = inputs.PARAMETERS['notice']
    known = {'kind': [], 'fields': []}
    drawn = [probe._drawn(generator, row, known, {}) for _ in range(_DRAWS)]
    expected = {*kinds.load()['notices'], 'resolver_notice'}
    assert {case['kind'] for case in drawn} == expected
    held: dict[str, set[str]] = collections.defaultdict(set)
    for case in drawn:
        fields = case['fields']
        assert fields['~'] == 'map'
        names = [name for name, _ in fields['items']]
        stated = [name for name, _ in inputs._NOTICE_FIELDS[case['kind']]]
        assert names == [name for name in stated if name in names]
        for name, value in fields['items']:
            held[name].add('empty' if value == '' else type(value).__name__)
        for name in set(stated) - set(names):
            held[name].add('missing')
    assert held['title'] == {'str', 'empty', 'NoneType', 'missing'}
    assert held['reason'] >= {'str', 'missing'}
    assert held['count'] == {'int'}


def test_settings_files_meet_each_block_each_refusal_and_unknown_keys() -> None:
    """A drawn settings file meets every block, a value of the wrong kind and an unknown key.

    Now and then the file is one the reader refuses; otherwise it is a JSON
    object of up to three blocks, each now and then no object, with keys
    now and then of the wrong kind of value, now and then a key no block
    reads, and now and then a key that names no block. A file of
    ``name_violation`` most often holds a naming block alone.
    """
    generator = random.Random('0/f')
    drawn = [bytes(inputs.settings_file(generator, ())) for _ in range(_DRAWS)]
    read = []
    for data in drawn:
        try:
            read.append(json.loads(data))
        except ValueError:
            continue
    refused = len(drawn) - len(read)
    assert _DRAWS * 0.01 < refused < _DRAWS * 0.06
    files = [value for value in read if isinstance(value, dict)]
    blocks = collections.Counter(key for value in files for key in value)
    assert set(inputs._SETTINGS_EXTRA) & set(blocks)
    known = {'naming', 'timestamp', 'map', 'titles', 'lint', 'exclude', 'links'}
    assert known <= set(blocks)
    assert any(len(value) == 3 for value in files)
    assert any(not isinstance(value.get('map', {}), dict) for value in files)
    leaves = [
        leaf
        for value in files
        for block in value.values()
        if isinstance(block, dict)
        for leaf in block
    ]
    assert set(inputs._SETTINGS_UNKNOWN) & set(leaves)
    wrong = [
        value['titles']['required']
        for value in files
        if isinstance(value.get('titles'), dict) and ('required' in value['titles'])
    ]
    assert any(not isinstance(value, bool) for value in wrong)
    assert any(isinstance(value, bool) for value in wrong)
    externals = [
        value['links'].get('external')
        for value in files
        if isinstance(value.get('links'), dict)
    ]
    climbs = [
        folder
        for external in externals
        if isinstance(external, list)
        for folder in external
        if isinstance(folder, str) and folder.startswith('../' * 10)
    ]
    assert climbs
    naming = [bytes(inputs.naming_file(generator, ())) for _ in range(_DRAWS)]
    alone = [data for data in naming if data.lstrip(b'{\r\n ').startswith(b'"naming"')]
    assert len(alone) > _DRAWS * 0.75


def test_policy_names_are_cut_to_the_subject_of_a_pattern() -> None:
    """A name a naming pattern runs over is no longer than a subject of the pattern.

    A file with no pattern leaves the names whole, among them v1's tests'
    and a long one.
    """
    generator = random.Random('0/f')
    plain = list(b'{"naming": {}}')
    whole = [inputs.policy_names(generator, (), plain) for _ in range(_DRAWS)]
    assert any(len(name) > inputs._SUBJECT_LENGTH for names in whole for name in names)
    assert {'123start', 'caf\xe9'} <= {name for names in whole for name in names}
    nested = list(b'{"naming": {"pattern": "(a*)*b"}}')
    cut = [inputs.policy_names(generator, (), nested) for _ in range(_DRAWS)]
    assert all(len(name) <= inputs._EMPTY_LENGTH for names in cut for name in names)
