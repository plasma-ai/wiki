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
import datetime as dt
import functools
import importlib
import json
import math
import os
import pathlib
import random
import re
import struct
import unicodedata
import warnings
from collections.abc import Callable, Generator, Iterator, Mapping, Sequence
from typing import Any, Optional

from . import formatmap, judge, tzif

__all__ = []

# NOTE: the parser of ``re`` is a private module of the standard library,
#   which no type checker knows; a draw walks what it reads from a pattern
_constants: Any = importlib.import_module('re._constants')
_parser: Any = importlib.import_module('re._parser')

#: the pools of a corpus: the frontmatter block of every Markdown file, the
#: text of every index, and the text of every page, which a run reads only
#: where it is asked to; the wiki's exclude patterns beside each path of its
#: tree, in runs of :data:`TREE_RUN` paths; the wiki's root on disk beside
#: each folder a walk starts from, which a run snapshots, and writes for the
#: fixture families, where a function walks a tree; and, where a function
#: plans a tree, those roots again beside a copy of each with no index
BLOCKS = 'blocks'
INDEXES = 'indexes'
PAGES = 'pages'
TREES = 'trees'
ROOTS = 'roots'
PLAN_ROOTS = 'plan roots'
POOLS = (BLOCKS, INDEXES, PAGES, TREES, ROOTS, PLAN_ROOTS)
#: the pools whose values are roots on disk, which a run snapshots
ROOT_POOLS = (ROOTS, PLAN_ROOTS)
#: the pools whose values are texts, which a pattern's draws may change
TEXT_POOLS = (BLOCKS, INDEXES, PAGES)
#: how many paths of a tree one value of :data:`TREES` holds
TREE_RUN = 1_000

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
# the characters of a pattern's literals and of the text it runs over: ASCII
# letters, the markup of a page, and letters whose case or class Python reads
# otherwise than a native engine does (the long s, the Kelvin sign, the dotted
# and dotless i, the final sigma, the micro sign, a superscript digit, an
# Arabic digit, the sharp s, a ligature and a character past the BMP)
_SUBJECT = (
    'a', 'a', 'b', 'b', 'c', 'x', 'A', 'B', 'K', 'S', '1', '0', '9', '_', '-',
    ' ', ' ', '\t', '\n', '\n', '.', ',', ':', '#', '|', '[', ']', '[[', ']]',
    '*', '`', '<!--', '-->', '\xe9', '\xb2', '\xdf', '\u017f', '\u212a', '\u0130',
    '\u0131', '\u03c3', '\u03c2', '\u03a3', '\xb5', '\u03bc', '\u0663', '\ufb01',
    '\u1e9e', '\U0001f600', '\xa0', '\u2028', '\r', '\x0b',
)  # fmt: skip
# the escapes of a pattern: the classes, the anchors, and the characters
# named by number or escaped, in a class or outside one, the ends of each range
# of numbers among them
_ESCAPES = (
    r'\d', r'\D', r'\w', r'\W', r'\s', r'\S', r'\b', r'\B', r'\A', r'\Z', r'\z',
    r'\n', r'\t', r'\x41', r'\u00e9', r'\U0001F600', r'\101', r'\0', r'\\', r'\.',
    r'\[', r'\-', r'\ ', r'\u212a', r'\a', r'\f', r'\v', r'\#', r'\377', r'\400',
    r'\uffff', r'\U0010ffff', r'\U00110000',
)  # fmt: skip
# the quantifiers of the item a nested repeat repeats: lazy and greedy, with
# and without bound, each of a round at least
_INNER = ('+', '+?', '{1,}?', '{2,}', '{1,3}', '{1,2}?')
# the quantifiers of the group a nested repeat repeats, most of them without
# an upper bound
_OUTER = ('*', '*?', '{0,}', '{0,}?', '+', '?', '{1,3}')
_CLASS_MEMBERS = (
    r'\d', r'\D', r'\w', r'\W', r'\s', r'\S', r'\n', r'\b', r'\x41', r'\u00e9',
    r'\377', r'\400',
    r'\\', r'\]', r'\-', 'a-c', 'A-Z', '0-9', 'x-\xe9', 'a-\u017f', r'\U00010400-\U0001044f',
    r'\ud800-\udfff', '--', '&&', '~~', '||', '[', '-', '^',
)  # fmt: skip
# what a group of flags may name, inside the set and outside it, and the
# constructs outside the set: among them characters named by a name `re`
# holds or one it does not, in a class or outside one, and ranges with a named
# end, in order and out of it
_INLINE = ('i', 'm', 's', 'x', 'im', '-i', 'i-s', '-m', 's-i', 'a')
# the flags a pattern may set for the whole of it, in a group that opens it,
# as a user most often writes a flag
_GLOBAL = ('i', 'm', 's', 'x', 'im', 'ix', 'ms', 'a')
_OUTSIDE = (
    '(?>a|ab)', 'a*+', 'a++', 'a{2}+', '(a)(?(1)b|c)', '(?a:\\w)', '(a*)*', '(a|)+',
    r'\N{LATIN SMALL LETTER A}', r'\N{PARITY NO SUCH NAME}', r'[\N{EM DASH}--]',
    r'[\N{KELVIN SIGN}-\N{LATIN SMALL LETTER A}]', r'[c-\N{LATIN SMALL LETTER A}]',
    r'[\N{LATIN SMALL LETTER A}-c]', r'[b-\N{PARITY NO SUCH NAME}]',
)  # fmt: skip
# the pieces of a look-behind's body, each of one width, a repeat of no
# round among them
_BEHIND = (
    'a', r'\w', r'\d', '.', '(?:a|b)', 'ab|cd', r'\b', '$', 'a{0}', '(?:ab){0}', r'\w{2}',
    'a{,0}',
)  # fmt: skip
# pieces that break a pattern: an error of `re` is held as an error
_BROKEN = (
    '(?', '(', ')', '[', '\\', '\\q', '{', '{1,', '{2,1}', 'a{4294967295}', '(?P<1>a)',
    '(?<=a+)', '\\8', '*', '(?i', '(?-', '(?i-)', '(?-:a)', '(?P', '(?P>', '\\x4', '\\u12',
    '\\U0011FFFF', '\\400', '[a', '[z-a]', '[\\d-a]', '(?L)', '(?P=zz)', 'a(?i)',
)  # fmt: skip
# the pieces of a replacement: text, references to a group by number and by
# name, the escapes `re` reads in one, and references it rejects
_REFERENCES = (
    'x', '-', ' ', '\xe9', '\\1', '\\2', '\\g<0>', '\\g<1>', '\\g<2>', '\\g<n1>', '\\g<n2>',
    '\\n', '\\t', '\\\\', '\\g<nope>', '\\9', '\\g<1', '\\g<>', '\\q', '\\', '\\01', '\\x41',
)  # fmt: skip
# a stated count of a repeat, and the counts a drawn pattern keeps below:
# a second engine refuses a pattern whose compiled form passes its size limit,
# which no judge can tell from Python's side, and Python itself refuses a
# count of 2**32 - 1 or more
_COUNT = re.compile(r'\{(\d*)(?:,(\d*))?\}')
_COUNTS = range(1_000, 2**32 - 1)
# the separators of the words of a page name
_SEPARATORS = ('', '', '-', '_', ' ', '.')
# what groups nested around one of a second engine's nesting limits open
# with, the levels of the deepest translation among them
_OPENERS = ('(', '(?:', '(?=', '(?!', '(?i:', '(?P<d{level}>')
# what decides how ``repr`` writes a text: both quotes, a backslash, the
# controls it names, and characters it writes by their code points
_QUOTED = (
    "'", '"', '\\', '\t', '\n', '\r', '\x00', '\x7f', '\x85', '\xa0', '\xad', '\u2028',
    '\ufeff', '\U000e0001', '\U0010ffff',
)  # fmt: skip
# the characters a strip is given: white space, the line ends, the byte order
# mark, the characters v1 strips by name, and ones a text holds
_STRIPPED = (
    ' ', '\t', '\n', '\r', '\x0b', '\x1f', '\xa0', '\u3000', '\u200b', '\ufeff',
    '/', '\\', '#', '-', '.', 'a', '\xe9', '\U0001f600',
)  # fmt: skip
# the pieces of a word for the case and the name rules of `str`: letters
# whose case maps to more than one or by what stands around them (the capital,
# small and final sigma among them), characters the sigma rule reads past,
# digits and numbers of several kinds, the marks and joiners a name may hold,
# and characters that are not printable
_WORD = (
    'a', 'B', 'z', '_', '1', ' ', "'", '.', ':', '-', '\xad', '\u0301', '\u0345',
    '\u02b0', '\xaa', '\xb2', '\xbd', '\u0662', '\u2160', '\u2167', '\xdf', '\u1e9e',
    '\u0130', '\u0131', '\u01c5', '\u03a3', '\u03c3', '\u03c2', '\u0391', '\u1f88',
    '\ufb03', '\u0587', '\u5b57', '\u200c', '\u200d', '\x00', '\x7f', '\x85',
    '\u2028', '\ue000', '\U000e0001', '\U0001d4b3', '\U00010400',
)  # fmt: skip
# the margins of a line: spaces and tabs, and white space that is neither
_MARGINS = ('', ' ', '  ', '    ', '\t', ' \t', '\t ', '\xa0', '\x0c', '\u3000')
# the bytes UTF-8 reads otherwise than one byte of text: the start of each
# length of sequence with its continuation bytes, overlong forms, surrogates,
# code points past U+10FFFF, bytes no sequence starts with, sequences cut
# short, and the line ends a read writes as a newline
_UTF8 = (
    b'a', b' ', b'\n', b'\r\n', b'\r', b'\x00', b'\x7f', b'\xc3\xa9', b'\xe2\x82\xac',
    b'\xf0\x9f\x98\x80', b'\xef\xbb\xbf', b'\xc2\x85', b'\xe2\x80\xa8', b'\xc0\x80',
    b'\xc1\xbf', b'\xe0\x80\x80', b'\xe0\x9f\xbf', b'\xf0\x80\x80\x80',
    b'\xf0\x8f\xbf\xbf', b'\xed\xa0\x80', b'\xed\xbf\xbf', b'\xed\x9f\xbf',
    b'\xf4\x8f\xbf\xbf', b'\xf4\x90\x80\x80', b'\xf5\x80\x80\x80', b'\xf8', b'\xfe',
    b'\xff', b'\x80', b'\xbf', b'\xc3', b'\xe2\x82', b'\xf0\x9f', b'\xf0\x9f\x98',
    b'\xed', b'\xe0', b'\xf4',
)  # fmt: skip
# the error numbers an operating system gives, those past its last, and
# numbers no call gives
_ERRNO_LAST = 107
_ERRNO_PAST = range(108, 141)
_ERRNO_ODD = (0, -1, 255, 1_000, 2**31 - 1)
# the sizes of a tab, the one v1 gives most often
_TABSIZES = (4, 4, 4, 0, 1, 2, 3, 8)
# the directives of a timestamp format, those that write a number first, and
# literal text: what a format holds, what `re` takes for syntax, white space
# of each kind, the apostrophe and the letter `strptime` reads as one, digits,
# and letters whose case Python folds in other ways
_STAMP_DIRECTIVES = ('%Y', '%m', '%d', '%H', '%M', '%S', '%z', '%%')
_STAMP_NUMBERS = ('%Y', '%m', '%d', '%H', '%M', '%S')
_STAMP_LITERALS = (
    '-', ':', 'T', 'Z', 'z', ' ', '.', '/', ',', '_', 'at', 'UTC', '0', '5', '9',
    '\t', '  ', ' \t', '\u3000', '\xa0', '\x1c', '\x85', '\u2028', "'", '\u02bc',
    '(', ')', '[', ']', '{', '}', '|', '\\', '^', '$', '*', '+', '?', '#', '\xe9',
    '\xdf', '\u017f', '\u212a', 'k', '\u0130', '\u0131', 'i', '\u03c3', '\u03a3',
    '\u03c2', '\u4e2d',
)  # fmt: skip
# the default formats, and those of the fixtures and the tests
_STAMP_FORMATS = (
    '%Y-%m-%dT%H:%M:%SZ',
    '%Y-%m-%dT%H:%M:%S%z',
    '%Y%m%d at %H.%M.%S (100%%)',
    '%Y',
    '%z',
    '%Y-%m-%d',
    '%d/%m/%Y %H:%M:%S',
    '%H%M%S',
    '%Y%m%d%H%M%S%z',
)
# the spellings of an offset `strptime` reads, colons that do not agree among
# them, by its hours, minutes, seconds and microseconds
_OFFSET_FORMS = (
    '{h}{m}', '{h}:{m}', '{h}{m}{s}', '{h}:{m}:{s}', '{h}{m}:{s}', '{h}:{m}{s}',
    '{h}{m}{s}.{f}', '{h}:{m}:{s}.{f}',
)  # fmt: skip
# the zero of a run of decimal digits of each of some scripts, which `int`
# reads as it reads ASCII ones
_DIGIT_ZEROS = (
    0x660,
    0x6F0,
    0x7C0,
    0x966,
    0x9E6,
    0xE50,
    0xF20,
    0x1040,
    0xFF10,
    0x1D7CE,
)
# the first and the last second Python's `datetime` holds, v1's own instants
# for the check that a format reads back, and the years most zones change
# their offset in
_FIRST_INSTANT = -62_135_596_800
_LAST_INSTANT = 253_402_300_799
_PROBE_INSTANTS = (1_700_950_496, 1_702_462_354)
_CHANGING_YEARS = (1850, 2100)
# the first and the last second `WIKI_FREEZE_TIME` may pin: the UTC years
# 1001 to 9998
_PINNED_FIRST = -30_578_688_000
_PINNED_LAST = 253_370_764_799
# the instants the stamps of a merge's sides are written of: a few hours
# and days apart, so the sides tie now and then
_MERGE_INSTANTS = (
    1_772_960_400, 1_772_960_400, 1_772_962_200, 1_772_964_000, 1_773_046_800,
    1_772_874_000,
)  # fmt: skip
# the seconds of a file's last write a file system holds: from the first
# second before the epoch that 32 bits of seconds hold to the last second
# that 64 bits of nanoseconds hold
_WRITE_FIRST = -2_147_483_648
_WRITE_LAST = 9_223_372_035
# how far a file's last write falls from the instant of its stamp, in
# seconds: at it, within the grace and past it, before it, and an hour or a
# day away, as a change of the clock or a stamp of the date alone puts it
_WRITE_SHIFTS = (0, 0, 1, 30, 59, 60, 61, -1, -60, 3600, -3600, 3660, 86_400, -86_400)
# the fractions of a second of a file's last write, in nanoseconds: none,
# half of one, and those a read to the microsecond rounds down, half to
# even, up and up into the next second
_WRITE_FRACTIONS = (0, 0, 500_000_000, 500, 999_999_499, 999_999_500, 999_999_600)
# instants far past the years `datetime` holds that 64 bits still hold: the
# two ends of a signed 64-bit integer and the halfway marks, past which the C
# library's `gmtime` overflows
_FAR_INSTANTS = (-(2**63), -(2**62), 2**62, 2**63 - 1)
# the numbers a directive of a stamp writes, from the least to the most a
# date in the calendar holds, and numbers past them that `strptime` still
# reads; the years a stamp most often holds
_STAMP_VALUES = {
    '%Y': (1, 9999, (0,)),
    '%m': (1, 12, (0, 13)),
    '%d': (1, 31, (0, 32)),
    '%H': (0, 23, (24,)),
    '%M': (0, 59, (60,)),
    '%S': (0, 59, (60, 61, 62)),
}
_STAMP_YEARS = (1900, 2100)
# the days some months do not have
_LAST_DAYS = (29, 30, 31)
# the white space a stamp's own may be changed to, and what may be put into
# a stamp or after it
_STAMP_SPACES = ('\t', '  ', '\u3000', '\xa0\x1c', '\x85')
_STAMP_INSERTS = ('0', '5', ' ', 'T', ':', '+', '\u0665')
_STAMP_TAILS = ('Z', '0', ' ', 'x', '\n', '+0000')
# the keys of zones: the file that lists those of the IANA database, and keys
# that hold no zone, refer to a file that holds none, or take a form
# `zoneinfo` refuses
_ZONES = pathlib.Path(__file__).with_name('zones.txt')
_ODD_ZONES = (
    '', '.', '..', '/', '/etc/localtime', 'Europe', 'Europe/', 'Europe//Paris',
    './UTC', 'UTC/', 'Europe/../Europe/Paris', '../UTC', '../_/UTC', 'zone.tab',
    'zone1970.tab', 'tzdata.zi', 'iso3166.tab', 'leapseconds', '+VERSION', 'localtime',
    'Nope/Zone', 'UTC\x00', ' UTC', 'utc', 'europe/paris',
)  # fmt: skip
# the bytes of a settings file the reader refuses before it reads a block,
# or reads as no object: a byte order mark, bytes that are not UTF-8, JSON of
# another kind, broken JSON, and each refusal of the strict reader
_SETTINGS_FILES = (
    b'\xef\xbb\xbf{}', b'\xff{}', b'{"naming": "\xc3"}', b'', b'{', b'{} x', b'[]',
    b'1', b'"x"', b'null', b'{"a": NaN}', b'{"a": -Infinity}', b'{"a": 1e400}',
    b'{"a": "\\ud800"}', b'{"a": 1, "a": 2}', b'[' * 128 + b']' * 128,
    b'{"naming": ' + b'[' * 126 + b']' * 126 + b'}', b'{}\r\n', b'{\r"map": {}\r}',
)  # fmt: skip
# what a key of a settings file may hold that the key does not take: JSON of
# every kind, among it values an error prints cut short
_SETTINGS_ODD = (
    None, True, False, 0, 1, -1, -2, 2**70, -(2**70), 10**300, 0.0, -0.0, 1.0, 0.5,
    1e-07, 1e300, '', 'x', '\xe9', '中\U0001f600', '"q"\\', '\x00\x1f\x7f',
    'x' * 79, 'x' * 80, '\xe9' * 30, [], [1], ['a'], [None, [True]], {}, {'a': 1},
    {'\xe9': ['x' * 90]},
)  # fmt: skip
# the keys a block holds that no block reads, and the keys a file holds that
# name no block
_SETTINGS_UNKNOWN = ('foo', 'Validate', 'patterns ', 'timezone', 'strict', '')
_SETTINGS_EXTRA = ('nmaing', 'extra', 'Naming', 'search', '')
# the values of the naming block: its rules, characters, patterns, lengths
# and names, valid and not
_NAMING_RULES = ('ascii', 'alpha', 'alphanum', 'identifier')
_NAMING_ODD_RULES = ('Alpha', 'digit', '', 1, None, ['ascii'])
_NAMING_CHARACTERS = '-_ $.\xe9\t#/*'
_NAMING_PATTERNS = (
    '[a-z]+(_[a-z]+)*', r'\w+', '.*', '', '[', '(?P<a>', 'a{99999999999}',
    'a{' + '9' * 5000 + '}', '(' * 30 + 'a' + ')' * 30, '(' * 1000 + ')' * 1000,
    r'\N{LATIN SMALL LETTER A}+', '(?<=a)b', 'a**', r'(a)\1', '(?i)[A-Z]+', '(a*)*b',
)  # fmt: skip
_NAMING_LENGTHS = (None, 1, 2, 3, 5, 8, 0, -1, True, 1.5, 10**30, '3')
_NAMING_NAMES = ('drafts', '_index', 'a', 'Index', '\xe9', '')
# the values of the timestamp block: formats no draw of a format reaches,
# and keys of zones the system's database holds files of that are no zone
_SETTINGS_FORMATS = (
    '', ' ', '\t\x1c', 'a\nb', '%Y\r', '%Y\x00', '%', '%Y%', '%j', '%%Y', '%Y%Y',
    '%z5', '%z%H', '%z %H', '%m%d', '%d%m', '%Y%m%d%H%M%S', '%H:%M', 'plain',
    '%Y-%m-%dT%H:%M:%SZ', '%Y-%m-%dT%H:%M:%S%z', '%Y-%m-%d', '%%', '%Y %Y',
)  # fmt: skip
# the values of the map block's texts
_MAP_TEXTS = ('', ' ', '  ', '\t', '→ ', '...', '…')
# the patterns of the exclude block that its check refuses, and ones it takes
# with a space at an end, which draw a warning
_EXCLUDE_ODD = (
    '', ' ', '!a', 'a\\b', '[^a]', 'a//b', './a', 'a/..', '/', '//', 'a/', '/a',
    ' a', 'a ', ' ', '\t',
)  # fmt: skip
# the folders of the links block that its check refuses: blank, absolute,
# unlinkable, broken into empty or dot segments, climbing late, and inside the
# wiki's own root
_LINKS_ODD = (
    '', ' ', '/abs', '~/x', 'a\\b', '#x', 'x|y', '[x]', '../\x00x', '../a//b', '../.',
    '../a/../b', '..', '../', '../x/', 'a', 'a/b', '..//x', '../../',
)  # fmt: skip
_LINKS_NAMES = ('x', 'y', 'shared', '\xe9', 'a b')
# how many `..` segments a drawn link folder climbs at most: enough to reach
# the filesystem's root from a folder for temporary files
_LINKS_CLIMB = 14
# the names a naming policy is put to: v1's tests', and ones each rule and
# each structural character refuses
_POLICY_NAMES = (
    '', 'a', 'ab', 'abc', 'abcdef', 'good_name', 'BadName', '123start', 'caf\xe9',
    'spin-lock', 'pri$e', 'drafts', '_index', '.hidden', 'a/b', 'a*b', 'a\\b',
    'a[b', 'a|b', 'a#b', 'a\tb', '\x07', 'Machine Learning', 'x' * 300,
    '\u65e5\u672c', '\u01c5', '\u0661\u0662', '_', '__init__', 'MyPage', 'a.b',
)  # fmt: skip
_POLICY_NAME_COUNT = 6
# the parts of a drawn path: names that a dot splits where pathlib reads a
# suffix and where it does not, names past ASCII in both normal forms, one
# that holds a NUL, and parts that are no name; the separators between them,
# what opens a path and what ends one
_PATH_PARTS = (
    '', '.', '..', '...', 'a', 'b', 'b.md', '_index.md', '.a', 'a.', 'a..', '..a',
    '..md', '.a.b', 'a.tar.gz', '\xe9', 'e\u0301', '\u4e2d', ' ', 'a b', '~', '\\', ':',
    'a\x00b',
)  # fmt: skip
_PATH_SEPARATORS = ('/', '/', '/', '/', '//', '///')
_PATH_ANCHORS = ('', '', '', '/', '/', '//', '///', './', '../')
_ABSOLUTE_ANCHORS = ('/', '/', '/', '//', '///')
_PATH_ENDS = ('', '', '', '/', '//', '/.', '/..')
# how many parts a drawn path holds; how many a very long one holds, and how
# many characters a very long name: past what a path and a name may hold
_PATH_LENGTH = 6
_LONG_PARTS = 400
_LONG_NAME = 300
# the names and the suffixes a path is given in place of its own
_PATH_NAMES = ('x.md', 'a', '', '.', '..', 'a/b', '/', '\xe9', '.md', 'a.', ' ')
_SUFFIXES = ('', '', '', '.md', '.', 'md', '.a.b', '.a/b', '/', '.\xe9', '..', '.md/')
# the names of a drawn tree, no two of which fold to one, so that a file
# system that folds case and normal forms builds the same tree; the same
# names in another case or normal form; names no tree holds; how many
# entries a tree holds, and how many parts a link's target or a path below
# the tree holds after its first
_TREE_NAMES = ('a', 'b', 'c.md', '\xe9', 'D d')
_TREE_RESPELT = ('A', 'B', 'C.MD', '\xc9', 'e\u0301', 'd D')
_TREE_MISSING = ('missing', 'c', 'a.md')
_TREE_ENTRIES = 7
_TARGET_PARTS = 3
_TREE_PATH_PARTS = 5
# the names a user types that name no entry of a tree: blank ones, the root
# by a dot, folders above it, and absolute paths; the name that replaces an
# entry's last part, or goes below it, where the name is to be missing; and
# how many changes a drawn name takes at most
_ENTRY_ODD = ('', ' ', '\t', '.', './', '..', '../', '/', '//', '/usr', '../outside.md')
_ENTRY_MISSING = 'no such entry'
# the names a page's path is made of: words, names a name's normal form,
# case, dots or markup tell apart, and the index's own; the suffixes its
# last name takes, `.md` most often; and how many folders it is below
_PAGE_PATH_NAMES = (
    'notes', 'notes', 'design', 'a b', 'x.y', '_index', 'index', 'null', '- item',
    '[x]', "it's", '#tag', 'v1.2', 'caf\u00e9', 'cafe\u0301', 'A\u030a', '\u00c5',
    '\U0001f600', 'NOTES', '~x', '...a', 'a:b', '"q"',
)  # fmt: skip
_PAGE_SUFFIXES = ('.md', '.md', '.md', '.md', '.md', '.md.md', '.txt', '.MD', '')
_PAGE_FOLDERS = 2
# the path of the page a planner plans for a write of one file; and the line
# of the stamp a page of a corpus is read with in place of its own, its key
# alone, so the write stamps the page
_PAGE_FILE = 'page.md'
_STAMP_LINE = re.compile(r'^updated:[^\n]*', re.MULTILINE)
_STAMP_KEY = 'updated:'
# the lines of a merge conflict, git's markers in their sizes, and lines
# only shaped like one; and the merge driver's hint line, whole, ending a line
# and cut short of its end
_CONFLICT_LINES = (
    '<<<<<<< HEAD', '<<<<<<< HEAD', '=======', '>>>>>>> branch', '>>>>>>> branch',
    '<<<<<<<', '>>>>>>>', '<<<<<<<<<< HEAD', '<<<<<<<\t', '<<<<<<', ' <<<<<<< HEAD',
    '<<<<<<<x', '>>>>>>>> b', '<<<<<<< \r', '`<<<<<<< HEAD`',
    '<!-- redo the merge, and delete this line when resolving -->',
    'name: c <!-- delete this line when resolving -->',
    'delete this line when resolving',
)  # fmt: skip
_ENTRY_CHANGES = 2
# the link texts that name no entry of a tree: blank ones, the root by a dot
# and by a climb, the file system's root, a NUL and a backslash, which no
# folder of the settings may hold, and climbs to the file system's root and
# past it; and the folder no setting names, beside the root and above it
_LINK_ODD = (
    '',
    '.',
    '..',
    '../',
    '/',
    '//',
    'a\x00b',
    '..\\x',
    '../' * 40 + 'x',
)
_LINK_ELSEWHERE = 'elsewhere'
# the links of prose that name no target as a page writes one: a stray
# bracket in the target or after it, a same-page anchor, a blank target, an
# empty display text, a target the table's escape ends, and an unclosed link
# that runs on to the next line; the anchors and the display texts a link
# takes; the white space at either end of a target; and how many links a
# drawn prose holds at most
_LINK_JUNK = (
    '[[[x]]]', '[[a]b]]', '[[x[y]]', '[[#heading]]', '[[#^block|here]]', '[[ ]]',
    '[[|x]]', '[[x|]]', '[[x\\]]', '[[x\\|y]]', '[[unclosed\nnext line]]', '[[a|b|c]]',
)  # fmt: skip
_LINK_ANCHORS = ('#heading', '#^block', '#', '#a#b', '#x|y')
_LINK_DISPLAYS = ('shown', '', 'a b', 'caf\u00e9', '[[x', 'a|b')
_LINK_PADS = (' ', '\t', '  ', ' \t')
_LINKED_LINKS = 8
# the pieces of a drawn glob: its wildcards; classes of fnmatch's form, with
# `!`, a `]` first, ranges in order and reversed, set operators, a `/`, a `[`
# with no `]` and the `[^` form v1 refuses; the characters a drawn class
# holds; names, among them ones `re` reads as syntax, escapes, and parts a
# settings check refuses; and the white space at either end of a glob
_GLOB_WILDCARDS = ('*', '*', '?', '**', '***')
_GLOB_CLASSES = (
    '[ab]', '[!a]', '[a-z]', '[z-a]', '[!]a]', '[]-a]', '[!]-a]', '[.-0]', '[!.-0]',
    '[/-z]', '[a/b]', '[a&&b]', '[a~~b]', '[a||b]', '[a--b]', '[^a]', '[[:alpha:]]',
    '[[a]', '[a[b]', '[x', '[', '[!', '[!]', '[]', '[]]', '[\xe9-\xfc]',
    '[\U0001f600-\U0001f602]', '[\n-\r]', '[a-c-e]', '[--z]', '[!--z]', '[b-a-c]',
    '[z-ab]', '[!z-a]', '[z-a!x]', '[z-a^x]', '[a-]', '[-a]', '[!-]', '[\\]',
    '[a\\-z]', '[b-a!-z]',
)  # fmt: skip
_GLOB_CLASS_CHARACTERS = 'ab!-]^&~|[\\/z.0\xe9\U0001f600\n'
_GLOB_NAMES = (
    'a', 'b', 'x', 'build', 'vendor', 'Foo', '.md', 'a.b', '\xe9', 'e\u0301', '\xdf',
    '\U0001f600', ' ', '{a,b}', 'a+b', '(x)', '$x', '^x', 'a|b', '#x', '\\', '\\*',
    '\\[', '\n', '!x', '.', '..', '',
)  # fmt: skip
_GLOB_ENDS = ('', '', '', '', ' ', '  ', '\t')
# how many segments a drawn glob holds, and how many pieces a segment; how
# many globs a drawn list of exclude patterns holds, and how many paths a
# drawn list of paths
_GLOB_SEGMENTS = 4
_GLOB_PIECES = 4
_GLOB_LIST = 6
_PATH_LIST = 12
# what a wildcard of a glob stands for in a path drawn to match it, and the
# names of the folders a path is drawn below
_GLOB_FILLS = ('', 'a', 'xy', '\xe9', '*', '\n')
_GLOB_FOLDERS = ('a', 'b', 'build', 'x y', '\xe9', 'a\nb', '\U0001f600')
# how many tokens a drawn text may hold, how many changes a changed one, how
# many pieces a YAML text, how deep the groups of a drawn pattern nest and how
# many characters a text a pattern runs over may hold: a pattern runs as Python
# runs it, by backtracking, so a drawn one stays small enough to end at once
_TOKENS = 12
_CHANGES = 3
_PIECES = 16
_DEPTH = 2
_SUBJECT_LENGTH = 12
# how many texts a pattern's verdicts are asked for, and how many words a
# page name holds
_TEXTS = 4
_NAME_WORDS = 3
# the fewest characters a match of a pattern may hold for a walk of it to draw
# one: a walk takes a few rounds past the fewest of each repeat, so it is kept
# from a pattern whose repeats nest to a match too long to draw
_WALK_WIDTH = 1_000
# how many characters a text holds that a pattern with a repeat inside a
# repeat runs over, and one with a repeat of two rounds or more of what can
# match the empty text: Python's engine tries every way to share such a text
# out between the rounds, which takes five to ten times as long for each
# character more where what is repeated can match the empty text. The gateway
# refuses a pattern of the second kind, so its shorter text costs no comparison
_NESTED_LENGTH = 8
_EMPTY_LENGTH = 5
# the keys of a frontmatter block: the ones an engine writes, ones that hold
# a character a pattern reads otherwise than a key does, ones a block spells
# in quotes or not at all, and ones past ASCII
_KEYS = (
    'name', 'title', 'desc', 'category', 'tags', 'created', 'updated', 'k1',
    'a.b', 'a-b', 'a_b', 'a+b', 'k*', 'a|b', '(k)', '[k]', '{k}', 'k?', '^k',
    'k$', 'a\\b', '\\d', '.', 'a b', 'k:', "it's", '"q"', '#k', '&k', '!k', '-',
    '', '\xe9', 'e\u0301', 'cl\xe9', '\u043a\u043b\u044e\u0447', '\u540d\u524d',
    'n\xb2', 'stra\xdfe', '\u0130', '\U0001f600',
)  # fmt: skip
# the parts of a field: the properties before its key, the spellings of the
# key, what follows the key, the value on the key line, and the lines below
_FIELD_PROPERTIES = ('', '', '', '', '&a ', '!t ', '&a !t ', '!!str\t', '&a')
_FIELD_SPELLINGS = ('{key}', '{key}', '"{key}"', "'{key}'")
_FIELD_COLONS = (
    ': ', ': ', ': ', ': ', ':  ', ' : ', ' :\t', ':\t', ':', ':\xa0', '',
)  # fmt: skip
_FIELD_VALUES = (
    '', '', 'v', 'a value', '"q"', "'it''s'", '"open', '|', '>-', '|2 # c', '>+ text',
    '&a !t v', '!t', '# c', 'v # c', '[a, b]', '- x',
)  # fmt: skip
_FIELD_BELOW = (
    '  more\n', '\tx\n', '\n', '   \n', ' \t\n', '- item\n', '-\n', '-x\n',
    '# note\n', '  # note\n', '  - nested\n', 'next: v\n',
)  # fmt: skip
# the characters beside those a pattern names that a scan of it is likeliest
# to read as one of them: the blanks and the line breaks `[ \t]` and `\n`
# leave out, and the space of other scripts
_NEIGHBOURS = ('\t', '\r', '\x0b', '\xa0', '\u3000')
# the flag of `re` each letter of a pattern's flags names
_FLAG_BITS = {'i': re.IGNORECASE, 'm': re.MULTILINE, 's': re.DOTALL, 'x': re.VERBOSE}
# the pieces of a line of a block as the line grammar reads one: what opens
# it, a key at column 0 among them, keys with their colons, quoted scalars
# with a quote or an escape inside them or left open, an escaped quote that
# may end a line, flow brackets and separators, comments, anchors and tags,
# plain words with an apostrophe, blanks and the headers of a block scalar
_LINE_OPENINGS = (
    '', '', '', '', '  ', '\t', '- ', '  - ', '- - ', '? ', '#', '  # ', 'k: ',
    'a.b:', '"k": ', "&a 'k':\t", '!t k-1: ', 'k :',
)  # fmt: skip
_LINE_PIECES = (
    'k: ', 'key:', '"q k": ', "'k': ", 'a.b: ', '&a ', '!t ', '!!str ', '&a !t ',
    '"a"', "'a'", '"a\\"b"', "'it''s'", "'Bob's #1 hit'", '"a # b"', "'a #b'",
    '"open', "'open", '"\\\\"', '"a\\', "''", '""', '"\xe9"', "'\u4e2d'",
    '\\"', 'a\\" # c', '\\"\t', '\\\\"',
    '[', ']', '{', '}', '[a, b]', '{k: v}', ', ', ',', ': ', ':', '- ', '? ',
    ' #', ' # c', '#', '\t# c', '#x', 'a', "rock 'n roll", 'null', '~', 'v',
    '\xe9', '\U0001f600', ' ', '  ', '\t', '\xa0', '\u3000', '|', '>-', '|2',
    '>+',
)  # fmt: skip
# values a key line holds that read as no value, or as one only under a tag,
# and anchors and tags with other blanks between them
_KEY_VALUES = (
    'null', 'null # c', 'Null', '~', '!!str null', '!t null', '&a null', '!!str',
    '!!str ""', "&a ''", '!t  # c', '"" # c', '&a  !t v', '!t\t&a null',
    '&a\u3000!!str x', '&a\xa0!t', '!t &a\t#c',
)  # fmt: skip
# how many pieces a drawn line of a block holds at most, and the indentation
# of a line below a key line
_LINE_LENGTH = 8
_BODY_INDENTS = ('', '  ', '  ', '    ', ' \t')
# the lines that may end a block above its closing fence: ends of a document,
# with a comment after one or text a document end does not take, comments,
# blank lines, a fence and a field
_EPILOGUE = (
    '...', '... # end', '...\t', '... x', '....', '# c', '  # c', '\t#', '#',
    '', ' ', '---', 'a: b',
)  # fmt: skip
# v1's two tuples of the spellings of no value, in the marked form of a tuple
_NULLS = (
    {'~': 'tuple', 'items': ['', "''", '""']},
    {'~': 'tuple', 'items': ['', 'null']},
)
# the depths a walk of flow text starts at, shallow most often
_DEPTHS = (0, 0, 0, 1, 2, 3, 99, 100, 101)
# the quote a line above leaves open, or none
_QUOTES = (None, None, "'", '"')
# how many lines a drawn field runs below its key line at most, and how many
# rounds a walk of a pattern gives a repeat beyond the fewest it takes
_FIELD_LINES = 4
_ROUNDS = 3
# the parts of a frontmatter block as a strict reader composes one. The keys
# are few, so a drawn block names one twice now and then, and some of them a
# resolver reads as no string. `KEY` stands where the key goes in a spelling
# that is not the plain one, `NEW` for an anchor no part before states and
# `OLD` for one a part before states. A key a reader composes is quoted,
# under an anchor or a tag, an alias, a collection, or after a byte order
# mark or a space that is none to YAML. One it rejects is indented, after a
# second byte order mark or a character the parser alone breaks a line at,
# left open, under an anchor stated twice or under a tag that does not
# decode.
_BLOCK_KEYS = (
    'name', 'name', 'title', 'desc', 'category', 'tags', 'sources', 'created',
    'updated', 'a', 'k1', 'a.b', 'note', '\xe9t\xe9', '\u540d\u524d', '<<', '=',
    '~', 'null', 'true', '1', '2026-01-02',
)  # fmt: skip
_BLOCK_SPELLINGS = (
    '"KEY"', "'KEY'", '&NEW KEY', '!!str KEY', '!t KEY', '&NEW !t KEY', '! KEY',
    '!!merge KEY', '*OLD', '*OLD', '\ufeffKEY', '\xa0KEY', '"KEY\\n"', '""',
    '[KEY]', '{KEY: v}',
)  # fmt: skip
_BLOCK_MISSPELLINGS = (
    ' KEY', '  KEY', '\tKEY', '\ufeff\ufeffKEY', '- KEY', 'x\x85KEY',
    'x\u2028KEY', 'x\u2029KEY', '"\\x4KEY"', '"KEY', '!<%C0%80> KEY',
    '&NEW &NEW KEY', '&OLD KEY', '',
)  # fmt: skip
_BLOCK_COLONS = (':', ' : ', ':\t', ':  ', ' :', ': \t')
# the values of a field that leave a block one a strict reader composes:
# plain scalars a resolver gives each tag, quoted ones with their escapes,
# block scalars, values that run over lines, flow and block collections with
# a key named twice inside them, in two mappings of one line among them,
# anchors with aliases that name them, tags
# that state a type or resolve one, and the characters the parser alone
# breaks a line at
_BLOCK_SOUND = (
    'v', 'v', 'a value', 'a value', 'true', 'null', '~', '', '', '', '1e3',
    '0x1F', '2026-01-02', '2026-01-02T03:04:05Z', '<<', '=', "it's", 'a #b',
    'v # c', '# c', 'k:v', 'caf\xe9 \u540d\u524d \U0001f600',
    '"q"', '"a\\"b"', '"\\x41\\u00e9"', '"two\n  lines"', '"a\n\n  b"', "'s'",
    "'it''s'", "'two\n  lines'", '"a # b"',
    '|\n  lit\n  eral', '>\n  fold\n  ed', '|-\n  x\n', '>+\n  x\n\n', '|2\n   x',
    '| # c\n  x', 'plain\n  continued', 'plain\n\n  far',
    '[a, b]', '[a, [b, c]]', '{a: 1, b: 2}', '{a: 1, a: 2}', '[{a: 1, a: 2}]',
    '{a: {b: 1, b: 2}}', '[a,\n  b]', '{a: 1,\n  b: 2}', '[\n  a\n ]',
    '{[a]: b}', '{? a : b, ? a : c}', '{a: 1, a: 2, a: 3}',
    '{{a: 1, a: 2}: {b: 1, b: 2}}', '{x: {a: 1, a: 2}, y: {b: 1, b: 2}}',
    '[{a: 1, a: 2}, {b: 1, b: 2}, [{c: 1, c: 2}]]',
    '\n- a\n- b', '\n  - a\n  - b', '\n- a: 1\n  a: 2', '\n  x: 1\n  y: 2',
    '\n  x: 1\n  x: 2', '\n  x:\n    y: 1\n    y: 2', '\n  ? [a]\n  : b',
    '\n  [a]: b', '\n  x: 1\n  "x": 2\n  y: {z: 1, z: 2}',
    '&NEW v', '&NEW v', '&NEW [x, y]', '&NEW {x: 1}', '&NEW\n  x: 1', '*OLD',
    '*OLD', '[*OLD, *OLD]', '&NEW [*NEW]', '{*OLD : x}', '[&NEW x, *NEW]',
    '&NEW', '&NEW {x: *NEW}',
    '!!str v', '! v', '! "v"', '! "!"', '!t v', '!!int x', '!<tag:a,2000:b> v',
    '!!map {a: 1}', '!!merge v', '!<!> 1', '!', '!!null', '! |\n  12',
    '!<%E4%B8%AD> v', '!<a%00b> v',
    'a\x85b: c', 'a\u2028b: c', 'a\u2029b: c', 'x\ufeffy', 'x\ty', '\ta',
    '[\n a\n]',
)  # fmt: skip
# the values that leave a block one a strict reader rejects: a colon or an
# indicator where none can stand, escapes that do not decode, quotes and
# brackets left open, text after a closed one, lines indented too little or
# by a tab, an alias with no anchor and an anchor stated twice, a tag that
# does not decode or whose handle no directive states, and the characters a
# reader refuses
_BLOCK_FAULTY = (
    'Text with: a colon', '- x', '? x', ': x', '@x', '`x', '%x', '"\\q"',
    '"\\x4"', '"\\uD800"', '"\\U00110000"', '"\\xZZ"', '"\\u12"', '"open',
    "'open", '"a" b', '"a": b', '|\n\ttab', '>\nx', '|0\n x', '|x',
    'plain\n  continued\n  more: text', 'plain\nnot indented', '[a, b', '{a: 1',
    '[a, b]]', '[a, b] x', '\n  x: 1\n y: 2', '\n  - a\n - b', '\n\tx: 1',
    '*nope', '&NEW *NEW', '[&NEW x, &NEW y]', '&OLD v', '&', '* a',
    '!<%C0%80> v', '!<%C0%80> {b: *nope}', '!<%F4%90%80%80> [a]', '!<%C3> v',
    '!e!x v', 'x\x01y', 'x\x7fy', 'x\ufffey', 'a\x0bb', 'a\u2028b',
)  # fmt: skip
# parts of two fields or more that a reader composes and finds something in:
# a key named twice, in two spellings or on one line, an alias for a key, a
# key that is no scalar, a merge key, a node reached twice, and several
# findings on the lines of one part
_BLOCK_GROUPS = (
    'KEY: v\nKEY: w\n', 'KEY: v\n"KEY": w\n', 'KEY: v\nother: x\nKEY: w\n',
    'KEY: v\x85KEY: w\n', 'KEY: v\u2028j: w\nKEY: x\n', '&NEW KEY: v\n*NEW : w\n',
    'x: &NEW KEY\n*NEW : w\n', '&NEW [KEY]: v\n*NEW : w\n',
    'x: &NEW\n  y: 1\n*NEW : w\n', '&NEW KEY: v\nother:\n  - x\n\n*NEW : w\n',
    'KEY: &NEW {x: 1}\n<<: *NEW\n', '<<: {x: 1}\nKEY: v\n', '<<: v\n<<: w\n',
    'KEY: &NEW [x]\nother: *NEW\n', 'KEY: &NEW v\nKEY: *NEW\n', '[KEY]: v\n',
    '{KEY: v}: w\n', '? [KEY]\n: v\n', '? KEY\n? KEY\n',
    'KEY:\n  x: 1\n  x: 2\n  y: {z: 1, z: 2}\nKEY: w\n',
    'KEY: {a: 1, a: 2}\nj: [{b: 1, b: 2}]\nj: {c: 1, c: 2}\n',
    'j:\n  text\nKEY: v\n more\n', '[KEY]: v\n{KEY: w}: x\nKEY: y\nKEY: z\n',
    'KEY: {a: 1, a: 2}\x85j: {b: 1, b: 2}\n', '? {a: 1, a: 2}\n: {b: 1, b: 2}\n',
    '{a: 1, a: 2}: {b: 1, b: 2}\nKEY: v\nKEY: {c: 1, c: 2}\n',
)  # fmt: skip
# parts a reader rejects by what one line is to another: an anchor stated
# twice, on a node whose tag does not decode among them, a second document,
# a bracket or a quote left open above a field, and text above a field
_BLOCK_CLASHES = (
    'KEY: &NEW x\nj: &NEW y\n', 'KEY: v\n...\nKEY: w\n', 'KEY: v\n---\nj: w\n',
    'KEY: &NEW x\nj: &NEW !<%C0%80> y\n', 'KEY: &NEW x\nj: !<%C0%80> &NEW [y]\n',
    'KEY: &NEW x\n&NEW !<%ED%A0%80> j: y\n', 'KEY: !<%C0%80> [*none, &NEW x, &NEW y]\n',
    'KEY: [a\nj: b\n', 'KEY: "a\nj: b\n', 'text\nKEY: v\n', 'KEY:v\nj: w\n',
    'text\n\nmore\nKEY: v\n', '# c\ntext\n  more\nKEY: v\n', '- item\ntext\nKEY: v\n',
    'j: w\ntext\nKEY: v\n', 'j: w\n\ntext\n\n\nmore\n  yet\nKEY: v\n',
)  # fmt: skip
# the lines between two fields a reader reads past, comments and blank lines
# with a byte order mark before some, and the ones it does not: the ends and
# starts of a document, a directive, and lines no key opens
_BLOCK_BETWEEN = (
    '# c\n', '# c\n', '\n', '\n', '  \n', '  # c\n', '#\n', '\ufeff\n',
    '\ufeff# c\n', '\r\n', '  - x\n', '\ufeff\ufeff\n',
)  # fmt: skip
_BLOCK_BREAKS = (
    '...\n', '---\n', '--- # c\n', '- item\n', 'text\n', 'more text\n', '\x0c\n',
    '%YAML 1.1\n', ' text: x\n', '\t\n',
)  # fmt: skip
# bodies that are no block mapping of plain keys: flow collections, scalars,
# sequences, nothing, more than one document, directives, mappings indented
# as a whole or opened by an explicit key, a merge key or a node property,
# text no document opens with, and a bracket left open above lines of white
# space alone, where a finding names the last line that holds content
_BLOCK_ROOTS = (
    '{name: a, desc: b}', '{name: a,\n desc: b}', '{name: a, name: b}',
    '{name: a}\ndesc: b', '[a, b]', '- a\n- b', '- name: a\n  name: b',
    'just a sentence', 'a sentence\nof two lines', 'a sentence\nname: a',
    'a sentence\n\nand more\nname: a\ndesc: b', '# c\ntext\nname: a',
    'name: a\ntext\ndesc: b', 'name: a\n- item\ntext\ndesc: b',
    'name: a\n\n\ntext\n\nmore\ndesc:b\nk: v', 'name:a\ndesc: b',
    '"quoted"', "'quoted'\nname: a", '|\n text', '', '# only a comment',
    '\n\n', '   ', '~', '*a', '&a x', '!!str', '...', '... x', '--- \nname: a',
    '--- name: a', '---\nname: a\n---\nname: b', 'name: a\n...\nname: b',
    'name: a\n...\n', 'name: a\n--- |\n  x', '%YAML 1.1\n---\nname: a',
    '%YAML 1.1\nname: a', '%TAG !e! tag:%C0%80\n--- # doc\nname: a',
    'name: a\n...\n%TAG !e! tag:%C0%80\n--- # d\nb: 2', '%FOO\n---\nname: a',
    '  name: a\n  desc: b', '\tname: a', 'name: a\n desc: b', ' name: a\ndesc: b',
    '? a\n: b\n? c\n: d', '? a\n? b', '<<: {a: 1}\nname: x', '<<: *a\nname: x',
    '&r\nname: a', '!!map\nname: a', '!!set\n? a\n? b', '&r\n*r : x',
    '{', '}', ']', '[', ':', '- ', '? ', '@a', '`a', '%', '! ', 'key', 'a: b: c',
    'name: a\x01\ndesc: b', '\x01', 'name: a\n\x7f', 'a: 1\nb: \ufffe\nc: 2',
    'name: [a,\ndesc: b', 'name: {a: 1\ndesc: b\n', 'name: "a\ndesc: b',
    'name: a\n  \t', 'name: a\n\t', 'name: [a\n   \n \n',
    '\ufeff\ufeffname: a\nname: b', '\ufeff\ufeffname: a\ndesc: [a\n',
    '\ufeff\ufeff# c\nname: &a b\n*a : c\nd:\n  e: 1\n  e: 2',
    '\ufeff\ufeffname: a\ntext\n\nmore\ndesc: b', '\ufeff\ufeffname: &a b\ndesc: &a c',
    'name: [\n   \n \n', 'k: {a: [\n \t\n', '[a,\n  \n\n \n', '%YAML 1.2\n  \n \n',
    'name: a\nj: {\n\xa0\n\n', 'name: a\nj: [[\n \n\t\n \n',
)  # fmt: skip
# the lines that open and close a block: the fence most often, one after a
# byte order mark or two, one with white space around it, none, and lines
# that are none
_BLOCK_OPENINGS = (
    '---', '---', '---', '---', '---', '---', '---', '---', '---', '---',
    '\ufeff---', '--- ', '---\t', ' ---', '\ufeff\ufeff---', '\ufeff ---', '',
    '----', '--- x', '...', '-- -',
)  # fmt: skip
_BLOCK_CLOSINGS = (
    '---', '---', '---', '---', '---', '---', '---', '---', '---', '---',
    '--- ', '---\t\r', '', '...', ' ---', '----', '\ufeff---',
)  # fmt: skip
# lines of white space alone that end a body, where a finding past the end of
# the content names the last line that holds any
_BLOCK_TAILS = ('  \n', '\t\n', ' \t', '   \n \n', '\n\n\n', ' \n\t', '\xa0\n', '\x0c')
# the keys whose values the tool owns, which a repair rewrites whole; the
# lines a quote folds in right below its key line, the comment shaped as a
# key below the line it closes on, and the node properties before it; the
# fields a repair removes, with no value; the stamps a drawn repair writes,
# in the forms a clock and a timestamp format give; and the node properties
# that open what a line holds before its colon
_OWNED = ('name', 'created', 'updated')
_FOLDED = ('- item', '-', '- k: v', '#k: v', 'k:', 'k: v')
_COMMENT_KEY = '#k: v'
_QUOTE_PROPERTIES = ('', '', '', '!t ', '&q ', '!!str &q ')
_UNSET = ('title:', 'title: null', 'category:', 'category: null', 'title: ""')
_STAMPS = (
    '2026-01-02T03:04:05Z', '2026-11-30T12:00:00+01:00', '2026-01-02', '2026-01-02 03:04',
)  # fmt: skip
_PROPERTIES = re.compile(r'^(?:[&!]\S*\s+)+')
# the keys whose values v1 reads, and the values that each reader of a field
# tells apart: double-quoted ones whose escapes decode to controls or to
# text, a carriage return and a NUL among them, plain ones a comment cuts
# on the key line or below it and ones below which a comment line holds a
# ` #`, which cuts nothing, the spellings that unset a field and the
# ones that are text, block scalars with their indicators, one whose body
# opens with a blank line among them, collections in flow and in blocks, and
# values over several lines, a bare key over a quoted body among them
_READ_KEYS = ('name', 'title', 'desc', 'desc', 'category', 'tags', 'created', 'updated')
_READ_VALUES = (
    '"a\\tb"', '"\\f\\x01\\x7f"', '"x\\N\\L\\P"', '"\\0\\e\\a\\b\\v"',
    '"a\\rb\\r\\nc\\0d"', '"a\\u0007\\x1f"', '"\\x41\\u00e9"', '"t\\tt\\t"',
    'v # c', 'a #b', 'a\t# c', 'text # c\n  more', 'one\n  two # c\n  three',
    'a\n  # c\n  b', 'a\n  # c # d', '"a" # c', "'b' # c",
    'null', 'null # c', '~', 'Null', '"null"', "'null'", '!!str null', '', '""',
    '|\n  null', '&a null', '!t',
    '|\n  lit\n  eral\n', '>-\n  fold\n  ed', '|2\n   x\n  y', '>\n  a\n\n  b',
    '| # c\n  x', '>+ text', '|', '|\n\n   x\n  y',
    '[a, b]', '\n  - a\n  - b # c', '{a: 1}', '[a,\n  b]', '\n- x\n- y',
    '"two\n  lines"', "'it''s'", 'plain\n  continued', '\n  "two\n  lines"',
    "\n  'q' # c", '&a v', '!t v',
)  # fmt: skip
# the key line of a block scalar that ends a block with no closing fence, the
# lines between two fields, a comment line with a ` #` in it among them, and
# the marks that open a body
_READ_HEADERS = ('|', '>-', '|2 # c')
_READ_BETWEEN = ('# c', '', '  # c', '# c # d')
_READ_MARKS = '\ufeff\ufeff'

