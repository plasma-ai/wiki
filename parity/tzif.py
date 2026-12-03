"""Functions for the zone files the function differential draws.

``zoneinfo`` builds a zone from the TZif data (RFC 8536) of a file on its
search path, and v1 judges the file first: it refuses one ``zoneinfo`` reads
otherwise than the RFC, and one a strict reader of the RFC refuses
(``SPEC.md``, Function Differential). A drawn zone file is TZif
data written from a number: its two headers and their versions, its
transitions, its local time types, leap second records, indicators and a
footer, which holds a rule of the grammar of POSIX's ``TZ`` variable or
none. The draw puts a part now and then on either side of a margin at which
a file is refused, and names each class of fault the file is in
(:data:`CLASSES`), by the rules the specification states for them. A class
says what the draw aimed at; whether a file can be used, and why not, is
v1's to say, and an engine is held to that.

A key names a drawn file whole, as ``Drawn/<classes>/<number>``: the file is
written from the number again wherever the key is read, so a case that names
one is a case of its own, and the classes are joined by ``+``, or are
``clean`` for a file in none.
"""

from __future__ import annotations

import calendar
import dataclasses
import datetime as dt
import functools
import itertools
import random
import re
import struct
from collections.abc import Iterable, Sequence
from typing import Any, Optional

__all__ = [
    'CLASSES',
    'CLEAN',
    'FOLDER',
    'File',
    'data',
    'draw',
    'instants',
    'near',
    'paired',
    'read',
]

#: the folder below the zone folder of a run that holds every drawn file; no
#: key of the IANA database opens with it
FOLDER = 'Drawn'
#: the classes of a file in none of :data:`CLASSES`
CLEAN = 'clean'
#: the classes of fault a drawn zone file is in, each with what puts a file in
#: it: the ways ``zoneinfo`` reads a file otherwise than RFC 8536, and what a
#: strict reader of TZif data refuses
CLASSES = {
    'version-one': 'its first header is of version 1 by the digit 1',
    'version-below': (
        'its second header is of a version below 2, over a footer that holds a rule'
    ),
    'daylight-first': (
        'its first local time type is daylight time, and a later one that is'
        ' not has another offset'
    ),
    'set-back': (
        'a transition sets the clock back by more than the time since the one before it'
    ),
    'set-backs': (
        'two transitions in a row set the clock back, and the local times the'
        ' first repeats reach the smaller wall-clock time of the second'
    ),
    'daylight-day': (
        'a daylight type is a day or more from standard time, by the transitions'
        ' around it'
    ),
    'descending': 'a transition is at an instant below the one before it',
    'late': 'a transition comes after 9599-12-30T22:00:00Z',
    'early': (
        'its first transition comes more than 2**63 - 1 seconds before the last'
        ' second of 9999'
    ),
    'rule-day': 'a date of its rule is a zero-based day',
    'rule-j59': 'a date of its rule is J59',
    'rule-apart': 'its rule has daylight time a day or more from standard time',
    'rule-margin': (
        'the dates of its rule come within three days of each other or of an'
        ' end of the year'
    ),
    'rule-near': 'its rule first changes the clock within four days of its last transition',
    'offset-26h': 'a local time type is 26 hours or more from UTC',
    'footer-disagrees': (
        'its rule gives another type than its last transition at that instant'
    ),
    'rule-unread': 'its rule has an offset of 25 hours or more',
    'offset-day': (
        'a local time type or its rule is a day or more from UTC, which datetime'
        ' does not hold'
    ),
    'damaged': 'bytes are cut from its end or changed',
}

# the seconds of a day and of a year of 365 days, the days of each month of
# such a year, and the margins of a rule's dates and of its first change
_DAY = 86_400
_YEAR = 365 * _DAY
_MONTHS = (31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31)
_RULE_MARGIN = 3 * _DAY
_TRANSITION_MARGIN = 4 * _DAY
# the least and the most instant 64 bits hold, and so a case
_LEAST = -(2**63)
_MOST = 2**63 - 1
# the last instant the engine's own instants reach, which it reads an
# instant past 400 years before; the last transition it reads, 400 years
# before that instant; and the first, 2**63 - 1 seconds before the last
# instant `datetime` holds
_REACHED = 253_402_207_200
_CYCLE = 146_097 * _DAY
_LATE = _REACHED - _CYCLE
_EARLY = _LEAST + 253_402_300_799
# the first and the last instant `datetime` holds, and the offset past which
# the engine's reader refuses a type
_FIRST = -62_135_596_800
_LAST = 253_402_300_799
_OFFSET_LIMIT = 93_599
# the offset of a rule from which the engine's reader refuses it, 25 hours
_RULE_LIMIT = 90_000
# the key of a drawn file, and the version bytes of a header
_KEY = re.compile(rf'{FOLDER}/([a-z0-9+-]+)/([0-9a-f]{{16}})')
_VERSION_1 = b'\x00'
_DIGIT_1 = b'1'

# the offsets of local time types, among them a day apart and a second short
# of a day from UTC; the gaps between transitions; and where the first falls
_OFFSETS = (
    0,
    3_600,
    -3_600,
    7_200,
    -18_000,
    19_800,
    20_700,
    34_200,
    -12_645,
    50_400,
    -43_200,
    43_200,
    43_199,
    -43_199,
    86_399,
    -86_399,
)
_GAPS = (0, 1, 1_799, 1_800, 3_599, 3_600, 3_601, 7_200, 86_399, 86_400)
_STARTS = (
    -(2**31) - 3_600,
    -2_208_988_800,
    -1,
    0,
    1_000_000_000,
    1_700_000_000,
    2_147_480_000,
    4_102_444_800,
    32_503_680_000,
)
# the abbreviations of types and rules, and the daylight bytes of a type:
# `zoneinfo` reads any but zero as daylight time, the engine's reader one
_NAMES = ('AAA', 'BBB', 'CCC', 'STD', 'DST', 'LMT', '+03', '-0330')
_DAYLIGHT = (0, 0, 0, 1, 1, 1, 2)
# the offsets of a rule's standard time, and what daylight time adds to it
_RULE_OFFSETS = (0, 3_600, -18_000, 19_800, 34_200, -12_600, 45_900, -43_200, 50_400)
_RULE_SHIFTS = (3_600, 3_600, 1_800, 7_200, -3_600, 1_200, 82_800, 43_200)
_RULE_TIMES = (7_200, 7_200, 0, 3_600, -3_600, 90_000, 1_800, -7_200)
# the years a rule's changes are put to, and the moments around a change
_YEARS = (1970, 2000, 2023, 2024, 2038, 2100)
_AROUND = (-3_601, -3_600, -1, 0, 1, 1_799, 3_599, 3_600, 86_400)
# rules a day from UTC, and dates of a rule within three days of a year's end
# or start or of each other, for a file past the margins of two checks
_DAY_RULES = (
    'XXX-24',
    'XXX24',
    'XXX0YYY24,M3.2.0,M11.1.0',
    'XXX-23YYY,M3.2.0,M11.1.0',
)
_MARGINED = ('M1.1.0,M11.1.0', 'M3.2.0,M3.3.0', 'J100/0,J104/0')
# how far past a rule's first change after the last transition its instants
# reach, and in how many parts they cut that time and the time before it
_SPREAD = 7_200
_PARTS = 8


