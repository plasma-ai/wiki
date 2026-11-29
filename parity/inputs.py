"""Functions for the inputs of the function differential.

The function differential puts one function of two engines to the same
arguments. This module says what each parameter of a function takes
(:data:`PARAMETERS`) and draws it: a :class:`Kind` writes a value from a
grammar of its own, or changes one that a test or a wiki already holds, and
names the pool of a corpus whose every value its parameter is given.

A draw turns on its generator and on the values it is handed to change: the
calls of v1's format tests, which a run records under a fixed clock, and a
sample of the pools of the corpora the run names. So one seed gives one
sequence of cases wherever those calls and those corpora are the same.
"""

from __future__ import annotations

import dataclasses
import random
from collections.abc import Callable, Mapping, Sequence
from typing import Any

__all__ = []

#: the pools of a corpus: the frontmatter block of every Markdown file, and
#: the text of every index
BLOCKS = 'blocks'
INDEXES = 'indexes'
POOLS = (BLOCKS, INDEXES)

# the file an index is
INDEX_NAME = '_index.md'

# texts the page format reads as structure, the empty one among them
_MARKUP = (
    '', '..', '...', '---', '***', '[[', ']]', '|', ':', ': ', '#', '# ', '- ',
    '* ', '>', '\\', '\\[', '\\]', '\\_', '"', "'", '`', '```', '<!--', '-->',
    '{', '}', '[', ']', '&', '!', '%', '@', ',', '?', '~', '=', '.', '/', '_',
    '-', '+', '<', '(', ')', '0', '10',
)  # fmt: skip
# words a page may hold, the keys and the values of its frontmatter among them
_WORDS = (
    'a', 'B', 'page', 'index', 'readme', 'name', 'title', 'desc', 'category',
    'tags', 'created', 'updated', 'null', 'true', 'no', 'Lemma', 'testing',
    'and', 'or', '2026-01-02T03:04:05Z', '1e3',
)  # fmt: skip
# white space as Python reads it, and what only looks like it
_SPACES = (
    ' ', '  ', '\t', '\x1f', '\xa0', '\u1680', '\u2000', '\u202f', '\u205f',
    '\u3000', '\u200b', '\ufeff',
)  # fmt: skip
# the ends of a line: the one the engine splits at, and the others Python's
# `splitlines` knows
_NEWLINE = '\n'
_BREAKS = ('\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\x85', '\u2028', '\u2029')
# text past ASCII: letters whose case, width or normal form is not plain,
# digits, controls and the ends of the planes
_UNICODE = (
    '\xe9', 'e\u0301', '\xdf', '\u0130', '\u0131', '\u03a3', '\u03c2', '\u01c5',
    'n\xb2', '\u0662', '\u5b57', '\u304b\u3099', '\u1100\u1161\u11a8',
    '\U0001d4b3', '\U0001f600', '\x00', '\x07', '\x1b[31m', '\x7f', '\xad',
    '\ud7fb', '\ue000', '\ufffd', '\U0010ffff',
)  # fmt: skip
# the code points no text of a second engine holds: the surrogates
_SURROGATES = range(0xD800, 0xE000)
# the letters a mark may follow: plain ones, ones that hold a mark already,
# ones that a normal form replaces, and the three parts of a Hangul syllable
_BASES = (
    'a', 'e', 'o', 'A', 'N', '\u03b1', '\u0438', '\u304b', '\u05d1', '\u0915',
    '\xe9', '\u1ea1', '\u01d6', '\u212b', '\u2126', '\uf900', '\u0344',
    '\u1100', '\u1161', '\u11a8', '\uac00',
)  # fmt: skip
# ranges of combining marks, of several combining classes each
_MARKS = (
    range(0x0300, 0x0370),
    range(0x0591, 0x05BE),
    range(0x064B, 0x0653),
    range(0x093C, 0x093D),
    range(0x094D, 0x094E),
    range(0x0F71, 0x0F7F),
    range(0x1AB0, 0x1ACF),
    range(0x1DC0, 0x1E00),
    range(0x20D0, 0x20F1),
    range(0x302A, 0x3030),
    range(0x3099, 0x309B),
    range(0xFE20, 0xFE30),
    range(0x1D165, 0x1D16A),
)
# the pieces of a YAML text: its indicators, quoted scalars with their
# escapes, anchors and aliases, tags, directives, block scalars, and the
# characters its reader refuses or reads as a break
_YAML_INDICATORS = (
    '- ', '-', '? ', ': ', ':', ', ', ',', '[', ']', '{', '}', '#', ' #', '|',
    '>', '|-', '>+', '|2', '>-1', "'", '"', '%', '@', '`', '---', '--- ', '...',
    '\n', '\n  ', '\n- ', '\n  - ', '\n? ', '  ', '\t', '\r\n', '\r',
)  # fmt: skip
_YAML_QUOTED = (
    '"a\\"b"', "'it''s'", '"\\x41"', '"\\u00e9"', '"\\U0001F600"', '"\\0"',
    '"\\N"', '"\\_"', '"\\L"', '"\\P"', '"\\e\\a"', '"\\x"', '"\\x4"',
    '"\\uD800"', '"\\U00110000"', '"\\q"', '"a\n  b"', "'a\n\n  b'", '"\\\n b"',
    '"', "'",
)  # fmt: skip
_YAML_NODES = (
    '&a ', '*a', '&a1 ', '*b', '&\xe9 ', '*', '& ', '!!str ', '!!int ', '!!map ',
    '!e!x ', '!e! ', '!<tag:a,2000:b> ', '! ', '!local ', '!e!%C3%A9 ',
    '!<a%00b> ', '!<%E4%B8%AD> ', '!<%41> ', '!<%4> ', '!<%C3> ', '!<> ',
)  # fmt: skip
# tags and %TAG prefixes whose escapes have the form of UTF-8 and spell
# bytes that are none: an overlong form, a surrogate, a code point past the
# last one, and the leads past F4. The prefixes are last.
_YAML_UNDECODABLE = (
    '!<%C0%80> ', '!<%C1%BF> ', '!<%E0%80%80> ', '!<%ED%A0%80> ', '!<%ED%BF%BF> ',
    '!<%F4%90%80%80> ', '!<%F5%80%80%80> ', '!<%F7%BF%BF%BF> ', '!e!%C0%80 ',
    '%TAG !e! tag:%C0%80\n', '%TAG !e! %ED%A0%80\n', '%TAG !f! a%F4%90%80%80\n',
)  # fmt: skip
_YAML_DIRECTIVES = (
    '%YAML 1.1\n', '%YAML 1.2\n', '%YAML 1.3\n', '%YAML 2.0\n', '%YAML 1.1\n%YAML 1.1\n',
    '%TAG !e! tag:e,2000:\n', '%TAG ! !\n', '%TAG !! tag:x:\n', '%FOO bar\n',
    '%TAG !e! a\n%TAG !e! b\n', '%YAML\n', '%TAG !e!\n',
)  # fmt: skip
_YAML_BLOCKS = (
    '|\n  lit\n', '>\n  fold\n  ed\n', '|-\n x', '>2\n   a', '|\n\n  a\n',
    '>+\n a\n\n', '|\n a\n  b\n c', '>\n\ta',
)  # fmt: skip
_YAML_CHARACTERS = (
    '\x00', '\x01', '\x07', '\x1f', '\x7f', '\x85', '\x9f', '\xa0', '\u2028',
    '\u2029', '\ufeff', '\ufffe', '\uffff', '\ud7ff', '\ue000', '\U0001f600',
)  # fmt: skip
# the characters of a long key, one of each width in UTF-8, and the forms a
# key is written in, with KEY where the key goes
_KEY_CHARACTERS = ('a', '\xe9', '\u4e2d', '\U0001f600')
_KEY_FORMS = (
    'KEY: v\n', '- KEY: v\n', '"KEY": v\n', "'KEY': v\n", '{KEY: v}\n',
    '[KEY: v]\n', 'KEY   : v\n', 'name: a\nKEY: x\n', 'k:\n  KEY: v\n',
    '? KEY\n: v\n', 'KEY',
)  # fmt: skip
# libyaml's limit of a simple key, in code points
_KEY_LIMIT = 1024
# how many tokens a drawn text may hold, how many changes a changed one, and
# how many pieces a YAML text
_TOKENS = 12
_CHANGES = 3
_PIECES = 16


