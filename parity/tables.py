"""Functions for the character tables.

The Rust engine reads no interpreter: what Python's ``str`` and ``re`` make
of a code point, it holds as tables. :func:`read` builds every table from
the answers of a side's ``points`` command, :func:`rust` renders them as the
source file the engine compiles, and :func:`expected` as the file the
engine's tests hold its lookups to. :func:`check` holds both committed files
to the interpreter at every code point, so a table can differ from the
oracle's interpreter in neither.
"""

from __future__ import annotations

import dataclasses
import pathlib
from collections.abc import Iterator, Mapping, Sequence

from . import interpreters, points
from .side import Side

__all__ = []

#: what a table holds for a code point: nothing but the code point itself,
#: a text, one code point, a list of code points, or a digit
SET = 'set'
TEXT = 'text'
CHAR = 'char'
CHARS = 'chars'
DIGIT = 'digit'

# the folder of the crate that holds Python's text behavior
_CRATE = pathlib.Path(__file__).parents[1] / 'crates' / 'wiki-pytext'
#: the committed source file that holds the tables for the engine
RUST = _CRATE / 'src' / 'unicode' / 'tables.rs'
#: the committed file the engine's tests hold its lookups to
EXPECTED = _CRATE / 'tests' / 'fixtures' / 'unicode.txt'

# the code points no Rust `char` holds: the surrogates
_SURROGATES = range(0xD800, 0xE000)
# the pairs of properties the engine reads as one: Python holds the second
# of a pair for every code point it holds the first for, and for no other
# but the ones listed
_PAIRS = (
    ('isspace', r'\s', ()),
    ('isdecimal', r'\d', ()),
    ('isdecimal', 'decimal', ()),
    ('isalnum', r'\w', (ord('_'),)),
)
# the Rust type of one entry of a table, by what the table holds
_TYPES = {
    SET: 'RangeInclusive<char>',
    TEXT: '(char, &str)',
    CHAR: '(char, char)',
    CHARS: '(char, &[char])',
    DIGIT: '(char, u8)',
}
# the command that writes both files, as their headers name it
_COMMAND = 'python -m parity tables --write'


@dataclasses.dataclass(frozen=True)
class Table:
    """One character table.

    Attributes:
        name: The name of the table in both files.
        property: The property of :data:`parity.points.PROPERTIES` the table
            holds: every code point the property is true of, or every code
            point it maps with what it maps to.
        holds: What the table holds for a code point, one of :data:`SET`,
            :data:`TEXT`, :data:`CHAR`, :data:`CHARS` and :data:`DIGIT`.
        engine: Whether the engine holds the table. The tests alone read
            one it does not: it states what a library of the engine's
            must answer.

    """

    name: str
    property: str
    holds: str
    engine: bool = True


#: every table, in the order both files list them
TABLES = (
    Table(name='WHITESPACE', property='isspace', holds=SET),
    Table(name='LINE_BREAK', property='line break', holds=SET),
    Table(name='PRINTABLE', property='isprintable', holds=SET),
    Table(name='ALPHA', property='isalpha', holds=SET),
    Table(name='ALNUM', property='isalnum', holds=SET),
    Table(name='DECIMAL', property='isdecimal', holds=SET),
    Table(name='IDENTIFIER_START', property='identifier start', holds=SET),
    Table(name='IDENTIFIER_CONTINUE', property='identifier part', holds=SET),
    Table(name='CASED', property='cased', holds=SET),
    Table(name='CASE_IGNORABLE', property='case ignorable', holds=SET),
    Table(name='LOWER', property='lower', holds=TEXT),
    Table(name='CASEFOLD', property='casefold', holds=TEXT),
    Table(name='DECIMAL_VALUE', property='decimal', holds=DIGIT),
    Table(name='RE_LOWER', property='re lower', holds=CHAR),
    Table(name='RE_UPPER', property='re upper', holds=CHAR),
    Table(name='RE_CASES', property='re cases', holds=CHARS),
    Table(name='NFC', property='NFC', holds=TEXT, engine=False),
)

