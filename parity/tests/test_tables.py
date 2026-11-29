"""Test the ``parity.tables`` module.

The committed tables are held to the oracle's interpreter through the
command a sync runs. What the command reads, renders and refuses is held on
answers written here: a stand-in side prints them, so each case states the
few code points it is about.
"""

from __future__ import annotations

import json
import pathlib
import sys
from collections.abc import Mapping
from typing import Any

import pytest

from parity import __main__ as cli, points, side, tables

from .conftest import _needs_git

__all__ = [
    'test_tables_command_holds_the_committed_tables_to_the_interpreter',
    'test_tables_command_writes_the_committed_tables',
    'test_tables_render_as_the_two_files_and_read_back',
    'test_check_names_the_file_that_is_not_what_the_interpreter_answers',
    'test_answers_no_table_can_hold_are_refused',
    'test_file_that_states_no_tables_is_refused',
]

# what a stand-in side answers for a few code points: a line end, a space, an
# apostrophe, a digit, two letters with their cases, the underscore, a letter
# `re` matches another for, and a letter that normalizes. No two tables hold
# the same, so each is bound to its property
_ANSWERS = {
    0x0A: {'line break': True, 'isspace': True, r'\s': True},
    0x20: {'isspace': True, r'\s': True, 'isprintable': True},
    0x27: {'case ignorable': True},
    0x35: {
        'isdecimal': True,
        r'\d': True,
        'decimal': 5,
        'isalnum': True,
        r'\w': True,
        'identifier part': True,
    },
    0x41: {
        'isalpha': True,
        'isalnum': True,
        r'\w': True,
        'lower': 'a',
        're lower': 'a',
        'cased': True,
    },
    0x42: {
        'isalpha': True,
        'isalnum': True,
        r'\w': True,
        'lower': 'b',
        're lower': 'b',
        'cased': True,
    },
    0x5F: {r'\w': True, 'identifier start': True, 'identifier part': True},
    0x73: {'re upper': 'S', 're cases': '\u017f', 'cased': True},
    0x130: {'lower': 'i\u0307', 're lower': 'i', 'casefold': 'i\u0307'},
    0x1F600: {'isprintable': True},
    0x1F601: {'isprintable': True},
    0x2F800: {'NFC': '\u4e3d'},
}
# the tables those answers make
_HELD = {
    'WHITESPACE': {0x0A: (), 0x20: ()},
    'LINE_BREAK': {0x0A: ()},
    'PRINTABLE': {0x20: (), 0x1F600: (), 0x1F601: ()},
    'ALPHA': {0x41: (), 0x42: ()},
    'ALNUM': {0x35: (), 0x41: (), 0x42: ()},
    'DECIMAL': {0x35: ()},
    'IDENTIFIER_START': {0x5F: ()},
    'IDENTIFIER_CONTINUE': {0x35: (), 0x5F: ()},
    'CASED': {0x41: (), 0x42: (), 0x73: ()},
    'CASE_IGNORABLE': {0x27: ()},
    'LOWER': {0x41: (0x61,), 0x42: (0x62,), 0x130: (0x69, 0x307)},
    'CASEFOLD': {0x130: (0x69, 0x307)},
    'DECIMAL_VALUE': {0x35: (5,)},
    'RE_LOWER': {0x41: (0x61,), 0x42: (0x62,), 0x130: (0x69,)},
    'RE_UPPER': {0x73: (0x53,)},
    'RE_CASES': {0x73: (0x17F,)},
    'NFC': {0x2F800: (0x4E3D,)},
}
# the lines of the engine's source file that state those tables
_RUST = r"""
pub(super) const VERSION: &str = "1.2.3";

pub(super) const WHITESPACE: &[RangeInclusive<char>] = &[
    '\u{000A}'..='\u{000A}',
    '\u{0020}'..='\u{0020}',
];

pub(super) const LINE_BREAK: &[RangeInclusive<char>] = &[
    '\u{000A}'..='\u{000A}',
];

pub(super) const PRINTABLE: &[RangeInclusive<char>] = &[
    '\u{0020}'..='\u{0020}',
    '\u{1F600}'..='\u{1F601}',
];

pub(super) const ALPHA: &[RangeInclusive<char>] = &[
    '\u{0041}'..='\u{0042}',
];

pub(super) const ALNUM: &[RangeInclusive<char>] = &[
    '\u{0035}'..='\u{0035}',
    '\u{0041}'..='\u{0042}',
];

pub(super) const DECIMAL: &[RangeInclusive<char>] = &[
    '\u{0035}'..='\u{0035}',
];

pub(super) const IDENTIFIER_START: &[RangeInclusive<char>] = &[
    '\u{005F}'..='\u{005F}',
];

pub(super) const IDENTIFIER_CONTINUE: &[RangeInclusive<char>] = &[
    '\u{0035}'..='\u{0035}',
    '\u{005F}'..='\u{005F}',
];

pub(super) const CASED: &[RangeInclusive<char>] = &[
    '\u{0041}'..='\u{0042}',
    '\u{0073}'..='\u{0073}',
];

pub(super) const CASE_IGNORABLE: &[RangeInclusive<char>] = &[
    '\u{0027}'..='\u{0027}',
];
"""
_MAPPED = r"""
pub(super) const LOWER: &[(char, &str)] = &[
    ('\u{0041}', "\u{0061}"),
    ('\u{0042}', "\u{0062}"),
    ('\u{0130}', "\u{0069}\u{0307}"),
];

pub(super) const CASEFOLD: &[(char, &str)] = &[
    ('\u{0130}', "\u{0069}\u{0307}"),
];

pub(super) const DECIMAL_VALUE: &[(char, u8)] = &[
    ('\u{0035}', 5),
];

pub(super) const RE_LOWER: &[(char, char)] = &[
    ('\u{0041}', '\u{0061}'),
    ('\u{0042}', '\u{0062}'),
    ('\u{0130}', '\u{0069}'),
];

pub(super) const RE_UPPER: &[(char, char)] = &[
    ('\u{0073}', '\u{0053}'),
];

pub(super) const RE_CASES: &[(char, &[char])] = &[
    ('\u{0073}', &['\u{017F}']),
];
"""
# the same in the file the engine's tests read
_EXPECTED = """
[WHITESPACE]
000A..000A
0020..0020

[LINE_BREAK]
000A..000A

[PRINTABLE]
0020..0020
1F600..1F601

[ALPHA]
0041..0042

[ALNUM]
0035..0035
0041..0042

[DECIMAL]
0035..0035

[IDENTIFIER_START]
005F..005F

[IDENTIFIER_CONTINUE]
0035..0035
005F..005F

[CASED]
0041..0042
0073..0073

[CASE_IGNORABLE]
0027..0027
"""
_LISTED = """
[LOWER]
0041 0061
0042 0062
0130 0069 0307

[CASEFOLD]
0130 0069 0307

[DECIMAL_VALUE]
0035 5

[RE_LOWER]
0041 0061
0042 0062
0130 0069

[RE_UPPER]
0073 0053

[RE_CASES]
0073 017F

[NFC]
2F800 4E3D
"""