@dataclasses.dataclass(frozen=True)
class File:
    """A drawn zone file.

    Attributes:
        data: The bytes of the file.
        classes: The classes of :data:`CLASSES` it is in, sorted; empty for
            a file in none.

    """

    data: bytes
    classes: tuple[str, ...]


@dataclasses.dataclass(frozen=True)
class _Date:
    """A date of a rule, and the local time it changes the clock at.

    Attributes:
        form: ``M`` for a weekday of a month, ``J`` for a day of the year
            that never counts 29 February, ``n`` for a zero-based one.
        numbers: The month, the week and the weekday of ``M``; the day of
            the others.
        time: The local time, in seconds after midnight.

    """

    form: str
    numbers: tuple[int, ...]
    time: int


@dataclasses.dataclass(frozen=True)
class _Rule:
    """A rule of a footer, as the grammar of POSIX's ``TZ`` variable writes it.

    Attributes:
        standard: The abbreviation and the offset of standard time, east of
            UTC in seconds.
        daylight: Those of daylight time, or ``None`` for a rule of standard
            time alone.
        dates: The date daylight time starts and the date it ends; empty for
            standard time alone.
        spelled: The offsets the text of the rule spells, which leaves out
            that of daylight time an hour from standard time.

    """

    standard: tuple[str, int]
    daylight: Optional[tuple[str, int]]
    dates: tuple[_Date, ...]
    spelled: tuple[int, ...] = ()


@dataclasses.dataclass(frozen=True)
class _Zone:
    """The parts of a drawn zone file.

    Attributes:
        versions: The version byte of the first header and of the second.
            ``NUL`` first is data of version 1, one block and no footer.
        transitions: Each transition's instant and the index of its type.
        types: Each local time type's offset east of UTC in seconds, its
            daylight byte and its abbreviation.
        leaps: Each leap second record's instant and correction.
        indicators: How many standard and UT indicators the data holds:
            none, or one for each type.
        footer: The rule of the footer, empty for an empty footer.
        cut: How many bytes of the data are kept; ``None`` for all.
        changed: The position of a byte changed, and its new value.

    """

    versions: tuple[bytes, bytes]
    transitions: tuple[tuple[int, int], ...]
    types: tuple[tuple[int, int, str], ...]
    leaps: tuple[tuple[int, int], ...] = ()
    indicators: tuple[int, int] = (0, 0)
    footer: str = ''
    cut: Optional[int] = None
    changed: Optional[tuple[int, int]] = None


def draw(generator: random.Random) -> str:
    """Draw a zone file and return its key."""
    number = generator.getrandbits(64)
    file = _file(number)
    classes = '+'.join(file.classes) or CLEAN
    return f'{FOLDER}/{classes}/{number:016x}'


def data(generator: random.Random) -> bytes:
    """Draw a zone file and return its bytes."""
    return _file(generator.getrandbits(64)).data


def paired(generator: random.Random) -> bytes:
    """Draw a zone file past the margins of two checks in a row, and return its bytes.

    v1's judge refuses data with several faults for the check it runs first,
    so a file with the faults of two checks it runs one after the other holds
    an engine to their order. Its data is of version 2 or later, and each part
    past a margin is one of a few.
    """
    version = generator.choice((b'2', b'3', b'4'))
    pair = generator.randrange(13)
    year = generator.choice(_YEARS)
    start = _start(year)
    gap = generator.choice((1, 600, 1_800, 3_599))
    first = generator.choice((_EARLY, _EARLY - 1, _LEAST))
    last = _LATE + generator.choice((1, 3_600, _LAST - _REACHED))
    day = generator.randint(0, 365)
    margined = generator.choice(_MARGINED)
    transitions = []
    types = [(-18_000, 0, 'EST')]
    footer = ''
    if pair == 0:
        # a rule a day from UTC that disagrees with the last transition
        transitions = [(start + 60 * _DAY, 0)]
        footer = generator.choice(_DAY_RULES)
    elif pair == 1:
        # a rule that disagrees with the last transition, and that names
        # a zero-based day
        transitions = [(start + 60 * _DAY, 0)]
        forms = (f'CET-1CEST,{day},M10.5.0', f'CET-1CEST,M3.5.0,{day}')
        footer = generator.choice(forms)
    elif pair == 2:
        # a rule of a zero-based day and of J59, either first
        footer = generator.choice((f'AAA0BBB,J59,{day}', f'AAA0BBB,{day},J59'))
    elif pair == 3:
        # a rule of daylight time a day from standard time, and of a
        # zero-based day or of J59
        date = generator.choice((f'{day}', 'J59'))
        forms = (f'AAA12BBB-12,{date},M11.1.0', f'AAA-12BBB12,M3.2.0,{date}')
        footer = generator.choice(forms)
    elif pair == 4:
        # a rule of daylight time a day from standard time, and dates of
        # it at a margin
        footer = generator.choice(('AAA12BBB-12', 'AAA-12BBB12')) + f',{margined}'
    elif pair == 5:
        # a rule at a margin of its dates, and transitions out of order in
        # December, which the rule's standard time agrees with
        transitions = [(start + 340 * _DAY + gap, 0), (start + 340 * _DAY, 0)]
        footer = f'EST5EDT,{margined}'
    elif pair == 6:
        # transitions out of order past the last the engine reads
        transitions = [(last + gap, 0), (last, 0)]
    elif pair == 7:
        # a first transition at the 64-bit bound or below, and a last one
        # past the last the engine reads
        transitions = [(first, 0), (last, 0)]
    elif pair == 8:
        # a first transition at the 64-bit bound or below, from a first type
        # of daylight time
        offset = generator.choice((3_600, -3_600, 7_200))
        transitions = [(first, 1)]
        types = [(offset, 1, 'XDT'), (0, 0, 'XST')]
    elif pair == 9:
        # a first type of daylight time, and a transition that sets the
        # clock back past the one before it
        transitions = [(start, 1), (start + gap, 2)]
        types = [(3_600, 1, 'XDT'), (0, 0, 'XST'), (-7_200, 0, 'YST')]
    elif pair == 10:
        # two transitions in a row that set the clock back, the second
        # past the first
        transitions = [(start, 1), (start + gap, 2)]
        types = [(7_200, 0, 'AAA'), (3_600, 0, 'BBB'), (0, 0, 'CCC')]
    elif pair == 11:
        # a daylight type a day from standard time, and a transition after
        # it that sets the clock back past the one before
        transitions = [
            (start, 0),
            (start + 30 * _DAY, 1),
            (start + 60 * _DAY, 0),
            (start + 60 * _DAY + gap, 2),
        ]
        types = [(-7_200, 0, 'AAA'), (79_200, 1, 'BBB'), (-36_000, 0, 'CCC')]
    else:
        # a daylight type a day from standard time, and a last transition one
        # to four days before the rule first changes the clock
        change = start + (99 + calendar.isleap(year)) * _DAY + 7_200
        later = change - generator.randint(1, 4) * _DAY
        transitions = [(later - 60 * _DAY, 0), (later - 30 * _DAY, 1), (later, 0)]
        types = [(-7_200, 0, 'AAA'), (79_200, 1, 'BBB')]
        footer = 'AAA2BBB,J100/0,J200/0'
    zone = _Zone(
        versions=(version, version),
        transitions=tuple(transitions),
        types=tuple(types),
        footer=footer,
    )
    return _data(zone)