#: what the tables hold: for each table, by name, the code points it holds,
#: each with what it maps to (nothing, for a set)
Held = Mapping[str, Mapping[int, tuple[int, ...]]]


def read(item: Side) -> dict[str, dict[int, tuple[int, ...]]]:
    """Return what every table holds under the interpreter of ``item``.

    Raises:
        RuntimeError: If the side's ``points`` command fails, or does not
            answer for every code point.
        ValueError: If two properties the engine reads as one differ at a
            code point, if a table holds a surrogate, or if a table maps a
            code point to something its entries cannot hold.

    """
    answers = interpreters.answers(item)
    column = {name: index for index, name in enumerate(points.PROPERTIES)}
    # hold the properties the engine reads as one against each other
    for first, second, beside in _PAIRS:
        for point, held in enumerate(answers):
            expected = _holds(held[column[first]]) or (point in beside)
            if _holds(held[column[second]]) != expected:
                raise ValueError(
                    f'Side {item.name!r}: {first!r} and {second!r} differ at'
                    f' {interpreters.spell(point)}, and the engine reads them'
                    ' as one.'
                )
    # build each table from its property
    result = {}
    for table in TABLES:
        index = column[table.property]
        entries = {
            point: _mapped(table, held[index])
            for point, held in enumerate(answers)
            if _holds(held[index])
        }
        _hold(item, table, entries)
        result[table.name] = entries
    return result


def rust(held: Held, *, unicode: str) -> str:
    """Return the Rust source file that holds the tables of the engine.

    The text is formatted as ``cargo fmt`` leaves it, so the committed file
    is the rendered one byte for byte.

    Args:
        held: What the tables hold, from :func:`read`.
        unicode: The version of the Unicode tables of the interpreter.

    """
    lines = [
        '//! What the interpreter of the oracle makes of every character, as data.',
        '//!',
        f'//! `{_COMMAND}` writes this file from the answers of the',
        '//! interpreter that `parity/oracle.toml` names, whose Unicode tables are',
        f'//! version {unicode}. Never edit it by hand.',
        '',
        'use std::ops::RangeInclusive;',
        '',
        f'pub(super) const VERSION: &str = "{unicode}";',
    ]
    for table in TABLES:
        if not table.engine:
            continue
        lines.append('')
        opening = f'pub(super) const {table.name}: &[{_TYPES[table.holds]}] = &['
        if not held[table.name]:
            lines.append(f'{opening}];')
            continue
        lines.append(opening)
        if table.holds == SET:
            for first, last in _ranges(held[table.name]):
                lines.append(f'    {_char(first)}..={_char(last)},')
        else:
            for point, value in held[table.name].items():
                lines.append(f'    ({_char(point)}, {_value(table, value)}),')
        lines.append('];')
    return '\n'.join(lines) + '\n'


def expected(held: Held, *, unicode: str) -> str:
    """Return the file the engine's tests hold its lookups to.

    A line that opens with ``#`` is a comment, and ``[NAME]`` opens the
    table of that name. A set lists its code points as ranges, one
    ``first..last`` on a line. Every other table lists each code point it
    holds on a line of its own, followed by what the code point maps to.
    Every number is in hexadecimal: a code point, or the digit a code point
    stands for in a table that holds digits.

    Args:
        held: What the tables hold, from :func:`read`.
        unicode: The version of the Unicode tables of the interpreter.

    """
    lines = [
        '# What the interpreter of the oracle makes of every code point, by table.',
        '#',
        f'# `{_COMMAND}` writes this file from the answers of the',
        '# interpreter that `parity/oracle.toml` names, whose Unicode tables are',
        f'# version {unicode}. Never edit it by hand.',
        '#',
        '# A table holds each code point it lists and no other. A set lists its code',
        '# points as ranges. Every other table lists each code point it holds before',
        '# what the code point maps to. Every number is in hexadecimal: a code point,',
        '# or in DECIMAL_VALUE the digit a code point stands for.',
    ]
    for table in TABLES:
        lines.append('')
        lines.append(f'[{table.name}]')
        if table.holds == SET:
            for first, last in _ranges(held[table.name]):
                lines.append(f'{first:04X}..{last:04X}')
        else:
            width = 1 if table.holds == DIGIT else 4
            for point, value in held[table.name].items():
                mapped = ' '.join(f'{code:0{width}X}' for code in value)
                lines.append(f'{point:04X} {mapped}')
    return '\n'.join(lines) + '\n'