@dataclasses.dataclass(frozen=True)
class Kind:
    """What one parameter of a probed function takes.

    Attributes:
        name: The name of the kind in a result file.
        draw: Draws one value. It is handed the generator to draw from, and
            the values the parameter is known to take: those the tests of
            v1 gave it, and a sample of the kind's pool. It may write a
            value from nothing or change one of those.
        pool: The pool of a corpus whose every value the parameter is given
            once, one of :data:`POOLS`; empty for a parameter that takes
            none.
        judged: The input of the registry's refusal entry the parameter is,
            as the judge names it (``regex`` or ``zone``): an engine may
            refuse a value the judge calls outside the supported set. Empty
            for a parameter no engine may refuse.

    """

    name: str
    draw: Callable[[random.Random, Sequence[Any]], Any]
    pool: str = ''
    judged: str = ''


def line(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a text that holds no newline."""
    return _text(generator, known, breaks=False)


def text(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a text of any number of lines."""
    return _text(generator, known, breaks=True)


def marks(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a text of letters that carry combining marks, in any order.

    The marks of one letter are drawn from several scripts and combining
    classes and are not sorted, so a normal form has to order them, and a
    letter that already holds a mark has to take a second one.
    """
    if known and (generator.random() < 0.5):
        return _changed(generator, known, breaks=True)
    parts = []
    for _ in range(generator.randint(1, 4)):
        parts.append(generator.choice(_BASES))
        for _ in range(generator.randint(0, 4)):
            marks = generator.choice(_MARKS)
            parts.append(chr(generator.choice(marks)))
    return ''.join(parts)


def yaml(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a YAML text: a changed one, a long key, or a run of YAML's pieces.

    A changed text also takes one piece. A long key is near the limit of a
    simple key, which libyaml counts in code points, of characters of every
    width in UTF-8, in each form a key is written in.
    """
    drawn = generator.random()
    if known and (drawn < 0.4):
        value = _changed(generator, known, breaks=True)
        at = generator.randint(0, len(value))
        return value[:at] + _piece(generator) + value[at:]
    if drawn < 0.45:
        return _long_key(generator)
    # a directive is read only before the start of a document
    opening = ''
    if generator.random() < 0.2:
        directives = _YAML_DIRECTIVES + _YAML_UNDECODABLE[-3:]
        opening = generator.choice(directives) + '--- '
    count = generator.randint(1, _PIECES)
    return opening + ''.join(_piece(generator) for _ in range(count))


#: a text on one line, a text of several, and a text of combining marks
LINE = Kind(name='line', draw=line)
TEXT = Kind(name='text', draw=text)
MARKS = Kind(name='marks', draw=marks)
#: a frontmatter block, the text of an index, and a YAML text: each also
#: takes every one a corpus holds
BLOCK = Kind(name='block', draw=text, pool=BLOCKS)
INDEX = Kind(name='index', draw=text, pool=INDEXES)
YAML = Kind(name='yaml', draw=yaml, pool=BLOCKS)

#: what each parameter of a function takes, by the name the probe answers
#: for the function under and the name of the parameter
PARAMETERS: Mapping[str, Mapping[str, Kind]] = {
    'format_link': {'target': LINE, 'label': LINE, 'description': TEXT},
    'nfc': {'text': MARKS},
    'yaml_events': {'text': YAML},
}
#: the functions that take no frontmatter block and no index, so that no
#: corpus case is theirs. Any other function with a row is given every value
#: of a pool, through the kind of the parameter that takes it, and a run on
#: corpora fails where it is given none.
UNPOOLED = frozenset({'format_link', 'nfc'})


def held(value: Any) -> bool:
    """Return whether a second engine's text can hold every text of ``value``.

    ``value`` is JSON data. A text with half a surrogate pair is one Python
    holds and an engine whose text is UTF-8 does not.
    """
    if isinstance(value, str):
        return not any(ord(char) in _SURROGATES for char in value)
    if isinstance(value, list):
        return all(held(item) for item in value)
    if isinstance(value, dict):
        return all(held(key) and held(item) for key, item in value.items())
    return True


# ------ helper functions


def _text(generator: random.Random, known: Sequence[Any], *, breaks: bool) -> str:
    """Draw a text: a changed one of ``known``, one token, or a run of tokens."""
    if known and (generator.random() < 0.5):
        return _changed(generator, known, breaks=breaks)
    # one piece of markup alone is what a comparison with it meets
    if generator.random() < 0.1:
        return generator.choice(_MARKUP)
    count = generator.randint(1, _TOKENS)
    return ''.join(_token(generator, breaks=breaks) for _ in range(count))


def _token(generator: random.Random, *, breaks: bool) -> str:
    """Draw one token of a text."""
    drawn = generator.random()
    if drawn < 0.30:
        return generator.choice(_WORDS)
    if drawn < 0.58:
        return generator.choice(_MARKUP)
    if drawn < 0.73:
        return generator.choice(_SPACES)
    if drawn < 0.85:
        return generator.choice(_UNICODE)
    if drawn < 0.88:
        return _char(generator)
    if drawn < 0.91:
        return generator.choice(_BREAKS)
    return _NEWLINE if breaks else ' '


def _piece(generator: random.Random) -> str:
    """Draw one piece of a YAML text, or a token of any text."""
    drawn = generator.random()
    if drawn < 0.30:
        return generator.choice(_YAML_INDICATORS)
    if drawn < 0.42:
        return generator.choice(_YAML_QUOTED)
    if drawn < 0.54:
        return generator.choice(_YAML_NODES)
    if drawn < 0.58:
        return generator.choice(_YAML_UNDECODABLE)
    if drawn < 0.64:
        return generator.choice(_YAML_DIRECTIVES)
    if drawn < 0.70:
        return generator.choice(_YAML_BLOCKS)
    if drawn < 0.76:
        return generator.choice(_YAML_CHARACTERS)
    return _token(generator, breaks=True)


def _long_key(generator: random.Random) -> str:
    """Draw a key of hundreds of code points, most near the limit of a simple key."""
    if generator.random() < 0.5:
        length = generator.randint(_KEY_LIMIT - 8, _KEY_LIMIT + 8)
    else:
        length = generator.randint(250, 1_100)
    widths = generator.sample(_KEY_CHARACTERS, generator.randint(1, 4))
    key = ''.join(generator.choice(widths) for _ in range(length))
    return generator.choice(_KEY_FORMS).replace('KEY', key)


def _char(generator: random.Random) -> str:
    """Draw one code point that is no surrogate."""
    point = generator.randrange(0x110000 - len(_SURROGATES))
    if point >= _SURROGATES.start:
        point += len(_SURROGATES)
    return chr(point)


def _changed(generator: random.Random, known: Sequence[Any], *, breaks: bool) -> str:
    """Draw a text of ``known`` and change it in a few places.

    A value of ``known`` that is no text is drawn as the empty one.
    """
    drawn = generator.choice(known)
    value = drawn if isinstance(drawn, str) else ''
    for _ in range(generator.randint(1, _CHANGES)):
        start = generator.randint(0, len(value))
        end = min(len(value), start + generator.randint(0, 8))
        change = generator.randrange(5)
        if change == 0:
            # cut a run of characters
            value = value[:start] + value[end:]
        elif change == 1:
            # write a run twice
            value = value[:end] + value[start:end] + value[end:]
        elif change == 2:
            # put a token between two characters
            value = value[:start] + _token(generator, breaks=breaks) + value[start:]
        elif change == 3:
            # put a token in the place of a run
            value = value[:start] + _token(generator, breaks=breaks) + value[end:]
        else:
            # end the text with the end of another
            other = generator.choice(known)
            other = other if isinstance(other, str) else ''
            value = value[:start] + other[generator.randint(0, len(other)) :]
    if not breaks:
        value = value.replace(_NEWLINE, ' ')
    return value