def read(key: Any) -> Optional[File]:
    """Return the drawn file ``key`` names, or ``None`` for a key that names none.

    The file is written again from the number of the key, and a key whose
    classes are not those of its file names none.
    """
    if not isinstance(key, str):
        return None
    match = _KEY.fullmatch(key)
    if match is None:
        return None
    file = _file(int(match[2], 16))
    if ('+'.join(file.classes) or CLEAN) != match[1]:
        return None
    return file


def instants(key: str) -> tuple[int, ...]:
    """Return the instants a case of the drawn file ``key`` is put to.

    They lie around each transition and each change of its rule in a few
    years, before the first transition and at the edges of ``datetime``,
    and they hold every instant of :func:`near`.
    """
    zone = _zone(_number(key))
    found = {_FIRST - 1, _FIRST, 0, _LAST, _LAST + 1, *near(key)}
    transitions = _transitions(zone)
    for instant, _ in transitions:
        found.update(instant + moment for moment in _AROUND)
    rule = _parse(zone.footer) if _wide(zone) else None
    if (rule is not None) and rule.dates:
        years: set[int] = set(_YEARS)
        if transitions:
            year = _year(transitions[-1][0])
            years.update(range(year - 1, year + 3))
        for year in sorted(years):
            if 1 < year < 9999:
                for change in _changes(rule, year):
                    found.update(change + moment for moment in _AROUND)
    return _held(found)


def near(key: str) -> tuple[int, ...]:
    """Return the instants where the readers of the drawn file ``key`` part most often.

    Those are the instants around its last transition and its rule's first
    change after it, where the transitions give way to the rule; and those
    of each margin the file stands near: past the last instant the engine
    reaches, up to its last transition 400 years on; before the transition
    after a first one near the 64-bit bound; and, for a rule whose dates
    come near an end of the year, each other or 29 February, the hours in
    which the local year and the year in UTC differ, and the day after
    each change of a leap year (:func:`_margins`). Empty for a file with no
    transition and no rule.
    """
    zone = _zone(_number(key))
    transitions = _transitions(zone)
    rule = _parse(zone.footer) if _wide(zone) else None
    found: set[int] = set()
    if transitions:
        last = transitions[-1][0]
        found.update(last + moment for moment in _AROUND)
        if (rule is not None) and rule.dates:
            following = [change for change in _around(rule, last) if change > last]
            if following:
                change = min(following)
                found.update(change + moment for moment in _AROUND)
                # and instants spread from the last transition to that change,
                # and from it over the time a clock set back by the rule repeats
                for start, span in ((last, change - last), (change, _SPREAD)):
                    found.update(_spread(start, span))
        # an instant past the engine's last reads 400 years before, where a
        # last transition after that earlier instant has not yet come
        if last > _LATE - _DAY:
            end = min(last + _CYCLE, _LAST)
            found.update({_REACHED + 1, end - 1, end, end + 1})
            found.update(_spread(_REACHED, end - _REACHED))
        # the local times the transition after the first repeats, which
        # `zoneinfo` looks up in the other fold where its sums wrap
        if (transitions[0][0] < _EARLY + _DAY) and (len(transitions) > 1):
            second = transitions[1][0]
            found.update(second + moment for moment in _AROUND)
            found.update(_spread(second - _SPREAD, _SPREAD))
    # a rule alone changes the clock in a leap year and the year after it,
    # and after the last transition it governs the years that follow
    if (rule is not None) and rule.dates:
        years = (2024, 2025)
        if transitions:
            year = min(_year(transitions[-1][0]), 9995)
            years = (year + 1, year + 2)
        else:
            for year in years:
                for change in _changes(rule, year):
                    found.update(change + moment for moment in _AROUND)
        found.update(_margins(rule, years))
    return _held(found)


# ------ helper functions


def _held(found: Iterable[int]) -> tuple[int, ...]:
    """Return the instants of ``found`` that 64 bits hold, which a case holds alone, in order."""
    return tuple(sorted(instant for instant in found if _LEAST <= instant <= _MOST))