@_needs_git
def test_tables_command_holds_the_committed_tables_to_the_interpreter(
    capsys: pytest.CaptureFixture[str],
) -> None:
    """The committed tables are what the oracle's interpreter answers.

    The command asks the interpreter of the oracle side what it makes of
    every code point, and holds the engine's source file and the file its
    tests read to the answers: it exits 0. A sync that moves the oracle to
    an interpreter with other Unicode tables meets exit 1 here until it
    writes the tables again.
    """
    assert cli.main(['tables']) == 0
    printed = capsys.readouterr().out
    held = f"hold the oracle's {len(tables.TABLES)} tables over 1,114,112 code points"
    assert printed.startswith(f'tables.rs and unicode.txt: {held} (Unicode ')


@_needs_git
def test_tables_command_writes_the_committed_tables(
    tmp_path: pathlib.Path,
    capsys: pytest.CaptureFixture[str],
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """``--write`` writes the two committed files, byte for byte.

    The files are written where there were none, folders and all, and the
    check then holds them.
    """
    committed = {'RUST': tables.RUST, 'EXPECTED': tables.EXPECTED}
    for name, path in committed.items():
        monkeypatch.setattr(tables, name, tmp_path / name.lower() / path.name)
    assert cli.main(['tables']) == 1
    assert 'tables.rs: no such file' in capsys.readouterr().out
    # the command as a sync runs it
    assert cli.main(['tables', '--write']) == 0
    assert 'tables.rs and unicode.txt: wrote' in capsys.readouterr().out
    for name, path in committed.items():
        assert getattr(tables, name).read_bytes() == path.read_bytes()
    assert cli.main(['tables']) == 0


def test_tables_render_as_the_two_files_and_read_back(tmp_path: pathlib.Path) -> None:
    """A table is the code points its property holds, in both files.

    A set is the code points a property is true of, as ranges; a mapping is
    the code points a property changes, each with what it changes it to. A
    code point no property holds is in no table, and a table that holds no
    code point is still stated. The file the tests read states what was
    read, so reading it back gives the same tables.
    """
    held = tables.read(_standin(tmp_path, _ANSWERS))
    assert held == _HELD
    # each table is bound to its property, since no two hold the same
    assert len({f'{entries}' for entries in held.values()}) == len(tables.TABLES)
    # the engine's source file, which holds no table the engine does not read
    rust = tables.rust(held, unicode='1.2.3')
    assert rust.startswith('//! What the interpreter of the oracle makes of')
    assert 'whose Unicode tables are\n//! version 1.2.3.' in rust
    assert rust.endswith(_RUST + _MAPPED)
    assert 'NFC' not in rust
    # the file the tests read
    expected = tables.expected(held, unicode='1.2.3')
    assert expected.startswith('# What the interpreter of the oracle makes of')
    assert expected.endswith(_EXPECTED + _LISTED)
    assert tables.parse(expected) == held
    # a table that holds nothing
    empty = tables.read(_standin(tmp_path, {}))
    assert set(map(len, empty.values())) == {0}
    opening = 'pub(super) const LINE_BREAK: &[RangeInclusive<char>] = &['
    assert f'\n{opening}];\n' in tables.rust(empty, unicode='1.2.3')
    listed = tables.expected(empty, unicode='1.2.3')
    assert '\n[LINE_BREAK]\n\n[PRINTABLE]\n' in listed
    assert tables.parse(listed) == empty


@pytest.mark.parametrize(
    argnames=('doctored', 'findings'),
    argvalues=[
        (None, []),
        (
            'engine',
            ['tables.rs: not the file the tables render; run'],
        ),
        (
            'tests',
            [
                'unicode.txt: PRINTABLE is not what the interpreter answers at'
                ' 2 code points, the first U+1F601',
                'unicode.txt: LOWER is not what the interpreter answers at 1'
                ' code points, the first U+0130',
                'unicode.txt: not the file the tables render; run',
            ],
        ),
        (
            'layout',
            ['unicode.txt: not the file the tables render; run'],
        ),
        (
            'entry',
            [
                "unicode.txt: Line 14 states no entry: '0020'.",
                'unicode.txt: not the file the tables render; run',
            ],
        ),
        (
            'missing',
            ['tables.rs: no such file; run'],
        ),
    ],
    ids=['written', 'engine', 'tests', 'layout', 'entry', 'missing'],
)
def test_check_names_the_file_that_is_not_what_the_interpreter_answers(
    tmp_path: pathlib.Path,
    doctored: str,
    findings: list[str],
) -> None:
    """The check holds each file to the answers, and names what differs.

    The files as written hold the tables. A table of the engine's source
    file that states another range fails the check, since the file is no
    more the rendered one. In the file the tests read, a table that
    states other code points is named with the first of them, whatever
    the layout; a file that states the same tables in another layout is
    not the rendered one either; and a line that states no entry is
    named.
    """
    held = tables.read(_standin(tmp_path, _ANSWERS))
    paths = {
        'rust_path': tmp_path / 'tables.rs',
        'expected_path': tmp_path / 'unicode.txt',
    }
    tables.write(held, unicode='1.2.3', **paths)
    changes = {
        'engine': (
            'rust_path',
            "'\\u{1F600}'..='\\u{1F601}'",
            "'\\u{1F600}'..='\\u{1F600}'",
        ),
        'tests': ('expected_path', '1F600..1F601\n', '1F600..1F600\n1F602..1F602\n'),
        'layout': ('expected_path', '1F600..1F601\n', '1F600..1F600\n1F601..1F601\n'),
        'entry': ('expected_path', '0020..0020\n', '0020\n'),
    }
    if doctored == 'missing':
        paths['rust_path'].unlink()
    elif doctored is not None:
        (name, old, new) = changes[doctored]
        text = paths[name].read_text(encoding='utf-8')
        assert old in text
        text = text.replace(old, new, 1)
        if doctored == 'tests':
            text = text.replace('0130 0069 0307\n', '0130 0069\n', 1)
        paths[name].write_text(text, encoding='utf-8')
    found = tables.check(held, unicode='1.2.3', **paths)
    assert len(found) == len(findings)
    for line, finding in zip(found, findings):
        assert line.startswith(finding)


@pytest.mark.parametrize(
    argnames=('answers', 'message'),
    argvalues=[
        (
            {0x20: {'isspace': True}},
            r"'isspace' and '\\s' differ at U+0020, and the engine reads them as one.",
        ),
        (
            {0x41: {r'\w': True}},
            r"'isalnum' and '\\w' differ at U+0041, and the engine reads them as one.",
        ),
        (
            {0x5F: {r'\w': False}},
            r"'isalnum' and '\\w' differ at U+005F, and the engine reads them as one.",
        ),
        (
            {0x30: {'isdecimal': True, r'\d': True}},
            "'isdecimal' and 'decimal' differ at U+0030, and the engine reads"
            ' them as one.',
        ),
        (
            {0xD800: {'isprintable': True}},
            'PRINTABLE holds the surrogate U+D800, and a Rust char holds none.',
        ),
        (
            {0x41: {'lower': '\ud800'}},
            'LOWER holds the surrogate U+D800, and a Rust char holds none.',
        ),
        (
            {0x41: {'re lower': 'ab'}},
            'RE_LOWER maps U+0041 to [97, 98].',
        ),
        (
            {0x41: {'isdecimal': True, r'\d': True, 'decimal': 10}},
            'DECIMAL_VALUE maps U+0041 to [10].',
        ),
    ],
    ids=['space', 'word', 'underscore', 'digit', 'held', 'mapped', 'two', 'ten'],
)
def test_answers_no_table_can_hold_are_refused(
    tmp_path: pathlib.Path,
    answers: Mapping[int, Mapping[str, Any]],
    message: str,
) -> None:
    r"""Answers the engine's tables cannot hold are refused, with the code point.

    The engine reads one table where Python reads one function: for
    ``isspace`` and ``\s``, for ``isdecimal`` and ``\d``, and for
    ``isalnum`` and ``\w`` but for the underscore; and it reads a digit
    for every decimal. An interpreter that answers a pair apart needs two
    tables, so its answers are refused. So are a surrogate in a table,
    which no Rust ``char`` holds, a mapping to two code points where the
    engine holds one, and a digit past nine.
    """
    with pytest.raises(ValueError, match=r"^Side 'standin': ") as refused:
        tables.read(_standin(tmp_path, answers))
    assert f'{refused.value}'.endswith(message)


@pytest.mark.parametrize(
    argnames=('old', 'new', 'message'),
    argvalues=[
        ('[ALPHA]\n', '[ALPHABET]\n', "Line 23 opens no table: '[ALPHABET]'."),
        ('[ALPHA]\n', '[WHITESPACE]\n', "Line 23 opens no table: '[WHITESPACE]'."),
        ('[ALPHA]\n', '', "The tables are ['WHITESPACE', 'LINE_BREAK', 'PRINTABLE',"),
        ('[WHITESPACE]\n', '', "Line 12 states no entry: '000A..000A'."),
        ('0020..0020\n', '0020..002G\n', "Line 14 states no entry: '0020..002G'."),
        ('0035 5\n', '0035\n', "Line 56 states no entry: '0035'."),
    ],
    ids=['unknown', 'twice', 'absent', 'outside', 'number', 'unmapped'],
)
def test_file_that_states_no_tables_is_refused(
    tmp_path: pathlib.Path,
    old: str,
    new: str,
    message: str,
) -> None:
    """A file that does not state every table once, entry by entry, is refused.

    The file names a table the engine does not have, or one twice, or
    leaves one out; or it holds a line outside every table, a number that
    is none, or a code point that maps to nothing.
    """
    held = tables.read(_standin(tmp_path, _ANSWERS))
    text = tables.expected(held, unicode='1.2.3')
    assert old in text
    with pytest.raises(ValueError) as refused:
        tables.parse(text.replace(old, new, 1))
    assert f'{refused.value}'.startswith(message)


# ------ helper functions


def _standin(
    folder: pathlib.Path,
    answers: Mapping[int, Mapping[str, Any]],
) -> side.Side:
    r"""Return a side whose ``points`` command prints ``answers``.

    The side holds no property for any code point but the underscore,
    which ``\w`` matches unless ``answers`` state it, and the code points
    of ``answers``: each states the properties it holds, by name.
    """
    stated = {ord('_'): {r'\w': True}, **answers}
    plain: list[Any] = [None] * len(points.PROPERTIES)
    lines = []
    first = 0
    for point in sorted(stated):
        held = list(plain)
        for name, value in stated[point].items():
            held[points.PROPERTIES.index(name)] = value
        if point > first:
            lines.append(json.dumps([first, point - 1, plain]))
        lines.append(json.dumps([point, point, held]))
        first = point + 1
    lines.append(json.dumps([first, points.LAST, plain]))
    path = folder / 'answers.jsonl'
    path.write_text('\n'.join(lines) + '\n', encoding='utf-8')
    script = 'import sys; sys.stdout.write(open(sys.argv[1]).read())'
    command = (sys.executable, '-c', script, f'{path}')
    return side.Side(name='standin', argv=(), points=command)