# the keys of the stamps; the values of a stamp's field a writer fills, keeps
# or replaces, with no value, comments alone, node properties over nothing,
# a stamp, a stamp behind properties or before a comment, a value a quote
# leaves open, a block scalar and a collection; the lines below its key line,
# the stamp continued among them; and how many lines below it at most
_STAMP_KEYS = ('created', 'updated')
_STAMP_FIELD_VALUES = (
    '', '', '', "''", '""', '# c', '&a', '&a # c', '!t', '!!str', '&a !t',
    'null', '~', '2026-01-02', '"2026-01-02T03:04:05Z"', "'x' # c", '"a # b"',
    '2026-01-02 # c', '&a 2026-01-02', '!!str 2026-01-02 # c', '"open', '|',
    '>- # c', '[a, b]', '{}',
)  # fmt: skip
_STAMP_FIELD_BELOW = (
    '  03:04\n', '  # c\n', '# c\n', '\n', ' \t\n', '- x\n', '  - x\n', '#k: v\n',
    '  more\n', 'x"\n',
)  # fmt: skip
_STAMP_FIELD_LINES = 3
# the fields of a page whose `updated` value holds what its stamp drops: an
# anchor an earlier field states with the alias of it, which pins the fields
# to the order they are written in, and the quotes and brackets it opens and
# leaves open, which keep a blank line below it as content
_PINNED_FIELDS = ('name: page', 'desc: A page.', 'extra: 1')
_PINNED_ANCHORS = (
    ('created: &when 2025-01-01T00:00:00Z', '*when'), ('title: &t Page', '*t'),
)  # fmt: skip
_PINNED_OPENINGS = ('"2025', "'2025", '[2025', '{a: 1')
# the fields a repair reads in the spellings it tells apart: a name it writes
# again, plain with a tail comment and comment lines below it, a block scalar
# with comment lines inside and at column 0, quoted over lines, behind node
# properties or with no value; a description it fills or keeps, with no
# value, empty quotes, null, node properties over nothing, comments alone, an
# empty block scalar, or a value; and a title or a category it removes or
# keeps, unset with comments after it, quoted, a block scalar or text; and
# values a quote or a bracket goes on with at column 0, over a line shaped as
# a key, and keys outside the line grammar's spelling
_REPAIR_FIELDS = (
    'name: a # t\n  # c\n  more', 'name: |\n  x\n  # in\n# out', 'name: >-\n  x\n\n  y',
    'name: "a\n  b" # t', "name: &n !t 'a' # c", 'name:', 'name: # c\n  # d', 'name: a',
    'desc:', "desc: ''", 'desc: ""', 'desc: null', 'desc: ~', 'desc: # c\n  # d', 'desc: &d',
    'desc: !t', 'desc: &d !!str # c', 'desc: |', 'desc: |\n  x', 'desc: text', 'desc: |+\n  x\n\n',
    'title:', 'title: null', 'title: null # t\n  # c\n    # deeper', "title: ''", "title: 'null'",
    'title: |', 'title: x', 'title: !!str null', 'title: &t', 'title: |\n  null',
    'category:', 'category: null # t', 'category:\n# c', 'category: ~', 'category: "null"',
    'category: >', 'category: x', 'category: null\n  null', 'desc: "a\nk: v"',
    'tags: [a,\nk: v]', "k: 'a\nname: b'", '"quoted key": v', 'a b: v',
)  # fmt: skip
# the lines a repair's block takes between its fields: blank ones, white space
# alone, and byte order marks that open a line, three of which leave the
# strict reader a mark that opens the body once the repair strips one, where
# the first line of the body holds them
_REPAIR_BETWEEN = ('', '', '  ', '\t', '\ufeff# c', '\ufeff', '\ufeff\ufeff\ufeff')
# what a timestamp format may hold with a backslash, which a writer writes
# as it stands, and the offsets from UTC, in minutes, a rendered stamp takes
_BACKSLASHED = ('\\', '\\n', '\\x41', 'C:\\t', '\\\\', '\\"', "\\'")
_RENDER_OFFSETS = (0, 0, 0, 60, -300, 330, 345, -570, 840, -720)
# what opens and ends a line of a description of several lines, what a line
# holds, and the characters that leave one a double-quoted scalar; how many
# lines such a description holds at most
_DESC_MARGINS = ('', '', '', ' ', '  ', '\t', ' \t', '\u3000', '\xa0')
_DESC_ENDS = ('', '', '', ' ', '\t', '  ', '\u3000', '\xa0')
_DESC_PIECES = (
    'a line', 'more text', '', '', '- item', '# c', '---', '...', 'key: v', '"q"',
    "it's", '|', '\\x41', 'caf\xe9 \u540d\u524d', '[[a|b]]',
)  # fmt: skip
_DESC_CONTROLS = ('\x01', '\r', '\x85', '\u2028', '\x7f', '\x1c', '\ufffe')
_DESC_LINES_DRAWN = 5
# how many parts a drawn block holds at most, how many levels a drawn nest
# opens, either side of the deepest v1 reads below the root and below one
# level more, how many of them a nest by indentation opens above the rest,
# where a nest of two halves often splits, so that what opens the second
# half is the collection at the bound or next to it, and the byte order
# marks that now and then open a body whose levels open at column 0: one,
# and two for the body of a block, whose reader cuts one from each line
_BLOCK_PARTS = 8
_BLOCK_DEPTHS = (99, 100, 100, 101, 101, 102, 102, 130)
_BLOCK_INDENTED = (3, 30, 120)
_BLOCK_SPLITS = (99, 100, 100, 101)
_BLOCK_MARKS = ('', '\ufeff', '\ufeff\ufeff')
# the characters a walk of a pattern draws where the pattern takes any of a
# class: ones of each class `re` names, and the ones a page is marked up with
_WALKED = (
    'a', 'b', 'Z', 'k', '0', '7', '_', '-', ' ', ' ', '\t', '.', ':', '#', '|', '[',
    ']', '`', '~', '<', '>', '!', '&', '"', "'", '\\', '*', '+', '\xe9', '\xb2',
    '\u0663', '\u3000', '\u5b57', '\U0001f600',
)  # fmt: skip
# how many pieces a word, lines a text with margins and pieces drawn bytes
# hold, and the last position a slice is given
_WORD_PIECES = 6
_MARGIN_LINES = 6
_BYTE_PIECES = 12
# bytes that are no TZif data, or the start of a header and no more; where the
# six counts of a TZif header start; and counts a header is given: small ones,
# and those either side of what a signed 32-bit number holds
_NO_ZONE_DATA = (
    b'',
    b'T',
    b'TZ',
    b'TZi',
    b'TZif',
    b'TZif2',
    b'TZif\0',
    b'Not a zone.\n',
)
_ZONE_COUNTS = 20
_ZONE_COUNT_VALUES = (0, 1, 2, 3, 6, 255, 256, 2**31 - 1, 2**31, 2**32 - 1)
_POSITION = 16
# doubles whose text is a boundary of a form: zeros, the smallest and largest
# subnormal and normal, the infinities and a NaN, where `repr` turns to an
# exponent, 2**53 and past, ties of one decimal, and the edges of a tier of a
# word count
_DOUBLES = (
    0.0, -0.0, 5e-324, 2.225073858507201e-308, 2.2250738585072014e-308,
    1.7976931348623157e308, math.inf, -math.inf, math.nan, 1e16, 1e15,
    9999999999999998.0, 1e17, 1e-4, 1e-5, 0.0001, 0.00009999999999999999, 0.1,
    0.25, 0.05, 0.15, 1.05, 1.25, 2.5, 999.95, 999.9499999999999, 9.995,
    2.0**53, 2.0**53 + 2, 2.0**63, 2.0**64, 123456789012345680.0, 1e22, 1e23,
    5e-324 * 3, 1.5, 0.3, 2.0 / 3,
)  # fmt: skip
# the sizes of the tiers of a word count, and the counts at their edges:
# each size, one either side of it, the counts whose quotient rounds to 1,000
# and those just below them, 2**53 and the last count of 64 bits
_TIER_SIZES = (1_000, 1_000_000, 1_000_000_000, 1_000_000_000_000)
_LAST_COUNT = 2**64 - 1
# the pieces of a JSON text a value is built from: literals, numbers of every
# form (past a double's range and Python's digit limit among them), and
# strings with every escape, brackets, characters past ASCII and the halves of
# a surrogate pair, the pairs at both ends of the range among them
_JSON_LITERALS = ('null', 'true', 'false')
_JSON_NUMBERS = (
    '0', '-0', '1', '-1', '42', '1.5', '-0.0', '0.1', '1e5', '1E5', '1e+5', '1e-5',
    '2.5e-3', '1.0', '9007199254740993', '-9223372036854775809',
    '18446744073709551616', '1e308', '1.7976931348623157e308',
    '1.7976931348623158e308', '1e309', '1e400', '-1e400', '5e-324', '1e-400',
    '123456789012345678901234567890', '0.30000000000000004', '1e16', '1e22',
)  # fmt: skip
# the opening of a JSON escape of one code unit, which four hex digits follow
_U = '\\u'
_JSON_STRINGS = (
    '""', '"a"', '"k"', '"name"', '"a b"', '"[["', '"]]"', '"{"', '"}"', '"[{"',
    r'"\""', r'"\\"', r'"\/"', r'"\b\f\n\r\t"', f'"{_U}0041"', f'"{_U}00e9"',
    f'"{_U}0000"', f'"{_U}001f"', f'"{_U}007f"', f'"{_U}2028"', f'"{_U}FFFF"',
    f'"{_U}d83d{_U}de00"', f'"{_U}D83D{_U}DE00"', f'"{_U}d800{_U}dc00"',
    f'"{_U}dbff{_U}dfff"', f'"{_U}4e2d"', r'"\x41"',
    f'"{_U}12"', f'"{_U}12G4"', r'"\\["', r'"\"["', '"\xe9"', '"\U0001f600"',
    '"\U00004e2d"', '"\x7f"', '"\U00002028"', '"\'"',
)  # fmt: skip
# strings that hold a lone surrogate: each half alone, a high one before a
# character that is no low one, and a low one before a high one
_JSON_LONE = (
    f'"{_U}d800"', f'"{_U}dc00"', f'"{_U}dbff"', f'"{_U}d800{_U}0041"',
    f'"a{_U}dfffb"', f'"{_U}de00{_U}d83d"', f'"{_U}d800{_U}d800"',
    f'"{_U}d800{_U}zzzz"',
)  # fmt: skip
# what breaks a JSON text, or a strict reader refuses: tokens out of place,
# the constants, a control character, an escape outside a string, a byte
# order mark, a space JSON does not hold, and a number past a double's range
_JSON_FAULTS = (
    ',', ':', '[', ']', '{', '}', '"', '\\', 'x', '-', '.', 'e', '+', '0', '01',
    '1.', '.5', '--1', 'NaN', 'Infinity', '-Infinity', 'nan', 'Inf', 'nul', 'tru',
    '\x01', '\x1f', '\U0000feff', f'{_U}0041', '1e400', '//', '[]', '{}', '\xa0',
    ',]', ',}',
)  # fmt: skip
# the white space between the tokens of a JSON text, the reader's four
_JSON_SPACES = ('', '', '', ' ', '\n', '\t', '\r', '  ', '\n  ')
# the keys an object draws, few so that a key is often named twice, the
# same key escaped among them
_JSON_KEYS = ('"a"', '"b"', '"k"', f'"{_U}0061"', '"\xe9"', '""', '"[["')
# the levels of nesting either side of the strict reader's limit, and how
# deep and how wide a drawn value is
_JSON_LEVELS = (126, 127, 128, 129, 200)
_JSON_DEPTH = 4
_JSON_WIDTH = 4
# the indents a writer is given: none, v1's, and others
_JSON_INDENTS = (None, None, 2, 2, 0, 4)
# the lines a diff draws its sequences from, few so that a line repeats: lines
# that differ in white space alone, empty and blank lines, and lines a page
# holds; and the white space a line is changed by
_DIFF_LINES = (
    '', ' ', '\t', 'a', 'a ', ' a', '\ta', 'a\t', 'a\xa0', 'a b', 'a  b', 'b',
    '---', '***', '- item', '-  item', '# Title', 'name: a', 'name:  a',
)  # fmt: skip
_DIFF_SPACES = (' ', ' ', '\t', '\xa0', '\u3000', '\r')
# how many lines a short sequence holds at most; the lengths of a long one,
# from below the length from which a matcher leaves out a line that fills
# more than one percent of the second sequence to past where that limit has
# risen twice; and the lengths at the edges, where the rule starts and where
# the limit first rises
_DIFF_SHORT = 24
_DIFF_LONG = (150, 420)
_DIFF_EDGES = (199, 200, 201, 299, 300, 301)
# how many edits a changed copy of a sequence takes at most, and how many
# lines one edit puts in, takes out or moves
_DIFF_EDITS = 4
_DIFF_RUN = 8
# the words the loader resolves a value to a boolean or a null by, in each
# case it reads and in some it does not, a tilde, and words near them
_SCALAR_WORDS = (
    'yes', 'Yes', 'YES', 'yEs', 'y', 'Y', 'no', 'No', 'NO', 'nO', 'n', 'N', 'true',
    'True', 'TRUE', 'tRUE', 'false', 'False', 'FALSE', 'fALSE', 'on', 'On', 'ON', 'oN',
    'off', 'Off', 'OFF', 'oFf', '', '~', '~~', 'null', 'Null', 'NULL', 'nULL', 'nul',
    'nil', 'None',
)  # fmt: skip
# the keys the loader resolves to tags of its own, and texts near them
_SCALAR_KEYS = ('<<', '=', '!', '&', '*', '<', '<<<', '==', '!!', '&a', '*a', '<<=')
# the infinities and the NaNs of a float, in each case it reads and in some it
# does not
_SCALAR_SPECIALS = (
    '.inf', '.Inf', '.INF', '.iNF', '.inF', '.nan', '.NaN', '.NAN', '.nAn', 'inf',
    'nan', '.infinity',
)  # fmt: skip
# the signs of a number, two the loader does not read among them, and the
# exponents of a float
_SCALAR_SIGNS = ('', '', '', '-', '+', '--', '+-')
_SCALAR_EXPONENTS = ('', '', 'e+5', 'E-12', 'e5', 'e+', 'E+0_1', 'e+999')
# the lengths of a run of decimal digits, either side of the most Python's
# `int` reads (4,300) and far from it; and the places of a sexagesimal float,
# either side of the first power of 60 that is no double (174 colons) and far
# past it
_SCALAR_DIGITS = (640, 641, 4_299, 4_300, 4_301, 4_302, 5_000)
_SCALAR_PLACES = (172, 173, 174, 175, 200, 400)
# the parts of a timestamp: dates no calendar has and days at the end of a
# month, in leap years and in century years; times no clock shows; and offsets
# either side of a day
_SCALAR_YEARS = (
    '0000', '0001', '1900', '2000', '2001', '2023', '2024', '2100', '2400', '9999',
    '999', '10000',
)  # fmt: skip
_SCALAR_MONTHS = (
    '01',
    '02',
    '02',
    '02',
    '04',
    '09',
    '11',
    '12',
    '13',
    '00',
    '1',
    '9',
    '99',
)
_SCALAR_DAYS = (
    '01',
    '15',
    '28',
    '29',
    '29',
    '29',
    '30',
    '31',
    '32',
    '00',
    '1',
    '9',
    '99',
)
_SCALAR_GAPS = ('T', 't', ' ', ' ', '  ', '\t', ' \t ', '', 'x')
_SCALAR_HOURS = ('00', '0', '9', '12', '23', '23', '24', '25', '99')
_SCALAR_MINUTES = ('00', '30', '59', '59', '60', '61', '99', '5')
_SCALAR_ZONES = (
    'Z', 'z', '+00', '-5', '+5:30', '-05:00', '+23:59', '-23:59', '+24', '-24:00',
    '+23:60', '+99:99', '+12:5', '+123', '-1:00', '+0:99',
)  # fmt: skip
# what a value holds at either end or inside: white space and line breaks,
# the characters that read as structure, a comment, an indicator or a quote,
# the controls and noncharacters no stream carries plain, and digits and
# letters past ASCII
_SCALAR_ODD = (
    '\n', '\n\n', ' ', '\t', '\r', '\x0b', '\x85', '\xa0', '\u3000', '\x1c', '_', ':',
    '.', '-', '+', '#', ' #', ': ', '- ', '? ', ',', '[', '{', '|', '>', "'", '"',
    "''", '%', '@', '`', '!', '&', '*', '\\', '\x00', '\x07', '\x1b', '\x7f', '\x9f',
    '\u2028', '\ufeff', '\ufffe', '\uffff', '\u0661', '\uff11', '\xe9',
    '\U0001f600',
)  # fmt: skip
# the escapes of a double-quoted scalar: each letter, code points in
# hexadecimal (one past U+10FFFF and a surrogate among them), and escapes it
# does not hold or that are cut short
_SCALAR_ESCAPES = (
    '\\0', '\\a', '\\b', '\\t', '\\\t', '\\n', '\\v', '\\f', '\\r', '\\e', '\\ ',
    '\\"', '\\/', '\\\\', '\\N', '\\_', '\\L', '\\P', '\\x41', '\\xe9', '\\u00e9',
    '\\u2028', '\\uD800', '\\U0001F600', '\\U00110000', '\\U0000DFFF', '\\q',
    '\\x4', '\\u12', '\\\n', '\\',
)  # fmt: skip
# the values a run puts to the resolver most often: a line break alone, which
# the null pattern takes and which opens with no character the resolver
# selects a pattern by, the null words before a line break, and nothing
_SCALAR_FIXED = ('\n', '~\n', 'null\n', '')
# the digits of the bases of a number
_DECIMALS = '0123456789'
_HEXADECIMALS = '0123456789abcdefABCDEF'
# the characters a drawn value is made of, and how many a short one holds
_SCALAR_ALPHABET = '0123456789_:.-+eExXbBoOinfINFaAnNyYsStTrRuUlL~<=!&* \t\nZz'
_SCALAR_LENGTH = 12
# the parts of a file a frontmatter block opens: the lines that open a block,
# past byte order marks and white space, the lines that close one, and what
# only looks like either; an empty closing line stands for none, a block left
# open
_FENCE_OPENINGS = (
    '---', '---', '---', '---', '\ufeff---', '\ufeff\ufeff---', ' ---', '--- ',
    '\x1f---\x85', '----', '-- -', '\ufeff ---',
)  # fmt: skip
_FENCE_CLOSINGS = (
    '---', '---', '---', '---', '---  ', '---\t', '---\x1f', '---\u3000', ' ---',
    '\t---', '--- #', '...', '',
)  # fmt: skip
# the parts of an index: its heading and what only looks like one; the
# targets and labels of a row, a category before a label among them, and what
# stands between a row and its description; descriptions; the rows a reader
# reads as no row; the lines a description goes on with, which a reader must
# not take for a row or the delimiter; the delimiters and what a formatter
# leaves in place of one; blank lines and prose
_HEADINGS = (
    '# Title', '# Title', '# Title', '#\tTitle', '# ', '#', '#Title', '## Sub',
    ' # Title', '#\x1fTitle', '#\u3000x', '\\# Title',
)  # fmt: skip
_TARGETS = (
    'a', 'a', 'a/b', 'a/b/', '..', '../a', 'a.md', 'a_b', 'a__b_', 'a b', '\xe9',
    'a|b', '[a]', 'a]', 'a\\b', '\x1f', ' a ', '',
)  # fmt: skip
_LABELS = (
    'a', 'a', 'a/', '..', '..', '[cat] a', '[store] db/', '[a b] c/', '[] a',
    '[cat]a', 'a_b', '_a_', 'a|b', 'a]', '[a', '\xe9/', ' a', '',
)  # fmt: skip
_DESC_STARTS = (
    ': ', ': ', ': ', ': ', ':', ':  ', ':\t', ':\x1f', ': \x1f', ':\u3000',
    ':\xa0', ' : ', '',
)  # fmt: skip
_DESCS = (
    'A desc.', 'A desc.', '...', '', 'a: b', 'see [[a|b]]', 'ends ]]', 'a_b',
    '\\_a\\_', 'x\x1f', '\x1f', '\xe9 \U0001f600', '***', '[[a|b]]: c', ' # c',
)  # fmt: skip
_UNFORMED_ROWS = (
    '[[a]]', '[[a|b]', '[a|b]]', '[[|b]]', '[[a|]]', '[[a||b]]: c', '[[a|b]]x',
    '[[a|b]] : c', '* [[a|b]]: c', '- [[a|b]]', '[\\[a|b]]: c', '[\\[a|b]]',
    '\\[a|b]]', '\\[\\[a|b]', '`[[a|b]]`', '[[a|b]]\\: c',
)  # fmt: skip
_CONTINUATIONS = (
    'more of it', 'more of it', '  indented', '- item', '***', ' *** ', '\\***',
    '***\x1f', '[[a|b]]', ' [[a|b]]: c ', '\\[\\[a|b]]', '\\[[a|b]]: c',
    '[\\[a|b]]', '# a heading', '---', '___', '* * *', '***bold*** text', '--- x',
    '___a', '**', '--', '\x1f', 'a\x1f', 'a: b',
)  # fmt: skip
_DELIMITERS = (
    '***', '***', '***', '***', '***', '***', '*** ', '***\t', '***\x1f',
    '***\x85', ' ***', '\x1f***', '****', '* * *', '---', '___', '\\*\\*\\*',
)  # fmt: skip
_BLANKS = ('', '', '', '', ' ', '\t', '\x1f', '\u3000', '\r', '\x0c')
_INDEX_PROSE = (
    'Prose above the rows.', 'See [[a|b]] here.', '> a quote', '<!-- start: a -->',
    '<!-- end: a -->', '- a list', '1. one', '| a | b |', '```', 'a\x1fb',
)  # fmt: skip
# the delimiters a reader of an index is given: v1's, and others no caller
# gives, which a port that holds no delimiter of its own reads alike
_DELIMITER_ARGUMENTS = ('***',) * 8 + ('---', '', '* * *', '#', '[[a|b]]')
# how many rows, lines of user content and blank lines between rows an index
# holds at most, and how many lines a description goes on with
_ROWS = 6
_CONTENT_LINES = 4
_ROW_BLANKS = 2
_DESC_LINES = 3
# the shape of a link row, as an index lists one: what a cut reads its rows by
_ROW = re.compile(r'^\[\[(.+?)\|(.+?)\]\](?::\s*(.*))?$')
_INDEX_DELIMITER = '***'
# the lines of a page the masks, the first heading and the scans of lint read:
# fences of backticks and of tildes, of several lengths, with text after them,
# indented and too far indented, and lines that close a fence or only look as
# if they do; headings and what only looks like one; code spans of one to three
# backticks, closed, left open and across lines; comments, closed, left open
# and across lines; directives of a region, well and badly formed; list items,
# bulleted and numbered, nested and out of form; prose and the lines a bullet
# may stand under; code indented by spaces and tabs; escaped wikilinks; lines
# a hyphen ends and the words of a suspended one; control characters; and
# blank lines
_MARKDOWN_FENCES = (
    '```', '```', '~~~', '~~~', '````', '~~~~~', '```python', '~~~ a ~~~',
    '``` a`b', '   ```', '    ```', '``', '~~', '```  ', '``````', ' ~~~\t',
    '``` x', '~~~`', '\t```',
)  # fmt: skip
_MARKDOWN_HEADINGS = (
    '# Title', '# Title', '#Title', '   # Title', '    # Title', '## Sub', '# ',
    '#', '# `code`', '# a\r', '#\tTitle', '\ufeff# Title', '#  two  ',
)  # fmt: skip
_MARKDOWN_SPANS = (
    '`a`', 'a `b` c', '``a ` b``', '```x```', '` `', '`open', 'a `b` c `d` e',
    '`a``b`', '\\`a`', '``', '`\xe9\U0001f600`', '`a\nb`', '`a\n\nb`',
    '``a\n  \nb``', '`a\n- b`',
)  # fmt: skip
_MARKDOWN_COMMENTS = (
    '<!-- c -->', '<!-- open', '-->', '<!--', 'a <!-- b --> c', '<!---->',
    '<!-- [[x]] -->', 'x <!-- y', '<!-- a\nb -->', '<!-- a\n\n- b -->',
)  # fmt: skip
_MARKDOWN_DIRECTIVES = (
    '<!-- start: no-lint -->', '<!-- end: no-lint -->', '<!-- start: no-lint -->',
    '<!-- end: no-lint -->', '<!-- start: a-b c d-e -->', '<!-- end: a-b -->',
    '  <!-- start: x -->  ', '<!-- end: x -->', '<!-- start:no-lint -->',
    '<!--start: no-lint-->', '<!-- start: No-Lint -->', '<!-- start: a- -->',
    '<!-- end: no-lint --> x', '\t<!-- end: no-lint -->\x1f',
    '<!--  start:\tno-lint  -->', '<!-- start: no-lint\n-->',
)  # fmt: skip
_MARKDOWN_ITEMS = (
    '- item', '- item', '* item', '+ item', '1. one', '12) x', '1234567890. x',
    '-item', '  - nested', '    - deep', '\t- tab', '- ', '-', '\u0661. one',
    '* * *', '- [[a|b]]', '> - quoted', '\u3000- wide',
)  # fmt: skip
_MARKDOWN_PROSE = (
    'Prose text.', 'a line of a paragraph', 'See [[a|b]] here.',
    '\xe9 \u4e2d \U0001f600', '| a | b |', '> quote', '***', '---', '___',
    'desc: |', 'key: >-', 'and more', 'or this', 'nor that', 'class', 'x',
    '<b>tag</b>', '#hashtag', '\u0661 digit',
)  # fmt: skip
_MARKDOWN_INDENTED = (
    '    code', '    code [[x]]', '\tcode', '  \tcode', '     x', '        deeper',
    '   three', '\t\t- x', '    1. one', ' \t \tx',
)  # fmt: skip
_MARKDOWN_ESCAPES = (
    '\\[\\[a|b]]', '\\[[a]]', '[\\[a]]', 'x \\[[y', '\\[a]', '[\\[\\[a]]',
)  # fmt: skip
_MARKDOWN_DANGLES = (
    'twenty-', 'twenty- ', 'a -', 'x-\t', '\xe9-', '\xb2-', '--', 'a-b-', '-',
    'end-\u3000',
)  # fmt: skip
_MARKDOWN_CONTROLS = (
    '\x0c', '\x01', '\x7f', '\x1b', '\r', '\x0b', '\x1f', '\x85', '\x00',
)  # fmt: skip
_MARKDOWN_BLANKS = ('', '', '', ' ', '\t', '\u3000', '\x1c', '    ')
# the groups a line of a page is drawn from, each with its weight
_MARKDOWN_GROUPS = (
    (_MARKDOWN_FENCES, 1),
    (_MARKDOWN_HEADINGS, 1),
    (_MARKDOWN_SPANS, 2),
    (_MARKDOWN_COMMENTS, 1),
    (_MARKDOWN_DIRECTIVES, 2),
    (_MARKDOWN_ITEMS, 3),
    (_MARKDOWN_PROSE, 4),
    (_MARKDOWN_INDENTED, 2),
    (_MARKDOWN_ESCAPES, 1),
    (_MARKDOWN_DANGLES, 2),
    (_MARKDOWN_BLANKS, 3),
)
# what stands in the raw text of a page where its masked text holds a blank
# line, and the code spans a masked line may have lost from its start
_UNMASKED_BLANKS = ('```', '~~~', '`path/to/a`', '``a``', '- item', 'prose')
_UNMASKED_SPANS = ('`x`', '`a b` ', '``c``')
# how many lines a drawn page holds at most; how many well-formed regions
# are put around its lines, which may nest or overlap, and their directives
_MARKDOWN_LINES = 12
_REGION_COUNTS = (0, 0, 0, 1, 1, 2)
_REGION_NAMES = ('no-lint', 'no-lint', 'no-lint', 'a-b', 'x')
# how often a drawn region is spoiled by a start nested in it and followed by
# a well-formed region of its directive, and how often a page ends with a
# start of a new directive and then one of a directive closed above it
_REGION_SPOILED = 0.1
_REGION_LEFT_OPEN = 0.1
# the fields of a block the checks of one file read, in the spellings each
# check tells apart: a desc that ends in a period or in none, behind a
# bracket, the placeholder, cut by a comment, a block scalar a hyphen or a
# list marker breaks, a mapping or a list, escapes that decode to controls
# and one that decodes to nothing, and an empty one; a title absent, blank,
# null in its spellings, a collection, or with a control; a name and a
# category with a control or as a collection; stamps that read in the
# default format, in the other default, in none, or as a collection; and
# lines a strict reader rejects, a key that is a collection among them
_LINT_FIELDS = (
    'desc: A desc.', 'desc: A desc.', 'desc: A desc', 'desc: A desc. ', 'desc: ...',
    'desc: "..."', 'desc: Ends.)', 'desc: Ends?', 'desc: text # a comment',
    'desc: text. # c', 'desc: "a # b"', 'desc: two\n  lines # c\n  more',
    'desc: >-\n  a well-\n  known one.', 'desc: |\n  first line\n  - wrapped item',
    'desc: >\n  prose\n  * star item.', 'desc:\n  Key: value', 'desc: [a, b]',
    'desc:\n  - a\n  - b', 'desc: "\\frac{a}{b}."', 'desc: "\\theta, \\nu and \\x01."',
    'desc: "\\N\\L\\P"', 'desc: "a\\tb\\tc."', 'desc: "\\x7f\\e"', "desc: ''",
    'desc:', 'desc: "bad \\q escape."', 'desc: "\\x4"', 'desc: a: b.',
    'title:', 'title: null', 'title: ~', "title: 'null'", 'title: Mine',
    'title: [a, b]', 'title: {k: v}', 'title: "a\\fb"', 'title: |\n  null',
    'name: x', 'name: "\\a"', 'name:\n  - a', 'category: "\\L"', 'category: [a]',
    'category: x',
    'created: 2026-01-02T03:04:05Z', 'updated: 2026-01-02T03:04:05Z',
    'created: 2026-01-02T03:04:05+00:00', 'updated: 2026-01-02', 'created: yesterday',
    'updated: [2026, 1]', 'created:\n  - 2026-01-02T03:04:05Z', 'updated:\n  a: b',
    'created: "2026-01-02T03:04:05Z"', "updated: ''", 'created: 2026-13-02T03:04:05Z',
    'updated: \uff12\uff10\uff12\uff16-01-02T03:04:05Z',
    'created: 2026-01-02T03:04:05Z # c', 'updated: [2026,\n  1]', 'created: ~',
    'tags: [unclosed', '? [a]\n: b', 'tags: *missing', 'k: v\n k2: v2', '\ttabbed: x',
)  # fmt: skip
# whole blocks the checks meet besides fields: bodies that are no mapping, a
# mapping indented as a whole and a flow mapping, which hold no key line a
# writer can reach, and a body a byte order mark opens
_LINT_BLOCKS = (
    '---\n- a\n- b\n---', '---\njust text\n---', '---\n  name: x\n  desc: "\\f"\n---',
    '---\n{name: x, desc: "\\x01", title: [a]}\n---',
    '---\n\ufeffname: x\ndesc: d\n---', '---\n\ufeff\ufeff\ufeff\ndesc:\n  - a\n---',
    '---\n---',
)  # fmt: skip
# the characters a long desc is written in, one code point each but the last,
# and the lengths it takes, around the length past which lint notes a desc
_LONG_DESC_CHARS = ('a', '\xe9', '\U0001f600', 'e\u0301')
_LONG_DESC_LENGTHS = (499, 500, 500, 501, 501, 502, 1000)
# the paths of a file below a wiki's root a check is given: pages and
# indexes, in folders or not
_LINTED_PATHS = (
    'page.md', 'page.md', 'a/page.md', 'a b/\xe9.md', 'notes.txt.md', '_index.md',
    '_index.md', 'a/_index.md', 'a/b/_index.md',
)  # fmt: skip
# the reasons a planner keeps a block as written: a body that is no
# mapping, keys no writer reaches, a repair that breaks the block, and a
# block whose closing fence is missing
_REFUSALS = (
    'not a key: value mapping',
    'keys are not column-0 key: value lines',
    'its repair would break the YAML',
    'no closing ---',
)
# the format of v1's default timestamp policy, which a corpus case takes, the
# default with an offset, which a wiki that names a zone takes, and a format
# of dates alone, in which one stamp of the checks' fields reads
_DEFAULT_FORMAT = '%Y-%m-%dT%H:%M:%SZ'
_ZONED_FORMAT = '%Y-%m-%dT%H:%M:%S%z'
_DATE_FORMAT = '%Y-%m-%d'
# rows of an index whose description lint judges: with a period, with none,
# the placeholder, a parent's row, and a description that goes on below
_LINT_ROWS = (
    '[[a|a]]: A desc.', '[[a|a]]: A desc', '[[a|a]]: ...', '[[a|a]]',
    '[[../_index|..]]: Up', '[[a/_index|a/]]: Goes\n  on.', '[[b|b]]: Ends?',
    '[[b|b]]: ends.)', '[[c|c]]: a-\n  b',
)  # fmt: skip