def parse(text: str) -> dict[str, dict[int, tuple[int, ...]]]:
    """Return what the tables hold as the text of :func:`expected` states it.

    Raises:
        ValueError: If a line states no entry of the table it stands in, or
            if the text does not hold every table of :data:`TABLES` once, in
            order.

    """
    result = {}
    tables = {table.name: table for table in TABLES}
    table = None
    for number, line in enumerate(text.splitlines(), start=1):
        if (not line) or line.startswith('#'):
            continue
        if line.startswith('['):
            table = tables.get(line[1:-1])
            if (table is None) or (table.name in result) or not line.endswith(']'):
                raise ValueError(f'Line {number} opens no table: {line!r}.')
            result[table.name] = {}
            continue
        try:
            if table is None:
                raise ValueError
            result[table.name].update(_entries(table, line))
        except ValueError:
            raise ValueError(f'Line {number} states no entry: {line!r}.') from None
    if list(result) != list(tables):
        raise ValueError(f'The tables are {list(result)}, not {list(tables)}.')
    return result


def check(
    held: Held,
    *,
    unicode: str,
    rust_path: pathlib.Path,
    expected_path: pathlib.Path,
) -> list[str]:
    """Hold the two committed files to what the tables hold.

    The file the tests read is expanded again to the code points it states,
    and each table is held to the interpreter's answers at every code point.
    Both files must then be the rendered ones byte for byte.

    Args:
        held: What the tables hold, from :func:`read`.
        unicode: The version of the Unicode tables of the interpreter.
        rust_path: The source file of the engine.
        expected_path: The file the engine's tests read.

    Returns:
        One line for each finding; none when the files hold the tables.

    """
    findings = []
    rendered = {rust_path: rust(held, unicode=unicode)}
    rendered[expected_path] = expected(held, unicode=unicode)
    texts = {}
    for path in rendered:
        if not path.is_file():
            findings.append(f'{path.name}: no such file; run `{_COMMAND}`')
            continue
        texts[path] = path.read_text(encoding='utf-8')
    # hold what the file states to the interpreter, code point by code point
    if expected_path in texts:
        try:
            stated = parse(texts[expected_path])
        except ValueError as e:
            findings.append(f'{expected_path.name}: {e}')
        else:
            for table in TABLES:
                differing = _differing(stated[table.name], held[table.name])
                if differing:
                    findings.append(
                        f'{expected_path.name}: {table.name} is not what the'
                        f' interpreter answers at {len(differing)} code points,'
                        f' the first {interpreters.spell(differing[0])}'
                    )
    # hold both files to the rendered ones
    for path, text in texts.items():
        if text != rendered[path]:
            findings.append(
                f'{path.name}: not the file the tables render; run `{_COMMAND}`'
            )
    return findings


def write(
    held: Held,
    *,
    unicode: str,
    rust_path: pathlib.Path,
    expected_path: pathlib.Path,
) -> None:
    """Write the two files from what the tables hold.

    Args:
        held: What the tables hold, from :func:`read`.
        unicode: The version of the Unicode tables of the interpreter.
        rust_path: The source file of the engine.
        expected_path: The file the engine's tests read.

    """
    rendered = {rust_path: rust(held, unicode=unicode)}
    rendered[expected_path] = expected(held, unicode=unicode)
    for path, text in rendered.items():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding='utf-8')