def _spread(start: int, span: int) -> set[int]:
    """Return the instants that cut ``span`` seconds from ``start`` in :data:`_PARTS` parts."""
    return {start + span * part // _PARTS for part in range(1, _PARTS)}


def _margins(rule: _Rule, years: Sequence[int]) -> set[int]:
    """Return the instants of ``years`` around the margins the dates of a rule come near.

    Where a date comes within four days of an end of the year or of the
    other date, they are the hours of a year's start in which the local
    year and the year in UTC differ, either of which a reader may take the
    rule's dates from. The starts are the first two, in the 28 years from
    ``years`` on in which the weekdays of the calendar repeat, that a change
    comes within four days of or that daylight time runs across in one of
    the years it parts and not in the other; or else those of ``years``.
    Where a date is a day of the year from ``J58`` to ``J60``, they are the
    day after each change of the next leap year, which holds 29 February.
    """
    found: set[int] = set()
    edges = [_span(date) for date in rule.dates if date.form != 'n']
    close = (len(edges) == 2) and not (
        (edges[0][1] + _TRANSITION_MARGIN < edges[1][0])
        or (edges[1][1] + _TRANSITION_MARGIN < edges[0][0])
    )
    if close or any(
        (earliest < _TRANSITION_MARGIN) or (latest > _YEAR - _TRANSITION_MARGIN)
        for earliest, latest in edges
    ):
        starts: dict[int, None] = {}
        for year in range(years[0], min(years[0] + 28, 9997)):
            changes, following = _changes(rule, year), _changes(rule, year + 1)
            if (changes[0] < changes[1]) != (following[0] < following[1]):
                starts[_start(year + 1)] = None
            for change in changes:
                for start in (_start(year), _start(year + 1)):
                    if abs(change - start) < _TRANSITION_MARGIN:
                        starts[start] = None
        for start in list(starts)[:2] or [_start(year) for year in years]:
            found.update({start - 1, start, start + 1})
            for offset in _offsets(rule):
                found.update(_spread(start - offset, offset))
    if any((date.form == 'J') and (58 <= date.numbers[0] <= 60) for date in rule.dates):
        leap = next(
            year for year in range(years[0], years[0] + 8) if calendar.isleap(year)
        )
        for change in _changes(rule, leap):
            found.update(_spread(change, _DAY))
    return found


def _start(year: int) -> int:
    """Return the instant ``year`` starts at in UTC."""
    return _local(_Date('n', (0,), 0), year)


def _number(key: str) -> int:
    """Return the number a key of a drawn file is written from."""
    return int(key.rpartition('/')[2], 16)


@functools.lru_cache(maxsize=4_096)
def _file(number: int) -> File:
    """Return the drawn file of ``number``."""
    zone = _zone(number)
    return File(data=_data(zone), classes=_classes(zone))


@functools.lru_cache(maxsize=4_096)
def _zone(number: int) -> _Zone:
    """Return the parts of the drawn file of ``number``.

    Three in ten are a rule alone, from the whole grammar an engine reads or
    a sound one, now and then at a margin of its dates; four in ten are
    transitions and types, with a footer they agree with or not; and three
    in ten stand at one margin each. One in twenty is cut or has a byte
    changed.
    """
    generator = random.Random(number)
    drawn = generator.random()
    if drawn < 0.3:
        zone = _ruled(generator)
    elif drawn < 0.7:
        zone = _transitioned(generator)
    else:
        zone = _edged(generator)
    if generator.random() < 0.05:
        size = len(_data(zone))
        if generator.random() < 0.5:
            zone = dataclasses.replace(zone, cut=generator.randrange(size))
        else:
            at = generator.randrange(size)
            zone = dataclasses.replace(zone, changed=(at, generator.randrange(256)))
    return zone


def _ruled(generator: random.Random) -> _Zone:
    """Draw a zone of no transition: a rule alone, with one type.

    Now and then it has no rule and two or three types, of which
    ``zoneinfo`` reads the last at every instant, and RFC 8536 the first.
    """
    if generator.random() < 0.1:
        offsets = generator.sample(_OFFSETS, generator.randint(2, 3))
        types = tuple(
            (offset, generator.choice(_DAYLIGHT), generator.choice(_NAMES))
            for offset in offsets
        )
        version = generator.choice((_VERSION_1, b'2', b'3'))
        return _Zone(
            versions=(version, version),
            transitions=(),
            types=types,
            indicators=_indicators(generator),
        )
    drawn = generator.random()
    if drawn < 0.5:
        footer = _wild(generator)
    elif drawn < 0.8:
        footer = _text(_sound(generator))
    else:
        footer = _text(_marginal(generator))
    version = generator.choice((b'2', b'3', b'4'))
    types = ((0, 0, 'UTC'),)
    if generator.random() < 0.5:
        types = ((generator.choice(_OFFSETS), 0, generator.choice(_NAMES)),)
    return _Zone(
        versions=(version, version), transitions=(), types=types, footer=footer
    )


def _transitioned(generator: random.Random) -> _Zone:
    """Draw a zone of transitions and types.

    Its data is of version 1 now and then, and otherwise has an empty
    footer or a rule; the last transition takes the type the rule gives at
    its instant, but now and then another.
    """
    types = [
        (
            generator.choice(_OFFSETS),
            generator.choice(_DAYLIGHT),
            generator.choice(_NAMES),
        )
        for _ in range(generator.randint(1, 5))
    ]
    # the first type is standard time most often, as in a file of the database
    if generator.random() < 0.8:
        types[0] = (types[0][0], 0, types[0][2])
    transitions = _drawn_transitions(generator, types)
    drawn = generator.random()
    versions = (b'2', b'2')
    footer = ''
    if drawn < 0.2:
        versions = (_VERSION_1, _VERSION_1)
    elif drawn < 0.5:
        version = generator.choice((b'2', b'3', b'4'))
        versions = (version, version)
    else:
        version = generator.choice((b'2', b'3', b'4'))
        versions = (version, version)
        rule = _sound(generator)
        footer = _text(rule)
        transitions = _agreeing(generator, rule, types, transitions)
    return _Zone(
        versions=versions,
        transitions=tuple(transitions),
        types=tuple(types),
        leaps=_leaps(generator, transitions),
        indicators=_indicators(generator),
        footer=footer,
    )


def _edged(generator: random.Random) -> _Zone:
    """Draw a zone that stands on either side of one margin."""
    zone = _transitioned(generator)
    edge = generator.randrange(8)
    step = generator.choice((-1, 0, 1))
    transitions = list(zone.transitions)
    types = list(zone.types)
    if edge == 0:
        # a last transition a second before the last the engine reads, or at
        # it; or past it by up to the hours from the engine's last instant to
        # the last of `datetime`, where an instant read 400 years before
        # comes before the transition; to a type of another offset than the
        # one before
        if step == 1:
            step = generator.randint(1, _LAST - _REACHED)
        transitions[-1] = (_LATE + step, transitions[-1][1])
        transitions = _sorted(transitions)
        rule = _parse(zone.footer) if zone.footer else None
        if rule is not None:
            transitions = _agreeing(generator, rule, types, transitions, near=True)
        last = transitions[-1]
        before = types[transitions[-2][1]] if len(transitions) > 1 else types[0]
        if before[0] == types[last[1]][0]:
            types.append((types[last[1]][0] + 3_600, 0, 'PRE'))
            transitions.insert(-1, (last[0] - 10**6, len(types) - 1))
    elif edge == 1:
        # a first transition a second after the 64-bit bound, or at it; or
        # down at the least instant 64 bits hold, where the sums of
        # `zoneinfo` wrap and it looks the local times the next transition
        # repeats up in the other fold; to a type an hour or two ahead of the
        # next one
        first = _EARLY + step
        if step == -1:
            first = _LEAST + generator.choice((0, 1, 3_600))
        if len(transitions) < 2:
            later = max(transitions[0][0], 0) + 10**6
            transitions.append((later, transitions[0][1]))
        following = types[transitions[1][1]][0]
        types.append((following + generator.choice((3_600, 7_200)), 0, 'LMT'))
        transitions[0] = (first, len(types) - 1)
    elif edge == 2:
        # a rule whose first change falls four days after the last
        # transition, a second either side, or sooner; and now and then a
        # last transition that sets the clock back past that change, where
        # `zoneinfo` reads the local times it repeats by its table of
        # transitions and not by the rule
        rule = _sound(generator, changes=True)
        change = _changes(rule, generator.choice(_YEARS))[generator.randrange(2)]
        set_back = generator.choice((0, 3_600, 43_200))
        if generator.random() < 0.4:
            last = change - _TRANSITION_MARGIN + step
        else:
            last = change - generator.randint(1, set_back or 2 * _DAY)
        transitions = [item for item in transitions if item[0] < last - 10**6]
        transitions.append((last, 0))
        transitions = _agreeing(generator, rule, types, transitions, near=True)
        if set_back:
            offset = types[transitions[-1][1]][0] + set_back
            types.append((offset, 0, 'PRE'))
            transitions.insert(-1, (last - 10**6, len(types) - 1))
        zone = dataclasses.replace(zone, footer=_text(rule))
    elif edge == 3:
        # a version byte of either header other than the file's own
        first = generator.choice((b'1', b'0', b'2', b'9', _VERSION_1))
        second = generator.choice((b'1', b'0', b'2', b'5', _VERSION_1))
        footer = zone.footer if generator.random() < 0.5 else _text(_sound(generator))
        zone = dataclasses.replace(zone, versions=(first, second), footer=footer)
    elif edge == 4:
        # a first type of daylight time beside a later one of standard time
        offset = types[0][0]
        types[0] = (offset, 1, types[0][2])
        types.append((offset if generator.random() < 0.5 else offset + 3_600, 0, 'STD'))
    elif edge == 5:
        # a daylight type a day, or a second less, from standard time
        offset = generator.choice((-43_200, -43_199, 0, -7_200))
        shift = generator.choice((86_399, 86_400, -86_399, -86_400))
        types.extend([(offset, 0, 'STD'), (offset + shift, 1, 'DST')])
        start = transitions[-1][0] + generator.choice(_GAPS[5:]) + 10**6
        standard, daylight = len(types) - 2, len(types) - 1
        transitions.extend(
            [
                (start, standard),
                (start + 10**7, daylight),
                (start + 2 * 10**7, standard),
            ]
        )
    elif edge == 6:
        # a type a day or 26 hours, or a second less, from UTC either way
        margin = generator.choice((_DAY, _OFFSET_LIMIT + 1))
        offset = (margin - 1 + max(step, 0)) * generator.choice((-1, 1))
        types.append((offset, 0, 'FAR'))
        transitions.append((transitions[-1][0] + 10**6, len(types) - 1))
    elif generator.random() < 0.5:
        # a transition one second either side of the one before it
        if len(transitions) < 2:
            transitions.append((transitions[0][0], transitions[0][1]))
        at = generator.randrange(1, len(transitions))
        instant = transitions[at - 1][0] + step
        transitions[at] = (instant, transitions[at][1])
    else:
        # two last transitions, the second below the first, each to an offset
        # that far above the one before: the wall-clock times stay in order,
        # and only the instants are out of it
        gap = generator.choice((1, 1_800, 3_600, 7_200))
        offset = types[transitions[-1][1]][0]
        start = transitions[-1][0] + 10**6
        types.extend([(offset + gap, 0, 'ONE'), (offset + 2 * gap, 0, 'TWO')])
        transitions.extend([(start, len(types) - 2), (start - gap, len(types) - 1)])
        zone = dataclasses.replace(zone, footer='')
    if zone.versions[0] == _VERSION_1 and edge in (0, 1, 2):
        zone = dataclasses.replace(zone, versions=(b'2', b'2'))
    return dataclasses.replace(zone, transitions=tuple(transitions), types=tuple(types))


def _drawn_transitions(
    generator: random.Random, types: Sequence[tuple[int, int, str]]
) -> list[tuple[int, int]]:
    """Draw one to six transitions to the types ``types``, in order most often.

    A gap is now and then the change of offset it makes, a second either
    side of it, or nothing, so a clock set back meets the one before.
    """
    instant = generator.choice(_STARTS) + generator.randrange(-_DAY, _DAY)
    previous = 0
    transitions = []
    for _ in range(generator.randint(1, 6)):
        index = generator.randrange(len(types))
        if transitions:
            drawn = generator.random()
            if drawn < 0.7:
                gap = generator.randint(10**6, 10**8)
            elif drawn < 0.85:
                change = abs(types[previous][0] - types[index][0])
                gap = change + generator.choice((-1, 0, 1))
            elif drawn < 0.97:
                gap = generator.choice(_GAPS)
            else:
                gap = -generator.choice((1, 3_600))
            instant += gap
        transitions.append((instant, index))
        previous = index
    return transitions


def _agreeing(
    generator: random.Random,
    rule: _Rule,
    types: list[tuple[int, int, str]],
    transitions: list[tuple[int, int]],
    *,
    near: bool = False,
) -> list[tuple[int, int]]:
    """Return ``transitions`` with the last one to the type ``rule`` gives at its instant.

    The type is added to ``types`` where it is missing. One file in ten
    takes another type instead. Unless ``near``, a last transition within
    two days of a change of the rule moves five days earlier, where the
    type the rule gives is plain.
    """
    instant = transitions[-1][0]
    if not near and any(
        abs(change - instant) < 2 * _DAY for change in _around(rule, instant)
    ):
        instant -= 5 * _DAY
    offset, daylight, name = _at(rule, instant)
    wanted = (offset, daylight, name)
    if generator.random() < 0.1:
        wanted = (offset + generator.choice((3_600, -1)), daylight, name)
    if wanted not in types:
        types.append(wanted)
    transitions = [item for item in transitions[:-1] if item[0] <= instant]
    transitions.append((instant, types.index(wanted)))
    return transitions


def _leaps(
    generator: random.Random, transitions: Sequence[tuple[int, int]]
) -> tuple[tuple[int, int], ...]:
    """Draw up to two leap second records, which both readers skip."""
    count = generator.choice((0, 0, 0, 1, 2))
    start = transitions[0][0] if transitions else 0
    return tuple((start + 10**6 * (number + 1), number + 1) for number in range(count))


def _indicators(generator: random.Random) -> tuple[int, int]:
    """Draw how many standard and UT indicators a file holds: none or one for each type."""
    return generator.choice(((0, 0), (0, 0), (1, 0), (1, 1)))


def _sorted(transitions: Iterable[tuple[int, int]]) -> list[tuple[int, int]]:
    """Return the transitions by instant."""
    return sorted(transitions, key=lambda item: item[0])


def _sound(generator: random.Random, *, changes: bool = False) -> _Rule:
    """Draw a rule of daylight time between two dates of mid-year, or now and then of standard time alone unless it ``changes`` the clock."""
    standard = generator.choice(_RULE_OFFSETS)
    names = generator.sample(('STD', 'DST', 'XYZ', 'ABC', '+03', '-0330'), 2)
    if (not changes) and (generator.random() < 0.2):
        return _Rule(standard=(names[0], standard), daylight=None, dates=())
    daylight = standard + generator.choice(_RULE_SHIFTS)
    dates = (_month(generator, (3, 4, 5)), _month(generator, (9, 10, 11)))
    if generator.random() < 0.3:
        dates = (_month(generator, (9, 10)), _month(generator, (3, 4)))
    if generator.random() < 0.3:
        dates = (
            _Date(form='J', numbers=(generator.randint(70, 150),), time=7_200),
            _Date(form='J', numbers=(generator.randint(220, 300),), time=3_600),
        )
    return _Rule(
        standard=(names[0], standard),
        daylight=(names[1], daylight),
        dates=dates,
    )


def _month(generator: random.Random, months: Sequence[int]) -> _Date:
    """Draw a weekday of a month among ``months``."""
    numbers = (
        generator.choice(months),
        generator.randint(1, 5),
        generator.randint(0, 6),
    )
    return _Date(form='M', numbers=numbers, time=generator.choice(_RULE_TIMES))


def _marginal(generator: random.Random) -> _Rule:
    """Draw a rule a second either side of a margin of its dates or its offsets, or inside it.

    A date lies three days from the start or the end of the year, or two
    dates three days apart, or less; a zero-based day or ``J59``; or
    daylight time a day, or a second less, from standard time.
    """
    rule = _sound(generator, changes=True)
    step = generator.choice((-1, 0, 1, 2))
    # half the dates lie deeper inside the margin, where `zoneinfo` reads the
    # rule otherwise
    if generator.random() < 0.5:
        step = -generator.randrange(_RULE_MARGIN + 1)
    start, end = rule.dates
    edge = generator.randrange(6)
    if edge == 0:
        # a date three days after the year starts
        start = _Date('J', (4,), step)
    elif edge == 1:
        # a date three days before the year ends
        end = _Date('J', (362,), -step)
    elif edge == 2:
        # two dates three days apart: `J100` spans two days, so a later date
        # four days on reads from a time past midnight
        start = _Date('J', (100,), 0)
        end = _Date('J', (104,), step)
    elif edge == 3:
        # a zero-based day
        start = _Date('n', (generator.randint(1, 364),), 7_200)
    elif edge == 4:
        # J59, or a day either side of it
        start = _Date('J', (generator.choice((58, 59, 60)),), 7_200)
    else:
        # daylight time a day from standard time
        standard = generator.choice((-43_200, -36_000))
        daylight = standard + _DAY - max(step, 0)
        return _Rule(
            standard=(rule.standard[0], standard),
            daylight=('DST', daylight),
            dates=rule.dates,
        )
    return dataclasses.replace(rule, dates=(start, end))


def _wild(generator: random.Random) -> str:
    """Draw a rule from the whole grammar an engine reads in a footer.

    Offsets reach 24 hours, dates take every form and day, among them a
    zero-based day and ``J59``, and times reach a week either way.
    """

    def offset() -> str:
        hours = generator.randrange(-14, 15)
        if generator.random() >= 0.8:
            hours = generator.randrange(-24, 25)
        text = f'{hours}'
        if generator.random() < 0.3:
            text += ':' + generator.choice(('30', '45', '00', '15'))
            if generator.random() < 0.3:
                text += ':' + generator.choice(('00', '30', '59'))
        return text

    def name() -> str:
        if generator.random() < 0.6:
            length = generator.choice((3, 3, 4, 5))
            return ''.join(generator.choice('ABCDEFGH') for _ in range(length))
        return '<' + generator.choice(('+03', '-0330', 'AB1', '+1245')) + '>'

    def date() -> str:
        drawn = generator.random()
        if drawn < 0.6:
            text = (
                f'M{generator.randrange(1, 13)}.{generator.randrange(1, 6)}'
                f'.{generator.randrange(0, 7)}'
            )
        elif drawn < 0.8:
            text = f'J{generator.randrange(1, 366)}'
        else:
            text = f'{generator.randrange(0, 366)}'
        if generator.random() < 0.6:
            hours = generator.choice(
                (0, 1, 2, 3, 24, 25, -1, -3, 26, 48, 167, -167, 100, 12)
            )
            text += f'/{hours}'
            if generator.random() < 0.3:
                text += ':30'
        return text

    if generator.random() < 0.15:
        return f'{name()}{offset()}'
    text = f'{name()}{offset()}{name()}'
    if generator.random() < 0.6:
        text += offset()
    return f'{text},{date()},{date()}'


def _text(rule: _Rule) -> str:
    """Return the text of a rule, as a footer holds it."""
    text = _abbreviation(rule.standard[0]) + _clock(-rule.standard[1])
    if rule.daylight is None:
        return text
    text += _abbreviation(rule.daylight[0])
    if rule.daylight[1] != rule.standard[1] + 3_600:
        text += _clock(-rule.daylight[1])
    for date in rule.dates:
        if date.form == 'M':
            text += ',M{}.{}.{}'.format(*date.numbers)
        else:
            text += f',{"J" if date.form == "J" else ""}{date.numbers[0]}'
        if date.time != 7_200:
            text += f'/{_clock(date.time)}'
    return text


def _abbreviation(name: str) -> str:
    """Return an abbreviation as a rule spells it: bare letters, or quoted."""
    return name if name.isalpha() else f'<{name}>'


def _clock(seconds: int) -> str:
    """Return a time or an offset as a rule spells it, ``[-]h[:mm[:ss]]``."""
    sign = '-' if seconds < 0 else ''
    hours, rest = divmod(abs(seconds), 3_600)
    minutes, seconds = divmod(rest, 60)
    if seconds:
        return f'{sign}{hours}:{minutes:02}:{seconds:02}'
    if minutes:
        return f'{sign}{hours}:{minutes:02}'
    return f'{sign}{hours}'


def _parse(text: str) -> Optional[_Rule]:
    """Return the rule a footer's text holds, or ``None`` for none.

    The grammar is the engine's: abbreviations of letters or quoted, offsets
    ``[+-]h[:mm[:ss]]`` of two digits of hours, dates ``Mm.w.d``, ``Jn`` and
    ``n``, and times of up to three digits of hours.
    """
    if not text:
        return None
    reader = _Reader(text)
    try:
        standard = (reader.abbreviation(), -reader.clock(2))
        if reader.done():
            return _Rule(
                standard=standard, daylight=None, dates=(), spelled=(standard[1],)
            )
        name = reader.abbreviation()
        spelled = [standard[1]]
        if reader.peek(','):
            offset = standard[1] + 3_600
        else:
            offset = -reader.clock(2)
            spelled.append(offset)
        dates = []
        for _ in range(2):
            reader.expect(',')
            dates.append(reader.date())
        if not reader.done():
            return None
    except ValueError:
        return None
    return _Rule(
        standard=standard,
        daylight=(name, offset),
        dates=tuple(dates),
        spelled=tuple(spelled),
    )


class _Reader:
    """Reads a rule from the front of its text."""

    def __init__(self: _Reader, text: str) -> None:
        """Initialize the reader at the start of ``text``."""
        self._text = text
        self._at = 0

    def done(self: _Reader) -> bool:
        """Return whether the text is read."""
        return self._at == len(self._text)

    def peek(self: _Reader, char: str) -> bool:
        """Return whether ``char`` comes next."""
        return self._text.startswith(char, self._at)

    def expect(self: _Reader, char: str) -> None:
        """Read ``char``.

        Raises:
            ValueError: If it does not come next.

        """
        if not self.peek(char):
            raise ValueError(char)
        self._at += 1

    def abbreviation(self: _Reader) -> str:
        """Read an abbreviation: letters, or any text between ``<`` and ``>``.

        Raises:
            ValueError: If there is none.

        """
        if self.peek('<'):
            end = self._text.find('>', self._at)
            if end < 0:
                raise ValueError('<')
            name = self._text[self._at + 1 : end]
            self._at = end + 1
            return name
        start = self._at
        while (
            (self._at < len(self._text))
            and self._text[self._at].isascii()
            and (self._text[self._at].isalpha())
        ):
            self._at += 1
        if self._at == start:
            raise ValueError('abbreviation')
        return self._text[start : self._at]

    def number(self: _Reader, fewest: int, most: int) -> int:
        """Read a number of ``fewest`` to ``most`` digits.

        Raises:
            ValueError: If fewer digits come next.

        """
        start = self._at
        while (
            (self._at - start < most)
            and (self._at < len(self._text))
            and self._text[self._at] in '0123456789'
        ):
            self._at += 1
        if self._at - start < fewest:
            raise ValueError('number')
        return int(self._text[start : self._at])

    def clock(self: _Reader, digits: int) -> int:
        """Read a time ``[+-]h[:mm[:ss]]`` of up to ``digits`` digits of hours, in seconds."""
        sign = -1 if self.peek('-') else 1
        if self.peek('-') or self.peek('+'):
            self._at += 1
        seconds = self.number(1, digits) * 3_600
        for unit in (60, 1):
            if not self.peek(':'):
                break
            self._at += 1
            seconds += self.number(2, 2) * unit
        return sign * seconds

    def date(self: _Reader) -> _Date:
        """Read a date and the local time it changes the clock at."""
        if self.peek('M'):
            self._at += 1
            month = self.number(1, 2)
            self.expect('.')
            week = self.number(1, 1)
            self.expect('.')
            weekday = self.number(1, 1)
            if not ((1 <= month <= 12) and (1 <= week <= 5) and (weekday <= 6)):
                raise ValueError('M')
            form, numbers = 'M', (month, week, weekday)
        elif self.peek('J'):
            self._at += 1
            form, numbers = 'J', (self.number(1, 3),)
            if not 1 <= numbers[0] <= 365:
                raise ValueError('J')
        else:
            form, numbers = 'n', (self.number(1, 3),)
            if numbers[0] > 365:
                raise ValueError('n')
        time = 7_200
        if self.peek('/'):
            self._at += 1
            time = self.clock(3)
        return _Date(form=form, numbers=numbers, time=time)


def _wide(zone: _Zone) -> bool:
    """Return whether the engine reads the second block of the zone and its footer."""
    return zone.versions[0] != _VERSION_1


def _transitions(zone: _Zone) -> tuple[tuple[int, int], ...]:
    """Return the transitions as the engine reads them: in four bytes for data of version 1."""
    if _wide(zone):
        return zone.transitions
    return tuple((_clamped(instant), index) for instant, index in zone.transitions)


def _clamped(instant: int) -> int:
    """Return an instant as four bytes hold it, at the nearer bound past them."""
    return max(-(2**31), min(2**31 - 1, instant))


def _classes(zone: _Zone) -> tuple[str, ...]:
    """Return the classes of :data:`CLASSES` the zone is in, by the rules the specification states."""
    if (zone.cut is not None) or (zone.changed is not None):
        return ('damaged',)
    first, second = zone.versions
    if first == _DIGIT_1:
        return ('version-one',)
    rule = _parse(zone.footer) if _wide(zone) else None
    below = second in (_VERSION_1, _DIGIT_1, b'0')
    if _wide(zone) and below and zone.footer:
        return ('version-below',)
    transitions = _transitions(zone)
    # where v1 raises as it writes a stamp
    offsets = [offset for offset, _, _ in zone.types]
    if rule is not None:
        offsets.extend(_offsets(rule))
    found = {'offset-day'} if any(abs(offset) >= _DAY for offset in offsets) else set()
    # what the engine's reader of TZif data refuses
    if any(abs(offset) > _OFFSET_LIMIT for offset, _, _ in zone.types):
        found.add('offset-26h')
    if (rule is not None) and any(
        abs(offset) >= _RULE_LIMIT for offset in rule.spelled
    ):
        found.add('rule-unread')
    if transitions and (rule is not None):
        instant, index = transitions[-1]
        offset, daylight, name = zone.types[index]
        if _at(rule, instant) != (offset, int(daylight == 1), name):
            found.add('footer-disagrees')
    if found - {'offset-day'}:
        return tuple(sorted(found))
    # what `zoneinfo` reads otherwise
    if rule is not None:
        found.update(_rule_classes(rule))
    if transitions:
        found.update(_transition_classes(zone, transitions, rule))
    return tuple(sorted(found))


def _offsets(rule: _Rule) -> list[int]:
    """Return the offsets of a rule: of standard time, and of daylight time where it has one."""
    if rule.daylight is None:
        return [rule.standard[1]]
    return [rule.standard[1], rule.daylight[1]]


def _rule_classes(rule: _Rule) -> set[str]:
    """Return the classes of a rule's dates and offsets."""
    if rule.daylight is None:
        return set()
    found = set()
    if abs(rule.daylight[1] - rule.standard[1]) >= _DAY:
        found.add('rule-apart')
    spans = []
    for date in rule.dates:
        if date.form == 'n':
            found.add('rule-day')
        elif date.numbers == (59,) and date.form == 'J':
            found.add('rule-j59')
        else:
            spans.append(_span(date))
    if len(spans) == 2:
        start, end = spans
        inside = all(
            (earliest > _RULE_MARGIN) and (latest < _YEAR - _RULE_MARGIN)
            for earliest, latest in spans
        )
        apart = (start[1] + _RULE_MARGIN < end[0]) or (end[1] + _RULE_MARGIN < start[0])
        if not (inside and apart):
            found.add('rule-margin')
    return found


def _span(date: _Date) -> tuple[int, int]:
    """Return the earliest and the latest second of the year a date falls on, over every year."""
    if date.form == 'J':
        (day,) = date.numbers
        days = (day - 1, day if day >= 60 else day - 1)
    else:
        month, week, _ = date.numbers
        earliest, latest = 1 << 62, -(1 << 62)
        for leap in (0, 1):
            before = sum(_MONTHS[: month - 1]) + (leap if month > 2 else 0)
            length = _MONTHS[month - 1] + (leap if month == 2 else 0)
            last = length if week == 5 else 7 * week
            earliest = min(earliest, before + last - 7)
            latest = max(latest, before + last - 1)
        days = (earliest, latest)
    return days[0] * _DAY + date.time, days[1] * _DAY + date.time


def _transition_classes(
    zone: _Zone, transitions: Sequence[tuple[int, int]], rule: Optional[_Rule]
) -> set[str]:
    """Return the classes of a zone's transitions and types."""
    found = set()
    offsets = [offset for offset, _, _ in zone.types]
    daylight = [flag != 0 for _, flag, _ in zone.types]
    if any(later[0] < earlier[0] for earlier, later in itertools.pairwise(transitions)):
        found.add('descending')
    if transitions[-1][0] > _LATE:
        found.add('late')
    if transitions[0][0] <= _EARLY:
        found.add('early')
    before = next((index for index, flag in enumerate(daylight) if not flag), 0)
    if offsets[before] != offsets[0]:
        found.add('daylight-first')
    found.update(_walls(transitions, offsets))
    for offset in _daylight_offsets(transitions, offsets, daylight):
        if abs(offset) >= _DAY:
            found.add('daylight-day')
    if (rule is not None) and rule.dates:
        last = transitions[-1][0]
        following = [change for change in _around(rule, last) if change > last]
        if following and min(following) - last <= _TRANSITION_MARGIN:
            found.add('rule-near')
    return found


def _walls(transitions: Sequence[tuple[int, int]], offsets: Sequence[int]) -> set[str]:
    """Return the classes of the two tables of wall-clock times ``zoneinfo`` looks a local time up in."""
    found = set()
    last: Optional[tuple[int, int]] = None
    previous = 0
    set_back = False
    for instant, index in transitions:
        one, other = offsets[previous], offsets[index]
        walls = (instant + max(one, other), instant + min(one, other))
        if (last is not None) and ((walls[0] < last[0]) or (walls[1] < last[1])):
            found.add('set-back')
        sets_back = one > other
        if set_back and sets_back and (last is not None) and (last[0] > walls[1]):
            found.add('set-backs')
        last = walls
        previous = index
        set_back = sets_back
    return found


def _daylight_offsets(
    transitions: Sequence[tuple[int, int]],
    offsets: Sequence[int],
    daylight: Sequence[bool],
) -> list[int]:
    """Return the offsets from standard time ``zoneinfo`` gives the daylight types the transitions find one for."""
    found: dict[int, int] = {}
    for at in range(1, len(transitions)):
        index = transitions[at][1]
        if (not daylight[index]) or (index in found):
            continue
        before = transitions[at - 1][1]
        offset = 0
        if not daylight[before]:
            offset = offsets[index] - offsets[before]
        if (offset == 0) and (index + 1 < len(offsets)) and (at + 1 < len(transitions)):
            after = transitions[at + 1][1]
            if daylight[after]:
                continue
            offset = offsets[index] - offsets[after]
        if offset != 0:
            found[index] = offset
    return list(found.values())


def _changes(rule: _Rule, year: int) -> tuple[int, int]:
    """Return the instants a rule starts and ends daylight time at in ``year``."""
    if rule.daylight is None:
        raise ValueError(
            'A rule of standard time alone changes the clock at no instant.'
        )
    start, end = rule.dates
    return (
        _local(start, year) - rule.standard[1],
        _local(end, year) - rule.daylight[1],
    )


def _around(rule: _Rule, instant: int) -> list[int]:
    """Return the changes of a rule in the years around ``instant``."""
    if rule.daylight is None:
        return []
    year = _year(instant)
    return [
        change
        for near in range(max(year - 1, 2), min(year + 2, 9998) + 1)
        for change in _changes(rule, near)
    ]


def _at(rule: _Rule, instant: int) -> tuple[int, int, str]:
    """Return the offset, the daylight flag and the abbreviation a rule gives at ``instant``."""
    if rule.daylight is None:
        return (rule.standard[1], 0, rule.standard[0])
    year = min(max(_year(instant), 2), 9998)
    start, end = _changes(rule, year)
    if start < end:
        inside = start <= instant < end
    else:
        inside = not (end <= instant < start)
    if inside:
        return (rule.daylight[1], 1, rule.daylight[0])
    return (rule.standard[1], 0, rule.standard[0])


def _local(date: _Date, year: int) -> int:
    """Return the instant of the local time a date of a rule changes the clock at in ``year``, as if it were UTC."""
    if date.form == 'M':
        month, week, weekday = date.numbers
        first = dt.date(year, month, 1)
        day = 1 + (weekday - (first.weekday() + 1) % 7) % 7 + 7 * (week - 1)
        length = calendar.monthrange(year, month)[1]
        while day > length:
            day -= 7
        moment = dt.date(year, month, day)
    elif date.form == 'J':
        (number,) = date.numbers
        moment = dt.date(year, 1, 1) + dt.timedelta(days=number - 1)
        if calendar.isleap(year) and (number >= 60):
            moment += dt.timedelta(days=1)
    else:
        moment = dt.date(year, 1, 1) + dt.timedelta(days=date.numbers[0])
    midnight = dt.datetime(moment.year, moment.month, moment.day, tzinfo=dt.UTC)
    return int(midnight.timestamp()) + date.time


def _year(instant: int) -> int:
    """Return the year of an instant in UTC, held to the years ``datetime`` holds."""
    instant = min(max(instant, _FIRST), _LAST)
    return (dt.datetime(1970, 1, 1, tzinfo=dt.UTC) + dt.timedelta(seconds=instant)).year


def _data(zone: _Zone) -> bytes:
    """Return the TZif data of a zone: data of version 1, or two blocks and a footer."""
    names = list(dict.fromkeys(name for _, _, name in zone.types))
    chars = b''.join(name.encode('ascii') + b'\x00' for name in names)
    starts = {}
    position = 0
    for name in names:
        starts[name] = position
        position += len(name) + 1
    standard, universal = zone.indicators

    def header(version: bytes) -> bytes:
        counts = (
            universal * len(zone.types),
            standard * len(zone.types),
            len(zone.leaps),
            len(zone.transitions),
            len(zone.types),
            len(chars),
        )
        return b'TZif' + version + b'\x00' * 15 + struct.pack('>6I', *counts)

    def block(wide: bool) -> bytes:
        time = '>q' if wide else '>i'
        out = b''.join(
            struct.pack(time, instant if wide else _clamped(instant))
            for instant, _ in zone.transitions
        )
        out += bytes(index for _, index in zone.transitions)
        for offset, daylight, name in zone.types:
            out += struct.pack('>iBB', offset, daylight, starts[name])
        out += chars
        for instant, correction in zone.leaps:
            out += struct.pack(time, instant if wide else _clamped(instant))
            out += struct.pack('>i', correction)
        out += bytes([standard]) * (standard * len(zone.types))
        out += bytes([universal]) * (universal * len(zone.types))
        return out

    first, second = zone.versions
    data = header(first) + block(False)
    if first != _VERSION_1:
        data += header(second) + block(True)
        data += b'\n' + zone.footer.encode('ascii') + b'\n'
    if zone.cut is not None:
        data = data[: zone.cut]
    if zone.changed is not None:
        at, value = zone.changed
        data = data[:at] + bytes([value]) + data[at + 1 :]
    return data