# the kinds of v1's notices, by the name `lint --json` gives each, with the
# fields of its event in their order: a text, a count, a text the event may
# leave unset (`optional`), or a text whose unset value is v1's own default
# for it (`defaulted`)
_NOTICE_FIELDS = {
    'index_create': (('path', 'text'),),
    'page_adopt': (('path', 'text'), ('title', 'optional')),
    'restamp': (('path', 'text'),),
    'link_add': (('path', 'text'), ('target', 'text'), ('label', 'text')),
    'link_prune': (('path', 'text'), ('target', 'text'), ('label', 'text')),
    'desc_overwrite': (
        ('path', 'text'), ('target', 'text'), ('label', 'text'), ('page', 'optional'),
    ),
    'name_skip': (('path', 'text'), ('reason', 'text')),
    'symlink_skip': (('path', 'text'), ('target', 'text'), ('label', 'text')),
    'exclude_skip': (
        ('path', 'text'), ('target', 'text'), ('label', 'text'), ('pattern', 'text'),
    ),
    'gitignore_skip': (('path', 'text'), ('target', 'text'), ('label', 'text')),
    'git_fence_unavailable': (),
    'path_untrackable': (
        ('path', 'text'), ('source', 'text'), ('line', 'count'), ('pattern', 'text'),
    ),
    'merge_driver_unconfigured': (),
    'page_merge_unmapped': (),
    'write_skip': (('path', 'text'),),
    'read_skip': (('path', 'text'),),
    'frontmatter_malformed': (('path', 'text'), ('reason', 'defaulted')),
    'index_truncated': (('path', 'text'),),
    'index_markerless': (('path', 'text'),),
    'settings_restore': (('path', 'text'),),
    'settings_warning': (('path', 'text'), ('key', 'text'), ('reason', 'text')),
    'cache_restore': (('path', 'text'),),
    'desc_missing': (('path', 'text'),),
    'desc_long': (('path', 'text'), ('length', 'count')),
    'content_empty': (('path', 'text'),),
    'crlf_notice': (('path', 'text'),),
    'content_control_character': (
        ('path', 'text'), ('line', 'count'), ('character', 'text'), ('count', 'count'),
    ),
    'link_stale': (('path', 'text'), ('target', 'text'), ('canonical', 'optional')),
    'link_folder_missing': (('folder', 'text'),),
    'resolver_notice': (('text', 'text'),),
}  # fmt: skip
# the counts a notice is given: those its line tests or names a limit by, and
# the ends of what 64 bits hold
_NOTICE_COUNTS = (0, 1, 2, 3, 499, 500, 501, 2**63 - 1, 2**64 - 1)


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
        wider: The pool that takes the place of ``pool`` where the run
            reads it, one that holds every value of ``pool`` and more: every
            page in place of the indexes. Empty for a parameter that takes
            ``pool`` alone.
        judged: The input of the registry's refusal entry the parameter is,
            as the judge names it (``regex``, ``zone`` or ``settings``, the
            bytes of a settings file): an engine may refuse a value the
            judge calls outside the supported set.
            ``flags`` for a parameter that gives the flag letters a pattern
            of the same call is judged under. Empty for any other
            parameter, which no engine may refuse.
        worded: The library whose own words for a value it rejects an
            engine need not repeat, under the registry's entry for a
            library's text: ``json`` for a JSON text. Empty for a parameter
            whose errors are compared whole.
        beside: The parameter of the same call whose value the draw is
            written beside, such as the format a stamp is written in or
            the sequence a changed copy is made from. The parameter is
            drawn first, and the draw is also handed its value. Empty for
            a parameter drawn by itself.
        cut: Cuts a value of the pool into the parts the parameter takes,
            such as the lines of a block or its fields; the parameter is
            given every distinct part of the pool once, and the values it
            is known to take are the parts of the sample. ``None`` for a
            parameter given each value whole.
        fixed: The value the parameter takes in a corpus case where another
            parameter takes the value of a pool: the one every caller of v1
            gives, so that each value of the pool is read as the tool reads
            it. ``None`` for a parameter drawn there as in any case.
        copied: Whether the parameter takes, in a corpus case where the
            parameter it is drawn beside takes the value of a pool, that
            value unchanged, as v1's caller gives the two for a value that
            holds nothing to change, such as the raw text of a page beside
            the text masked from it. ``False`` for a parameter drawn there
            as in any case.
        zone_file: Reads the drawn zone file a value names as its key, which
            the run writes below its zone folder before the case is asked,
            with the classes of refusal the file is in; ``None`` for a value
            that names none. ``None`` for a kind whose values name no file.
        whole: Whether each part of the pool is a whole case: the argument
            of every parameter of the row, by name, as a corpus gives them
            together, such as a wiki's exclude patterns beside the paths of
            its tree. Each parameter's draws change its own arguments of the
            parts. ``False`` for a part the parameter takes alone.
        located: The parameter of the same call that takes, in a corpus
            case where this parameter takes a file's text, the path of that
            file below its wiki's root, as a check of the file reads it.
            Empty for a call that takes no path beside the text.

    """

    name: str
    draw: Callable[..., Any]
    pool: str = ''
    wider: str = ''
    judged: str = ''
    worded: str = ''
    beside: str = ''
    cut: Optional[Callable[[str], Sequence[Any]]] = None
    fixed: Any = None
    copied: bool = False
    zone_file: Optional[Callable[[Any], Optional[tzif.File]]] = None
    whole: bool = False
    located: str = ''


@dataclasses.dataclass(frozen=True)
class Asked:
    """A call of v1's whose answer a draw asks the reference side for.

    Attributes:
        name: The name the reference side answers for the function under.
        args: The argument of every parameter of the function, by name.

    """

    name: str
    args: Mapping[str, Any]


@dataclasses.dataclass(frozen=True)
class Joint(Mapping[str, Kind]):
    """A row of :data:`PARAMETERS` that draws all the arguments of a case at once.

    A row of kinds draws each parameter by itself, or beside one other. A
    joint row draws a case whole, so that an argument can be what v1 makes
    of another, such as the block a repair writes of the block it read. As
    a mapping it is the kind of each parameter, which names the pool the
    parameter is given every value of, gives the values it is known to take
    and says what an engine may refuse, as in a row of kinds; the kinds draw
    nothing.

    Attributes:
        kinds: The kind of each parameter, in the order of v1's parameters.
        draw: Draws the arguments of one case. A generator function: it is
            handed the generator, the values each parameter is known to take
            and the arguments the case is given, a value of a pool or none.
            It may yield an :class:`Asked`, and is then sent the reference
            side's answer to it, and it returns the argument of every
            parameter. So a draw turns on the seed and on v1's answers, and
            one seed still gives one sequence of cases.

    """

    kinds: Mapping[str, Kind]
    draw: Callable[..., Generator[Asked, Mapping[str, Any], dict[str, Any]]]

    def __getitem__(self: Joint, parameter: str) -> Kind:
        """Return the kind of ``parameter``."""
        return self.kinds[parameter]

    def __iter__(self: Joint) -> Iterator[str]:
        """Yield the parameters, in the order of v1's."""
        return iter(self.kinds)

    def __len__(self: Joint) -> int:
        """Return how many parameters the function takes."""
        return len(self.kinds)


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


def pattern(generator: random.Random, known: Sequence[Any]) -> str:
    r"""Draw a Python pattern: one of v1's changed, or one from a grammar.

    The grammar reaches every construct of the supported set, a few outside
    it and pieces that break a pattern; named characters (``\N{...}``) are
    among those outside, with names ``re`` does not hold and ranges with a
    named end. A pattern of v1 is one of the texts the format map states,
    changed in a few places. No pattern names the flag ``u``, which ``re``
    refuses beside ``a`` with an error that is not its own. A drawn pattern
    is held text. Now and then its groups nest around one of a second
    engine's nesting limits, and one in twenty opens with a group that sets
    flags for the whole pattern, as a user most often writes one.
    """
    while True:
        chance = generator.random()
        if chance < 0.01:
            drawn = _deep(generator)
        elif chance < 0.3:
            drawn = _changed_pattern(generator, (*known, *_literals()))
        else:
            drawn = _alternation(generator, _DEPTH, _Groups())
        if generator.random() < 0.05:
            drawn = f'(?{generator.choice(_GLOBAL)}){drawn}'
        if _drawable(drawn):
            return drawn