# ------ helper functions


def _holds(value: object) -> bool:
    """Return whether a property that answers ``value`` holds its code point.

    A property that is false of a code point does not hold it, and neither
    does a mapping that leaves it as it is.
    """
    # NOTE: by identity: the digit zero is something a code point maps to
    return (value is not None) and (value is not False)


def _mapped(table: Table, value: object) -> tuple[int, ...]:
    """Return what ``table`` holds for a code point whose property is ``value``."""
    if table.holds == SET:
        return ()
    if isinstance(value, str):
        return tuple(map(ord, value))
    if isinstance(value, int):
        return (value,)
    raise ValueError(f'{table.name}: {table.property!r} answers {value!r}.')


def _hold(item: Side, table: Table, entries: Mapping[int, Sequence[int]]) -> None:
    """Refuse entries that the table's type in the engine cannot hold.

    Raises:
        ValueError: If a surrogate is held or mapped to, if a table of
            single code points maps to none or to several, or if a table of
            digits maps to another number.

    """
    for point, value in entries.items():
        surrogates = [code for code in (point, *value) if code in _SURROGATES]
        if surrogates:
            raise ValueError(
                f'Side {item.name!r}: {table.name} holds the surrogate'
                f' {interpreters.spell(surrogates[0])}, and a Rust char holds none.'
            )
        fits = True
        if table.holds == CHAR:
            fits = len(value) == 1
        elif table.holds == DIGIT:
            fits = (len(value) == 1) and (value[0] in range(10))
        elif table.holds in (TEXT, CHARS):
            fits = len(value) > 0
        if not fits:
            raise ValueError(
                f'Side {item.name!r}: {table.name} maps'
                f' {interpreters.spell(point)} to {list(value)}.'
            )


def _ranges(entries: Mapping[int, object]) -> Iterator[tuple[int, int]]:
    """Yield the code points of ``entries`` as ranges, first and last, in order.

    No two ranges overlap or touch.
    """
    first = last = None
    for point in sorted(entries):
        if (last is not None) and (point == last + 1):
            last = point
            continue
        if (first is not None) and (last is not None):
            yield (first, last)
        first = last = point
    if (first is not None) and (last is not None):
        yield (first, last)


def _char(point: int) -> str:
    r"""Return the Rust literal of the character at ``point``.

    >>> _char(0x1F600)
    "'\\u{1F600}'"
    """
    return f"'\\u{{{point:04X}}}'"


def _value(table: Table, value: Sequence[int]) -> str:
    """Return the Rust literal of what ``table`` maps a code point to."""
    if table.holds == DIGIT:
        return f'{value[0]}'
    if table.holds == CHAR:
        return _char(value[0])
    if table.holds == CHARS:
        return f'&[{", ".join(_char(code) for code in value)}]'
    escaped = ''.join(f'\\u{{{code:04X}}}' for code in value)
    return f'"{escaped}"'


def _entries(table: Table, line: str) -> dict[int, tuple[int, ...]]:
    """Return the entries one line of the table ``table`` states.

    Raises:
        ValueError: If the line states none.

    """
    if table.holds == SET:
        (first, separator, last) = line.partition('..')
        if not separator:
            raise ValueError
        return dict.fromkeys(range(int(first, 16), int(last, 16) + 1), ())
    (point, *value) = line.split(' ')
    if not value:
        raise ValueError
    return {int(point, 16): tuple(int(code, 16) for code in value)}


def _differing(
    stated: Mapping[int, Sequence[int]],
    held: Mapping[int, Sequence[int]],
) -> list[int]:
    """Return the code points two tables do not hold alike, in order."""
    return sorted(
        point
        for point in stated.keys() | held.keys()
        if stated.get(point) != held.get(point)
    )