def flags(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the letters of the flags a pattern is compiled under, none most often."""
    return ''.join(letter for letter in 'imsx' if generator.random() < 0.15)


def user_flags(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the letters of the flags v1 compiles a pattern a user wrote under: ``i`` or none.

    v1 reads the hints of such a pattern under no flag, so a flag that
    changes how the pattern parses, such as ``x``, would put the hints and
    the verdicts to two readings of one text, which no call of v1 makes.
    """
    return 'i' if (generator.random() < 0.5) else ''


def subject(generator: random.Random, known: Sequence[Any], pattern: str = '') -> str:
    """Draw a short text for a pattern to run over, of the characters of its literals.

    The text is shorter where ``pattern`` nests repeats, read under no flag
    or under ``x``, since the flags of its case may hold ``x``. A few of the
    characters it is drawn from come in runs, so it is cut to its length.
    """
    length = _length(pattern, ('', 'x'))
    count = generator.randint(0, length)
    return ''.join(generator.choice(_SUBJECT) for _ in range(count))[:length]


def name(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a page name: words of a page and characters of a pattern's literals."""
    words = []
    for _ in range(generator.randint(1, _NAME_WORDS)):
        if generator.random() < 0.5:
            words.append(generator.choice(_WORDS))
        else:
            words.append(generator.choice(_SUBJECT))
    return generator.choice(_SEPARATORS).join(words)


def texts(
    generator: random.Random, known: Sequence[Any], pattern: str = ''
) -> list[str]:
    """Draw the texts a pattern a user wrote is put to: lines of a page and page names.

    A line is one of a page, or one of the characters of a pattern's
    literals; neither holds a newline, since ``match`` reads a page by its
    lines. One text in three holds a walk of ``pattern``, where ``re``
    compiles it, which reads past what the pattern asserts: so a second
    engine's line filter, the pattern with its boundaries and lookarounds
    left out, takes the text where no anchor of the pattern stands in the
    way, and the pattern itself may not. Each is cut to the length of a text
    a pattern runs over, or shorter where the pattern nests repeats.
    """
    parsed = _readable(pattern, '')
    length = _length(pattern, ('',))
    kinds = (line, name, subject)
    drawn = []
    for _ in range(generator.randint(0, _TEXTS)):
        text = generator.choice(kinds)(generator, known)
        walked = _walk(generator, parsed) if (generator.random() < 1 / 3) else None
        if walked is not None:
            text = planted(generator, text[: max(0, length - len(walked))], walked)
        drawn.append(text.replace(_NEWLINE, '')[:length])
    return drawn


def replacement(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a replacement for ``sub``, of text and references to groups."""
    count = generator.randint(0, 4)
    return ''.join(generator.choice(_REFERENCES) for _ in range(count))


def passage(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw what a pattern of the page format runs over: one line, or a text of several.

    A line is drawn from one line of a known text, not from the text with
    its lines joined.
    """
    if generator.random() < 0.5:
        return text(generator, known)
    return line(generator, _lines(generator, known) if known else ())


def key(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the key of a field: a known one, one a pattern could misread, or a short text.

    A pattern built for a key holds the key escaped, so the keys hold the
    characters a pattern gives a meaning to, the quotes a block spells a key
    in, and letters past ASCII. The empty key is among them.
    """
    drawn = generator.random()
    if known and (drawn < 0.3):
        value = generator.choice(known)
        return value if isinstance(value, str) else ''
    if drawn < 0.8:
        return generator.choice(_KEYS)
    if drawn < 0.9:
        return generator.choice(_WORDS) + generator.choice(_MARKUP)
    return ''.join(
        _token(generator, breaks=False) for _ in range(generator.randint(1, 2))
    )


def field(generator: random.Random, key: str) -> str:
    """Draw the lines of a field of ``key``: its key line, and now and then lines below it.

    The key line holds the key in one of the spellings of a block, after
    node properties now and then, with a value or none. Not every draw is a
    field as the line grammar reads one: a key line with no colon, or with
    no space after it, is among them.
    """
    spelled = generator.choice(_FIELD_SPELLINGS).format(key=key)
    opening = generator.choice(_FIELD_PROPERTIES) + spelled
    key_line = (
        opening + generator.choice(_FIELD_COLONS) + generator.choice(_FIELD_VALUES)
    )
    count = generator.randint(0, _FIELD_LINES)
    below = ''.join(generator.choice(_FIELD_BELOW) for _ in range(count))
    return f'{key_line}{_NEWLINE}{below}'


def keys(text: str) -> list[str]:
    """Return what each line of ``text`` holds before its first colon, as a key spells it.

    The spaces and the quotes around it are left out. So the list holds the
    key of every field a block of that text opens, and whatever else a line
    holds before a colon.
    """
    found = []
    for drawn in text.split(_NEWLINE):
        opening, colon, _ = drawn.partition(':')
        opening = opening.strip(' \t')
        if (len(opening) > 1) and (opening[0] == opening[-1]) and (opening[0] in '"\''):
            opening = opening[1:-1]
        if colon and opening:
            found.append(opening)
    return found


def key_or_none(generator: random.Random, known: Sequence[Any]) -> Optional[str]:
    """Draw the key of a field, as :func:`key` does, or now and then none."""
    if generator.random() < 0.25:
        return None
    return key(generator, known)


def boolean(generator: random.Random, known: Sequence[Any]) -> bool:
    """Draw ``True`` or ``False``."""
    return generator.random() < 0.5


def always(generator: random.Random, known: Sequence[Any]) -> bool:
    """Draw ``True``, for a flag every caller of v1 sets."""
    return True


def matching(generator: random.Random, pattern: str, flags: str = '') -> str:
    """Draw a text ``pattern`` takes whole, from a walk of what ``re`` reads it as.

    The walk takes one arm of each choice, a few rounds of each repeat and
    one character of each class, and gives a reference the text of its
    group. It reads past everything else, the anchors and the lookarounds
    among them, so a text it draws may still be one the pattern does not
    match.

    Args:
        generator: The generator to draw from.
        pattern: The pattern, which ``re`` compiles.
        flags: The letters of the flags the pattern is compiled under.

    """
    return _walked(generator, _parsed(pattern, flags), {})


def planted(generator: random.Random, text: str, piece: str) -> str:
    """Put ``piece`` into ``text``: in its place, at its start, at the start of a line, or anywhere."""
    drawn = generator.randrange(4)
    if drawn == 0:
        return piece
    if drawn == 1:
        return piece + text
    if drawn == 2:
        starts = [0, *(at + 1 for at, char in enumerate(text) if char == _NEWLINE)]
        at = generator.choice(starts)
    else:
        at = generator.randint(0, len(text))
    return text[:at] + piece + text[at:]


def reaching(pattern: str, flags: str = '') -> Kind:
    """Return the kind of the texts ``pattern`` is put to, most of which reach it.

    A drawn passage alone seldom holds what a pattern looks for, and a
    pattern that matches nothing is held to nothing. So two draws in five
    plant a text the pattern takes whole, from :func:`matching`, in the
    passage. One in four is a run of the characters the pattern itself
    names, with a space, a letter, a newline and the characters a scan
    likeliest reads as a blank or a line break: what a pattern looks at
    around a match, before it or after it, is made of those, and a walk
    reads past it.

    Args:
        pattern: The pattern, which ``re`` compiles.
        flags: The letters of the flags the pattern is compiled under.

    """
    named = (*_named(pattern, flags), ' ', 'a', _NEWLINE, *_NEIGHBOURS)

    def draw(generator: random.Random, known: Sequence[Any]) -> str:
        chance = generator.random()
        if chance < 0.25:
            count = generator.randint(0, _TOKENS * 2)
            return ''.join(generator.choice(named) for _ in range(count))
        drawn = passage(generator, known)
        if chance < 0.65:
            return planted(generator, drawn, matching(generator, pattern, flags))
        return drawn

    return Kind(name='passage', draw=draw)


def block_line(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a line of a block: a changed one, or a run of the pieces of the line grammar.

    The pieces put a quote where a value starts and inside a value, leave
    a quoted scalar open, nest flow brackets, and follow text with a
    comment, so one line meets them together.
    """
    if known and (generator.random() < 0.4):
        return _changed(generator, known, breaks=False)
    pieces = [generator.choice(_LINE_OPENINGS)]
    for _ in range(generator.randint(1, _LINE_LENGTH)):
        if generator.random() < 0.85:
            pieces.append(generator.choice(_LINE_PIECES))
        else:
            pieces.append(_token(generator, breaks=False))
    return ''.join(pieces)


def quoted_value(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a value that a quote opens, most often: a changed one, or a quote and a line of a block.

    Now and then the value opens with no quote, and seldom it is empty.
    """
    drawn = generator.random()
    if drawn < 0.03:
        return ''
    if drawn < 0.15:
        return block_line(generator, ())
    if known and (drawn < 0.5):
        return _changed(generator, known, breaks=False)
    return generator.choice(('"', "'")) + block_line(generator, ())


def quote_start(generator: random.Random, known: Sequence[Any], value: str) -> int:
    """Draw where in ``value`` a quoted scalar opens: most often at a quote, now and then anywhere.

    Seldom it is the end of ``value``, where v1 indexes past the text.
    """
    quotes = [index for index, char in enumerate(value) if char in '\'"']
    drawn = generator.random()
    if quotes and (drawn < 0.8):
        return generator.choice(quotes)
    if value and (drawn < 0.97):
        return generator.randrange(len(value))
    return len(value)


def key_line(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the key line of a field: a changed one, or a key with its colon and a value.

    The key is spelled as a block spells one, after node properties now and
    then, and the value is one a field holds, one that reads as no value or
    as one only under a tag, anchors and tags with other blanks between
    them, or a line of a block. A few lines hold no colon, where v1 indexes
    past the parts of the line.
    """
    if known and (generator.random() < 0.4):
        return _changed(generator, known, breaks=False)
    key = generator.choice(_KEYS)
    opening = generator.choice(_FIELD_PROPERTIES) + generator.choice(_FIELD_SPELLINGS)
    opening = opening.format(key=key) + generator.choice(_FIELD_COLONS)
    drawn = generator.random()
    if drawn < 0.3:
        return opening + generator.choice(_FIELD_VALUES)
    if drawn < 0.5:
        return opening + generator.choice(_KEY_VALUES)
    return opening + block_line(generator, ())


def field_body(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the lines below a key line, each with its newline: a changed body, or lines of a field.

    The lines continue a value, open items and comments, are blank, or are
    indented lines of a block. Now and then the body ends with no newline,
    as one at the end of a block does.
    """
    if known and (generator.random() < 0.4):
        return _changed(generator, known, breaks=True)
    lines = []
    for _ in range(generator.randint(0, _FIELD_LINES)):
        if generator.random() < 0.5:
            lines.append(generator.choice(_FIELD_BELOW))
        else:
            indent = generator.choice(_BODY_INDENTS)
            lines.append(indent + block_line(generator, ()) + _NEWLINE)
    body = ''.join(lines)
    if body and (generator.random() < 0.1):
        body = body[:-1]
    return body


def field_text(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the text of a field: a changed one, or a key line and the lines below it."""
    if known and (generator.random() < 0.4):
        return _changed(generator, known, breaks=True)
    return key_line(generator, ()) + _NEWLINE + field_body(generator, ())


def block_lines(generator: random.Random, known: Sequence[Any]) -> list[str]:
    """Draw the lines of a block, a text split at its newlines: a known one's, or fences around fields.

    The lines before the closing fence end a document, with a comment or
    not, or are comments and blank lines, and a known block takes some of
    them too. Now and then a block opens with such a line in place of its
    fence, so the first line is one an end of a document or a comment may
    stand on.
    """
    if known and (generator.random() < 0.4):
        value = generator.choice(known)
        lines = list(value) if isinstance(value, list) else ['']
        at = generator.randint(0, len(lines))
        count = generator.randint(0, _CHANGES)
        lines[at:at] = [generator.choice(_EPILOGUE) for _ in range(count)]
        return lines
    lines = ['---'] if generator.random() < 0.9 else [generator.choice(_EPILOGUE)]
    lines.extend(key_line(generator, ()) for _ in range(generator.randint(0, 3)))
    lines.extend(generator.choice(_EPILOGUE) for _ in range(generator.randint(0, 3)))
    if generator.random() < 0.9:
        lines.append('---')
    return lines


def depth(generator: random.Random, known: Sequence[Any]) -> int:
    """Draw the depth of flow collections a walk starts at, shallow most often."""
    return generator.choice(_DEPTHS)


def quote(generator: random.Random, known: Sequence[Any]) -> Optional[str]:
    """Draw the quote of a scalar a line above leaves open, or none."""
    return generator.choice(_QUOTES)


def nulls(generator: random.Random, known: Sequence[Any]) -> dict[str, Any]:
    """Draw one of v1's two tuples of the spellings of no value."""
    return generator.choice(_NULLS)


def fields(block: str) -> list[tuple[str, str]]:
    """Return the fields of ``block`` as pairs of a key line and the lines below it.

    A field opens at a line inside the fences that holds a colon and opens
    with no blank, no ``#`` and no ``-``, and runs to the next one or the
    closing fence. Each line below the key line keeps its newline.
    """
    found: list[tuple[str, list[str]]] = []
    for drawn in block.split(_NEWLINE)[1:-1]:
        if (drawn[:1] not in ('', ' ', '\t', '#', '-')) and (':' in drawn):
            found.append((drawn, []))
        elif found:
            found[-1][1].append(drawn)
    return [
        (opening, ''.join(f'{below}\n' for below in lines)) for opening, lines in found
    ]


def cut_lines(block: str) -> list[str]:
    """Return the lines of ``block``."""
    return block.split(_NEWLINE)


def cut_quoted(block: str) -> list[str]:
    """Return the quoted values of ``block``: each line, and the value after a key's colon, that opens with a quote."""
    found = []
    for drawn in block.split(_NEWLINE):
        _, colon, value = drawn.partition(': ')
        for part in (drawn.strip(), value.strip() if colon else ''):
            if part[:1] in ('"', "'"):
                found.append(part)
    return found


def cut_key_lines(block: str) -> list[str]:
    """Return the key lines of the fields of ``block``."""
    return [opening for opening, _ in fields(block)]


def cut_bodies(block: str) -> list[str]:
    """Return the lines below the key line of each field of ``block``."""
    return [body for _, body in fields(block)]


def cut_fields(block: str) -> list[str]:
    """Return the text of each field of ``block``: its key line, and the lines below it."""
    return [f'{opening}\n{body}' for opening, body in fields(block)]


def cut_block(block: str) -> list[list[str]]:
    """Return the lines of ``block`` as the one value it gives."""
    return [block.split(_NEWLINE)]


def block(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a frontmatter block: a changed one, or fences around a body of the grammar of a block.

    A changed block takes a part of the grammar now and then. A body is a
    YAML text, a nest of collections about as deep as v1 reads, a root that
    is no block mapping of plain keys, or most often a run of fields with
    lines between them.
    """
    if known and (generator.random() < 0.3):
        value = _changed(generator, known, breaks=True)
        if generator.random() < 0.5:
            at = generator.randint(0, len(value))
            value = value[:at] + _block_parts(generator, 1) + value[at:]
        return value
    opening = generator.choice(_BLOCK_OPENINGS)
    closing = generator.choice(_BLOCK_CLOSINGS)
    lines = [opening] if opening else []
    lines.append(body(generator, ()))
    return _NEWLINE.join(lines) + closing


def body(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the body of a block, the lines between its fences: a changed one, or one of the grammar.

    A body of the grammar is a run of parts most often, and else a YAML
    text, a nest of collections about as deep as v1 reads, or a root that
    is no block mapping of plain keys. It ends with a newline, as the body
    v1 hands its reader does, but for a few, and a few end with lines of
    white space alone.
    """
    drawn = generator.random()
    if known and (drawn < 0.2):
        return _changed(generator, known, breaks=True)
    if drawn < 0.28:
        written = yaml(generator, ())
    elif drawn < 0.4:
        written = _block_nest(generator)
    elif drawn < 0.5:
        written = generator.choice(_BLOCK_ROOTS)
    else:
        written = _block_parts(generator, generator.randint(0, _BLOCK_PARTS))
    if not (written.endswith(_NEWLINE) or (generator.random() < 0.05)):
        written += _NEWLINE
    if generator.random() < 0.06:
        written += generator.choice(_BLOCK_TAILS)
    return written


def cut_body(block: str) -> list[str]:
    """Return the body of ``block`` as the one value it gives: the lines between its fences, each with its newline."""
    return [''.join(f'{line}\n' for line in block.split(_NEWLINE)[1:-1])]


def quoted(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a text with quotes, backslashes and characters ``repr`` escapes put in."""
    value = text(generator, known)
    for _ in range(generator.randint(0, _CHANGES)):
        at = generator.randint(0, len(value))
        value = value[:at] + generator.choice(_QUOTED) + value[at:]
    return value


def chars(generator: random.Random, known: Sequence[Any]) -> Optional[str]:
    """Draw what a strip is given: ``None`` for white space, or characters."""
    if generator.random() < 0.3:
        return None
    count = generator.randint(0, 4)
    return ''.join(generator.choice(_STRIPPED) for _ in range(count))


def word(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a word for the case and the name rules: a run of their pieces."""
    pieces = []
    for _ in range(generator.randint(0, _WORD_PIECES)):
        if generator.random() < 0.1:
            pieces.append(_char(generator))
        else:
            pieces.append(generator.choice(_WORD))
    return ''.join(pieces)


def margined(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw lines with margins of spaces, tabs and other white space.

    A line is empty, white space alone, or a margin and a line of text, so
    that lines share a margin, share part of one, or share none.
    """
    lines = []
    shared = generator.choice(_MARGINS)
    for _ in range(generator.randint(1, _MARGIN_LINES)):
        drawn = generator.random()
        if drawn < 0.15:
            lines.append('')
        elif drawn < 0.3:
            lines.append(generator.choice(_MARGINS) + generator.choice(_SPACES))
        else:
            margin = shared + generator.choice(_MARGINS)
            lines.append(margin + line(generator, known))
    return '\n'.join(lines)


def utf8(generator: random.Random, known: Sequence[Any]) -> list[int]:
    """Draw bytes for a decode: a text in UTF-8, changed, or a run of UTF-8's pieces.

    A changed text has a byte changed, cut or put in, or ends inside a
    character. The pieces hold every way a sequence does not decode. Bytes
    are a list of integers, which JSON holds.
    """
    if generator.random() < 0.4:
        data = bytearray(text(generator, known).encode('utf-8'))
        for _ in range(generator.randint(0, _CHANGES)):
            at = generator.randint(0, len(data))
            change = generator.randrange(4)
            if (change == 0) and (at < len(data)):
                data[at] = generator.randrange(256)
            elif (change == 1) and (at < len(data)):
                del data[at]
            elif change == 2:
                data[at:at] = generator.choice(_UTF8)
            else:
                del data[at:]
        return list(data)
    count = generator.randint(0, _BYTE_PIECES)
    return list(b''.join(generator.choice(_UTF8) for _ in range(count)))


def zone_data(generator: random.Random, known: Sequence[Any]) -> list[int]:
    """Draw the bytes of a zone file, for v1's judge of one.

    Two in five are a drawn zone file whole (``parity/tzif.py``), in a class
    of fault or in none, and three in twenty one past the margins of two
    checks in a row of the judge. Most of the others are a drawn file with
    one to three faults more: a byte changed, cut out or put in, a count of
    a header set to another number, or the data cut short at any byte. So
    data with several faults meets the order the judge's checks come in. A
    few are no TZif data: the start of a header's magic, or text. Bytes are
    a list of integers, which JSON holds.
    """
    drawn = generator.random()
    if drawn < 0.05:
        return list(generator.choice(_NO_ZONE_DATA))
    if drawn < 0.2:
        return list(tzif.paired(generator))
    data = bytearray(tzif.data(generator))
    if drawn < 0.6:
        return list(data)
    for _ in range(generator.randint(1, _CHANGES)):
        at = generator.randrange(len(data) + 1)
        change = generator.randrange(5)
        if (change == 0) and (at < len(data)):
            data[at] = generator.randrange(256)
        elif (change == 1) and (at < len(data)):
            del data[at]
        elif change == 2:
            data[at:at] = bytes([generator.randrange(256)])
        elif change == 3:
            del data[at:]
        else:
            # set a count of the first header, or of the second if there is one
            header = generator.choice((0, data.find(b'TZif', 4)))
            field = header + _ZONE_COUNTS + 4 * generator.randrange(6)
            if (header >= 0) and (field + 4 <= len(data)):
                count = generator.choice(_ZONE_COUNT_VALUES)
                data[field : field + 4] = count.to_bytes(4, 'big')
    return list(data)


def errno(generator: random.Random, known: Sequence[Any]) -> int:
    """Draw an error number: most often one an operating system gives."""
    drawn = generator.random()
    if drawn < 0.85:
        return generator.randint(1, _ERRNO_LAST)
    if drawn < 0.95:
        return generator.choice(_ERRNO_PAST)
    return generator.choice(_ERRNO_ODD)


def tabsize(generator: random.Random, known: Sequence[Any]) -> int:
    """Draw the size of a tab: most often v1's."""
    return generator.choice(_TABSIZES)


def position(generator: random.Random, known: Sequence[Any]) -> int:
    """Draw a position in a text, past the end of a short one now and then."""
    return generator.randint(0, _POSITION)


def double(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a double as the text ``float.hex`` writes, so that it travels exactly.

    The double is a boundary of a form, or a step or two from one; any 64
    bits; a subnormal; a decimal of a few digits at any scale; or a tie of
    one decimal.
    """
    drawn = generator.random()
    if drawn < 0.2:
        value = generator.choice(_DOUBLES)
        for _ in range(generator.choice((0, 0, 1, 2))):
            value = math.nextafter(value, generator.choice((math.inf, -math.inf)))
    elif drawn < 0.4:
        bits = generator.getrandbits(64).to_bytes(8, 'little')
        value = struct.unpack('<d', bits)[0]
    elif drawn < 0.5:
        value = struct.unpack('<d', generator.getrandbits(52).to_bytes(8, 'little'))[0]
    elif drawn < 0.85:
        digits = generator.randint(1, 10 ** generator.randint(1, 17))
        value = float(f'{digits}e{generator.randint(-30, 30)}')
    else:
        tenths = generator.randint(0, 10 ** generator.randint(1, 7))
        value = float(f'{tenths}.{generator.choice((5, 45, 55, 95))}')
    if generator.random() < 0.3:
        value = -value
    return 'nan' if math.isnan(value) else value.hex()


def count(generator: random.Random, known: Sequence[Any]) -> int:
    """Draw a word count: one that ends in 50 at any scale, or one at a tier's edge."""
    drawn = generator.random()
    if drawn < 0.6:
        scale = min(10 ** generator.randint(2, 20), _LAST_COUNT - 50)
        return generator.randrange(scale // 100 + 1) * 100 + 50
    if drawn < 0.9:
        size = generator.choice(_TIER_SIZES)
        edge = generator.choice((size, size * 999_950 // 1_000, size * 1_000))
        return max(0, edge + generator.randint(-2, 2))
    return generator.choice((0, 1, 999, 2**53 - 1, 2**53, 2**53 + 1, _LAST_COUNT))


def notice_kind(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a kind of v1's notices, by the name `lint --json` gives it."""
    return generator.choice(sorted(_NOTICE_FIELDS))


def notice_fields(
    generator: random.Random,
    known: Sequence[Any],
    kind: str,
) -> dict[str, Any]:
    """Draw the fields of a notice of ``kind``, written beside it, in its event's order.

    A text is any text, a line most often, and a count one of
    :data:`_NOTICE_COUNTS` or a small one. A text the event may leave unset
    is left out, ``None``, empty or a text; one with v1's default is left out
    or a text. The fields are a mapping, in its marked form.
    """
    fields: dict[str, Any] = {}
    for name, held in _NOTICE_FIELDS[kind]:
        drawn = generator.random()
        if held == 'count':
            small = generator.randint(0, 99)
            fields[name] = generator.choice(_NOTICE_COUNTS) if drawn < 0.5 else small
        elif (held == 'optional') and (drawn < 0.45):
            choice = generator.randrange(3)
            if choice > 0:
                fields[name] = None if choice == 1 else ''
        elif (held == 'defaulted') and (drawn < 0.3):
            continue
        else:
            fields[name] = _text(generator, (), breaks=(drawn < 0.2))
    return _mapping(fields)


def strict_json(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a JSON text for the strict reader: lone surrogates among its strings."""
    return _json(generator, lone=True)


def plain_json(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a JSON text for ``json.loads``: one whose strings hold no lone surrogate.

    Python reads a lone surrogate into its text, which a second engine's
    text cannot hold, so its reader refuses one; the strict reader's kind
    draws them.
    """
    while True:
        drawn = _json(generator, lone=False)
        if not _holds_lone(drawn):
            return drawn


def indent(generator: random.Random, known: Sequence[Any]) -> Optional[int]:
    """Draw the indent a writer is given: most often none or v1's."""
    return generator.choice(_JSON_INDENTS)


def flag(generator: random.Random, known: Sequence[Any]) -> bool:
    """Draw a boolean option."""
    return generator.random() < 0.5


def stamp_format(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a timestamp format: a default or a test's, or directives among literal text.

    Now and then a directive is named twice, which ``strptime`` does not
    read, or a number follows ``%z``, which ``strptime`` may read as part of
    the offset.
    """
    if generator.random() < 0.4:
        parts = _stamp_parts(generator.choice(_STAMP_FORMATS))
    else:
        parts = []
        count = generator.randint(1, len(_STAMP_DIRECTIVES))
        for directive in generator.sample(_STAMP_DIRECTIVES, count):
            if generator.random() < 0.6:
                parts.append(generator.choice(_STAMP_LITERALS))
            parts.append(directive)
    if generator.random() < 0.3:
        parts.insert(
            generator.randint(0, len(parts)), generator.choice(_STAMP_LITERALS)
        )
    if generator.random() < 0.1:
        parts.insert(generator.randint(0, len(parts)), generator.choice(_STAMP_NUMBERS))
    if generator.random() < 0.15:
        follower = generator.choice((*'0123456789', *_STAMP_NUMBERS))
        parts.insert(generator.randint(0, len(parts)), '%z' + follower)
    return ''.join(parts)


def instant(
    generator: random.Random, known: Sequence[Any], zone: Optional[str] = None
) -> int:
    """Draw an instant, in seconds since the epoch, beside the key of a zone.

    It falls anywhere in the years Python's ``datetime`` holds, in the years
    most zones change their offset in, or a second either side of a whole or
    a half hour of a month most changes fall in; or it is one of v1's own,
    one of the first and the last instants ``datetime`` holds, a second or a
    day either side, or an instant far past them that 64 bits still hold.
    Beside a drawn zone file it most often lies around a transition of the
    file or a change of its rule, and above all around its last transition
    and the rule's first change after it, where the transitions give way to
    the rule.
    """
    if (zone is not None) and (tzif.read(zone) is not None):
        drawn = generator.random()
        if (drawn < 0.4) and tzif.near(zone):
            return generator.choice(tzif.near(zone))
        if drawn < 0.8:
            return generator.choice(tzif.instants(zone))
    drawn = generator.random()
    if drawn < 0.01:
        return generator.choice(_FAR_INSTANTS)
    if drawn < 0.05:
        edge = generator.choice((_FIRST_INSTANT, _LAST_INSTANT))
        return edge + generator.choice((-86_401, -86_400, -1, 0, 1, 86_400, 86_401))
    if drawn < 0.1:
        return generator.choice(_PROBE_INSTANTS)
    if drawn < 0.35:
        return generator.randint(_FIRST_INSTANT, _LAST_INSTANT)
    first, last = (_instant(year, 1, 1, 0, 0) for year in _CHANGING_YEARS)
    if drawn < 0.65:
        return generator.randint(first, last)
    moment = _instant(
        generator.randrange(*_CHANGING_YEARS),
        generator.choice((3, 4, 9, 10, 11)),
        generator.randint(1, 28),
        generator.randrange(24),
        generator.choice((0, 0, 30, 45)),
    )
    return moment + generator.choice((-1, 0, 1))


def zone(generator: random.Random, known: Sequence[Any]) -> Optional[str]:
    """Draw the key of a zone, or ``None`` for UTC.

    A key is one of a drawn zone file, one of the IANA database, one changed
    in its case or its folder, or one that holds no zone or that
    ``zoneinfo`` refuses.
    """
    if generator.random() < 0.4:
        return tzif.draw(generator)
    drawn = generator.random()
    if drawn < 0.25:
        return None
    key = generator.choice(zone_keys())
    if drawn < 0.8:
        return key
    if drawn < 0.9:
        change = generator.randrange(4)
        if change == 0:
            return key.lower()
        if change == 1:
            return key.upper()
        if change == 2:
            at = generator.randrange(len(key))
            return key[:at] + key[at + 1 :]
        return generator.choice(('posix/', 'right/')) + key
    return generator.choice(_ODD_ZONES)


def stamp(generator: random.Random, known: Sequence[Any], format: str) -> str:
    """Draw a stamp in the timestamp format ``format``.

    A stamp is written as ``strftime`` writes one, of a date that may not
    be in the calendar and an offset in any spelling ``strptime`` reads,
    and then changed in a few places: a digit in another script, a number
    written short, a letter in the other case, white space of another kind,
    a character put in or taken out, or text after it. Now and then it is
    literal text of the format alone.
    """
    if generator.random() < 0.05:
        count = generator.randint(0, 3)
        return ''.join(generator.choice(_STAMP_LITERALS) for _ in range(count))
    text = ''.join(_stamp_piece(generator, part) for part in _stamp_parts(format))
    for _ in range(generator.choice((0, 0, 1, 1, 2, 3))):
        text = _stamp_changed(generator, text)
    return text


def settings_file(generator: random.Random, known: Sequence[Any]) -> list[int]:
    """Draw the bytes of a settings file, as a list of integers.

    Now and then the file is one the reader refuses or reads as no object.
    Otherwise it holds a few blocks in any order, each now and then no
    object, with a few of its keys in any order, each now and then holding
    a value of the wrong kind, and now and then a key no block reads or a
    key that names no block. The text is written with or without escapes
    past ASCII and an indent, and now and then with Windows line ends.
    """
    if generator.random() < 0.04:
        return list(generator.choice(_SETTINGS_FILES))
    blocks = {
        'naming': _naming_block,
        'timestamp': _timestamp_block,
        'map': _map_block,
        'titles': _titles_block,
        'lint': _lint_block,
        'exclude': _exclude_block,
        'links': _links_block,
    }
    drawn: dict[str, Any] = {}
    for name in generator.sample(sorted(blocks), generator.randint(0, 3)):
        if generator.random() < 0.05:
            drawn[name] = _settings_value(generator)
        else:
            drawn[name] = _settings_leaves(generator, blocks[name](generator))
    if generator.random() < 0.08:
        drawn[generator.choice(_SETTINGS_EXTRA)] = _settings_value(generator)
    return list(_settings_bytes(generator, drawn))


def naming_file(generator: random.Random, known: Sequence[Any]) -> list[int]:
    """Draw the bytes of a settings file that holds a naming block, most often alone.

    Now and then it is any file :func:`settings_file` draws.
    """
    if generator.random() < 0.15:
        return settings_file(generator, known)
    drawn = {'naming': _settings_leaves(generator, _naming_block(generator))}
    return list(_settings_bytes(generator, drawn))


def policy_names(
    generator: random.Random,
    known: Sequence[Any],
    data: list[int],
) -> list[str]:
    """Draw the names a naming policy is put to, beside the bytes of its settings file.

    A name is one of v1's tests', one each rule or structural character
    refuses, or a drawn page name. Where the file's naming block holds a
    pattern, each name is cut to the length a text that pattern runs over
    holds, as a subject of a pattern is.
    """
    names = []
    for _ in range(generator.randint(1, _POLICY_NAME_COUNT)):
        if generator.random() < 0.6:
            names.append(generator.choice(_POLICY_NAMES))
        else:
            names.append(name(generator, known))
    limit = _policy_length(bytes(data))
    return [drawn[:limit] for drawn in names]


def lines(generator: random.Random, known: Sequence[Any]) -> list[str]:
    """Draw the first sequence of a diff: no line, a few, or many.

    Lines are drawn from a few, so that they repeat. A long sequence holds
    numbered lines, which do not repeat, among the repeated ones, in a share
    drawn for the sequence, and its length is often at the edge from which a
    matcher leaves out the lines that repeat most, so both sides of that rule
    are met.
    """
    drawn = generator.random()
    if drawn < 0.1:
        return []
    if drawn < 0.85:
        length = generator.randint(1, _DIFF_SHORT)
        return [_diff_line(generator, known) for _ in range(length)]
    if drawn < 0.92:
        length = generator.choice(_DIFF_EDGES)
    else:
        length = generator.randint(*_DIFF_LONG)
    numbered = generator.random()
    return [
        f'line {number}'
        if generator.random() < numbered
        else generator.choice(_DIFF_LINES)
        for number in range(length)
    ]


def changed_lines(
    generator: random.Random, known: Sequence[Any], first: list[str]
) -> list[str]:
    """Draw the second sequence of a diff beside the ``first``.

    Most often it is a changed copy of the first: a line given other white
    space or replaced, lines put in or taken out, and a run of lines
    repeated or moved; a copy with no edit is the first itself. Now and then
    it is empty, or a sequence of its own.
    """
    drawn = generator.random()
    if drawn < 0.05:
        return []
    if drawn < 0.15:
        return lines(generator, known)
    changed = list(first)
    edits = 0 if generator.random() < 0.1 else generator.randint(1, _DIFF_EDITS)
    for _ in range(edits):
        at = generator.randint(0, len(changed))
        run = generator.randint(1, _DIFF_RUN)
        edit = generator.randrange(6)
        if (edit == 0) and (at < len(changed)):
            changed[at] = _respaced(generator, changed[at])
        elif (edit == 1) and (at < len(changed)):
            changed[at] = _diff_line(generator, known)
        elif edit == 2:
            changed[at:at] = [_diff_line(generator, known) for _ in range(run)]
        elif edit == 3:
            del changed[at : at + run]
        elif edit == 4:
            changed[at:at] = changed[at : at + run]
        else:
            moved = changed[at : at + run]
            del changed[at : at + run]
            to = generator.randint(0, len(changed))
            changed[to:to] = moved
    return changed


def path(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a path: names and parts that are none, between separators.

    A path may open with one separator, two or three, or with a ``.`` or a
    ``..`` part, and may end with a separator, two, or a ``.`` or a ``..``
    part. A separator may be doubled. Now and then it is very long: hundreds
    of parts, or a name longer than a file system holds.
    """
    return generator.choice(_PATH_ANCHORS) + _path_body(generator)


def absolute(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw an absolute path: one separator, two or three, then the parts of a path."""
    return generator.choice(_ABSOLUTE_ANCHORS) + _path_body(generator)


def path_start(generator: random.Random, known: Sequence[Any], path: str) -> str:
    """Draw a path that the path ``path`` is read from, written beside it.

    Most share a beginning with ``path``: its parts up to one of them, now
    and then with others after or with one in another case, spelled with
    other separators and another end. The rest are drawn alone. Each is
    absolute where ``path`` is, and one drawn alone beside a relative path
    is now and then absolute.
    """
    if generator.random() < 0.15:
        drawn = generator.choice(_PATH_ANCHORS) + _path_body(generator)
    else:
        parts = path.split('/')
        kept = parts[: generator.randint(0, len(parts))]
        for _ in range(generator.choice((0, 0, 0, 1, 2))):
            kept.append(generator.choice(_PATH_PARTS))
        if kept and (generator.random() < 0.1):
            # a part in another case, which names another path
            at = generator.randrange(len(kept))
            kept[at] = kept[at].swapcase()
        drawn = generator.choice(_PATH_SEPARATORS).join(kept)
        drawn += generator.choice(_PATH_ENDS)
    if path.startswith('/') and not drawn.startswith('/'):
        return '/' + drawn
    return drawn


def path_name(generator: random.Random, known: Sequence[Any], path: str) -> str:
    """Draw a name the path ``path`` is given in place of its own, written beside it.

    Most are the last part of ``path`` with ``.md`` after it, as v1 names
    the page beside a folder; the rest are names, and texts that are none.
    """
    if generator.random() < 0.6:
        return path.rstrip('/').rpartition('/')[2] + '.md'
    return generator.choice(_PATH_NAMES)


def suffix(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a suffix a path is given in place of its own: none, one, or a text that is none."""
    return generator.choice(_SUFFIXES)


def tree(generator: random.Random, known: Sequence[Any]) -> list[list[str]]:
    """Draw a tree of folders, files and links, each entry after its folder.

    An entry is ``dir`` or ``file`` and its path, or ``link``, its path and
    its target. A target is read from the link's folder: it is a path below
    the tree, read from the tree's root; the link itself or another name in
    its folder, which may close a loop; or parts that climb out of the folder
    and come down by names that may not be there, in another case or normal
    form.
    """
    folders = ['']
    taken: list[str] = []
    entries: list[list[str]] = []
    for _ in range(generator.randint(0, _TREE_ENTRIES)):
        folder = generator.choice(folders)
        free = [name for name in _TREE_NAMES if _below(folder, name) not in taken]
        if not free:
            continue
        entry = _below(folder, generator.choice(free))
        taken.append(entry)
        drawn = generator.random()
        if drawn < 0.4:
            folders.append(entry)
            entries.append(['dir', entry])
        elif drawn < 0.6:
            entries.append(['file', entry])
        else:
            entries.append(['link', entry, _target(generator, folder, taken)])
    return entries


def tree_path(generator: random.Random, known: Sequence[Any], tree: Any) -> str:
    """Draw a path below the tree ``tree``, written beside it.

    Most open with the path of an entry of the tree. The parts after it are
    names of the tree, now and then in another case or normal form, names
    the tree does not hold, and ``.``, ``..`` and empty parts. Now and then a
    part holds a NUL, or is a name longer than a file system holds.
    """
    parts = []
    if tree and (generator.random() < 0.6):
        parts.append(generator.choice(tree)[1])
    for _ in range(generator.randint(0, _TREE_PATH_PARTS)):
        drawn = generator.random()
        if drawn < 0.015:
            parts.append('a\x00')
        elif drawn < 0.03:
            parts.append('n' * _LONG_NAME)
        else:
            parts.append(_tree_part(generator))
    return '/'.join(parts)


def glob(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a gitignore-style glob, as a wiki's exclude patterns hold one.

    A glob is segments between separators. A segment is ``**`` now and
    then, and otherwise pieces: wildcards, classes of fnmatch's form, among
    them ones drawn a character at a time, and names. A glob may open and
    end with a separator or two, and with white space.
    """
    segments = []
    for _ in range(generator.randint(1, _GLOB_SEGMENTS)):
        if generator.random() < 0.15:
            segments.append('**')
            continue
        pieces = []
        for _ in range(generator.randint(1, _GLOB_PIECES)):
            drawn = generator.random()
            if drawn < 0.25:
                pieces.append(generator.choice(_GLOB_WILDCARDS))
            elif drawn < 0.45:
                pieces.append(generator.choice(_GLOB_CLASSES))
            elif drawn < 0.6:
                pieces.append(_glob_class(generator))
            else:
                pieces.append(generator.choice(_GLOB_NAMES))
        segments.append(''.join(pieces))
    opening = generator.choice(_GLOB_ENDS) + generator.choice(('', '', '', '/', '//'))
    ending = generator.choice(('', '', '', '/', '//')) + generator.choice(_GLOB_ENDS)
    return opening + '/'.join(segments) + ending


def root_path(generator: random.Random, known: Sequence[Any], pattern: str) -> str:
    """Draw a root-relative path, written beside the glob ``pattern``.

    Most are drawn to match it (:func:`_filled`); the rest are folder names
    alone. Either may take a folder below it, and either may open or end
    with a separator, as no path a walk spells does.
    """
    if generator.random() < 0.6:
        drawn = _filled(generator, pattern)
    else:
        count = generator.randint(0, 3)
        drawn = '/'.join(generator.choice(_GLOB_FOLDERS) for _ in range(count))
    if generator.random() < 0.2:
        drawn += '/' + generator.choice(_GLOB_FOLDERS)
    if generator.random() < 0.1:
        drawn = generator.choice(('/', '//')) + drawn
    if generator.random() < 0.1:
        drawn += '/'
    return drawn


def globs(generator: random.Random, known: Sequence[Any]) -> list[str]:
    """Draw a wiki's exclude patterns, now and then one listed twice.

    They are globs, and globs that hold no wildcard. Now and then they are
    some of those a corpus lists, where the run reads one.
    """
    lists = [held for held in known if held]
    if lists and (generator.random() < 0.2):
        held = generator.choice(lists)
        return generator.sample(held, min(len(held), generator.randint(1, _GLOB_LIST)))
    patterns: list[str] = []
    for _ in range(generator.randint(0, _GLOB_LIST)):
        drawn = generator.random()
        if patterns and (drawn < 0.1):
            patterns.append(generator.choice(patterns))
        elif drawn < 0.4:
            count = generator.randint(1, 2)
            names = '/'.join(generator.choice(_GLOB_FOLDERS) for _ in range(count))
            opening = generator.choice(('', '', '/'))
            patterns.append(opening + names + generator.choice(('', '', '/')))
        else:
            patterns.append(glob(generator, ()))
    return patterns


def root_paths(
    generator: random.Random,
    known: Sequence[Any],
    patterns: list[str],
) -> list[str]:
    """Draw the paths of a tree, written beside the exclude patterns ``patterns``.

    Each is spelled as a walk spells a path: no part is empty, ``.`` or
    ``..``. Most are drawn to match one of the patterns (:func:`_filled`);
    the rest are paths a corpus holds, where the run reads one, or folder
    names alone. Each may take a folder below it.
    """
    held = [path for paths in known for path in paths]
    drawn_paths = []
    for _ in range(generator.randint(1, _PATH_LIST)):
        drawn = generator.random()
        if patterns and (drawn < 0.6):
            path = _filled(generator, generator.choice(patterns))
        elif held and (drawn < 0.8):
            path = generator.choice(held)
        else:
            count = generator.randint(1, 3)
            path = '/'.join(generator.choice(_GLOB_FOLDERS) for _ in range(count))
        if generator.random() < 0.3:
            path += '/' + generator.choice(_GLOB_FOLDERS)
        parts = [part for part in path.split('/') if part not in ('', '.', '..')]
        drawn_paths.append('/'.join(parts))
    return drawn_paths


def cut_tree(value: str) -> list[dict[str, Any]]:
    """Return the case a value of :data:`TREES` gives: its patterns and paths."""
    return [json.loads(value)]


def cut_root(value: str) -> list[dict[str, Any]]:
    """Return the case a value of :data:`ROOTS` gives: a wiki's root and the folder a walk starts from."""
    return [json.loads(value)]


def cut_wiki_root(value: str) -> list[str]:
    """Return the part a value of :data:`ROOTS` gives a function that takes a wiki's root alone: the root."""
    return [json.loads(value)['root']]


def wiki_root(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a wiki's root on disk: one of those the pool of roots holds."""
    return generator.choice(known)


def entry_name(generator: random.Random, known: Sequence[Any], root: str) -> str:
    """Draw a name a user types for an entry below the wiki's root ``root``, written beside it.

    Most name an entry of the tree on disk, a link among them and one a
    dot, a pattern or the fence takes out, and change it up to twice: a
    name of it in another case, the decomposed normal form, a ``/`` at its
    end, ``./`` before it, a ``..`` part inside or before it, ``.md`` added
    or taken off, its last name alone, the name of the root's own folder
    before it, a missing name in place of its last or below it, or the
    root's path before it. The rest name no entry: a blank name, the root
    by a dot, the folder above it, or an absolute path.
    """
    entries = _entries(root)
    if (not entries) or (generator.random() < 0.06):
        return generator.choice(_ENTRY_ODD)
    name, _ = generator.choice(entries)
    for _ in range(generator.randint(0, _ENTRY_CHANGES)):
        name = _changed_entry(generator, name, root)
    return name


def entry_path(generator: random.Random, known: Sequence[Any], root: str) -> str:
    """Draw the path of an entry below the wiki's root ``root``, as a walk spells it, written beside it.

    Each is an entry of the tree on disk, a link among them and one a dot,
    a pattern or the fence takes out, or now and then the root itself.
    """
    entries = _entries(root)
    if (not entries) or (generator.random() < 0.05):
        return ''
    return generator.choice(entries)[0]


def link_target(generator: random.Random, known: Sequence[Any], root: str) -> str:
    """Draw the target of a link row below the wiki's root ``root``, written beside it.

    Most are an entry of the tree on disk with ``.md`` taken off, as a row
    spells a page; the rest are an entry as it is, with ``.md`` added, or
    changed as a typed name is (:func:`entry_name`).
    """
    entries = _entries(root)
    drawn = generator.random()
    if (not entries) or (drawn < 0.05):
        return generator.choice(_ENTRY_ODD)
    target, _ = generator.choice(entries)
    if drawn < 0.6:
        return target.removesuffix('.md')
    if drawn < 0.75:
        return target
    if drawn < 0.85:
        return f'{target}.md'
    return _changed_entry(generator, target, root)


def link_text(generator: random.Random, known: Sequence[Any], root: str) -> str:
    """Draw the target of a link a page writes below the wiki's root ``root``, written beside it.

    About half name a folder the settings of the wiki list in
    ``links.external``, or an entry below it, spelled through the ``..``
    the setting writes; some leave the root for a folder no setting names,
    beside the root or above it; the rest name an entry of the tree below
    the root, now and then through ``./`` or the root's own folder. Each
    then may lose or gain ``.md``, end in ``/``, be spelled from the file
    system's root, or change as a typed name is (:func:`entry_name`). A few
    name no entry at all.
    """
    folders = _link_folders(root)
    drawn = generator.random()
    if drawn < 0.05:
        return generator.choice(_LINK_ODD)
    if folders and (drawn < 0.5):
        folder = generator.choice(folders).removesuffix('/')
        entries = _entries(os.path.normpath(os.path.join(root, folder)))
        if entries and (generator.random() < 0.85):
            entry, _ = generator.choice(entries)
            target = f'{folder}/{entry}'
        else:
            target = folder
    elif drawn < 0.6:
        climbs = ['..'] * generator.randint(1, 3)
        target = '/'.join([*climbs, _LINK_ELSEWHERE, 'page'])
    else:
        entries = _entries(root)
        if not entries:
            return generator.choice(_LINK_ODD)
        target, _ = generator.choice(entries)
        if generator.random() < 0.3:
            above = f'../{os.path.basename(root)}/{target}'
            target = generator.choice((f'./{target}', above))
    changed = generator.random()
    if changed < 0.4:
        return target.removesuffix('.md')
    if changed < 0.5:
        return f'{target}.md'
    if changed < 0.55:
        return f'{target}/'
    if changed < 0.6:
        return os.path.normpath(os.path.join(root, target))
    if changed < 0.7:
        return _changed_entry(generator, target, root)
    return target


def linked_path(generator: random.Random, known: Sequence[Any], root: str) -> str:
    """Draw the path of a markdown file below the wiki's root ``root``, a page or an index, as a walk spells it, written beside it.

    Each is a file of the tree on disk whose text reads as UTF-8, one a dot,
    a pattern or the fence takes out among them, or else the root's index.
    """
    files = _linked_files(root)
    if not files:
        return '_index.md'
    return generator.choice(files)


def linked_content(
    generator: random.Random,
    known: Sequence[Any],
    root: str,
) -> Optional[str]:
    """Draw the prose ``lint`` scans for wikilinks, written beside the wiki's root ``root``: most often ``None``, the file's own, else the lines of a page with links put among them.

    A link names a target a page writes (:func:`link_text`), now and then
    the target of an earlier link again, and takes an anchor, a display
    text, the escaped pipe of a table, white space at either end or the
    ``!`` of an embed; a few links are junk no target is read from. Each sits
    in a line of prose, or in a code span, a comment, an indented code block,
    a fenced block or a ``no-lint`` region, which the check passes over.
    """
    if generator.random() < 0.4:
        return None
    lines = markdown(generator, ()).split(_NEWLINE)
    targets: list[str] = []
    for _ in range(generator.randint(1, _LINKED_LINKS)):
        at = generator.randint(0, len(lines))
        lines[at:at] = _linked_line(generator, root, targets).split(_NEWLINE)
    return _NEWLINE.join(lines)


def undrawn(generator: random.Random, known: Sequence[Any], *beside: Any) -> Any:
    """Refuse to draw a value of a function :data:`UNDRAWN` names.

    Raises:
        ValueError: Always: such a function takes the cases of its pool
            alone.

    """
    raise ValueError('A walk is put to the cases of its pool alone.')


def scalar(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the value of a scalar, as the resolver, the constructor and a writer take it.

    Most are near a pattern of the loader's resolver: the boolean and null
    words, the keys of the loader's own, integers in each base, floats with
    exponents, infinities and NaNs, sexagesimal numbers, digit runs either
    side of Python's limit, and timestamps with dates, times and offsets
    either side of what the constructor builds. Others are quoted, with the
    escapes of a double-quoted scalar, changed from a value the tests give,
    or a value the resolver selects no pattern for. Each may then take
    white space, a line break or a character that reads as structure at
    either end or inside, or lose one.
    """
    drawn = generator.random()
    if drawn < 0.02:
        return generator.choice(_SCALAR_FIXED)
    if known and (drawn < 0.1):
        value = _changed(generator, known, breaks=True)
    elif drawn < 0.2:
        value = _quoted_scalar(generator, known)
    elif drawn < 0.28:
        value = generator.choice((*_SCALAR_WORDS, *_SCALAR_KEYS))
    elif drawn < 0.5:
        value = _scalar_int(generator)
    elif drawn < 0.7:
        value = _scalar_float(generator)
    elif drawn < 0.92:
        value = _scalar_timestamp(generator)
    else:
        length = generator.randint(0, _SCALAR_LENGTH)
        value = ''.join(generator.choice(_SCALAR_ALPHABET) for _ in range(length))
    return _touched(generator, value)


def fielded(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a block as a reader of one field meets it, with a field of the grammar of a line most often.

    The block is drawn as a block is. Half of them take a field of a key a
    block holds, after node properties now and then, with a value on its key
    line or none, a comment alone among them, and lines below it, items and
    comments among them, at the start of a line inside the fences. One in
    five then ends its document above the closing fence, with comments
    after the end or none.
    """
    lines = block(generator, known).split(_NEWLINE)
    if generator.random() < 0.5:
        planted = field(generator, generator.choice(_BLOCK_KEYS))
        at = generator.randint(min(1, len(lines)), max(1, len(lines) - 1))
        lines[at:at] = planted.removesuffix(_NEWLINE).split(_NEWLINE)
    if (len(lines) > 1) and (generator.random() < 0.2):
        ending = [generator.choice(_EPILOGUE[:5])]
        ending.extend(
            generator.choice(_EPILOGUE[5:9]) for _ in range(generator.randint(0, 2))
        )
        lines[-1:-1] = ending
    return _NEWLINE.join(lines)


def block_key(generator: random.Random, known: Sequence[Any], frontmatter: str) -> str:
    """Draw the key of a field of ``frontmatter``: most often one it holds, now and then one it does not.

    A held key is what a line of the block holds before its first colon,
    without the node properties and the quotes around it, so it is one the
    line grammar or a strict reader reads, or a near miss of one. A key the
    block may not hold is a key of the grammar of a block, among them those
    a repair writes, or one drawn as the key of a pattern is.
    """
    held = []
    for opening in keys(frontmatter):
        opening = _PROPERTIES.sub('', opening)
        if (len(opening) > 1) and (opening[0] == opening[-1]) and (opening[0] in '"\''):
            opening = opening[1:-1]
        held.append(opening)
    drawn = generator.random()
    if held and (drawn < 0.75):
        return generator.choice(held)
    if drawn < 0.9:
        return generator.choice(_BLOCK_KEYS)
    return key(generator, known)


def repair(
    generator: random.Random,
    known: Mapping[str, Sequence[Any]],
    given: Mapping[str, Any],
) -> Generator[Asked, Mapping[str, Any], dict[str, Any]]:
    """Draw a block and what a repair writes of it, which v1 is asked for.

    A ``before`` that is given, such as a block of a corpus, takes the
    ``after`` a planner passes: what v1's repair writes of it under the
    options a planner gives, with a drawn page name and stamp, and then
    with its stamp written again as a planner writes it.
    A drawn ``before`` is drawn as a block is, and then one in five has
    the value of a key the tool owns open a quote that folds the lines
    below it in, key lines among them, closed some lines down or never, and
    some take a title or a category with no value, which a repair removes.
    One in twenty is then a block no planner repairs, which ends in a quoted
    value of a key the tool owns that v1 may read as no text at all: its
    body indented as a whole, or its closing fence cut. Its ``after`` is
    most often what v1's repair writes of it, under the options a planner
    gives or others, restamped or not. One in four of those is changed: a
    quote opens the value of one of its key lines and swallows the key
    lines below it, closed some lines down or never, or a few characters
    change. The rest are ``before`` itself or an unrelated block, one a
    test gives or a drawn one. Where v1 raises on the repair, ``after`` is
    ``before``.
    """
    before = given.get('before')
    planner = before is not None
    if before is None:
        before = block(generator, known['before'])
        if generator.random() < 0.2:
            before = _swallowed(generator, before, _OWNED)
        if generator.random() < 0.15:
            lines = before.split(_NEWLINE)
            at = generator.randint(min(1, len(lines)), max(1, len(lines) - 1))
            lines.insert(at, generator.choice(_UNSET))
            before = _NEWLINE.join(lines)
        if generator.random() < 0.05:
            before = _unplanned(generator, before)
        drawn = generator.random()
        if drawn < 0.05:
            return {'before': before, 'after': before}
        if drawn < 0.12:
            return {'before': before, 'after': block(generator, known['after'])}
    planned = planner or (generator.random() < 0.8)
    options = {
        option: planned or (generator.random() < 0.5)
        for option in ('title', 'category', 'order')
    }
    stamp = generator.choice(_STAMPS)
    args = {'frontmatter': before, 'name': name(generator, ()), 'now': stamp, **options}
    answer = yield Asked(name='repair_frontmatter', args=args)
    after = answer.get('returned')
    if not isinstance(after, str):
        return {'before': before, 'after': before}
    if planner or (generator.random() < 0.8):
        args = {'frontmatter': after, 'now': stamp}
        answer = yield Asked(name='restamp_updated', args=args)
        restamped = answer.get('returned')
        if isinstance(restamped, str):
            after = restamped
    if planner:
        return {'before': before, 'after': after}
    changed = generator.random()
    if changed < 0.15:
        after = _swallowed(generator, after, ())
    elif changed < 0.25:
        after = _changed(generator, [after], breaks=True)
    return {'before': before, 'after': after}


def read_block(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a block as a reader of its fields meets it: one drawn as a reader of one field meets it, or fields of the keys v1 reads.

    Half the blocks are drawn as :func:`fielded` draws one. The others hold
    a few fields of the keys v1 reads, in the spellings each reader tells
    apart, with a comment or a blank line between two now and then, so most
    of them compose. One in twenty opens its body with two byte order marks,
    after which v1 names each key line a line early. One in four also takes
    a part a strict reader rejects, so that the line grammar reads the same
    fields, and one in twenty ends with the header of a block scalar and no
    closing fence.
    """
    if generator.random() < 0.5:
        return fielded(generator, known)
    lines = ['---']
    for _ in range(generator.randint(1, 5)):
        if generator.random() < 0.2:
            lines.append(generator.choice(_READ_BETWEEN))
        key = generator.choice(_READ_KEYS)
        lines.append(f'{key}: {generator.choice(_READ_VALUES)}')
    if generator.random() < 0.05:
        lines[1] = _READ_MARKS + lines[1]
    if generator.random() < 0.25:
        faulty = f'{generator.choice(_BLOCK_KEYS)}: {generator.choice(_BLOCK_FAULTY)}'
        lines.insert(generator.randint(1, len(lines)), faulty)
    if generator.random() < 0.05:
        key = generator.choice(_READ_KEYS)
        lines.append(f'{key}: {generator.choice(_READ_HEADERS)}')
    else:
        lines.append('---')
    return _NEWLINE.join(lines)


def line_key(
    generator: random.Random, known: Sequence[Any], line: str
) -> Optional[str]:
    """Draw what a search of one line of a block knows of the key the line opens.

    Most often it is what the line holds before its first colon, without
    the node properties and the quotes around it, as a strict reader names
    the key a line opens; now and then nothing, which leaves the key to the
    line grammar, the empty text, which says the line opens no key, or a key
    drawn as the key of a pattern is.
    """
    drawn = generator.random()
    if drawn < 0.25:
        return None
    if drawn < 0.4:
        return ''
    held = [_PROPERTIES.sub('', opening) for opening in keys(line)]
    if held and (drawn < 0.85):
        opening = held[0]
        if (len(opening) > 1) and (opening[0] == opening[-1]) and (opening[0] in '"\''):
            opening = opening[1:-1]
        return opening
    return key(generator, known)


def page_lines(
    generator: random.Random, known: Sequence[Any], frontmatter: str
) -> list[str]:
    """Draw the lines of the file ``frontmatter`` opens, as a search splits it or lint masks it.

    The lines are those of the block and most often those of a body below
    it. Now and then a line of the block is blanked or written otherwise, as
    a mask blanks a fence inside a block scalar, and now and then the lines
    end above the end of the block, which v1 reads past.
    """
    lines = frontmatter.split(_NEWLINE)
    if generator.random() < 0.7:
        lines.extend(text(generator, ()).split(_NEWLINE))
    drawn = generator.random()
    if (drawn < 0.15) and (len(lines) > 1):
        at = generator.randint(1, len(lines) - 1)
        lines[at] = '' if generator.random() < 0.5 else block_line(generator, ())
    elif drawn < 0.2:
        lines = lines[: generator.randint(0, len(lines))]
    return lines


def field_keys(
    generator: random.Random, known: Sequence[Any], frontmatter: str
) -> list[str]:
    """Draw the keys whose fields a search or lint reads lines of: none, ``desc`` alone, or a few keys of ``frontmatter`` as :func:`block_key` draws one."""
    drawn = generator.random()
    if drawn < 0.1:
        return []
    if drawn < 0.3:
        return ['desc']
    count = generator.randint(1, 3)
    return [block_key(generator, (), frontmatter) for _ in range(count)]


def now(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the stamp a writer is given: a clock's, one a timestamp format renders, or a value a plain scalar would misread.

    A rendered stamp is what ``strftime`` writes of an instant in a format
    drawn as a timestamp format is, at UTC or at an offset from it, and now
    and then of a format that holds a backslash, which a writer writes as it
    stands. A value a plain scalar would misread is drawn as a scalar is.
    """
    drawn = generator.random()
    if known and (drawn < 0.1):
        return _changed(generator, known, breaks=False)
    if drawn < 0.3:
        return generator.choice(_STAMPS)
    if drawn < 0.7:
        parts = _stamp_parts(stamp_format(generator, ()))
        if generator.random() < 0.3:
            parts.insert(
                generator.randint(0, len(parts)), generator.choice(_BACKSLASHED)
            )
        offset = dt.timedelta(minutes=generator.choice(_RENDER_OFFSETS))
        first, last = (_instant(year, 1, 1, 0, 0) for year in _CHANGING_YEARS)
        moment = dt.datetime.fromtimestamp(
            generator.randint(first, last), dt.timezone(offset)
        )
        return moment.strftime(''.join(parts))
    return scalar(generator, ())


def page_name(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the name of a new page: a known one changed, words of a page, or a value a plain scalar would misread."""
    drawn = generator.random()
    if known and (drawn < 0.2):
        return _changed(generator, known, breaks=False)
    if drawn < 0.6:
        return name(generator, ())
    return scalar(generator, ())


def block_desc(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the description of a new page: the placeholder, one line, or lines a literal block scalar takes.

    One line is a known description changed or a value a plain scalar would
    misread. Lines are those of a description of an index, or lines with
    white space before and after them, the first line of content after
    blank ones now and then and opening with a space or a tab, and now and
    then a character that leaves the description a double-quoted scalar.
    """
    drawn = generator.random()
    if drawn < 0.1:
        return '...'
    if known and (drawn < 0.25):
        return _changed(generator, known, breaks=True)
    if drawn < 0.4:
        return scalar(generator, ())
    if drawn < 0.55:
        return desc(generator, ())
    lines = [
        generator.choice(_DESC_MARGINS)
        + generator.choice(_DESC_PIECES)
        + generator.choice(_DESC_ENDS)
        for _ in range(generator.randint(2, _DESC_LINES_DRAWN))
    ]
    if generator.random() < 0.1:
        at = generator.randrange(len(lines))
        lines[at] += generator.choice(_DESC_CONTROLS)
    return _NEWLINE.join(lines)


def stamped(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a block as a writer of a stamp meets it, with fields of the stamps most often.

    The block is drawn as a block is. Most take a field of a stamp or two,
    after node properties now and then, with no value, comments alone,
    properties over nothing, a stamp, or a value that runs over lines, and
    lines below it, comments, items and the stamp continued among them. One
    in ten ends the key line of such a field with a carriage return, and one
    in ten ends every line of the block with one. One in twenty has the key
    line of such a field in place of its closing fence, a field v1 splits
    past its end.
    """
    lines = block(generator, known).split(_NEWLINE)
    for _ in range(generator.choice((0, 1, 1, 1, 2))):
        key_line = _stamp_key_line(generator)
        if generator.random() < 0.1:
            key_line += '\r'
        count = generator.randint(0, _STAMP_FIELD_LINES)
        below = ''.join(generator.choice(_STAMP_FIELD_BELOW) for _ in range(count))
        at = generator.randint(min(1, len(lines)), max(1, len(lines) - 1))
        lines[at:at] = f'{key_line}{_NEWLINE}{below}'.removesuffix(_NEWLINE).split(
            _NEWLINE
        )
    if (len(lines) > 1) and (generator.random() < 0.05):
        lines[-1] = _stamp_key_line(generator)
    if generator.random() < 0.1:
        return '\r\n'.join(lines)
    return _NEWLINE.join(lines)


def repaired(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a block as a repair meets it, with fields of the keys a repair reads most often.

    Half the blocks are drawn as a block is, most of which a strict reader
    rejects; the others are fences around fields alone, most of which it
    accepts, so a planner's case that composes is common. Most take a field
    or a few of a name, a description, a title or a category, in the
    spellings the repair tells apart, now and then the same field twice in a
    row, as a repair of an unset title or category removes each copy up to
    one with a value; and blank lines, lines of white space and lines a byte
    order mark opens between the fields. Some end their document above the
    closing fence, with comments after the end or none.
    """
    if generator.random() < 0.5:
        lines = block(generator, known).split(_NEWLINE)
    else:
        lines = ['---', '---']
    for _ in range(generator.choice((0, 1, 2, 2, 3))):
        planted = [generator.choice(_REPAIR_FIELDS)]
        if generator.random() < 0.2:
            planted.append(generator.choice(_REPAIR_FIELDS))
        if generator.random() < 0.15:
            planted.append(planted[0])
        if generator.random() < 0.3:
            planted.insert(
                generator.randint(0, len(planted)), generator.choice(_REPAIR_BETWEEN)
            )
        at = generator.randint(min(1, len(lines)), max(1, len(lines) - 1))
        lines[at:at] = _NEWLINE.join(planted).split(_NEWLINE)
    if (len(lines) > 1) and (generator.random() < 0.15):
        ending = [generator.choice(_EPILOGUE[:5])]
        ending.extend(
            generator.choice(_EPILOGUE[5:9]) for _ in range(generator.randint(0, 2))
        )
        lines[-1:-1] = ending
    return _NEWLINE.join(lines)


def stamp_key(generator: random.Random, known: Sequence[Any], frontmatter: str) -> str:
    """Draw the key of the stamp a writer writes into ``frontmatter``: a stamp's most often, else a key of a field of the block."""
    if generator.random() < 0.7:
        return generator.choice(_STAMP_KEYS)
    return block_key(generator, known, frontmatter)


def stamp_before(
    generator: random.Random, known: Sequence[Any], key: str
) -> Optional[str]:
    """Draw the key before whose field a missing stamp of ``key`` is added, or none for the end of the block.

    Most often it is the one v1 pairs ``key`` with: ``updated`` for
    ``created``, which goes before it, and none for any other. The rest are
    none, a stamp's key, or a key of a block.
    """
    drawn = generator.random()
    if drawn < 0.7:
        return 'updated' if key == 'created' else None
    if drawn < 0.8:
        return None
    if drawn < 0.9:
        return generator.choice(_STAMP_KEYS)
    return generator.choice(_BLOCK_KEYS)


def seed_title(generator: random.Random, known: Sequence[Any]) -> Optional[str]:
    """Draw the title a block is seeded with: none for the placeholder, ``null``, a known one changed, words of a page, or a value a plain scalar would misread."""
    drawn = generator.random()
    if drawn < 0.4:
        return None
    if drawn < 0.45:
        return 'null'
    titles = [value for value in known if value]
    if titles and (drawn < 0.55):
        return _changed(generator, titles, breaks=False)
    if drawn < 0.75:
        return name(generator, ())
    return scalar(generator, ())


def index(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the text of an index: a known one with lines put in, or one written from its parts.

    A written index opens with a frontmatter block, closed or left open,
    blank lines and a heading, or with prose, and runs on with rows: with a
    description and with none, a category before a label, escaped as a
    formatter escapes them, with white space and the unit separator around
    them, and with lines that go on with a description, blank lines between
    them and rows a reader reads as no row. A delimiter, or what a formatter
    leaves in its place, or none, ends the rows, and user content follows.
    Now and then its lines end with a carriage return too.
    """
    if known and (generator.random() < 0.4):
        value = generator.choice(known)
        lines = value.split(_NEWLINE) if isinstance(value, str) else ['']
        for _ in range(generator.randint(1, _CHANGES)):
            at = generator.randint(0, len(lines))
            lines[at:at] = [index_line(generator, ())]
        return _NEWLINE.join(lines)
    lines = _fenced(generator) if generator.random() < 0.85 else []
    lines.extend(generator.choice(_BLANKS) for _ in range(generator.randint(0, 2)))
    if generator.random() < 0.2:
        lines.append(generator.choice(_INDEX_PROSE))
    if generator.random() < 0.8:
        lines.append(generator.choice(_HEADINGS))
    lines.extend(generator.choice(_BLANKS) for _ in range(generator.randint(0, 2)))
    lines.extend(_rows(generator))
    if generator.random() < 0.85:
        lines.append(generator.choice(_DELIMITERS))
    for _ in range(generator.randint(0, _CONTENT_LINES)):
        lines.append(index_line(generator, ()))
    end = '\r\n' if generator.random() < 0.05 else _NEWLINE
    return end.join(lines)


def index_line(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw one line of an index: a row, a row out of form, a line that goes on with a description, a delimiter, a heading or a blank line, or a known one changed."""
    if known and (generator.random() < 0.3):
        return _changed(generator, known, breaks=False)
    drawn = generator.random()
    if drawn < 0.4:
        return _row(generator)
    if drawn < 0.5:
        return generator.choice(_UNFORMED_ROWS).replace(_NEWLINE, ' ')
    if drawn < 0.7:
        return generator.choice(_CONTINUATIONS)
    if drawn < 0.8:
        return generator.choice(_DELIMITERS)
    if drawn < 0.85:
        return generator.choice(_HEADINGS)
    if drawn < 0.9:
        return generator.choice(_INDEX_PROSE)
    return generator.choice(_BLANKS)


def index_body(generator: random.Random, known: Sequence[Any]) -> list[str]:
    """Draw the lines below the block and the heading of an index: a known run with lines put in, or rows with what may follow them.

    The rows are those of :func:`index`, and a delimiter, a thematic break
    or prose, with blank lines before it or not, now and then ends them;
    some runs open with prose, which ends the run at once.
    """
    if known and (generator.random() < 0.4):
        value = generator.choice(known)
        lines = list(value) if isinstance(value, list) else []
        for _ in range(generator.randint(1, _CHANGES)):
            at = generator.randint(0, len(lines))
            lines[at:at] = [index_line(generator, ())]
        return lines
    lines = [generator.choice(_INDEX_PROSE)] if generator.random() < 0.1 else []
    lines.extend(_rows(generator))
    if generator.random() < 0.6:
        lines.extend(generator.choice(_BLANKS) for _ in range(generator.randint(0, 1)))
        lines.append(generator.choice((*_DELIMITERS, *_INDEX_PROSE)))
    lines.extend(index_line(generator, ()) for _ in range(generator.randint(0, 2)))
    return lines


def desc(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a description of several lines: a known one changed, or a first line and lines that go on with it.

    The lines that go on with it are those of :func:`index`: delimiters,
    rows, escaped rows and blank lines among them, each with white space
    around it or not.
    """
    if known and (generator.random() < 0.4):
        return _changed(generator, known, breaks=True)
    lines = [generator.choice(_DESCS)]
    for _ in range(generator.randint(0, _DESC_LINES)):
        line = index_line(generator, ())
        if generator.random() < 0.2:
            line = generator.choice(_BLANKS) + line + generator.choice(_BLANKS)
        lines.append(line)
    return _NEWLINE.join(lines)


def links(generator: random.Random, known: Sequence[Any]) -> list[dict[str, Any]]:
    """Draw the rows an index is written with, each a tuple of a target, a label and a description, in the marked form of a tuple.

    A known list takes a drawn row; a drawn one holds rows of a parent link,
    rows with no description, descriptions of several lines and ones that
    open with a line break.
    """
    if known and (generator.random() < 0.4):
        value = generator.choice(known)
        rows = list(value) if isinstance(value, list) else []
        rows.insert(generator.randint(0, len(rows)), _link(generator))
        return rows
    return [_link(generator) for _ in range(generator.randint(0, _ROWS))]


def delimiter(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the delimiter a reader or a writer of an index is given: most often v1's."""
    return generator.choice(_DELIMITER_ARGUMENTS)


def page(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the text of a page: a known one changed, an index, or a frontmatter block, closed or left open, and a body.

    The body is a text of any number of lines, and now and then holds a line
    that only looks like a fence of a block.
    """
    drawn = generator.random()
    if known and (drawn < 0.3):
        return _changed(generator, known, breaks=True)
    if drawn < 0.45:
        return index(generator, ())
    lines = _fenced(generator) if drawn < 0.9 else []
    body = text(generator, ())
    if generator.random() < 0.2:
        body = generator.choice(_FENCE_CLOSINGS) + _NEWLINE + body
    return _NEWLINE.join([*lines, body])


def planned_page(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the text of a page as a planner meets it: a known one changed, a block a repair meets above a body, a page drawn as a page is, or a body with no block.

    A body is drawn as the first heading reads a page, so it holds headings
    in and out of fenced code. A body with no block now and then opens with
    byte order marks, or with a fence no line may close.
    """
    drawn = generator.random()
    if known and (drawn < 0.25):
        return _changed(generator, known, breaks=True)
    body = markdown(generator, ())
    if drawn < 0.6:
        between = generator.choice((_NEWLINE, _NEWLINE, _NEWLINE * 2, ''))
        return repaired(generator, ()) + between + body
    if drawn < 0.75:
        return page(generator, ())
    if generator.random() < 0.3:
        body = '\ufeff' * generator.randint(1, 2) + body
    if generator.random() < 0.1:
        body = generator.choice(_FENCE_OPENINGS) + _NEWLINE + body
    return body


def page_path(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the path of a page below a wiki's root: names below up to two folders, the last most often with the suffix ``.md``."""
    count = generator.randint(0, _PAGE_FOLDERS)
    names = [generator.choice(_PAGE_PATH_NAMES) for _ in range(count + 1)]
    names[-1] += generator.choice(_PAGE_SUFFIXES)
    return '/'.join(names)


def plan_zone(generator: random.Random, known: Sequence[Any]) -> Optional[str]:
    """Draw the zone of a planner's stamps: most often ``None`` for UTC, else a key drawn as a zone's is."""
    if generator.random() < 0.6:
        return None
    return zone(generator, known)


def pinned_instant(
    generator: random.Random,
    known: Sequence[Any],
    zone: Optional[str] = None,
) -> int:
    """Draw an instant ``WIKI_FREEZE_TIME`` may pin, beside the key of a zone: one drawn as an instant is, and an end of the years the variable takes where that falls outside them."""
    moment = instant(generator, known, zone)
    if _PINNED_FIRST <= moment <= _PINNED_LAST:
        return moment
    return generator.choice((_PINNED_FIRST, _PINNED_LAST))


def conflicted_page(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the text of a page as the scans for merge conflict markers and the merge driver's hint read it: one drawn as a page's lines are, with the lines of a conflict, the hint, or lines only shaped like one put among them.

    The lines go anywhere, and so inside a fenced block and a ``no-lint``
    region now and then.
    """
    lines = markdown(generator, known).split(_NEWLINE)
    for _ in range(generator.choice((0, 1, 1, 2, 3))):
        at = generator.randint(0, len(lines))
        lines.insert(at, generator.choice(_CONFLICT_LINES))
    return _NEWLINE.join(lines)


def policy_format(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the format of a timestamp policy: one drawn as a timestamp format is that names no directive twice, which the settings refuse."""
    while True:
        format = stamp_format(generator, known)
        directives = re.findall(r'%.', format)
        if len(directives) == len(set(directives)):
            return format


def merge_side(generator: random.Random, known: Sequence[Any], format: str) -> str:
    """Draw the text of a page as one side of a merge holds it, its stamps in ``format``.

    Its block most often holds a ``created`` and an ``updated`` stamp, each
    written of one of a few instants at an offset, so two sides tie now and
    then, or drawn as a stamp in the format is, which may not read back;
    now and then quoted, valueless or missing. Now and then the page has
    no block.
    """
    if generator.random() < 0.05:
        return 'Text with no block.\n'
    lines = ['---', 'name: page']
    for key in _STAMP_KEYS:
        drawn = generator.random()
        if drawn < 0.1:
            continue
        if drawn < 0.15:
            lines.append(f'{key}:')
            continue
        if drawn < 0.3:
            value = stamp(generator, (), format)
        else:
            seconds = generator.choice(_MERGE_INSTANTS)
            offset = dt.timedelta(minutes=generator.choice(_RENDER_OFFSETS))
            moment = dt.datetime.fromtimestamp(seconds, tz=dt.timezone(offset))
            value = moment.strftime(format)
        if generator.random() < 0.5:
            value = "'" + value.replace("'", "''") + "'"
        lines.append(f'{key}: {value}')
    lines.append('---')
    return _NEWLINE.join(lines) + '\n\n# Page\n'


def written_stamp(generator: random.Random, known: Sequence[Any], format: str) -> str:
    """Draw the ``updated`` stamp of a file, written in ``format``: one of the instants of a merge's sides written at an offset, or a stamp drawn as one is."""
    if generator.random() < 0.2:
        return stamp(generator, (), format)
    seconds = generator.choice(_MERGE_INSTANTS)
    offset = dt.timedelta(minutes=generator.choice(_RENDER_OFFSETS))
    return dt.datetime.fromtimestamp(seconds, tz=dt.timezone(offset)).strftime(format)


def write_second(
    generator: random.Random,
    known: Sequence[Any],
    zone: Optional[str] = None,
) -> int:
    """Draw the second of a file's last write, beside the key of a zone: one near an instant of a merge's sides, now and then moved by the offset a stamp is written at, or one drawn as an instant is, inside the years a file system holds."""
    if generator.random() < 0.8:
        offset = 60 * generator.choice(_RENDER_OFFSETS)
        moved = generator.choice((0, offset)) + generator.choice(_WRITE_SHIFTS)
        return generator.choice(_MERGE_INSTANTS) + moved
    moment = instant(generator, known, zone)
    return min(max(moment, _WRITE_FIRST), _WRITE_LAST)


def write_nanoseconds(generator: random.Random, known: Sequence[Any]) -> int:
    """Draw the nanoseconds of the second of a file's last write: most often one a read to the microsecond rounds at an edge, else any."""
    if generator.random() < 0.7:
        return generator.choice(_WRITE_FRACTIONS)
    return generator.randrange(1_000_000_000)


def file_lines(generator: random.Random, known: Sequence[Any]) -> list[str]:
    """Draw the lines of a file, a text split at its newlines: a known one's with a fence or a blank line put in, or a page's."""
    if known and (generator.random() < 0.4):
        value = generator.choice(known)
        lines = list(value) if isinstance(value, list) else []
        for _ in range(generator.randint(1, _CHANGES)):
            at = generator.randint(0, len(lines))
            fence = (*_FENCE_OPENINGS, *_FENCE_CLOSINGS, *_BLANKS)
            lines[at:at] = [generator.choice(fence)]
        return lines
    return page(generator, ()).split(_NEWLINE)


def cut_file(text: str) -> list[list[str]]:
    """Return the lines of ``text`` as the one value it gives."""
    return [text.split(_NEWLINE)]


def cut_index_body(index: str) -> list[list[str]]:
    """Return the lines of ``index`` below its block, its heading and the blank lines around it, as the one value it gives."""
    lines = index.split(_NEWLINE)
    start = 0
    if lines and (lines[0].lstrip('\ufeff').strip() == '---'):
        closing = [at for at in range(1, len(lines)) if lines[at].rstrip() == '---']
        start = closing[0] + 1 if closing else 0
    body = lines[start:]
    while body and not body[0].strip():
        body.pop(0)
    if body and re.match(r'^#\s', body[0]):
        body.pop(0)
    while body and not body[0].strip():
        body.pop(0)
    return [body]


def cut_descs(index: str) -> list[str]:
    """Return the description of each row of ``index``, with the lines that go on with it."""
    return [row[2] for row in _index_rows(index)]


def cut_links(index: str) -> list[list[dict[str, Any]]]:
    """Return the rows of ``index``, each in the marked form of a tuple, as the one value it gives."""
    return [[_tuple(row) for row in _index_rows(index)]]


def markdown(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the text of a page as the masks, the first heading and the scans of lint read it: a known one with lines put in, or one written from lines.

    A line is a fence, a heading, a code span, a comment, a directive of a
    region, a list item, prose, indented code, an escaped wikilink, a line a
    hyphen ends or a blank one, each now and then with a code span, a comment
    or a control character put in it. Half the texts take the directives of
    a region or two around some of their lines, which may nest or overlap. A
    region now and then holds a start of its directive that spoils it, and a
    well-formed region of that directive follows it; a text with a region
    now and then ends with a start of a directive no region takes and then
    one of a directive a region closed, so that the starts it leaves open
    come in another order than their lines. A few texts end each line with a
    carriage return too, and some end with a line break.
    """
    if known and (generator.random() < 0.3):
        value = generator.choice(known)
        lines = value.split(_NEWLINE) if isinstance(value, str) else ['']
        for _ in range(generator.randint(1, _CHANGES)):
            at = generator.randint(0, len(lines))
            lines[at:at] = [_markdown_line(generator)]
        return _NEWLINE.join(lines)
    count = generator.randint(0, _MARKDOWN_LINES)
    lines = [_markdown_line(generator) for _ in range(count)]
    closed = []
    for _ in range(generator.choice(_REGION_COUNTS)):
        directive = generator.choice(_REGION_NAMES)
        start = generator.randint(0, len(lines))
        end = generator.randint(start, len(lines))
        if generator.random() < _REGION_SPOILED:
            lines.insert(end, f'<!-- start: {directive} -->')
            lines[end + 1 : end + 1] = [
                f'<!-- end: {directive} -->',
                f'<!-- start: {directive} -->',
                _markdown_line(generator),
                f'<!-- end: {directive} -->',
            ]
        else:
            lines.insert(end, f'<!-- end: {directive} -->')
        lines.insert(start, f'<!-- start: {directive} -->')
        closed.append(directive)
    if closed and (generator.random() < _REGION_LEFT_OPEN):
        opened = generator.choice(
            [name for name in _REGION_NAMES if name not in closed]
        )
        lines.append(f'<!-- start: {opened} -->')
        lines.append(f'<!-- start: {generator.choice(closed)} -->')
    end = '\r\n' if generator.random() < 0.05 else _NEWLINE
    text = end.join(lines)
    return text + _NEWLINE if generator.random() < 0.3 else text


def masks(
    parameter: str,
    chain: Sequence[str],
    *,
    raw: Optional[str] = None,
) -> Callable[..., Generator[Asked, Mapping[str, Any], dict[str, Any]]]:
    """Return the draw of a joint row whose ``parameter`` is a text v1's masks made.

    ``lint`` hands a scan, or a mask after the first, what v1's masks
    ``chain`` make of a page, in turn. A page that is given, an index of a
    corpus, is put to each of them on the reference side, and the scan is
    given what the last one answers, with the page itself as ``raw`` where
    the scan also reads the text it was masked from. A drawn case draws the
    text as a page is drawn, and ``raw`` beside it as the text it was masked
    from, as a row of kinds draws them.
    """

    def draw(
        generator: random.Random,
        known: Mapping[str, Sequence[Any]],
        given: Mapping[str, Any],
    ) -> Generator[Asked, Mapping[str, Any], dict[str, Any]]:
        page = given.get(parameter)
        if page is None:
            text = markdown(generator, known[parameter])
            args = {parameter: text}
            if raw is not None:
                args[raw] = unmasked(generator, known[raw], text)
            return args
        text = page
        for mask in chain:
            answer = yield Asked(name=mask, args={'text': text})
            text = answer.get('returned', text)
        args = {parameter: text}
        if raw is not None:
            args[raw] = page
        return args

    return draw


def unmasked(generator: random.Random, known: Sequence[Any], masked: str) -> str:
    """Draw the text a masked text was masked from: its lines, now and then one fewer.

    A line now and then takes a code span before it, which a mask removed,
    and a blank line stands for a fence, a span or a line a fence blanked. A
    text one line short has a line its masked text has, which v1 reads past
    the end of.
    """
    lines = masked.split(_NEWLINE)
    for at, line in enumerate(lines):
        drawn = generator.random()
        if drawn < 0.1:
            lines[at] = generator.choice(_UNMASKED_SPANS) + line
        elif (drawn < 0.3) and not line.strip():
            lines[at] = generator.choice(_UNMASKED_BLANKS)
    if generator.random() < 0.03:
        lines.pop()
    return _NEWLINE.join(lines)


def linted_file(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the text of a file as lint's checks of one file read it: a known one with lines put in, or a block of the fields the checks read above the body of a page or of an index.

    A known file takes fields of a block, rows of an index or lines of a
    page anywhere among its lines. A written one most often opens with a
    block of the fields each check reads, a long desc now and then among
    them, or with a whole block of another shape; an index then holds a
    heading, rows whose descriptions the check of a row reads and a
    delimiter, and a page a heading or none. Each ends with the lines of a
    page as the masks and the scans read one, ``no-lint`` regions among
    them. A few end each line with a carriage return too, and a few with a
    start of a region on the last line.
    """
    drawn = generator.random()
    if known and (drawn < 0.25):
        value = generator.choice(known)
        lines = value.split(_NEWLINE) if isinstance(value, str) else ['']
        for _ in range(generator.randint(1, _CHANGES)):
            at = generator.randint(0, len(lines))
            lines[at:at] = _linted_line(generator).split(_NEWLINE)
        return _NEWLINE.join(lines)
    lines = _linted_block(generator) if drawn < 0.9 else []
    if generator.random() < 0.5:
        lines.extend(generator.choice(_BLANKS) for _ in range(generator.randint(0, 1)))
        if generator.random() < 0.8:
            lines.append(generator.choice(_HEADINGS))
        for _ in range(generator.randint(0, _ROWS)):
            if generator.random() < 0.6:
                row = generator.choice(_LINT_ROWS)
            else:
                row = _row(generator)
            lines.extend(row.split(_NEWLINE))
        if generator.random() < 0.85:
            lines.append(generator.choice(_DELIMITERS))
    elif generator.random() < 0.7:
        lines.extend(['', generator.choice(_MARKDOWN_HEADINGS)])
    lines.extend(markdown(generator, ()).split(_NEWLINE))
    end = '\r\n' if generator.random() < 0.05 else _NEWLINE
    text = end.join(lines)
    if generator.random() < 0.05:
        text += _NEWLINE + generator.choice(_MARKDOWN_DIRECTIVES[:4])
    return text


def linted_path(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the path of a file below a wiki's root as a check of one file reads it: a page or an index, in a folder or not."""
    return generator.choice(_LINTED_PATHS)


def planned_text(generator: random.Random, known: Sequence[Any], text: str) -> str:
    """Draw the text ``update`` would write to a file beside its ``text``: the text itself, or a changed copy of it.

    Most often ``text`` is first read as v1's planner reads a file, each
    carriage return a newline, so for a file whose lines end in carriage
    returns the text itself differs from the file in its line endings
    alone. A copy differs in its final newline alone, gains blank lines at
    its end, or has its lines changed as the second sequence of a diff is.
    """
    if generator.random() < 0.8:
        text = text.replace('\r\n', _NEWLINE).replace('\r', _NEWLINE)
    drawn = generator.random()
    if drawn < 0.35:
        return text
    if drawn < 0.5:
        return (
            text.removesuffix(_NEWLINE) if text.endswith(_NEWLINE) else text + _NEWLINE
        )
    if drawn < 0.6:
        return text + generator.choice((_NEWLINE, _NEWLINE * 3, '\n \n', '\n\t'))
    return _NEWLINE.join(changed_lines(generator, (), text.split(_NEWLINE)))


def refusal(generator: random.Random, known: Sequence[Any]) -> Optional[str]:
    """Draw the reason a planner keeps a file's block as written: most often none, else one of the planners' reasons."""
    if generator.random() < 0.7:
        return None
    return generator.choice(_REFUSALS)


def lint_format(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw the format of a wiki's timestamp policy as lint reads stamps by it: most often v1's default, else the default with an offset, a format of dates alone or a format drawn as a policy's is."""
    drawn = generator.random()
    if drawn < 0.7:
        return _DEFAULT_FORMAT
    if drawn < 0.8:
        return _ZONED_FORMAT
    if drawn < 0.9:
        return _DATE_FORMAT
    return policy_format(generator, known)


def applied(
    generator: random.Random,
    known: Mapping[str, Sequence[Any]],
    given: Mapping[str, Any],
) -> Generator[Asked, Mapping[str, Any], dict[str, Any]]:
    """Draw one file of a plan as its writer meets it: the text the plan read, the text it planned, the text the file holds by the write, and the stamp.

    A ``planned`` text that is given, a block or a page of a corpus, is
    planned of a file that holds it with its first line that opens with
    ``updated:`` cut to the key, as the plan read it and by the write, so
    the write stamps the page's own block. A drawn case most often draws
    the text read as a page a planner meets is, and plans what v1's planner
    of a page plans of it, which v1 is asked for; else it draws the planned
    text so, and reads a changed copy of it, the text itself, or no file,
    one a write makes. A planned text so drawn is now and then a page whose
    ``updated`` value holds what its stamp drops, an alias that pins the
    order of the fields or a quote or a bracket left open over a blank
    line, so the order of the stamp and the steps after it shows. A text a
    plan read or planned holds no carriage return, as a read with universal
    newlines leaves none. The file holds by the write the text read, now
    and then with carriage returns, the planned text, so too, a changed copy
    of either, or nothing. The stamp is drawn as a writer's is.
    """
    stamp = now(generator, known['now'])
    page = given.get('planned')
    if page is not None:
        read = _STAMP_LINE.sub(_STAMP_KEY, page, count=1)
        return {'baseline': read, 'planned': page, 'disk': read, 'now': stamp}
    planned = None
    if generator.random() < 0.5:
        baseline = _read(planned_page(generator, known['baseline']))
        args = {
            'text': baseline,
            'path': _PAGE_FILE,
            'instant': generator.choice(_PROBE_INSTANTS),
            'format': _DEFAULT_FORMAT,
            'zone': None,
            'titles_required': generator.random() < 0.2,
        }
        answer = yield Asked(name='plan_page', args=args)
        returned = answer.get('returned')
        if isinstance(returned, list):
            planned = returned[1]
    if planned is None:
        if generator.random() < 0.3:
            planned = _pinned(generator)
        else:
            planned = _read(planned_page(generator, known['planned']))
        drawn = generator.random()
        if drawn < 0.15:
            baseline = None
        elif drawn < 0.35:
            baseline = planned
        else:
            baseline = _read(_changed(generator, [planned], breaks=True))
    drawn = generator.random()
    if drawn < 0.4:
        disk = baseline
    elif drawn < 0.5:
        disk = None if baseline is None else baseline.replace(_NEWLINE, '\r\n')
    elif drawn < 0.65:
        disk = planned
    elif drawn < 0.7:
        disk = planned.replace(_NEWLINE, '\r\n')
    elif drawn < 0.9:
        disk = _changed(generator, [baseline or planned], breaks=True)
    else:
        disk = None
    return {'baseline': baseline, 'planned': planned, 'disk': disk, 'now': stamp}


#: a text on one line, a text of several, and a text of combining marks
LINE = Kind(name='line', draw=line)
TEXT = Kind(name='text', draw=text)
MARKS = Kind(name='marks', draw=marks)
#: a frontmatter block, the text of an index, and a YAML text: each also
#: takes every one a corpus holds
BLOCK = Kind(name='block', draw=block, pool=BLOCKS)
INDEX = Kind(name='index', draw=index, pool=INDEXES)
YAML = Kind(name='yaml', draw=yaml, pool=BLOCKS)
#: a pattern, which an engine may refuse where the judge calls it outside
#: the supported set; the flags it is judged and compiled under; a text it
#: runs over, drawn beside it; a replacement of its matches; and the flags of
#: a pattern a user wrote and the lines and page names it is put to
PATTERN = Kind(name='pattern', draw=pattern, judged='regex')
FLAGS = Kind(name='flags', draw=flags, judged='flags')
SUBJECT = Kind(name='subject', draw=subject, beside='pattern')
REPLACEMENT = Kind(name='replacement', draw=replacement)
USER_FLAGS = Kind(name='user flags', draw=user_flags, judged='flags')
TEXTS = Kind(name='texts', draw=texts, beside='pattern')
#: what a pattern of the page format runs over, a line or a text of several
#: lines, and the key a pattern is built for
PASSAGE = Kind(name='passage', draw=passage)
KEY = Kind(name='key', draw=key)
#: the key a pattern is built for, or none for the pattern of any key, and
#: a choice between two forms of a pattern
KEY_OR_NONE = Kind(name='key or none', draw=key_or_none)
BOOLEAN = Kind(name='boolean', draw=boolean)
#: a line of a block, a value a quote opens and where in a value a quoted
#: scalar opens; the key line of a field, the lines below it and the two
#: together; and the lines of a block. Each also takes those of every block
#: of a corpus, cut from it.
BLOCK_LINE = Kind(name='block line', draw=block_line, pool=BLOCKS, cut=cut_lines)
QUOTED_VALUE = Kind(name='quoted value', draw=quoted_value, pool=BLOCKS, cut=cut_quoted)
QUOTE_START = Kind(name='quote start', draw=quote_start, beside='value')
KEY_LINE = Kind(name='key line', draw=key_line, pool=BLOCKS, cut=cut_key_lines)
FIELD_BODY = Kind(name='field body', draw=field_body, pool=BLOCKS, cut=cut_bodies)
FIELD = Kind(name='field', draw=field_text, pool=BLOCKS, cut=cut_fields)
BLOCK_LINES = Kind(name='block lines', draw=block_lines, pool=BLOCKS, cut=cut_block)
BODY = Kind(name='body', draw=body, pool=BLOCKS, cut=cut_body)
#: a block a reader of one field is given, which also takes every one a
#: corpus holds; the key of a field of the block a case gives; and a block a
#: repair writes, which the row of the check of a repair draws beside the
#: block it read
FIELDED = Kind(name='fielded block', draw=fielded, pool=BLOCKS)
BLOCK_KEY = Kind(name='block key', draw=block_key, beside='frontmatter')
WRITTEN = Kind(name='written block', draw=block)
#: a block the readers of its fields are given, which also takes every one
#: a corpus holds; what a search knows of the key a line of a block opens,
#: drawn beside the line; and the lines of the file a block opens and the
#: keys whose lines are read, each drawn beside the block
READ = Kind(name='read block', draw=read_block, pool=BLOCKS)
LINE_KEY = Kind(name='line key', draw=line_key, beside='line')
PAGE_LINES = Kind(name='page lines', draw=page_lines, beside='frontmatter')
FIELD_KEYS = Kind(name='field keys', draw=field_keys, beside='frontmatter')
#: a block a writer of a stamp is given, which also takes every one a corpus
#: holds; the key of the stamp written into it, the key a missing one goes
#: before, and the stamp; the name and the description of a new page, which
#: also takes every description of a row of a corpus's index
STAMPED = Kind(name='stamped block', draw=stamped, pool=BLOCKS)
STAMP_KEY = Kind(name='stamp key', draw=stamp_key, beside='frontmatter')
STAMP_BEFORE = Kind(name='stamp before', draw=stamp_before, beside='key')
NOW = Kind(name='now', draw=now)
PAGE_NAME = Kind(name='page name', draw=page_name)
BLOCK_DESC = Kind(name='block desc', draw=block_desc, pool=INDEXES, cut=cut_descs)
#: a block a repair is given, which also takes every one a corpus holds; the
#: three options of a repair, each set in a corpus case as a planner sets it;
#: and the title a block is seeded with, or none for the placeholder
REPAIRED = Kind(name='repaired block', draw=repaired, pool=BLOCKS)
UNSET_TITLE = Kind(name='unset title', draw=boolean, fixed=True)
UNSET_CATEGORY = Kind(name='unset category', draw=boolean, fixed=True)
ORDER = Kind(name='order', draw=boolean, fixed=True)
SEED_TITLE = Kind(name='seed title', draw=seed_title)
#: the depth of flow collections a walk starts at, the quote a line above
#: leaves open, and v1's tuples of the spellings of no value
DEPTH = Kind(name='depth', draw=depth)
QUOTE = Kind(name='quote', draw=quote)
NULLS = Kind(name='nulls', draw=nulls)
#: a text with what ``repr`` escapes, what a strip strips, a word for the
#: case and the name rules, and lines with margins
QUOTED = Kind(name='quoted', draw=quoted)
CHARS = Kind(name='chars', draw=chars)
WORD = Kind(name='word', draw=word)
MARGINED = Kind(name='margined', draw=margined)
#: bytes a read decodes, an error number, the size of a tab and a position
#: that a slice starts or stops at
BYTES = Kind(name='bytes', draw=utf8)
ERRNO = Kind(name='errno', draw=errno)
TABSIZE = Kind(name='tabsize', draw=tabsize)
POSITION = Kind(name='position', draw=position)
#: a double, as the text ``float.hex`` writes, and a word count
DOUBLE = Kind(name='double', draw=double)
COUNT = Kind(name='count', draw=count)
#: a JSON text for the strict reader and one for ``json.loads``, each well
#: formed or with one or two faults, and the options of a writer
STRICT_JSON = Kind(name='strict_json', draw=strict_json, worded='json')
PLAIN_JSON = Kind(name='plain_json', draw=plain_json, worded='json')
INDENT = Kind(name='indent', draw=indent)
FLAG = Kind(name='flag', draw=flag)
#: a timestamp format, an instant in seconds since the epoch drawn beside
#: the key of a zone, the key, which an engine may refuse where the judge
#: finds no file of it on the search path and which may name a drawn zone
#: file, and a stamp written beside the format it is in
STAMP_FORMAT = Kind(name='stamp format', draw=stamp_format)
INSTANT = Kind(name='instant', draw=instant, beside='zone')
ZONE = Kind(name='zone', draw=zone, judged='zone', zone_file=tzif.read)
STAMP = Kind(name='stamp', draw=stamp, beside='format')
#: the text of a page a planner meets, which also takes every block a
#: corpus holds, or every page where the run reads them; the path of a page
#: below a wiki's root, the one of v1's page reads in a corpus case; and an
#: instant ``WIKI_FREEZE_TIME`` may pin, drawn beside the key of a zone,
#: which is UTC most often, so most pages are planned, and the database's
#: UTC in a corpus case, so every page is
PLANNED_PAGE = Kind(name='planned page', draw=planned_page, pool=BLOCKS, wider=PAGES)
PAGE_PATH = Kind(name='page path', draw=page_path, fixed='page.md')
PINNED = Kind(name='pinned instant', draw=pinned_instant, beside='zone')
#: an instant ``WIKI_FREEZE_TIME`` may pin, for a run under the zone its
#: wiki's settings name, which no draw knows
RUN_INSTANT = Kind(name='run instant', draw=pinned_instant)
#: what the writer of one file of a plan meets: the text the plan read, and
#: the text the file holds by the write, or none, which a joint row draws
#: beside the planned text, a page a planner meets
BASELINE = Kind(name='baseline', draw=planned_page)
ON_DISK = Kind(name='on disk', draw=planned_page)
PLAN_ZONE = Kind(
    name='plan zone',
    draw=plan_zone,
    judged='zone',
    fixed='UTC',
    zone_file=tzif.read,
)
#: the text of a page the scans for conflict markers and the merge driver's
#: hint read, an index of a corpus each, or a page where the run reads them
CONFLICTED_PAGE = Kind(
    name='conflicted page',
    draw=conflicted_page,
    pool=INDEXES,
    wider=PAGES,
)
#: the format of a timestamp policy, which names no directive twice; and a
#: side of a merge of a page, its stamps drawn beside that format
POLICY_FORMAT = Kind(name='policy format', draw=policy_format)
MERGE_SIDE = Kind(name='merge side', draw=merge_side, beside='format')
#: the ``updated`` stamp of a file, written beside the format; the second of
#: its last write, near the instant of its stamp or beside the key of a
#: zone; and the nanoseconds of that second
WRITTEN_STAMP = Kind(name='written stamp', draw=written_stamp, beside='format')
WRITE_SECOND = Kind(name='write second', draw=write_second, beside='zone')
WRITE_NANOSECONDS = Kind(name='write nanoseconds', draw=write_nanoseconds)
#: the bytes of a zone file, whole or with faults
ZONE_DATA = Kind(name='zone data', draw=zone_data)
#: the bytes of a settings file, any or one that holds a naming block, which
#: an engine may refuse where the judge calls its pattern or its zone outside
#: the supported set, and the names a naming policy is put to
SETTINGS_FILE = Kind(name='settings file', draw=settings_file, judged='settings')
NAMING_FILE = Kind(name='naming file', draw=naming_file, judged='settings')
POLICY_NAMES = Kind(name='policy names', draw=policy_names, beside='data')
#: a kind of v1's notices, and the fields of a notice of it, drawn beside it
NOTICE_KIND = Kind(name='notice kind', draw=notice_kind)
NOTICE_FIELDS = Kind(name='notice fields', draw=notice_fields, beside='kind')
#: the two sequences of lines a diff compares: the first, and the second
#: drawn beside it, most often a changed copy of it
LINES = Kind(name='lines', draw=lines)
CHANGED_LINES = Kind(name='changed lines', draw=changed_lines, beside='a')

#: a path; an absolute one; one a path is read from, which shares a beginning
#: with it; a name and a suffix a path is given in place of its own; a tree of
#: folders, files and links, and a path below it
PATH = Kind(name='path', draw=path)
ABSOLUTE = Kind(name='absolute path', draw=absolute)
PATH_START = Kind(name='path start', draw=path_start, beside='path')
PATH_NAME = Kind(name='path name', draw=path_name, beside='path')
SUFFIX = Kind(name='suffix', draw=suffix)
TREE = Kind(name='tree', draw=tree)
TREE_PATH = Kind(name='tree path', draw=tree_path, beside='tree')
#: a glob, and a root-relative path drawn beside it; a wiki's exclude
#: patterns, each corpus's beside every path of its tree, and the paths of a
#: tree drawn beside the patterns
GLOB = Kind(name='glob', draw=glob)
ROOT_PATH = Kind(name='root path', draw=root_path, beside='pattern')
GLOBS = Kind(name='globs', draw=globs, pool=TREES, cut=cut_tree, whole=True)
ROOT_PATHS = Kind(name='root paths', draw=root_paths, beside='patterns')
#: a wiki's root on disk, each root of a corpus and of a fixture family
#: beside each folder a walk starts from, and that folder
ROOT = Kind(name='root', draw=undrawn, pool=ROOTS, cut=cut_root, whole=True)
SCOPE = Kind(name='scope', draw=undrawn, beside='root')
#: a wiki's root on disk, each root of a corpus and of a fixture family; and
#: beside it, drawn from the tree on disk, a name a user types for an entry,
#: the path of an entry as a walk spells it, and the target of a link row
WIKI_ROOT = Kind(name='wiki root', draw=wiki_root, pool=ROOTS, cut=cut_wiki_root)
#: a wiki's root on disk as :data:`ROOT` gives one, and a copy of each with
#: every index deleted, which a plan builds again from the tree
PLAN_ROOT = Kind(
    name='plan root',
    draw=undrawn,
    pool=PLAN_ROOTS,
    cut=cut_root,
    whole=True,
)
ENTRY_NAME = Kind(name='entry name', draw=entry_name, beside='root')
ENTRY_PATH = Kind(name='entry path', draw=entry_path, beside='root')
LINK_TARGET = Kind(name='link target', draw=link_target, beside='root')
#: beside a wiki's root on disk, the target of a link a page writes, which
#: may leave the root for a folder its settings list in ``links.external``
LINK_TEXT = Kind(name='link text', draw=link_text, beside='root')
#: beside a wiki's root on disk, the path of a markdown file of its tree
#: whose prose ``lint`` scans for wikilinks, and that prose: the file's own,
#: or the lines of a page with links put among them
LINKED_PATH = Kind(name='linked path', draw=linked_path, beside='root')
LINKED_CONTENT = Kind(name='linked content', draw=linked_content, beside='root')
#: the value of a scalar
SCALAR = Kind(name='scalar', draw=scalar)
#: a line of an index, the lines below its block and heading, a description
#: of a row with the lines that go on with it, and the rows an index is
#: written with, each also taken from every index of a corpus, cut from it;
#: the delimiter of an index, v1's own in a corpus case, and v1's flag that
#: repairs a row, which every caller of v1 sets; and the text of a page and
#: the lines of a file, an index of a corpus each, or a page where the
#: run reads them
INDEX_LINE = Kind(name='index line', draw=index_line, pool=INDEXES, cut=cut_lines)
INDEX_BODY = Kind(name='index body', draw=index_body, pool=INDEXES, cut=cut_index_body)
DESC = Kind(name='desc', draw=desc, pool=INDEXES, cut=cut_descs)
LINKS = Kind(name='links', draw=links, pool=INDEXES, cut=cut_links)
DELIMITER = Kind(name='delimiter', draw=delimiter, fixed=_INDEX_DELIMITER)
REPAIR = Kind(name='repair', draw=always, fixed=True)
PAGE = Kind(name='page', draw=page, pool=INDEXES, wider=PAGES)
FILE_LINES = Kind(
    name='file lines',
    draw=file_lines,
    pool=INDEXES,
    wider=PAGES,
    cut=cut_file,
)
#: the text of a page as the masks, the first heading and the scans of lint
#: read it, an index of a corpus each, or a page where the run reads them,
#: which a scan and the masks after the first take as v1's masks make it,
#: and the text a masked one was masked from, the page itself in a corpus
#: case
MARKDOWN = Kind(name='markdown', draw=markdown, pool=INDEXES, wider=PAGES)
UNMASKED = Kind(name='unmasked', draw=unmasked, beside='masked', copied=True)
#: the text of a file lint's checks of one file read, an index of a corpus
#: each or a page where the run reads them, beside the path of its file; the
#: path of a drawn file; the text ``update`` would write to the file, its own
#: text in a corpus case; the reason a planner keeps its block as written, or
#: none; and the format of the wiki's timestamp policy, which a corpus case
#: takes as v1's default
LINTED_FILE = Kind(
    name='linted file',
    draw=linted_file,
    pool=INDEXES,
    wider=PAGES,
    located='path',
)
LINTED_PATH = Kind(name='linted path', draw=linted_path)
PLANNED_TEXT = Kind(name='planned text', draw=planned_text, beside='text', copied=True)
REFUSAL = Kind(name='refusal', draw=refusal)
LINT_FORMAT = Kind(name='lint format', draw=lint_format, fixed=_DEFAULT_FORMAT)
# the masks `lint` puts a page through before a scan reads it, or before the
# mask of comments, which the mask of indented code follows
_MASKED_BY = ('mask_code',)
# what each parameter of v1's repair of a block takes
_REPAIR_ROW = {
    'frontmatter': REPAIRED,
    'name': PAGE_NAME,
    'now': NOW,
    'title': UNSET_TITLE,
    'category': UNSET_CATEGORY,
    'order': ORDER,
}
#: what each parameter of a function takes, by the name the probe answers
#: for the function under and the name of the parameter
PARAMETERS: Mapping[str, Mapping[str, Kind]] = {
    'format_link': {'target': LINE, 'label': LINE, 'description': TEXT},
    'nfc': {'text': MARKS},
    'yaml_events': {'text': YAML},
    're_search': {'pattern': PATTERN, 'flags': FLAGS, 'text': SUBJECT},
    're_match': {'pattern': PATTERN, 'flags': FLAGS, 'text': SUBJECT},
    're_fullmatch': {'pattern': PATTERN, 'flags': FLAGS, 'text': SUBJECT},
    're_finditer': {'pattern': PATTERN, 'flags': FLAGS, 'text': SUBJECT},
    're_findall': {'pattern': PATTERN, 'flags': FLAGS, 'text': SUBJECT},
    're_split': {'pattern': PATTERN, 'flags': FLAGS, 'text': SUBJECT},
    're_sub': {
        'pattern': PATTERN,
        'flags': FLAGS,
        'text': SUBJECT,
        'repl': REPLACEMENT,
    },
    're_escape': {'text': TEXT},
    'regex_verdict': {'pattern': PATTERN, 'flags': USER_FLAGS, 'texts': TEXTS},
    '_key_pattern': {'key': KEY},
    'keyed_value': {'text': PASSAGE, 'key': KEY_OR_NONE},
    'field_extent': {'text': BLOCK, 'key': KEY},
    'valued_extent': {'text': BLOCK, 'key': KEY},
    'key_value': {'text': BLOCK, 'key': KEY},
    'plain_body': {'text': BLOCK, 'key': KEY, 'items': BOOLEAN},
    'block_body': {'text': BLOCK, 'key': KEY},
    'fold_lines': {'text': FIELD_BODY},
    '_uncommented': {'text': BLOCK_LINE, 'quote': QUOTE},
    '_properties': {'indicator': KEY_LINE},
    '_flow_depth': {'text': BLOCK_LINE, 'depth': DEPTH, 'quote': QUOTE},
    '_collection_text': {'text': FIELD},
    '_line_value': {'line': BLOCK_LINE},
    '_is_valueless': {'indicator': KEY_LINE, 'body': FIELD_BODY, 'nulls': NULLS},
    '_comment_lines': {'body': FIELD_BODY, 'indented': BOOLEAN},
    '_field_comments': {'indicator': KEY_LINE, 'body': FIELD_BODY},
    '_end_line': {'lines': BLOCK_LINES},
    '_key_of': {'line': BLOCK_LINE},
    '_closing_quote': {'value': BLOCK_LINE, 'start': QUOTE_START},
    '_flow_close': {'value': BLOCK_LINE, 'start': QUOTE_START},
    '_quote_close': {'value': QUOTED_VALUE},
    'is_nonmapping_frontmatter': {'frontmatter': BLOCK},
    'is_unaddressable_frontmatter': {'frontmatter': BLOCK},
    'frontmatter_issues': {'frontmatter': BLOCK},
    '_nested_too_deep': {'body': BODY},
    '_compose_block': {'frontmatter': BLOCK},
    '_continues_a_scalar': {'line': BLOCK_LINE},
    'repair_breaks_frontmatter': Joint(
        kinds={'before': BLOCK, 'after': WRITTEN}, draw=repair
    ),
    'field_text': {'frontmatter': FIELDED, 'key': BLOCK_KEY},
    'field_line': {'frontmatter': FIELDED, 'key': BLOCK_KEY},
    '_key_at': {'frontmatter': BLOCK},
    '_block_end': {'frontmatter': BLOCK},
    '_field_span': {'frontmatter': FIELDED, 'key': BLOCK_KEY},
    'is_collection_field': {'frontmatter': READ, 'key': BLOCK_KEY},
    'quoted_controls': {'frontmatter': READ, 'key': BLOCK_KEY},
    'comment_cuts_desc': {'frontmatter': READ},
    'read_frontmatter_field': {'frontmatter': READ, 'key': BLOCK_KEY},
    'read_frontmatter_name': {'frontmatter': READ},
    'read_frontmatter_title': {'frontmatter': READ},
    'read_frontmatter_desc': {'frontmatter': READ},
    'read_frontmatter_category': {'frontmatter': READ},
    'field_value': {'line': BLOCK_LINE, 'key': LINE_KEY},
    'line_keys': {'frontmatter': READ},
    'field_line_ranges': {
        'frontmatter': READ,
        'lines': PAGE_LINES,
        'fields': FIELD_KEYS,
    },
    'join_lines': {'text': TEXT},
    '_scalar_fields': {'frontmatter': READ},
    '_read_field_lines': {'frontmatter': READ, 'key': BLOCK_KEY},
    '_is_unset_field': {'frontmatter': READ, 'key': BLOCK_KEY},
    'build_frontmatter': {
        'name': PAGE_NAME,
        'created': NOW,
        'updated': NOW,
        'desc': BLOCK_DESC,
    },
    'build_frontmatter_checked': {
        'name': PAGE_NAME,
        'created': NOW,
        'updated': NOW,
        'desc': BLOCK_DESC,
    },
    'strip_blank_lines': {'frontmatter': REPAIRED},
    'strip_blank_lines_checked': {'frontmatter': REPAIRED},
    'repair_frontmatter': _REPAIR_ROW,
    'repair_frontmatter_checked': _REPAIR_ROW,
    'repaired': _REPAIR_ROW,
    'order_frontmatter': {'frontmatter': REPAIRED},
    'order_frontmatter_checked': {'frontmatter': REPAIRED},
    'seed_frontmatter_title': {'frontmatter': REPAIRED, 'title': SEED_TITLE},
    'seed_frontmatter_title_checked': {'frontmatter': REPAIRED, 'title': SEED_TITLE},
    'restamp_updated': {'frontmatter': STAMPED, 'now': NOW},
    'restamp_updated_checked': {'frontmatter': STAMPED, 'now': NOW},
    'restamp': {'frontmatter': STAMPED, 'key': STAMP_KEY, 'now': NOW},
    'restamp_checked': {'frontmatter': STAMPED, 'key': STAMP_KEY, 'now': NOW},
    '_fill_stamp': {
        'frontmatter': STAMPED,
        'key': STAMP_KEY,
        'now': NOW,
        'before': STAMP_BEFORE,
    },
    '_fill_stamp_checked': {
        'frontmatter': STAMPED,
        'key': STAMP_KEY,
        'now': NOW,
        'before': STAMP_BEFORE,
    },
    'split_lines': {'text': TEXT},
    'str_strip': {'text': TEXT, 'chars': CHARS},
    'str_lstrip': {'text': TEXT, 'chars': CHARS},
    'str_rstrip': {'text': TEXT, 'chars': CHARS},
    'str_split': {'text': TEXT},
    'str_splitlines': {'text': TEXT},
    'str_expandtabs': {'text': TEXT, 'tabsize': TABSIZE},
    'str_lower': {'text': WORD},
    'str_casefold': {'text': WORD},
    'str_isalpha': {'text': WORD},
    'str_isalnum': {'text': WORD},
    'str_isidentifier': {'text': WORD},
    'str_isprintable': {'text': WORD},
    'textwrap_dedent': {'text': MARGINED},
    'str_len': {'text': TEXT},
    'str_slice': {'text': TEXT, 'start': POSITION, 'stop': POSITION},
    'py_repr': {'text': QUOTED},
    'read_text': {'data': BYTES},
    'decode_replace': {'data': BYTES},
    'os_strerror': {'errno': ERRNO},
    'os_error': {'errno': ERRNO, 'filename': LINE},
    'format_words': {'count': COUNT},
    'float_repr': {'value': DOUBLE},
    'float_format_1f': {'value': DOUBLE},
    'strict_loads': {'text': STRICT_JSON},
    'json_repr': {'text': PLAIN_JSON},
    'json_dumps': {
        'text': PLAIN_JSON,
        'indent': INDENT,
        'sort_keys': FLAG,
        'ensure_ascii': FLAG,
    },
    'strftime': {'format': STAMP_FORMAT, 'instant': INSTANT, 'zone': ZONE},
    'strptime': {'data_string': STAMP, 'format': STAMP_FORMAT},
    'strptime_pattern': {'format': STAMP_FORMAT},
    'refusal': {'data': ZONE_DATA},
    'unified_diff': {'a': LINES, 'b': CHANGED_LINES},
    'os_path_normpath': {'path': PATH},
    'os_path_relpath': {'path': ABSOLUTE, 'start': PATH_START},
    'os_path_realpath': {'tree': TREE, 'path': TREE_PATH},
    'pathlib_parse': {'path': PATH},
    'pathlib_joinpath': {'path': PATH, 'other': PATH},
    'pathlib_relative_to': {'path': PATH, 'other': PATH_START},
    'pathlib_with_name': {'path': PATH, 'name': PATH_NAME},
    'pathlib_with_suffix': {'path': PATH, 'suffix': SUFFIX},
    'translate': {'pattern': GLOB, 'path': ROOT_PATH},
    'literal': {'pattern': GLOB},
    'exclusion_verdict': {'patterns': GLOBS, 'paths': ROOT_PATHS},
    'quote': {'value': SCALAR},
    'unquote': {'value': SCALAR},
    '_is_plain_safe': {'value': SCALAR},
    'yaml_resolve': {'value': SCALAR},
    'yaml_constructs': {'value': SCALAR},
    'extract_frontmatter': {'lines': FILE_LINES},
    'match_link_row': {'line': INDEX_LINE, 'repair': REPAIR},
    'parse_index': {'text': INDEX, 'delimiter': DELIMITER},
    'reclaim_link_run': {'body': INDEX_BODY},
    'parse_page': {'text': PAGE},
    'body_words': {'text': PAGE},
    'render_index': {
        'heading': LINE,
        'frontmatter': BLOCK,
        'links': LINKS,
        'user_content': TEXT,
        'delimiter': DELIMITER,
    },
    'render_page': {'frontmatter': BLOCK, 'content': TEXT},
    'escape_desc': {'desc': DESC, 'delimiter': DELIMITER},
    'replace_heading': {'content': MARKDOWN, 'name': LINE},
    'parse_regions': Joint(
        kinds={'masked': MARKDOWN}, draw=masks('masked', _MASKED_BY)
    ),
    'no_lint_lines': Joint(
        kinds={'masked': MARKDOWN}, draw=masks('masked', _MASKED_BY)
    ),
    'escaped_wikilink_lines': Joint(
        kinds={'masked': MARKDOWN}, draw=masks('masked', _MASKED_BY)
    ),
    'hyphen_dangle_lines': Joint(
        kinds={'masked': MARKDOWN}, draw=masks('masked', _MASKED_BY)
    ),
    'wrapped_marker_lines': Joint(
        kinds={'masked': MARKDOWN, 'text': UNMASKED},
        draw=masks('masked', _MASKED_BY, raw='text'),
    ),
    'control_characters': {'text': MARKDOWN},
    'mask_code': {'text': MARKDOWN},
    'mask_comments': Joint(kinds={'text': MARKDOWN}, draw=masks('text', _MASKED_BY)),
    'mask_indented_code': Joint(
        kinds={'text': MARKDOWN}, draw=masks('text', (*_MASKED_BY, 'mask_comments'))
    ),
    'find_heading': {'text': MARKDOWN},
    'notice': {'kind': NOTICE_KIND, 'fields': NOTICE_FIELDS},
    'settings': {'data': SETTINGS_FILE},
    'name_violation': {'data': NAMING_FILE, 'names': POLICY_NAMES},
    'walk': {'root': ROOT, 'scope': SCOPE},
    'page_text': {'data': BYTES},
    'floor': {'root': ROOT, 'scope': SCOPE},
    'resolve_path': {'root': WIKI_ROOT, 'name': ENTRY_NAME},
    'resolve_folder': {'root': WIKI_ROOT, 'name': ENTRY_NAME},
    'path_to_name': {'root': WIKI_ROOT, 'path': ENTRY_PATH},
    'target_page': {'root': WIKI_ROOT, 'target': LINK_TARGET},
    'link_folders': {'root': WIKI_ROOT},
    'external_target': {'root': WIKI_ROOT, 'target': LINK_TEXT},
    'skip_cause': {'root': WIKI_ROOT, 'target': LINK_TARGET},
    'canonical_link_target': {
        'root': WIKI_ROOT,
        'path': ENTRY_PATH,
        'target': LINK_TEXT,
    },
    'plan_page': {
        'text': PLANNED_PAGE,
        'path': PAGE_PATH,
        'instant': PINNED,
        'format': STAMP_FORMAT,
        'zone': PLAN_ZONE,
        'titles_required': BOOLEAN,
    },
    'plan': {'root': PLAN_ROOT, 'scope': SCOPE, 'instant': RUN_INSTANT},
    'conflict_marker_lines': {'text': CONFLICTED_PAGE},
    'merge_hint_lines': {'text': CONFLICTED_PAGE},
    'conflicted': {'text': CONFLICTED_PAGE},
    'updated_stamp': {'text': PLANNED_PAGE},
    'stamp_instant': {'stamp': STAMP, 'format': POLICY_FORMAT, 'zone': ZONE},
    'settle_stamps': {
        'base': MERGE_SIDE,
        'ours': MERGE_SIDE,
        'theirs': MERGE_SIDE,
        'format': POLICY_FORMAT,
        'zone': PLAN_ZONE,
    },
    'last_write_stamped': {
        'stamp': WRITTEN_STAMP,
        'seconds': WRITE_SECOND,
        'nanoseconds': WRITE_NANOSECONDS,
        'format': POLICY_FORMAT,
        'zone': PLAN_ZONE,
    },
    'apply_plan': Joint(
        kinds={
            'baseline': BASELINE,
            'planned': PLANNED_PAGE,
            'disk': ON_DISK,
            'now': NOW,
        },
        draw=applied,
    ),
    'lint_file': {
        'text': LINTED_FILE,
        'path': LINTED_PATH,
        'planned': PLANNED_TEXT,
        'refusal': REFUSAL,
        'format': LINT_FORMAT,
        'titles_required': BOOLEAN,
    },
    'lint_stale_links': {
        'root': WIKI_ROOT,
        'path': LINKED_PATH,
        'content': LINKED_CONTENT,
        'strict': BOOLEAN,
    },
}
#: the functions that take no frontmatter block and no index, so that no
#: corpus case is theirs. Any other function with a row is given every value
#: of a pool, through the kind of the parameter that takes it, and a run on
#: corpora fails where it is given none.
UNPOOLED = frozenset({
    'format_link',
    'nfc',
    're_search',
    're_match',
    're_fullmatch',
    're_finditer',
    're_findall',
    're_split',
    're_sub',
    're_escape',
    'regex_verdict',
    '_key_pattern',
    'keyed_value',
    'join_lines',
    'split_lines',
    'str_strip',
    'str_lstrip',
    'str_rstrip',
    'str_split',
    'str_splitlines',
    'str_expandtabs',
    'str_lower',
    'str_casefold',
    'str_isalpha',
    'str_isalnum',
    'str_isidentifier',
    'str_isprintable',
    'textwrap_dedent',
    'str_len',
    'str_slice',
    'py_repr',
    'read_text',
    'decode_replace',
    'os_strerror',
    'os_error',
    'format_words',
    'float_repr',
    'float_format_1f',
    'strict_loads',
    'json_repr',
    'json_dumps',
    'strftime',
    'strptime',
    'strptime_pattern',
    'refusal',
    'unified_diff',
    'os_path_normpath',
    'os_path_relpath',
    'os_path_realpath',
    'pathlib_parse',
    'pathlib_joinpath',
    'pathlib_relative_to',
    'pathlib_with_name',
    'pathlib_with_suffix',
    'translate',
    'literal',
    'quote',
    'unquote',
    '_is_plain_safe',
    'yaml_resolve',
    'yaml_constructs',
    'notice',
    'settings',
    'name_violation',
    'page_text',
    'stamp_instant',
    'settle_stamps',
    'last_write_stamped',
})  # fmt: skip
#: the functions that walk a tree on disk, each put to the cases of its pool
#: alone: a drawn case would walk a tree the pool walks already, at the cost
#: of a walk and a run of git each time
UNDRAWN = frozenset({'walk', 'floor', 'plan'})
#: the functions that read a tree on disk and take drawn cases, each with
#: how many a run draws at most: each case builds a wiki, and may walk its
#: tree and run git
DRAWN_ON_DISK: Mapping[str, int] = {
    'resolve_path': 2_000,
    'resolve_folder': 2_000,
    'path_to_name': 2_000,
    'target_page': 2_000,
    'link_folders': 0,
    'external_target': 2_000,
    'skip_cause': 2_000,
    'canonical_link_target': 2_000,
    'lint_stale_links': 2_000,
}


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


def _block_parts(generator: random.Random, count: int) -> str:
    """Draw ``count`` parts of the body of a block, each a field, a group of fields or a line between two.

    A field is a key, a colon and a value. Three bodies in five hold only
    parts a strict reader composes, so that a body of several parts is
    composed whole and its findings are those of its keys; in the others
    one part in three is one it rejects. Most keys are plain and most
    colons have one space after them. Now and then the colon has no blank
    after it, which a reader takes for text, or the key is an explicit
    one, on a line of its own. An anchor a part states is one no part
    before it states, and an alias names an anchor of a part before it, or
    none where there is none yet.
    """
    parts = []
    anchors = 0
    composed = generator.random() < 0.6
    for _ in range(count):
        drawn = generator.random()
        sound = composed or (generator.random() < 0.67)
        if drawn < 0.12:
            part = generator.choice(_BLOCK_BETWEEN if sound else _BLOCK_BREAKS)
        elif drawn < 0.27:
            part = generator.choice(_BLOCK_GROUPS if sound else _BLOCK_CLASHES)
        else:
            spelled = 'KEY'
            if generator.random() < 0.25:
                spellings = _BLOCK_SPELLINGS if sound else _BLOCK_MISSPELLINGS
                spelled = generator.choice(spellings)
            colon = (
                ': ' if generator.random() < 0.8 else generator.choice(_BLOCK_COLONS)
            )
            value = generator.choice(_BLOCK_SOUND if sound else _BLOCK_FAULTY)
            form = generator.random()
            if (form < 0.1) and not sound:
                part = f'{spelled}:{value.lstrip()}\n'
            elif form < 0.15:
                part = f'? {spelled}\n: {value}\n'
            else:
                part = f'{spelled}{colon}{value}\n'
        key = generator.choice(_BLOCK_KEYS)
        old = f'a{generator.randrange(anchors)}' if anchors else 'none'
        parts.append(
            part.replace('KEY', key).replace('NEW', f'a{anchors}').replace('OLD', old)
        )
        anchors += 'NEW' in part
    return ''.join(parts)


def _block_nest(generator: random.Random) -> str:
    """Draw a body whose collections nest about as deep as v1 reads, among other fields.

    v1 counts every collection its loader's parser opens, the root at
    level 0. So the nest is of flow brackets on one line, across lines or
    one to a line, of the indicators of items or of explicit keys, of
    mappings by indentation alone, or of several of these: under a key, an
    item, an explicit key or value, a key that is quoted, holds a colon or
    is a flow collection, behind an anchor or a tag on its own line or the
    line above, after a second document starts, and across each character
    the parser breaks a line at. Or it is where v1 counts none: inside a
    quoted scalar, a block scalar, a continued plain value or a comment,
    and behind a no-break space, which separates nothing. Or it stands
    behind a tag directive whose prefix is no UTF-8, at the stream's start
    or after a document's end: v1's loader fails to make the event that
    opens the document and v1 counts on past it. Or the parser's events
    end before the nest or at it: at a tag that is no UTF-8, which v1's
    loader fails to make an event of, a tag on the collection at the bound
    or next to it and the root's through such a directive's handle among
    them, and at a part the reader rejects there.
    Now and then every level opens at column 0 of a line of its own, in a
    body a byte order mark may open, where v1 reads each place a character
    early and so names the line above.
    """
    depth = generator.choice(_BLOCK_DEPTHS)
    half = generator.randint(0, depth)
    if generator.random() < 0.4:
        half = min(depth, generator.choice(_BLOCK_SPLITS))
    opened, closed = generator.choice((('[', ']'), ('{a: ', '}'), ('[', ''), ('{', '')))
    whole = f'{opened * depth}x{closed * depth}'
    items = '- ' * depth
    indented = ''.join(f'{" " * level}a{level % 3}:\n' for level in range(depth))
    nests = (
        f'k: {whole}',
        whole,
        f'k: {opened * half}\n  {opened * (depth - half)}x{closed * depth}',
        f'k: {opened * half}"{closed}" # ]\n  {opened * (depth - half)}x',
        f'k: [{opened * half}\n\n  # {opened * depth}\n  {opened * (depth - half - 1)}',
        f'k: !!seq &a {whole}',
        f'- {opened * (depth - 1)}x{closed * (depth - 1)}',
        f'{items}x',
        '? ' * depth + 'x',
        '-\t' * depth + 'x',
        '- ' * half + '? ' * (depth - half) + 'x',
        '  ' + '-   ' * depth,
        f'k:\n{items}x',
        f'k: "{opened * depth}"',
        f"k: '{opened * half}\n  {opened * (depth - half)}'",
        f'k: |\n  {opened * depth}\n  {items}',
        f'k: >-\n  {opened * depth}\nj: {opened * half}',
        f'k: v\n  {opened * depth}\n  {items}',
        f'# {opened * depth}\nk: {opened * 3}x{closed * 3}',
        f'k: v # {opened * depth}',
        f'k: x{opened * depth}',
        ''.join(' ' * level + '? -\n' for level in range(depth)),
        # a level to a line, and a nest that opens the line below its key
        'k:\n' + f'  {opened}\n' * depth + f'  x{closed * depth}',
        'k:\r\n' + f'  {opened}\r\n' * depth + f'  x{closed * depth}',
        f'k:\n  {whole}',
        f'k:\n  &a {whole}',
        f'k: {opened * half} &a\n  {opened * (depth - half)}x{closed * depth}',
        f'k: {opened * half}\n  !t\n  {opened * (depth - half)}x{closed * depth}',
        # mappings by indentation alone, with a value or none
        f'{indented}{" " * depth}x',
        indented,
        # below an item, an explicit key or value, and each kind of key
        f'k:\n- a: v\n  l: {whole}',
        'k:\n- a: v\n  l:\n' + f'    {opened}\n' * depth + f'    x{closed * depth}',
        f'k:\n- {whole}',
        f'k:\n-\n  {whole}',
        f'k:\n- - x\n  {items}x',
        f'k:\n- a: |\n    x\n  l: {whole}',
        f'? {whole}',
        f'? k\n: {whole}',
        f'? k\n: {items}x',
        f'a:b: {whole}',
        f'"a\\"b": {whole}',
        f"'a''b': {whole}",
        f'{{a: b}}:\n  {whole}',
        f'{{"a}}": b}}: {whole}',
        f'k:\n  {{a: x,\n    b: {whole}}}',
        f'k: "a\nb"\nj: {whole}',
        f'a: &a [x]\nk: {"[*a, " * depth}x',
        # after a second document starts, and behind a tab the parser reads
        f'a: 1\n---\nk: {whole}',
        f'--- {{k: {whole}}}',
        f'k: b\t#c\nj: {whole}',
        f'k: [x,\ty]\nj: {whole}',
        # across each character the parser alone breaks a line at
        f'k:\n-\x85{items}x',
        f'k:\n{"- " * half}\u2028{"- " * (depth - half)}x',
        f'k:\n{"- " * half}\u2029  {"- " * (depth - half)}x',
        # text that only looks nested: quotes and comments in each place, and
        # a no-break space where a blank would separate
        f'k: "a\n{opened * depth} b"',
        f"k: 'a\n''\n{opened * depth}'",
        f'k: "a\n\\"\n{opened * depth}"',
        f'k: {{"x}}: {opened * depth}\n  "}}',
        f'k: {{a: b # }}: {opened * depth}\n  }}',
        f'k:\n- a: "v\n  {opened * depth} b"',
        f'k:\n- a: |\n    {opened * depth}\n  l: x',
        f'a\xa0#b: {whole}',
        f'{{a: b\xa0#c}}: {whole}',
        f'k: a:\xa0{opened * depth}',
        f'k: a:\u3000{opened * depth}',
        f'k: -\xa0{opened * depth}',
        f'k:\n- -\xa0{items}x',
        f'k:\n-\n \xa0{opened * depth}x',
        # a tag directive that is no UTF-8, which v1 counts past at the stream's
        # start and after a document's end
        f'%TAG !e! tag:%C0%80\n--- {{k: {whole}}}',
        f'a: 1\n...\n%TAG !e! tag:%ED%A0%80\n--- {{k: {whole}}}',
        f'%TAG !e! tag:x\n--- {{k: {whole}}}',
        # a tag that is no UTF-8, which ends the parser's events before the
        # nest, at it or past it, and a tag the reader rejects there
        f'%TAG !e! tag:%C0%80\n--- !e!x {{k: {whole}}}',
        f'a: !<%C0%80> x\nk: {whole}',
        f'k: {opened * half}!<%C0%80> {opened * (depth - half)}x{closed * depth}',
        f'k: {opened * half}!<%FF> {opened * (depth - half)}x',
    )
    nest = generator.choice(nests)
    if generator.random() < 0.1:
        lines = generator.choice(_BLOCK_INDENTED)
        rest = max(depth - lines - 1, 0)
        nest = ''.join(f'{" " * level}a{level % 3}:\n' for level in range(lines))
        nest += f'{" " * lines}- {"[" * rest}x'
    if generator.random() < 0.06:
        mark = generator.choice(_BLOCK_MARKS)
        return mark + f'{opened}\n' * depth + f'x{closed * depth}\n'
    # a directive opens its document, so nothing stands before it
    count = 0 if nest.startswith('%') else generator.randint(0, 2)
    before = _block_parts(generator, count)
    after = _block_parts(generator, generator.randint(0, 1))
    return f'{before}{nest}\n{after}'


def _swallowed(generator: random.Random, text: str, keys: Sequence[str]) -> str:
    """Return ``text`` with a quote opened where the value of one of its key lines starts, closed some lines down or never.

    The key line is one of ``keys``, or any line with a colon where
    ``keys`` is empty; ``text`` is returned as it is where no line is one.
    To a strict reader the lines below are the quoted scalar's up to the
    line the quote closes on, key lines among them, and a quote that never
    closes leaves the block one it rejects. Now and then node properties
    stand before the quote, a line shaped as a key, an item or a comment at
    column 0 goes right below the key line, the quote closing on it or
    later, and a comment shaped as a key right below the line the quote
    closes on.
    """
    lines = text.split(_NEWLINE)
    keyed = [
        index
        for index, drawn in enumerate(lines)
        if (':' in drawn) and ((not keys) or (drawn.partition(':')[0].strip() in keys))
    ]
    if not keyed:
        return text
    at = generator.choice(keyed)
    quote = generator.choice(('"', "'"))
    opening, _, value = lines[at].partition(':')
    properties = generator.choice(_QUOTE_PROPERTIES)
    lines[at] = f'{opening}: {properties}{quote}{value.strip()}'
    if generator.random() < 0.3:
        folded = generator.choice(_FOLDED)
        if generator.random() < 0.5:
            lines.insert(at + 1, folded + quote)
            return _NEWLINE.join(lines)
        lines.insert(at + 1, folded)
    if (at + 1 < len(lines) - 1) and (generator.random() < 0.7):
        close = generator.randint(at + 1, len(lines) - 2)
        lines[close] += quote
        if generator.random() < 0.3:
            lines.insert(close + 1, _COMMENT_KEY)
    return _NEWLINE.join(lines)


def _unplanned(generator: random.Random, text: str) -> str:
    """Return ``text`` as a block no planner repairs, its last field the quoted value of a key the tool owns.

    The field is put last in the body, which is then indented as a whole,
    so that no key line opens at column 0, or loses the closing fence, so
    that the field's key line is the last line of the block.
    """
    lines = text.split(_NEWLINE)
    quote = generator.choice(('"', "'"))
    field = f'{generator.choice(_OWNED)}: {quote}v{quote}'
    body = [*lines[1:-1], field]
    if generator.random() < 0.5:
        return _NEWLINE.join([lines[0], *(f'  {drawn}' for drawn in body), lines[-1]])
    return _NEWLINE.join([lines[0], *body])


def _stamp_key_line(generator: random.Random) -> str:
    """Draw the key line of a field of a stamp, after node properties now and then."""
    return (
        generator.choice(_FIELD_PROPERTIES)
        + generator.choice(_STAMP_KEYS)
        + generator.choice(_BLOCK_COLONS)
        + generator.choice(_STAMP_FIELD_VALUES)
    )


def _long_key(generator: random.Random) -> str:
    """Draw a key of hundreds of code points, most near the limit of a simple key."""
    if generator.random() < 0.5:
        length = generator.randint(_KEY_LIMIT - 8, _KEY_LIMIT + 8)
    else:
        length = generator.randint(250, 1_100)
    widths = generator.sample(_KEY_CHARACTERS, generator.randint(1, 4))
    key = ''.join(generator.choice(widths) for _ in range(length))
    return generator.choice(_KEY_FORMS).replace('KEY', key)


@dataclasses.dataclass
class _Groups:
    """The groups a drawn pattern has opened, for the references to them."""

    count: int = 0
    closed: list[int] = dataclasses.field(default_factory=list)
    names: list[str] = dataclasses.field(default_factory=list)


@functools.cache
def _literals() -> tuple[str, ...]:
    """Return every pattern text v1 hands to ``re`` whole, as the format map states it."""
    return tuple(
        pattern.text
        for pattern, _ in formatmap.load().patterns
        if pattern.form == 'literal'
    )


def _drawable(pattern: str) -> bool:
    """Return whether a drawn pattern is one to put to an engine.

    It holds no half of a surrogate pair, which a pattern of v1 that names
    the surrogates by escapes holds, and it names no flag ``u``. Nor does it
    state a count that Python takes and that may take a second engine past
    its size limit.
    """
    if not held(pattern):
        return False
    for found in _COUNT.finditer(pattern):
        if any(count and (int(count) in _COUNTS) for count in found.groups()):
            return False
    return '(?u' not in pattern


def _deep(generator: random.Random) -> str:
    """Draw groups nested a level either side of one of a second engine's nesting limits.

    The limits are the deepest a second engine compiles and the deepest
    its parser reads. Each level is a group of a kind the grammar draws,
    now and then of an alternation and left out, as the deepest translation
    is; the innermost holds a short run of items, and an item may follow
    the groups, so an error or a warning of Python's may lie past them.
    """
    limit = generator.choice((judge.NESTING_LIMIT, judge.PARSE_LIMIT))
    drawn = _sequence(generator, 0, _Groups())
    for level in range(limit + generator.randint(-1, 2)):
        opener = generator.choice(_OPENERS).format(level=level)
        branch = '|y' if (generator.random() < 0.3) else ''
        left = '?' if (generator.random() < 0.3) else ''
        drawn = f'{opener}{drawn}{branch}){left}'
    if generator.random() < 0.5:
        drawn += _item(generator, 0, _Groups())
    return drawn


def _alternation(generator: random.Random, depth: int, groups: _Groups) -> str:
    """Draw a choice of one to three sequences."""
    count = 1 if (generator.random() < 0.75) else generator.randint(2, 3)
    return '|'.join(_sequence(generator, depth, groups) for _ in range(count))


def _sequence(generator: random.Random, depth: int, groups: _Groups) -> str:
    """Draw a run of up to four items, each repeated now and then."""
    items = []
    for _ in range(generator.randint(0, 4)):
        item = _item(generator, depth, groups)
        if generator.random() < 0.3:
            item += _quantifier(generator)
        items.append(item)
    return ''.join(items)


def _item(generator: random.Random, depth: int, groups: _Groups) -> str:
    """Draw one item of a pattern: a literal, a class, an escape, an anchor or a group."""
    drawn = generator.random()
    if drawn < 0.34:
        return _literal(generator)
    if drawn < 0.40:
        return '.'
    if drawn < 0.52:
        return _class(generator)
    if drawn < 0.66:
        return generator.choice(_ESCAPES)
    if drawn < 0.70:
        return generator.choice(('^', '$'))
    # a construct outside the set, or a piece that breaks the pattern
    if drawn > 0.99:
        pieces = _OUTSIDE if (generator.random() < 0.5) else _BROKEN
        return generator.choice(pieces)
    if depth == 0:
        return _literal(generator)
    if drawn < 0.73:
        return _nested(generator, groups)
    if drawn < 0.80:
        groups.count += 1
        number = groups.count
        name = ''
        if generator.random() < 0.25:
            name = f'n{number}'
            groups.names.append(name)
        body = _alternation(generator, depth - 1, groups)
        groups.closed.append(number)
        return f'(?P<{name}>{body})' if name else f'({body})'
    if drawn < 0.85:
        return f'(?:{_alternation(generator, depth - 1, groups)})'
    if drawn < 0.90:
        look = generator.choice(('=', '!', '<=', '<!'))
        if look.startswith('<'):
            # a look-behind takes a body of one width
            pieces = []
            for _ in range(generator.randint(0, 3)):
                if generator.random() < 0.1:
                    # a group of no round still takes its number
                    groups.count += 1
                    groups.closed.append(groups.count)
                    pieces.append('(a){0}')
                else:
                    pieces.append(generator.choice(_BEHIND))
            body = ''.join(pieces)
        else:
            body = _alternation(generator, depth - 1, groups)
        return f'(?{look}{body})'
    if drawn < 0.94:
        if groups.closed and (generator.random() < 0.8):
            if groups.names and (generator.random() < 0.3):
                return f'(?P={generator.choice(groups.names)})'
            return f'\\{generator.choice(groups.closed)}'
        return generator.choice((r'\1', r'\2', '(?P=n1)'))
    if drawn < 0.975:
        letters = generator.choice(_INLINE)
        return f'(?{letters}:{_alternation(generator, depth - 1, groups)})'
    return generator.choice(('(?#c)', '(?#a)b)'))


def _nested(generator: random.Random, groups: _Groups) -> str:
    """Draw a group around one repeated item, itself repeated.

    A repeat of a repeat is what a second engine's backtracking library
    rewrites by rules of its own, and a lazy repeat inside a group repeated
    without bound is where one of those rules is not Python's. A sequence
    draws the shape too rarely to meet it, so it is an item of its own. The
    item is one character, a class or an escape, and takes a round at least,
    so the group never matches the empty text: Python's backtracking over a
    repeat of what can is what grows without bound on a short text.
    """
    if generator.random() < 0.5:
        item = _item(generator, 0, groups) + generator.choice(_INNER)
        return f'(?:{item}){generator.choice(_OUTER)}'
    groups.count += 1
    number = groups.count
    item = _item(generator, 0, groups) + generator.choice(_INNER)
    groups.closed.append(number)
    return f'({item}){generator.choice(_OUTER)}'


def _literal(generator: random.Random) -> str:
    """Draw one character of a pattern, escaped where the pattern would read it otherwise."""
    char = generator.choice(_SUBJECT)
    if char in '.^$*+?{}[]\\|()':
        return f'\\{char}'
    if (char == '\n') or ((char in ' #\t') and (generator.random() < 0.3)):
        return '\\n' if (char == '\n') else f'\\{char}'
    return char


def _class(generator: random.Random) -> str:
    """Draw a character class of one to four members, negated now and then."""
    members = []
    for _ in range(generator.randint(1, 4)):
        if generator.random() < 0.4:
            char = generator.choice(_SUBJECT)
            members.append(f'\\{char}' if char in '\\]^-[' else char)
        else:
            members.append(generator.choice(_CLASS_MEMBERS))
    negated = '^' if (generator.random() < 0.25) else ''
    return f'[{negated}{"".join(members)}]'


def _quantifier(generator: random.Random) -> str:
    """Draw a quantifier, greedy or lazy."""
    drawn = generator.random()
    if drawn < 0.25:
        quantifier = '*'
    elif drawn < 0.5:
        quantifier = '+'
    elif drawn < 0.7:
        quantifier = '?'
    else:
        low = generator.randint(0, 3)
        high = low + generator.randint(0, 2)
        quantifier = generator.choice(
            (f'{{{low}}}', f'{{{low},}}', f'{{{low},{high}}}', f'{{,{high}}}')
        )
    return quantifier + ('?' if (generator.random() < 0.25) else '')


def _changed_pattern(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a pattern of ``known`` and change it in a few places.

    A change cuts a run, writes one twice, or puts an item of the grammar
    in a place.
    """
    drawn = generator.choice(known)
    value = drawn if isinstance(drawn, str) else ''
    for _ in range(generator.randint(0, _CHANGES)):
        start = generator.randint(0, len(value))
        end = min(len(value), start + generator.randint(0, 6))
        change = generator.randrange(3)
        if change == 0:
            value = value[:start] + value[end:]
        elif change == 1:
            value = value[:end] + value[start:end] + value[end:]
        else:
            value = value[:start] + _item(generator, 0, _Groups()) + value[end:]
    return value


def _lines(generator: random.Random, known: Sequence[Any]) -> list[str]:
    """Return the lines of one text of ``known``, drawn."""
    value = generator.choice(known)
    return value.split(_NEWLINE) if isinstance(value, str) else ['']


@functools.cache
def _parsed(pattern: str, flags: str) -> Any:
    """Return what the parser of ``re`` reads ``pattern`` as under the flag letters ``flags``."""
    bits = 0
    for letter in flags:
        bits |= _FLAG_BITS[letter]
    with warnings.catch_warnings():
        warnings.simplefilter('ignore', FutureWarning)
        return _parser.parse(pattern, bits)


@functools.cache
def _named(pattern: str, flags: str) -> tuple[str, ...]:
    """Return the characters ``pattern`` names, each as often as it names it.

    They are its literals, the ends of the ranges of its classes and, where
    it runs one twice or more, a run of two and of three of it.
    """
    found: list[str] = []

    def collect(items: Any) -> None:
        for op, value in items:
            if op in (_constants.LITERAL, _constants.NOT_LITERAL):
                found.append(chr(value))
            elif op is _constants.RANGE:
                found.extend(chr(point) for point in value)
            elif op is _constants.IN:
                collect(value)
            elif op is _constants.BRANCH:
                for arm in value[1]:
                    collect(arm)
            elif op in (_constants.ASSERT, _constants.ASSERT_NOT):
                collect(value[1])
            elif op is _constants.SUBPATTERN:
                collect(value[3])
            elif op in (_constants.MAX_REPEAT, _constants.MIN_REPEAT):
                body = list(value[2])
                collect(body)
                if (
                    (int(value[1]) > 1)
                    and (len(body) == 1)
                    and (body[0][0] is _constants.LITERAL)
                ):
                    found.extend(chr(body[0][1]) * count for count in (2, 3))

    collect(_parsed(pattern, flags))
    return tuple(char for char in found if held(char))


def _walked(generator: random.Random, items: Any, groups: dict[int, str]) -> str:
    """Draw a text for a run of items of a parsed pattern."""
    parts = []
    for op, value in items:
        if op is _constants.LITERAL:
            parts.append(chr(value))
        elif op in (_constants.NOT_LITERAL, _constants.ANY, _constants.IN):
            parts.append(_member(generator, op, value))
        elif op is _constants.BRANCH:
            parts.append(_walked(generator, generator.choice(value[1]), groups))
        elif op is _constants.SUBPATTERN:
            drawn = _walked(generator, value[3], groups)
            if value[0] is not None:
                groups[value[0]] = drawn
            parts.append(drawn)
        elif op in (_constants.MAX_REPEAT, _constants.MIN_REPEAT):
            low, high, body = value
            count = min(low + generator.randint(0, _ROUNDS), int(high))
            parts.extend(_walked(generator, body, groups) for _ in range(count))
        elif op is _constants.GROUPREF:
            parts.append(groups.get(value, ''))
    return ''.join(parts)


def _readable(pattern: str, flags: str) -> Any:
    """Return what the parser of ``re`` reads ``pattern`` as under ``flags``, or ``None`` where it rejects it."""
    try:
        return _parsed(pattern, flags)
    except (re.error, OverflowError):
        return None


def _length(pattern: str, readings: Sequence[str]) -> int:
    """Return how many characters a text ``pattern`` runs over holds at most.

    ``readings`` are the flag letters the pattern may be read under. Where
    one reading nests repeats, the text is shorter, and shorter still where
    one repeats what can match the empty text.
    """
    parsed = [_readable(pattern, flags) for flags in readings]
    if any(_repeats_empty(items) for items in parsed):
        return _EMPTY_LENGTH
    if any(_nests_repeats(items) for items in parsed):
        return _NESTED_LENGTH
    return _SUBJECT_LENGTH


def _nests_repeats(items: Any, inside: bool = False) -> bool:
    """Return whether a run of items of a parsed pattern holds a repeat of two rounds or more inside another."""
    for op, value in items or ():
        if op in (
            _constants.MAX_REPEAT,
            _constants.MIN_REPEAT,
            _constants.POSSESSIVE_REPEAT,
        ):
            rounds = int(value[1]) > 1
            if (rounds and inside) or _nests_repeats(value[2], inside or rounds):
                return True
        elif op is _constants.BRANCH:
            if any(_nests_repeats(arm, inside) for arm in value[1]):
                return True
        elif op is _constants.SUBPATTERN:
            if _nests_repeats(value[3], inside):
                return True
        elif op in (_constants.ASSERT, _constants.ASSERT_NOT):
            if _nests_repeats(value[1], inside):
                return True
        elif op is _constants.ATOMIC_GROUP:
            if _nests_repeats(value, inside):
                return True
        elif op is _constants.GROUPREF_EXISTS:
            if any(_nests_repeats(arm, inside) for arm in value[1:]):
                return True
    return False


def _repeats_empty(items: Any) -> bool:
    """Return whether a run of items of a parsed pattern holds a repeat of two rounds or more of what can match the empty text."""
    for op, value in items or ():
        if op in (
            _constants.MAX_REPEAT,
            _constants.MIN_REPEAT,
            _constants.POSSESSIVE_REPEAT,
        ):
            if (int(value[1]) > 1) and (value[2].getwidth()[0] == 0):
                return True
            if _repeats_empty(value[2]):
                return True
        elif op is _constants.BRANCH:
            if any(_repeats_empty(arm) for arm in value[1]):
                return True
        elif op is _constants.SUBPATTERN:
            if _repeats_empty(value[3]):
                return True
        elif op in (_constants.ASSERT, _constants.ASSERT_NOT):
            if _repeats_empty(value[1]):
                return True
        elif op is _constants.ATOMIC_GROUP:
            if _repeats_empty(value):
                return True
        elif op is _constants.GROUPREF_EXISTS:
            if any(_repeats_empty(arm) for arm in value[1:]):
                return True
    return False


def _walk(generator: random.Random, parsed: Any) -> Optional[str]:
    """Draw a text a parsed pattern takes, by the walk of :func:`matching`.

    It is ``None`` where ``re`` does not compile the pattern, where a match
    of it holds more than :data:`_WALK_WIDTH` characters, or where the walk
    takes a surrogate the pattern names, which an engine cannot hold.
    """
    if (parsed is None) or (parsed.getwidth()[0] > _WALK_WIDTH):
        return None
    walked = _walked(generator, parsed, {})
    return walked if held(walked) else None


def _member(generator: random.Random, op: Any, value: Any) -> str:
    """Draw one character that an item of a parsed pattern takes.

    The item is a class, any character, or any but one. A class that
    names its members gives one of them most often; any other is drawn
    from the characters of :data:`_WALKED` the item takes, and is the
    empty text where it takes none of them.
    """
    if op is _constants.IN:
        named = [item for item in value if item[0] is not _constants.NEGATE]
        if (len(named) == len(value)) and (generator.random() < 0.7):
            kind, held = generator.choice(named)
            if kind is _constants.LITERAL:
                return chr(held)
            if kind is _constants.RANGE:
                point = generator.randint(*held)
                if point not in _SURROGATES:
                    return chr(point)
    taken = [char for char in _WALKED if _takes(op, value, char)]
    return generator.choice(taken) if taken else ''


def _takes(op: Any, value: Any, char: str) -> bool:
    """Return whether an item of a parsed pattern takes ``char``, by the tests of ``str``."""
    if op is _constants.ANY:
        return char != _NEWLINE
    if op is _constants.NOT_LITERAL:
        return ord(char) != value
    if op is _constants.LITERAL:
        return ord(char) == value
    if op is _constants.RANGE:
        return value[0] <= ord(char) <= value[1]
    if op is _constants.CATEGORY:
        word = char.isalnum() or (char == '_')
        tests = {
            _constants.CATEGORY_DIGIT: char.isdecimal(),
            _constants.CATEGORY_NOT_DIGIT: not char.isdecimal(),
            _constants.CATEGORY_SPACE: char.isspace(),
            _constants.CATEGORY_NOT_SPACE: not char.isspace(),
            _constants.CATEGORY_WORD: word,
            _constants.CATEGORY_NOT_WORD: not word,
        }
        return tests[value]
    # a class takes what one of its members takes, or what none does
    members = [item for item in value if item[0] is not _constants.NEGATE]
    held = any(_takes(kind, item, char) for kind, item in members)
    return held == (len(members) == len(value))


def _diff_line(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw one line of a diff: most often one of the few that repeat."""
    if generator.random() < 0.8:
        return generator.choice(_DIFF_LINES)
    return line(generator, known)


def _respaced(generator: random.Random, text: str) -> str:
    """Return ``text`` with white space put at either end or for its first space."""
    space = generator.choice(_DIFF_SPACES)
    drawn = generator.randrange(3)
    if (drawn == 0) and (' ' in text):
        return text.replace(' ', space, 1)
    if drawn == 1:
        return space + text
    return text + space


def _char(generator: random.Random) -> str:
    """Draw one code point that is no surrogate."""
    point = generator.randrange(0x110000 - len(_SURROGATES))
    if point >= _SURROGATES.start:
        point += len(_SURROGATES)
    return chr(point)


def _pinned(generator: random.Random) -> str:
    """Draw a page whose ``updated`` value holds what its stamp drops.

    The value is an alias of an anchor a field above it states, which keeps
    the fields in the order they are written in, or a quote or a bracket it
    opens and leaves open over a blank line below it, which keeps the line
    as content. The other fields fall in any order around it.
    """
    lines = list(_PINNED_FIELDS)
    generator.shuffle(lines)
    if generator.random() < 0.5:
        anchor, alias = generator.choice(_PINNED_ANCHORS)
        lines.insert(generator.randint(0, len(lines)), anchor)
        at = generator.randint(lines.index(anchor) + 1, len(lines))
        lines.insert(at, f'updated: {alias}')
    else:
        at = generator.randint(0, len(lines))
        lines.insert(at, f'updated: {generator.choice(_PINNED_OPENINGS)}')
        lines.insert(generator.randint(at + 1, len(lines)), '')
    return _NEWLINE.join(['---', *lines, '---', '', '# page', ''])


def _read(text: str) -> str:
    """Return ``text`` as a read with universal newlines leaves it: each carriage return, alone or before a newline, a newline."""
    return text.replace('\r\n', _NEWLINE).replace('\r', _NEWLINE)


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


def _json(generator: random.Random, *, lone: bool) -> str:
    """Draw a JSON text: a value with no fault, one or two.

    Now and then the value is nested either side of the strict reader's
    limit. ``lone`` puts strings with a lone surrogate among its strings.
    """
    value = _json_value(generator, 0, lone=lone)
    if generator.random() < 0.1:
        levels = generator.choice(_JSON_LEVELS)
        opens = [generator.choice(('[', '{"a": ')) for _ in range(levels)]
        closes = [']' if opened == '[' else '}' for opened in reversed(opens)]
        value = ''.join(opens) + value + ''.join(closes)
    for _ in range(generator.choice((0, 0, 1, 2))):
        value = _json_fault(generator, value, lone=lone)
    return generator.choice(_JSON_SPACES) + value + generator.choice(_JSON_SPACES)


def _json_value(generator: random.Random, depth: int, *, lone: bool) -> str:
    """Draw the text of one JSON value, whose arrays and objects nest at most so deep."""
    space = generator.choice(_JSON_SPACES)
    drawn = generator.random()
    if (depth < _JSON_DEPTH) and (drawn < 0.25):
        items = [
            _json_value(generator, depth + 1, lone=lone)
            for _ in range(generator.randint(0, _JSON_WIDTH))
        ]
        return '[' + space + f',{space}'.join(items) + ']'
    if (depth < _JSON_DEPTH) and (drawn < 0.5):
        pairs = []
        for _ in range(generator.randint(0, _JSON_WIDTH)):
            if generator.random() < 0.7:
                key = generator.choice(_JSON_KEYS)
            else:
                key = _json_string(generator, lone=lone)
            value = _json_value(generator, depth + 1, lone=lone)
            pairs.append(f'{key}{space}:{space}{value}')
        return '{' + space + f',{space}'.join(pairs) + '}'
    if drawn < 0.6:
        return generator.choice(_JSON_LITERALS)
    if drawn < 0.75:
        return _json_number(generator)
    return _json_string(generator, lone=lone)


def _json_number(generator: random.Random) -> str:
    """Draw a JSON number: one of its forms, a double's ``repr``, or a long integer.

    A long integer has about as many digits as a double's range or Python's
    digit limit allows.
    """
    drawn = generator.random()
    if drawn < 0.6:
        return generator.choice(_JSON_NUMBERS)
    if drawn < 0.95:
        value = float.fromhex(double(generator, ()))
        return repr(value) if math.isfinite(value) else '1e400'
    digits = generator.choice((308, 309, 310, 4_299, 4_300, 4_301))
    sign = generator.choice(('', '-'))
    tail = ''.join(generator.choice('0123456789') for _ in range(digits - 1))
    return f'{sign}{generator.randint(1, 9)}{tail}'


def _json_string(generator: random.Random, *, lone: bool) -> str:
    """Draw the text of a JSON string: the inside of one to three drawn strings."""
    pieces = list(_JSON_STRINGS)
    if lone:
        pieces.extend(_JSON_LONE)
    inside = ''.join(
        generator.choice(pieces)[1:-1] for _ in range(generator.randint(1, 3))
    )
    return f'"{inside}"'


def _json_fault(generator: random.Random, text: str, *, lone: bool) -> str:
    """Put one fault into a JSON text.

    The fault is a token out of place, a character cut, a run written twice,
    a string with a lone surrogate, or an end cut off.
    """
    at = generator.randint(0, len(text))
    drawn = generator.random()
    if drawn < 0.45:
        return text[:at] + generator.choice(_JSON_FAULTS) + text[at:]
    if drawn < 0.65:
        return text[:at] + text[at + 1 :]
    if drawn < 0.75:
        end = min(len(text), at + generator.randint(1, 8))
        return text[:end] + text[at:end] + text[end:]
    if lone and (drawn < 0.9):
        return text[:at] + generator.choice(_JSON_LONE) + text[at:]
    return text[:at]


def _holds_lone(text: str) -> bool:
    """Return whether ``json.loads`` reads ``text`` into a string with a lone surrogate."""
    try:
        value = json.loads(text)
    except (ValueError, RecursionError):
        return False
    return not held(value)


def _stamp_parts(format: str) -> list[str]:
    """Return the directives and the runs of literal text of a timestamp format, in order."""
    return re.findall(r'%.|[^%]+', format, re.DOTALL)


def _stamp_piece(generator: random.Random, part: str) -> str:
    """Draw what a stamp holds for ``part`` of its format.

    A number is written in its width, now and then without its leading zero
    or with a space for it, and is most often one the calendar holds; a day
    is often one that some months do not have.
    """
    if part == '%%':
        return '%'
    if part == '%z':
        return _offset(generator)
    if part not in _STAMP_VALUES:
        return part
    low, high, past = _STAMP_VALUES[part]
    if (part == '%Y') and (generator.random() < 0.6):
        number = generator.randint(*_STAMP_YEARS)
    elif (part == '%d') and (generator.random() < 0.3):
        number = generator.choice(_LAST_DAYS)
    elif generator.random() < 0.9:
        number = generator.randint(low, high)
    else:
        number = generator.choice(past)
    width = 4 if part == '%Y' else 2
    drawn = generator.random()
    if drawn < 0.1:
        return f'{number}'
    if (drawn < 0.15) and (number < 10):
        return f' {number}'
    return f'{number:0{width}d}'


def _offset(generator: random.Random) -> str:
    """Draw an offset from UTC in a spelling ``strptime`` reads, or one close to it.

    The hours may pass a day, the colons may not agree, and the
    microseconds may run a digit too long.
    """
    if generator.random() < 0.1:
        return generator.choice(('Z', 'z', '+', 'UTC'))
    hours = (
        generator.randint(0, 14)
        if generator.random() < 0.8
        else generator.randint(15, 99)
    )
    minutes = generator.choice((0, 0, 30, 45, generator.randrange(60)))
    fields = {
        'h': f'{hours:02d}',
        'm': f'{minutes:02d}',
        's': f'{generator.randrange(60):02d}',
        'f': ''.join(
            generator.choice('0123456789') for _ in range(generator.randint(1, 7))
        ),
    }
    return generator.choice('+-') + generator.choice(_OFFSET_FORMS).format(**fields)


def _stamp_changed(generator: random.Random, text: str) -> str:
    """Change the stamp ``text`` in one place, as a stamp written by hand may differ."""
    at = generator.randint(0, len(text))
    change = generator.randrange(6)
    if change == 0:
        # write a digit in another script
        digits = [index for index, char in enumerate(text) if '0' <= char <= '9']
        if not digits:
            return text
        index = generator.choice(digits)
        digit = chr(generator.choice(_DIGIT_ZEROS) + int(text[index]))
        return text[:index] + digit + text[index + 1 :]
    if change == 1:
        # write a letter in the other case
        return text[:at] + text[at : at + 1].swapcase() + text[at + 1 :]
    if change == 2:
        # write a run of white space as another
        return re.sub(r'\s+', generator.choice(_STAMP_SPACES), text, count=1)
    if change == 3:
        # take a character out
        return text[:at] + text[at + 1 :]
    if change == 4:
        # put a character in
        return text[:at] + generator.choice(_STAMP_INSERTS) + text[at:]
    return text + generator.choice(_STAMP_TAILS)


def _path_body(generator: random.Random) -> str:
    """Draw the parts of a path after its anchor, the separators between them, and its end."""
    drawn = generator.random()
    count = _LONG_PARTS if (drawn < 0.01) else generator.randint(0, _PATH_LENGTH)
    parts = [generator.choice(_PATH_PARTS) for _ in range(count)]
    if 0.01 <= drawn < 0.02:
        parts.append('n' * _LONG_NAME)
    text = ''
    for at, part in enumerate(parts):
        if at:
            text += generator.choice(_PATH_SEPARATORS)
        text += part
    return text + generator.choice(_PATH_ENDS)


def _below(folder: str, name: str) -> str:
    """Return the path of ``name`` in ``folder``, a path below a tree's root or empty for it."""
    return f'{folder}/{name}' if folder else name


def _target(generator: random.Random, folder: str, taken: Sequence[str]) -> str:
    """Draw the target of a link in ``folder``, a tree of the paths ``taken``.

    The link itself is the last of ``taken``.
    """
    drawn = generator.random()
    if drawn < 0.2:
        below = generator.choice(['', *taken])
        return f'/{below}' + generator.choice(('', '', '/missing', '/..'))
    if drawn < 0.35:
        names = [
            entry.rpartition('/')[2]
            for entry in taken
            if entry.rpartition('/')[0] == folder
        ]
        return generator.choice(names)
    depth = folder.count('/') + 1 if folder else 0
    parts = ['..'] * generator.randint(0, depth + 1)
    for _ in range(generator.randint(0, _TARGET_PARTS)):
        parts.append(_tree_part(generator))
    # NOTE: no link holds an empty target
    return '/'.join(parts) or '.'


@functools.cache
def _entries(root: str) -> tuple[tuple[str, str], ...]:
    """Return every entry below the folder ``root`` with what it is: ``dir``, ``file`` or ``link``.

    A path is spelled as a walk spells it. A link is not followed, and the
    folders git keeps its own data in are left out; an entry a walk takes
    out by a dot, a pattern or the fence is kept. A name that is no
    UTF-8 is left out: a name is a text a user typed.
    """
    entries = []
    for folder, folders, files in os.walk(root):
        below = os.path.relpath(folder, root)
        folders[:] = sorted(name for name in folders if name != '.git')
        for name in sorted([*folders, *files]):
            path = name if below == '.' else f'{below}/{name}'
            full = os.path.join(folder, name)
            if os.path.islink(full):
                kind = 'link'
            elif os.path.isdir(full):
                kind = 'dir'
            else:
                kind = 'file'
            if held(path):
                entries.append((path, kind))
    return tuple(entries)


@functools.cache
def _link_folders(root: str) -> tuple[str, ...]:
    """Return the folders the settings of the wiki at ``root`` list in ``links.external``, as written.

    A file that is not there, or does not read as such a list, lists none.
    """
    path = os.path.join(root, '.wiki', 'settings.json')
    try:
        with open(path, encoding='utf-8') as handle:
            settings = json.load(handle)
        folders = settings['links']['external']
    except (OSError, ValueError, KeyError, TypeError):
        return ()
    if not isinstance(folders, list):
        return ()
    return tuple(folder for folder in folders if isinstance(folder, str))


@functools.cache
def _linked_files(root: str) -> tuple[str, ...]:
    """Return every markdown file below the folder ``root`` whose text reads as UTF-8, as a walk spells its path."""
    files = []
    for path, kind in _entries(root):
        if (kind != 'file') or not path.endswith('.md'):
            continue
        try:
            with open(os.path.join(root, path), encoding='utf-8') as handle:
                handle.read()
        except (OSError, UnicodeDecodeError):
            continue
        files.append(path)
    return tuple(files)


def _linked_line(generator: random.Random, root: str, targets: list[str]) -> str:
    """Return a line of prose that holds a wikilink below the wiki's root ``root``, as :func:`linked_content` draws one, and add its target to ``targets``."""
    if generator.random() < 0.05:
        link = generator.choice(_LINK_JUNK)
    else:
        if targets and (generator.random() < 0.15):
            target = generator.choice(targets)
        else:
            target = link_text(generator, (), root)
            targets.append(target)
        if generator.random() < 0.15:
            target += generator.choice(_LINK_ANCHORS)
        if generator.random() < 0.1:
            pad = generator.choice(_LINK_PADS)
            target = f'{pad}{target}{pad}'
        drawn = generator.random()
        if drawn < 0.2:
            link = f'[[{target}|{generator.choice(_LINK_DISPLAYS)}]]'
        elif drawn < 0.27:
            link = f'[[{target}\\|{generator.choice(_LINK_DISPLAYS)}]]'
        else:
            link = f'[[{target}]]'
        if generator.random() < 0.05:
            link = f'!{link}'
    drawn = generator.random()
    if drawn < 0.6:
        return generator.choice((f'- {link}', f'See {link} here.', link))
    if drawn < 0.68:
        return f'Code `{link}` here.'
    if drawn < 0.76:
        return f'<!-- {link} -->'
    if drawn < 0.84:
        return f'{_NEWLINE}    {link}'
    if drawn < 0.92:
        return _NEWLINE.join(('<!-- start: no-lint -->', link, '<!-- end: no-lint -->'))
    return _NEWLINE.join(('```', link, '```'))


def _changed_entry(generator: random.Random, name: str, root: str) -> str:
    """Return ``name``, the name of an entry below the wiki's root ``root``, changed once as :func:`entry_name` changes it."""
    parts = name.split('/')
    drawn = generator.randrange(12)
    if drawn == 0:
        at = generator.randrange(len(parts))
        respell = generator.choice((str.upper, str.lower, str.swapcase, str.title))
        parts[at] = respell(parts[at])
        return '/'.join(parts)
    if drawn == 1:
        return unicodedata.normalize('NFD', name)
    if drawn == 2:
        return f'{name}/'
    if drawn == 3:
        return f'./{name}'
    if drawn == 4:
        at = generator.randrange(len(parts))
        return '/'.join([*parts[:at], generator.choice(('..', 'x/..')), *parts[at:]])
    if drawn == 5:
        return f'{name}.md'
    if drawn == 6:
        return name.removesuffix('.md')
    if drawn == 7:
        return parts[-1]
    if drawn == 8:
        return f'{os.path.basename(root)}/{name}'
    if drawn == 9:
        return '/'.join([*parts[:-1], _ENTRY_MISSING])
    if drawn == 10:
        return f'{name}/{_ENTRY_MISSING}'
    return f'{root}/{name}'


def _glob_class(generator: random.Random) -> str:
    """Draw a class of fnmatch's form a character at a time, now and then left open."""
    opening = '[' + generator.choice(('', '', '!')) + generator.choice(('', '', ']'))
    count = generator.randint(0, 6)
    body = ''.join(generator.choice(_GLOB_CLASS_CHARACTERS) for _ in range(count))
    return opening + body + generator.choice((']', ']', ']', ''))


def _filled(generator: random.Random, pattern: str) -> str:
    """Return a root-relative path drawn to match the glob ``pattern``, most often.

    The glob is anchored as v1 anchors it, and a floating one is put below a
    few folders. Each ``**`` segment stands for a run of folders, none among
    them, each wildcard for a few characters and each class for a character
    it names; any other character is itself.
    """
    pattern = pattern.removesuffix('/')
    floating = not (pattern.startswith('/') or ('/' in pattern))
    count = generator.choice((0, 0, 1, 2)) if floating else 0
    parts = [generator.choice(_GLOB_FOLDERS) for _ in range(count)]
    for segment in pattern.removeprefix('/').split('/'):
        if segment == '**':
            count = generator.choice((0, 1, 2))
            parts.extend(generator.choice(_GLOB_FOLDERS) for _ in range(count))
            continue
        filled = []
        index = 0
        while index < len(segment):
            char = segment[index]
            close = segment.find(']', index + 2) if char == '[' else -1
            if char == '*':
                filled.append(generator.choice(_GLOB_FILLS))
            elif char == '?':
                filled.append(generator.choice(_GLOB_FILLS[1:]))
            elif close > 0:
                filled.append(generator.choice(segment[index + 1 : close]))
                index = close
            else:
                filled.append(char)
            index += 1
        parts.append(''.join(filled))
    return '/'.join(parts)


def _tree_part(generator: random.Random) -> str:
    """Draw a part of a path below a tree or of a link's target."""
    drawn = generator.random()
    if drawn < 0.45:
        return generator.choice(_TREE_NAMES)
    if drawn < 0.6:
        return generator.choice(_TREE_RESPELT)
    if drawn < 0.72:
        return '..'
    if drawn < 0.8:
        return '.'
    if drawn < 0.88:
        return ''
    return generator.choice(_TREE_MISSING)


def _instant(year: int, month: int, day: int, hour: int, minute: int) -> int:
    """Return the instant of a moment of UTC, in seconds since the epoch."""
    return int(dt.datetime(year, month, day, hour, minute, tzinfo=dt.UTC).timestamp())


@functools.cache
def _policy_length(data: bytes) -> Optional[int]:
    """Return how long a name the naming pattern of the settings file ``data`` runs over may be.

    ``None`` where the file holds no pattern; the length is
    :func:`_length`'s for a pattern ``re`` parses, and the shortest for one
    it does not.
    """
    try:
        value = json.loads(data)
    except (ValueError, RecursionError):
        return None
    naming = value.get('naming') if isinstance(value, dict) else None
    held = naming.get('pattern') if isinstance(naming, dict) else None
    if not isinstance(held, str):
        return None
    try:
        return _length(held, ('',))
    except (ValueError, RecursionError):
        return _EMPTY_LENGTH


def _settings_value(generator: random.Random, depth: int = 2) -> Any:
    """Draw a JSON value no key of a settings file takes, or a list or object of them."""
    drawn = generator.random()
    if (depth > 0) and (drawn < 0.1):
        count = generator.randint(0, 3)
        return [_settings_value(generator, depth - 1) for _ in range(count)]
    if (depth > 0) and (drawn < 0.2):
        count = generator.randint(0, 3)
        keys = generator.sample(_SETTINGS_UNKNOWN, count)
        return {key: _settings_value(generator, depth - 1) for key in keys}
    return generator.choice(_SETTINGS_ODD)


def _settings_leaves(
    generator: random.Random,
    leaves: dict[str, Any],
) -> dict[str, Any]:
    """Return a few of a block's keys in any order, now and then a value of the wrong kind or a key no block reads."""
    count = generator.randint(0, len(leaves))
    chosen = {}
    for key in generator.sample(sorted(leaves), count):
        if generator.random() < 0.12:
            chosen[key] = _settings_value(generator)
        else:
            chosen[key] = leaves[key]
    if generator.random() < 0.08:
        chosen[generator.choice(_SETTINGS_UNKNOWN)] = _settings_value(generator)
    return chosen


def _settings_bytes(generator: random.Random, drawn: dict[str, Any]) -> bytes:
    """Return the bytes of a settings file that holds ``drawn``."""
    ascii_only = generator.random() < 0.5
    indent = generator.choice((None, 2))
    text = json.dumps(drawn, ensure_ascii=ascii_only, indent=indent)
    if generator.random() < 0.03:
        text = text.replace('\n', '\r\n')
    return text.encode('utf-8')


def _naming_block(generator: random.Random) -> dict[str, Any]:
    """Draw a value of each key of a naming block, now and then one its check refuses."""
    rules = generator.sample(_NAMING_RULES, generator.randint(0, 3))
    if generator.random() < 0.1:
        at = generator.randint(0, len(rules))
        rules.insert(at, generator.choice(_NAMING_ODD_RULES))
    reserved: list[Any] = generator.sample(_NAMING_NAMES, generator.randint(0, 2))
    if generator.random() < 0.1:
        reserved.append(generator.choice(_SETTINGS_ODD))
    if generator.random() < 0.5:
        drawn_pattern = generator.choice(_NAMING_PATTERNS)
    else:
        drawn_pattern = pattern(generator, ())
    return {
        'validate': rules,
        'allow': _digits(generator, 0, 3, _NAMING_CHARACTERS),
        'deny': _digits(generator, 0, 3, _NAMING_CHARACTERS),
        'pattern': None if generator.random() < 0.3 else drawn_pattern,
        'min_length': generator.choice(_NAMING_LENGTHS),
        'max_length': generator.choice(_NAMING_LENGTHS),
        'leading_digits': generator.random() < 0.5,
        'reserved': reserved,
    }


def _timestamp_block(generator: random.Random) -> dict[str, Any]:
    """Draw a format and the key of a zone, now and then ones the check refuses."""
    if generator.random() < 0.4:
        drawn_format = generator.choice(_SETTINGS_FORMATS)
    else:
        drawn_format = stamp_format(generator, ())
    drawn = generator.random()
    if drawn < 0.3:
        key = generator.choice((None, ''))
    elif drawn < 0.8:
        key = generator.choice(zone_keys())
    else:
        key = generator.choice(_ODD_ZONES)
    return {'timezone': key, 'format': drawn_format}


def _titles_block(generator: random.Random) -> dict[str, Any]:
    """Draw the flag of a titles block."""
    return {'required': generator.random() < 0.5}


def _lint_block(generator: random.Random) -> dict[str, Any]:
    """Draw the flag of a lint block."""
    return {'strict': generator.random() < 0.5}


def _map_block(generator: random.Random) -> dict[str, Any]:
    """Draw a value of each key of a map block, now and then one the check refuses."""
    limit = generator.choice((None, -1, 0, -2, generator.randint(1, 200)))
    return {
        'desc_limit': limit,
        'indent': generator.choice(_MAP_TEXTS),
        'ellipsis': generator.choice(_MAP_TEXTS),
    }


def _exclude_block(generator: random.Random) -> dict[str, Any]:
    """Draw a list of exclude patterns, now and then one the check refuses or warns of."""
    patterns: list[Any] = []
    for _ in range(generator.randint(0, 4)):
        drawn = generator.random()
        if drawn < 0.15:
            patterns.append(generator.choice(_EXCLUDE_ODD))
        elif drawn < 0.18:
            patterns.append(generator.choice(_SETTINGS_ODD))
        else:
            patterns.append(glob(generator, ()))
    return {'patterns': patterns}


def _links_block(generator: random.Random) -> dict[str, Any]:
    """Draw a list of link folders, now and then one the check refuses.

    A folder climbs out of the root by up to :data:`_LINKS_CLIMB` segments
    and names a folder there, so some climb to the filesystem's root and
    some spell one folder twice.
    """
    folders: list[Any] = []
    for _ in range(generator.randint(0, 3)):
        drawn = generator.random()
        if drawn < 0.2:
            folders.append(generator.choice(_LINKS_ODD))
        elif drawn < 0.23:
            folders.append(generator.choice(_SETTINGS_ODD))
        else:
            climb = '../' * generator.randint(1, _LINKS_CLIMB)
            count = generator.randint(0, 2)
            names = [generator.choice(_LINKS_NAMES) for _ in range(count)]
            folder = climb + '/'.join(names)
            if names and (generator.random() < 0.2):
                folder += '/'
            folders.append(folder)
    return {'external': folders}


def zone_keys() -> tuple[str, ...]:
    """Return the keys of the zones of the IANA database, as the committed list names them."""
    return tuple(_ZONES.read_text(encoding='utf-8').splitlines())


def _digits(generator: random.Random, low: int, high: int, chars: str) -> str:
    """Draw a run of ``low`` to ``high`` characters of ``chars``."""
    return ''.join(generator.choice(chars) for _ in range(generator.randint(low, high)))


def _scored(generator: random.Random, run: str) -> str:
    """Put underscores into a run now and then, as a number of YAML may hold them."""
    if run and (generator.random() < 0.3):
        at = generator.randint(0, len(run))
        return run[:at] + '_' * generator.randint(1, 2) + run[at:]
    return run


def _sixty(generator: random.Random) -> str:
    """Draw one place of a sexagesimal number the resolver takes, from 0 to 59."""
    return generator.choice(('', '', '0', '1', '5')) + generator.choice(_DECIMALS)


def _place(generator: random.Random) -> str:
    """Draw one place of a sexagesimal number: most from 0 to 59, some past it."""
    drawn = generator.random()
    if drawn < 0.8:
        return _sixty(generator)
    if drawn < 0.9:
        return generator.choice('6789') + generator.choice(_DECIMALS)
    return _digits(generator, 0, 3, _DECIMALS)


def _places(generator: random.Random) -> str:
    """Draw the places of a sexagesimal number after its first, each after a colon."""
    count = generator.randint(1, 4)
    return ''.join(':' + _place(generator) for _ in range(count))


def _scalar_int(generator: random.Random) -> str:
    """Draw an integer of YAML: binary, octal, decimal, hexadecimal or sexagesimal.

    A base prefix may have no digit after it, a run of decimal digits is
    drawn either side of Python's limit, in a first place too, and a run in
    a base that is a power of two past it.
    """
    sign = generator.choice(_SCALAR_SIGNS)
    drawn = generator.random()
    if drawn < 0.15:
        run = _scored(generator, _digits(generator, 0, 6, '01'))
        return f'{sign}0b{run}' + generator.choice(('', '', '', '2', '_'))
    if drawn < 0.3:
        run = _scored(generator, _digits(generator, 0, 6, _HEXADECIMALS))
        return f'{sign}0x{run}' + generator.choice(('', '', '', 'g', '_'))
    if drawn < 0.45:
        run = _scored(generator, _digits(generator, 0, 6, '01234567'))
        return f'{sign}0{run}' + generator.choice(('', '', '', '8', '_', 'o7'))
    if drawn < 0.6:
        return sign + _scored(generator, _digits(generator, 1, 8, _DECIMALS))
    if drawn < 0.7:
        count = generator.choice(_SCALAR_DIGITS)
        run = generator.choice('123456789') + _digits(
            generator, count - 1, count - 1, _DECIMALS
        )
        tail = generator.choice(('', '', '', ':30', ':5:59', '.', '.5', '_'))
        return sign + _scored(generator, run) + tail
    if drawn < 0.75:
        count = generator.choice(_SCALAR_DIGITS[-3:])
        base = generator.choice(('0b', '0x', '0'))
        run = _digits(generator, count, count, '01' if base == '0b' else '01234567')
        return sign + base + run
    return (
        sign
        + _scored(generator, _digits(generator, 1, 4, _DECIMALS))
        + _places(generator)
    )


def _scalar_float(generator: random.Random) -> str:
    """Draw a float of YAML: digits around a dot, an infinity, a NaN or a sexagesimal one.

    A sexagesimal float is drawn either side of the places past which the
    constructor overflows, and a float with a run of digits past Python's
    limit for an integer, which a float does not have.
    """
    sign = generator.choice(_SCALAR_SIGNS)
    exponent = generator.choice(_SCALAR_EXPONENTS)
    drawn = generator.random()
    if drawn < 0.3:
        whole = _scored(generator, _digits(generator, 0, 5, _DECIMALS))
        fraction = _scored(generator, _digits(generator, 0, 5, _DECIMALS))
        return f'{sign}{whole}.{fraction}{exponent}'
    if drawn < 0.4:
        return sign + generator.choice(_SCALAR_SPECIALS)
    if drawn < 0.6:
        first = _scored(generator, _digits(generator, 1, 4, _DECIMALS))
        fraction = _scored(generator, _digits(generator, 0, 3, _DECIMALS))
        return f'{sign}{first}{_places(generator)}.{fraction}'
    if drawn < 0.75:
        count = generator.choice(_SCALAR_PLACES)
        # each place is one the resolver takes, so the value is a float on
        # either side of the overflow; now and then one place is not
        body = generator.choice(('0', '1', '9', '00', '59'))
        places = [
            body if generator.random() < 0.5 else _sixty(generator)
            for _ in range(count)
        ]
        if generator.random() < 0.1:
            places[generator.randrange(count)] = _place(generator)
        first = _digits(generator, 1, 3, _DECIMALS)
        end = generator.choice(('.', '.0', '.5', '.5', '', '._', '.\n'))
        return (
            generator.choice(('', '', '-', '+')) + first + ':' + ':'.join(places) + end
        )
    if drawn < 0.85:
        run = _digits(generator, _SCALAR_DIGITS[-1], _SCALAR_DIGITS[-1], _DECIMALS)
        return _scored(generator, run) + '.' + _digits(generator, 0, 3, _DECIMALS)
    return sign + _digits(generator, 1, 3, _DECIMALS) + exponent


def _scalar_timestamp(generator: random.Random) -> str:
    """Draw a timestamp of YAML: a date, or a date and a time with a fraction and an offset."""
    year = generator.choice(_SCALAR_YEARS)
    month = generator.choice(_SCALAR_MONTHS)
    day = generator.choice(_SCALAR_DAYS)
    value = f'{year}-{month}-{day}'
    if generator.random() < 0.35:
        return value
    hour = generator.choice(_SCALAR_HOURS)
    minute = generator.choice(_SCALAR_MINUTES)
    second = generator.choice(_SCALAR_MINUTES)
    value += f'{generator.choice(_SCALAR_GAPS)}{hour}:{minute}:{second}'
    if generator.random() < 0.5:
        value += '.' + _digits(generator, 0, 9, _DECIMALS)
    if generator.random() < 0.5:
        value += generator.choice(('', '', ' ', '  ', '\t')) + generator.choice(
            _SCALAR_ZONES
        )
    return value


def _quoted_scalar(generator: random.Random, known: Sequence[Any]) -> str:
    """Draw a quoted value: pieces and escapes between quotes, which may not match."""
    quote = generator.choice(('"', '"', "'", "'", ''))
    pieces = []
    for _ in range(generator.randint(0, _TOKENS)):
        drawn = generator.random()
        if drawn < 0.35:
            pieces.append(generator.choice(_SCALAR_ESCAPES))
        elif drawn < 0.6:
            pieces.append(generator.choice(_SCALAR_ODD))
        elif drawn < 0.7:
            pieces.append(_char(generator))
        else:
            pieces.append(_token(generator, breaks=True))
    end = quote if generator.random() < 0.9 else generator.choice(('"', "'", ''))
    return quote + ''.join(pieces) + end


def _touched(generator: random.Random, value: str) -> str:
    """Return ``value`` as it is, or touched in one place.

    White space or a line break may end it, a character that reads as
    structure open it, or such a character go in anywhere; or one of its
    characters is taken out or replaced.
    """
    drawn = generator.random()
    if drawn < 0.55:
        return value
    if drawn < 0.65:
        return value + generator.choice(
            ('\n', '\n', '\n\n', ' ', '\t', '\r', '\x85', '\n ')
        )
    if drawn < 0.7:
        return generator.choice(_SCALAR_ODD) + value
    odd = generator.choice((*_SCALAR_ODD, *_SCALAR_ALPHABET))
    at = generator.randint(0, len(value))
    if (drawn < 0.8) or not value:
        return value[:at] + odd + value[at:]
    at = min(at, len(value) - 1)
    if drawn < 0.9:
        return value[:at] + value[at + 1 :]
    return value[:at] + odd + value[at + 1 :]


def _linted_block(generator: random.Random) -> list[str]:
    """Draw the lines of a block as the checks of one file read it: fields of the keys they read, or a whole block of another shape.

    Most blocks hold a few fields the checks tell apart, the same field
    twice now and then, with comment lines and blank lines between them and
    now and then a long desc; some are a block a repair or a reader of a
    field meets, and a few a body that is no mapping, a mapping no writer
    reaches or an empty block. A few are left open.
    """
    drawn = generator.random()
    if drawn < 0.1:
        return generator.choice(_LINT_BLOCKS).split(_NEWLINE)
    if drawn < 0.25:
        drawer = repaired if generator.random() < 0.5 else read_block
        return drawer(generator, ()).split(_NEWLINE)
    lines = ['---']
    for _ in range(generator.randint(0, 5)):
        if generator.random() < 0.15:
            lines.append(generator.choice(_READ_BETWEEN))
        lines.extend(generator.choice(_LINT_FIELDS).split(_NEWLINE))
    if generator.random() < 0.1:
        lines.extend(_long_desc(generator).split(_NEWLINE))
    if generator.random() < 0.95:
        lines.append('---')
    return lines


def _linted_line(generator: random.Random) -> str:
    """Draw what a known file takes among its lines: a field of a block, a row of an index, or a line of a page."""
    drawn = generator.random()
    if drawn < 0.4:
        return generator.choice(_LINT_FIELDS)
    if drawn < 0.55:
        return generator.choice(_LINT_ROWS)
    return _markdown_line(generator)


def _long_desc(generator: random.Random) -> str:
    """Draw a desc about as long as lint notes one: of one character, on one line or folded over several, with a period at its end."""
    char = generator.choice(_LONG_DESC_CHARS)
    text = char * (generator.choice(_LONG_DESC_LENGTHS) - 1) + '.'
    if generator.random() < 0.5:
        return f'desc: {text}'
    width = generator.randint(40, 120)
    folded = [text[at : at + width] for at in range(0, len(text), width)]
    return 'desc: >-\n' + _NEWLINE.join(f'  {line}' for line in folded)


def _markdown_line(generator: random.Random) -> str:
    """Draw one line of a page, by the weight of its group, now and then with a code span, a comment or a control character put in it."""
    groups = [group for group, _ in _MARKDOWN_GROUPS]
    weights = [weight for _, weight in _MARKDOWN_GROUPS]
    line = generator.choice(generator.choices(groups, weights)[0])
    if generator.random() < 0.15:
        piece = generator.choice(
            (*_MARKDOWN_SPANS, *_MARKDOWN_COMMENTS, *_MARKDOWN_CONTROLS)
        )
        at = generator.randint(0, len(line))
        line = line[:at] + piece + line[at:]
    return line


def _fenced(generator: random.Random) -> list[str]:
    """Draw the lines of a frontmatter block as a file opens with one: closed, left open, or opened by a line that only looks like a fence."""
    lines = [generator.choice(_FENCE_OPENINGS)]
    lines.extend(key_line(generator, ()) for _ in range(generator.randint(0, 3)))
    closing = generator.choice(_FENCE_CLOSINGS)
    if closing:
        lines.append(closing)
    return lines


def _rows(generator: random.Random) -> list[str]:
    """Draw the rows of an index: each with the lines that go on with its description, and blank lines and rows out of form between them."""
    lines = []
    for _ in range(generator.randint(0, _ROWS)):
        drawn = generator.random()
        if drawn < 0.1:
            lines.append(generator.choice(_UNFORMED_ROWS).replace(_NEWLINE, ' '))
        else:
            lines.append(_row(generator))
        for _ in range(generator.randint(0, 2) if drawn < 0.4 else 0):
            lines.append(generator.choice(_CONTINUATIONS))
        lines.extend(
            generator.choice(_BLANKS) for _ in range(generator.randint(0, _ROW_BLANKS))
        )
    return lines


def _row(generator: random.Random) -> str:
    """Draw a link row: with a description or none, now and then escaped as a formatter escapes it, and with white space or the unit separator around it."""
    row = f'[[{generator.choice(_TARGETS)}|{generator.choice(_LABELS)}]]'
    start = generator.choice(_DESC_STARTS)
    if start:
        row += start + generator.choice(_DESCS)
    if generator.random() < 0.3:
        row = _escaped(generator, row)
    if generator.random() < 0.2:
        row = generator.choice(_BLANKS) + row + generator.choice(_BLANKS)
    return row.replace(_NEWLINE, ' ')


def _escaped(generator: random.Random, row: str) -> str:
    """Return ``row`` with some of its brackets and underscores escaped with a backslash, as a formatter escapes them, its first bracket most often among them."""
    chars = []
    for at, char in enumerate(row):
        if (char in '[]_') and (generator.random() < (0.9 if at == 0 else 0.6)):
            chars.append('\\')
        chars.append(char)
    return ''.join(chars)


def _link(generator: random.Random) -> dict[str, Any]:
    """Draw one row an index is written with, as the marked form of a tuple of a target, a label and a description."""
    label = generator.choice(_LABELS)
    drawn = generator.random()
    if drawn < 0.3:
        description = desc(generator, ())
    elif drawn < 0.4:
        description = _NEWLINE + generator.choice(_DESCS)
    else:
        description = generator.choice(_DESCS)
    return _tuple([generator.choice(_TARGETS), label, description])


def _index_rows(index: str) -> list[list[str]]:
    """Return the rows of ``index`` above its delimiter, each a target, a label and a description with the lines that go on with it."""
    rows: list[list[str]] = []
    for line in index.split(_NEWLINE):
        if line.rstrip() == _INDEX_DELIMITER:
            break
        found = _ROW.match(line.strip())
        if found:
            rows.append([found[1], found[2], found[3] or ''])
        elif rows and line.strip():
            rows[-1][2] += _NEWLINE + line.rstrip()
    return rows


def _tuple(items: Sequence[Any]) -> dict[str, Any]:
    """Return ``items`` in the marked form of a tuple."""
    return {'~': 'tuple', 'items': list(items)}


def _mapping(items: Mapping[str, Any]) -> dict[str, Any]:
    """Return ``items`` in the marked form of a mapping, its pairs in order."""
    return {'~': 'map', 'items': [[key, value] for key, value in items.items()]}
