"""Functions for judging whether a zone file's TZif data can write stamps.

``zoneinfo`` reads some TZif data otherwise than RFC 8536 specifies, and
reads some malformed data at all, where the engine of wiki 2.0 refuses it or
reads it by the RFC. So a zone file writes stamps only where both read it
alike: a strict reader of RFC 8536 reads it, within that reader's limits
(the years -9999 to 9999), ``zoneinfo`` reads it as RFC 8536 does, and
Python's ``datetime`` holds its offsets. No zone file of the current IANA
data is refused, as the tzdata package holds it or as zic builds it in
full. A zone file zic builds otherwise can be: zoneinfo writes some stamps
with the wrong time from a rule of daylight time all year, which zic writes
for a zone whose rules end in daylight time, and from the slim file zic
2022g builds for America/Ojinaga.
"""

from __future__ import annotations

import dataclasses
import itertools
import sys
from typing import Optional

__all__ = []

# the bytes of a TZif header, which ends in the six counts of its block
_HEADER = 44
# the seconds of a day, and of a year of 365 days
_DAY = 86_400
_YEAR = 365 * _DAY
# the nanoseconds of a second, the unit of a moment of civil time
_NANOS = 1_000_000_000
# the days of each month of a year of 365 days
_MONTH_DAYS = (31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31)
# the first and last instants the strict reader holds, -9999-01-02T01:59:59Z
# and 9999-12-30T22:00:00Z: a transition outside them is read at the nearer
_FIRST = -377_705_023_201
_LAST = 253_402_207_200
# the seconds of 400 years: the strict reader reads an instant past its last
# 400 years before, so a transition in those last 400 years misreads it
_CYCLE = 146_097 * _DAY
# a first transition at or below this is over 2**63 seconds before the last
# second of 9999, where zoneinfo's 64-bit sums of an instant and an offset wrap
_EARLIEST = -(2**63) + 253_402_300_799
# the longest abbreviation a footer rule may spell
_ABBREVIATION_MAX = 255
# the leading bytes of a block's abbreviations, within which the abbreviation
# of each local time type ends on a NUL
_ABBREVIATION_WINDOW = 256
# the strict reader's limit on a footer: its closing line break comes within
# this many bytes of its opening one
_FOOTER_MAX = 1_024
# how far the two dates of a rule of daylight time stay from each other and
# from either end of the year, for zoneinfo to give each instant the type
# RFC 8536 gives it: zoneinfo takes an instant's type from the dates of its
# year in UTC and its offset from those of its local year, which differ only
# within an offset, short of 26 hours, of the end of a year
_RULE_MARGIN = 3 * _DAY
# how far past the last transition the rule's first change stays, for
# zoneinfo to give it the rule's offset: it writes the offset of a local time
# up to the last transition's wall-clock time by its table of transitions, and
# may read a repeated hour of the rule at the fold of the type before
_TRANSITION_MARGIN = 4 * _DAY
# whether this Python's zoneinfo looks for the type after the last transition,
# past the end of the transitions: its C module stops there from 3.13.13 and
# 3.14.4 on, and no 3.11 or 3.12 release does
# (https://github.com/python/cpython/issues/145883)
_BEFORE_3_13_13 = sys.version_info < (3, 13, 13)
_EARLY_3_14 = (3, 14) <= sys.version_info < (3, 14, 4)
_READS_PAST_TRANSITIONS = _BEFORE_3_13_13 or _EARLY_3_14

# the reasons a zone file cannot be used, each named after what is wrong
# with its data
_NO_DATA = 'it holds no TZif data'
_SHORT = 'it is cut short'
_MALFORMED = 'it is not valid TZif data'
_OFFSET = 'a local time type is a day or more from UTC'
_RULE_OFFSET = 'its footer rule is a day or more from UTC'
_FOOTER = 'its footer is not a valid rule'
_DISAGREES = 'its footer rule disagrees with its last transition'
_VERSION_ONE = 'its first header gives version 1 as a digit'
_VERSION_BELOW = 'it holds a footer rule after a header of a version below 2'
_DESCENDING = 'its transitions are out of order'
_LATE = 'a transition comes after 9599-12-30T22:00:00Z'
_EARLY = 'its first transition is too early for 64-bit arithmetic'
_DAYLIGHT_FIRST = (
    'its first local time type is daylight time at another offset than standard time'
)
_SET_BACK = 'a transition sets the clock back past the one before it'
_SET_BACKS = 'two transitions in a row set the clock back over the same local times'
_SKIPPED_AND_REPEATED = 'a local time is both skipped and repeated'
_DAYLIGHT_DAY = 'a daylight time type is a day or more from standard time'
_READ_PAST = (
    'its last transition is to a daylight time type this Python reads past;'
    ' Python 3.13.13, 3.14.4 and later read it'
)
_RULE_DAY = 'its footer rule names a zero-based day'
_RULE_J59 = 'its footer rule names day J59'
_RULE_APART = 'its footer rule puts daylight time a day or more from standard time'
_RULE_MARGIN_REASON = (
    'its footer rule changes the clock within three days of another change or'
    " of a year's end"
)
_RULE_NEAR = 'its footer rule changes the clock within four days of its last transition'


def refusal(data: bytes) -> Optional[str]:
    """Return why the TZif data ``data`` cannot write stamps, or ``None`` where it can.

    The data cannot where ``zoneinfo`` finds no TZif data in it, where a
    strict reader of RFC 8536 refuses it, or where ``zoneinfo`` reads it
    otherwise than RFC 8536 specifies.
    """
    try:
        _check_headers(data)
        block = _read(data)
        _check_reading(block)
    except _Unusable as e:
        return str(e)
    return None


# ------ helper classes


class _Unusable(Exception):
    """The TZif data cannot write stamps, for the reason the message gives."""


@dataclasses.dataclass(frozen=True)
class _Change:
    """A date of a footer rule and the local time it changes the clock at."""

    # 'J' for a day of the year that skips 29 February, 'n' for a zero-based
    # day of the year, 'M' for a weekday of a month
    kind: str
    # the day of the year, or the month
    day: int
    # the week of the month, 5 for its last; 0 for a day of the year
    week: int
    # the weekday, 0 for Sunday; 0 for a day of the year
    weekday: int
    # the local time of the change, in seconds after midnight
    time: int


@dataclasses.dataclass(frozen=True)
class _Daylight:
    """The daylight time of a footer rule, between two dates."""

    # the abbreviation, and the offset east of UTC in seconds
    abbreviation: str
    offset: int
    # the dates daylight time starts and ends
    start: _Change
    end: _Change


@dataclasses.dataclass(frozen=True)
class _Rule:
    """A footer rule: standard time, and daylight time between two dates."""

    # the abbreviation, and the offset east of UTC in seconds, of standard time
    abbreviation: str
    offset: int
    # daylight time, None for a rule of standard time alone
    daylight: Optional[_Daylight]


@dataclasses.dataclass(frozen=True)
class _Block:
    """The data block ``zoneinfo`` reads, and its footer."""

    # the instant of each transition, and the index of its local time type
    times: list[int]
    indices: list[int]
    # the offset east of UTC, the daylight byte and the abbreviation of each
    # local time type
    offsets: list[int]
    daylight: list[int]
    abbreviations: list[str]
    # the footer rule, None for an empty footer or none
    rule: Optional[_Rule]


class _Text:
    """The text of a footer rule, read from the front."""

    def __init__(self: _Text, text: bytes) -> None:
        """Initialize a reader at the front of the rule ``text``."""
        self.text = text
        self.at = 0

    def peek(self: _Text) -> Optional[str]:
        """Return the next character, ``None`` at the end."""
        return chr(self.text[self.at]) if self.at < len(self.text) else None

    def bump(self: _Text) -> None:
        """Step past the next character."""
        self.at += 1

    def expect(self: _Text, char: str) -> None:
        """Step past the next character, refusing the rule where it is not ``char``."""
        if self.peek() != char:
            raise _Unusable(_FOOTER)
        self.bump()


# ------ the headers zoneinfo reads


def _check_headers(data: bytes) -> None:
    """Refuse data whose headers ``zoneinfo`` reads otherwise than RFC 8536.

    ``zoneinfo`` reads a version of 1 for a NUL byte and the digit for an
    ASCII digit, and fails on any other byte. A first header of version 1
    has it read the first block with no footer; any other has it read the
    second block, and the footer after it where the second header is of
    version 2 or later. RFC 8536 reads the first block for a NUL byte
    alone, and the footer after the second block whatever its version.
    Data that begins as a TZif header begins, and ends before the version
    byte of either header, is cut short.
    """
    if data and b'TZif'.startswith(data):
        raise _Unusable(_SHORT)
    first = _version(data, 0)
    if first is None:
        raise _Unusable(_NO_DATA)
    if first == 1:
        if data[4] != 0:
            raise _Unusable(_VERSION_ONE)
        return
    # counts past a signed 32-bit number, or cut short, have zoneinfo seek
    # past the data, which the strict read refuses
    counts = _counts(data, 0)
    if (counts is None) or any(count >= 2**31 for count in counts):
        return
    second = _HEADER + _size(counts, 4)
    if len(data) <= second + 4:
        raise _Unusable(_SHORT)
    later = _version(data, second)
    if later is None:
        raise _Unusable(_NO_DATA)
    if later >= 2:
        return
    counts = _counts(data, second)
    if counts is None:
        return
    rest = data[second + _HEADER + _size(counts, 8) :]
    if rest.startswith(b'\n') and not rest.startswith(b'\n\n'):
        raise _Unusable(_VERSION_BELOW)


def _version(data: bytes, at: int) -> Optional[int]:
    """Return the version ``zoneinfo`` reads in the header at ``at``, or ``None`` where it finds none."""
    if (data[at : at + 4] != b'TZif') or (len(data) <= at + 4):
        return None
    byte = data[at + 4]
    if byte == 0:
        return 1
    if ord('0') <= byte <= ord('9'):
        return byte - ord('0')
    return None


def _counts(data: bytes, at: int) -> Optional[tuple[int, ...]]:
    """Return the six counts of the header at ``at``, or ``None`` where the data ends first.

    The counts are of the UT indicators, the standard time indicators, the
    leap seconds, the transitions, the local time types and the bytes of
    the abbreviations, in that order.
    """
    if len(data) < at + _HEADER:
        return None
    fields = data[at + _HEADER - 24 : at + _HEADER]
    return tuple(int.from_bytes(fields[i : i + 4], 'big') for i in range(0, 24, 4))


def _size(counts: tuple[int, ...], time_size: int) -> int:
    """Return the bytes of the block ``counts`` count, with times of ``time_size`` bytes."""
    ut, standard, leaps, times, types, chars = counts
    transition_bytes = times * (time_size + 1)
    leap_bytes = leaps * (time_size + 4)
    return transition_bytes + types * 6 + chars + leap_bytes + standard + ut


# ------ the strict read of RFC 8536


def _read(data: bytes) -> _Block:
    """Read the data block ``zoneinfo`` reads, refusing data a strict reader of RFC 8536 refuses.

    The strict reader reads the first block of data whose first version
    byte is NUL, and else the second block and its footer, and holds the
    data to every count and range the RFC gives, to the limits of its own
    types, and a footer rule to the type of the last transition. Every
    offset stays within a day of UTC, which Python's datetime holds.
    """
    counts = _header(data, 0)
    if data[4] == 0:
        block, _ = _block(data, _HEADER, counts, 4)
        return block
    start = _HEADER + _size(counts, 4)
    counts = _header(data, start)
    block, end = _block(data, start + _HEADER, counts, 8)
    rule = _footer(data, end)
    if rule is not None:
        daylight = [] if rule.daylight is None else [rule.daylight.offset]
        if any(abs(offset) >= _DAY for offset in [rule.offset, *daylight]):
            raise _Unusable(_RULE_OFFSET)
        if block.times:
            _check_last_type(block, rule)
    return dataclasses.replace(block, rule=rule)


def _header(data: bytes, at: int) -> tuple[int, ...]:
    """Return the counts of the header at ``at``, refusing counts that disagree.

    :func:`_check_headers` has found the magic of each header within the
    data, so only the counts remain.
    """
    counts = _counts(data, at)
    if counts is None:
        raise _Unusable(_SHORT)
    ut, standard, _, _, types, chars = counts
    if (ut not in (0, types)) or (standard not in (0, types)) or not (types and chars):
        raise _Unusable(_MALFORMED)
    return counts


def _block(
    data: bytes,
    at: int,
    counts: tuple[int, ...],
    time_size: int,
) -> tuple[_Block, int]:
    """Read the data block at ``at`` with times of ``time_size`` bytes, and return it with its end."""
    ut, standard, leaps, count, types, chars = counts

    def take(size: int) -> bytes:
        nonlocal at
        part = data[at : at + size]
        if len(part) < size:
            raise _Unusable(_SHORT)
        at += size
        return part

    # read the transitions and the type each names
    raw = take(count * time_size)
    times = [
        int.from_bytes(raw[i : i + time_size], 'big', signed=True)
        for i in range(0, len(raw), time_size)
    ]
    indices = list(take(count))
    if any(index >= types for index in indices):
        raise _Unusable(_MALFORMED)
    # read the local time types, each an offset, a daylight byte and the
    # start of its abbreviation: Python's datetime holds an offset strictly
    # within a day of UTC, and the strict reader within 25:59:59
    raw = take(types * 6)
    offsets = [
        int.from_bytes(raw[i : i + 4], 'big', signed=True)
        for i in range(0, len(raw), 6)
    ]
    if any(abs(offset) >= _DAY for offset in offsets):
        raise _Unusable(_OFFSET)
    daylight = list(raw[4::6])
    # each abbreviation runs from its start, on a character of UTF-8 text,
    # to a NUL within the abbreviation window
    text = take(chars)
    try:
        text.decode('utf-8')
    except UnicodeDecodeError:
        raise _Unusable(_MALFORMED) from None
    abbreviations = []
    for start in raw[5::6]:
        end = text.find(b'\0', start)
        continuation = (start < len(text)) and (0x80 <= text[start] < 0xC0)
        unended = (end == -1) or (end >= _ABBREVIATION_WINDOW)
        if (start > len(text)) or continuation or unended:
            raise _Unusable(_MALFORMED)
        abbreviations.append(text[start:end].decode('utf-8'))
    # leap seconds, which neither reader applies, then the indicators: a
    # standard indicator is 0 or 1, a UT indicator 1 only beside a standard one
    take(leaps * (time_size + 4))
    standards = take(standard)
    uts = take(ut)
    if standards and uts:
        pairs = zip(standards, uts)
        if any(pair not in ((0, 0), (1, 0), (1, 1)) for pair in pairs):
            raise _Unusable(_MALFORMED)
    elif any(byte > 1 for byte in standards) or any(uts):
        raise _Unusable(_MALFORMED)
    block = _Block(times, indices, offsets, daylight, abbreviations, None)
    return block, at


def _footer(data: bytes, at: int) -> Optional[_Rule]:
    """Return the rule of the footer at ``at``, ``None`` where it is empty.

    The footer is a line between two line breaks, the second within
    :data:`_FOOTER_MAX` bytes of the first.
    """
    rest = data[at:]
    if not rest:
        raise _Unusable(_SHORT)
    end = rest.find(b'\n', 1, _FOOTER_MAX + 1)
    if (rest[:1] != b'\n') or (end == -1):
        raise _Unusable(_FOOTER)
    if end == 1:
        return None
    return _parse_rule(rest[1:end])


def _check_last_type(block: _Block, rule: _Rule) -> None:
    """Refuse a footer rule that gives another type than the last transition at its instant.

    A daylight type is one whose daylight byte is 1.
    """
    last = min(max(block.times[-1], _FIRST), _LAST)
    index = block.indices[-1]
    offset, daylight, abbreviation = _rule_type(rule, last)
    found = (
        block.offsets[index],
        block.daylight[index] == 1,
        block.abbreviations[index],
    )
    if (offset, daylight, abbreviation) != found:
        raise _Unusable(_DISAGREES)


# ------ the footer rule


def _parse_rule(text: bytes) -> _Rule:
    """Parse the footer rule ``text``, as POSIX writes the ``TZ`` variable.

    An offset spells at most 24 hours, and the time of a change takes the
    IANA extension, -167 to 167 hours. A rule of daylight time names both
    dates. Every part that runs short of text fails on the part it misses.
    """
    reader = _Text(text)
    abbreviation = _abbreviation(reader)
    offset = _offset(reader)
    daylight = None
    char = reader.peek()
    if _is_abbreviation_character(char, quoted=False) or (char == '<'):
        name = _abbreviation(reader)
        shifted = offset + 3_600
        if reader.peek() != ',':
            shifted = _offset(reader)
        reader.expect(',')
        start = _change(reader)
        reader.expect(',')
        end = _change(reader)
        daylight = _Daylight(name, shifted, start, end)
    if reader.peek() is not None:
        raise _Unusable(_FOOTER)
    return _Rule(abbreviation, offset, daylight)


def _abbreviation(reader: _Text) -> str:
    """Read an abbreviation: three or more ASCII letters, or that many letters, digits and signs between ``<`` and ``>``."""
    quoted = reader.peek() == '<'
    if quoted:
        reader.bump()
    start = reader.at
    while _is_abbreviation_character(reader.peek(), quoted=quoted):
        if reader.at - start >= _ABBREVIATION_MAX:
            raise _Unusable(_FOOTER)
        reader.bump()
    end = reader.at
    if quoted:
        reader.expect('>')
    if end - start < 3:
        raise _Unusable(_FOOTER)
    return reader.text[start:end].decode('ascii')


def _is_abbreviation_character(char: Optional[str], *, quoted: bool) -> bool:
    """Return whether ``char`` is a character of an abbreviation."""
    if (char is None) or not char.isascii():
        return False
    return char.isalpha() or (quoted and (char.isdigit() or (char in '+-')))


def _offset(reader: _Text) -> int:
    """Read an offset, ``[+-]h[h][:mm[:ss]]`` west of UTC, and return it in seconds east of UTC."""
    sign = _sign(reader)
    hours = _number(reader, 2, 24)
    seconds = _clock(reader, hours)
    return -sign * seconds


def _change(reader: _Text) -> _Change:
    """Read a date of a rule, and the local time it changes the clock at, by default 02:00."""
    char = reader.peek()
    week = weekday = 0
    if char == 'J':
        reader.bump()
        kind, day = 'J', _number(reader, 3, 365, least=1)
    elif char == 'M':
        reader.bump()
        kind, day = 'M', _number(reader, 2, 12, least=1)
        reader.expect('.')
        week = _digit(reader, 1, 5)
        reader.expect('.')
        weekday = _digit(reader, 0, 6)
    else:
        kind, day = 'n', _number(reader, 3, 365)
    time = 7_200
    if reader.peek() == '/':
        reader.bump()
        sign = _sign(reader)
        hours = _number(reader, 3, 167)
        time = sign * _clock(reader, hours)
    return _Change(kind, day, week, weekday, time)


def _sign(reader: _Text) -> int:
    """Read an optional sign, and return -1 or 1."""
    char = reader.peek()
    if char in ('-', '+'):
        reader.bump()
    return -1 if char == '-' else 1


def _clock(reader: _Text, hours: int) -> int:
    """Read the optional ``:mm[:ss]`` after ``hours``, and return the time in seconds."""
    seconds = hours * 3_600
    for unit in (60, 1):
        if reader.peek() != ':':
            break
        reader.bump()
        seconds += unit * (10 * _digit(reader, 0, 5) + _digit(reader, 0, 9))
    return seconds


def _number(reader: _Text, digits: int, most: int, *, least: int = 0) -> int:
    """Read a number of one to ``digits`` digits, from ``least`` to ``most``."""
    value = None
    for _ in range(digits):
        char = reader.peek()
        if (char is None) or not ('0' <= char <= '9'):
            break
        value = 10 * (value or 0) + int(char)
        reader.bump()
    if (value is None) or not (least <= value <= most):
        raise _Unusable(_FOOTER)
    return value


def _digit(reader: _Text, least: int, most: int) -> int:
    """Read one digit, from ``least`` to ``most``."""
    char = reader.peek()
    if (char is None) or not ('0' <= char <= '9') or not (least <= int(char) <= most):
        raise _Unusable(_FOOTER)
    reader.bump()
    return int(char)


# ------ the rule's types, as the strict reader gives them


def _rule_type(rule: _Rule, instant: int) -> tuple[int, bool, str]:
    """Return the offset, whether daylight time, and the abbreviation ``rule`` gives at ``instant``."""
    daylight = rule.daylight
    if daylight is None:
        return rule.offset, False, rule.abbreviation
    moment = instant * _NANOS
    start, end = _daylight_span(rule.offset, daylight, _year(moment))
    inside = (start <= moment < end) if start <= end else not (end <= moment < start)
    if inside:
        return daylight.offset, True, daylight.abbreviation
    return rule.offset, False, rule.abbreviation


def _next_change(rule: _Rule, instant: int) -> Optional[int]:
    """Return the instant of the rule's first change after ``instant``, ``None`` where it has none.

    ``instant`` is one the strict reader holds and no later than the 400
    years before its last, so the change is one it holds too.
    """
    daylight = rule.daylight
    if daylight is None:
        return None
    moment = instant * _NANOS
    year = _year(moment)
    earlier, later = sorted(_daylight_span(rule.offset, daylight, year))
    if moment < earlier:
        change = earlier
    elif moment < later:
        change = later
    else:
        change = min(_daylight_span(rule.offset, daylight, year + 1))
    # a moment's whole seconds count toward the epoch
    return change // _NANOS if change >= 0 else -(-change // _NANOS)


def _daylight_span(offset: int, daylight: _Daylight, year: int) -> tuple[int, int]:
    """Return the moments in UTC ``daylight`` starts and ends in ``year``, in nanoseconds.

    ``offset`` is standard time's. A start at the year's first moment whose
    end, read in standard time, falls in another year is daylight time all
    year: its end is the year's last moment.
    """
    start = _change_moment(daylight.start, year, offset)
    end = _change_moment(daylight.end, year, daylight.offset)
    first = _days(year, 1, 1) * _DAY * _NANOS
    if start == first:
        bounds = (
            _days(-9999, 1, 1) * _DAY * _NANOS,
            (_days(10_000, 1, 1) * _DAY * _NANOS) - 1,
        )
        moved = min(max(end + offset * _NANOS, bounds[0]), bounds[1])
        if _year(moved) != year:
            end = _days(year + 1, 1, 1) * _DAY * _NANOS - 1
    return start, end


def _change_moment(change: _Change, year: int, offset: int) -> int:
    """Return the moment in UTC of ``change`` in ``year`` at ``offset``, held to that year, in nanoseconds."""
    first = _days(year, 1, 1) * _DAY * _NANOS
    last = _days(year + 1, 1, 1) * _DAY * _NANOS - 1
    date = _change_date(change, year)
    if date is None:
        return last
    days, second = divmod(change.time - offset, _DAY)
    moment = ((date + days) * _DAY + second) * _NANOS
    if _year(moment) < year:
        return first
    if _year(moment) > year:
        return last
    return moment


def _change_date(change: _Change, year: int) -> Optional[int]:
    """Return the day, counted from the epoch, ``change`` falls on in ``year``, ``None`` for none."""
    first = _days(year, 1, 1)
    leap = _days(year + 1, 1, 1) - first == 366
    if change.kind == 'J':
        return first + change.day - 1 + (leap and (change.day >= 60))
    if change.kind == 'n':
        if (change.day == 365) and not leap:
            return None
        return first + change.day
    month = change.day
    start = _days(year, month, 1)
    if change.week == 5:
        next_year = year + (month == 12)
        next_month = month % 12 + 1
        end = _days(next_year, next_month, 1) - 1
        return end - (_weekday(end) - change.weekday) % 7
    return start + (change.weekday - _weekday(start)) % 7 + 7 * (change.week - 1)


def _weekday(day: int) -> int:
    """Return the weekday of the day ``day`` counted from the epoch, 0 for Sunday."""
    return (day + 4) % 7


def _year(moment: int) -> int:
    """Return the year of the moment ``moment``, in nanoseconds from the epoch."""
    return _civil_year(moment // (_DAY * _NANOS))


def _days(year: int, month: int, day: int) -> int:
    """Return the days from the epoch to a date of the proleptic Gregorian calendar."""
    year -= month <= 2
    era = year // 400
    of_era = year - era * 400
    shift = -3 if month > 2 else 9
    of_year = (153 * (month + shift) + 2) // 5 + day - 1
    days = era * 146_097 + of_era * 365 + of_era // 4 - of_era // 100 + of_year
    return days - 719_468


def _civil_year(day: int) -> int:
    """Return the year of the day ``day`` counted from the epoch."""
    day += 719_468
    era = day // 146_097
    of_era = day - era * 146_097
    years = (of_era - of_era // 1_460 + of_era // 36_524 - of_era // 146_096) // 365
    of_year = of_era - (365 * years + years // 4 - years // 100)
    month = (5 * of_year + 2) // 153
    return years + era * 400 + (month >= 10)


# ------ how zoneinfo reads the data


def _check_reading(block: _Block) -> None:
    """Refuse data ``zoneinfo`` reads otherwise than RFC 8536 specifies.

    ``zoneinfo`` reads some rules otherwise (:func:`_check_rule`). It finds
    an instant's type by bisecting the transitions, which finds another
    where an instant is below the one before it. It gives the first type
    that is not daylight time before the first transition, where RFC 8536
    gives the first type. It finds the offset of a local time in tables of
    the transitions' wall-clock times (:func:`_check_walls`), and gives
    each daylight type an offset from standard time
    (:func:`_daylight_offsets`), failing on one of a day or more and,
    where :data:`_READS_PAST_TRANSITIONS` holds, reading past the
    transitions to find some. And it writes the offset of a local time up
    to the last transition's wall-clock time by its transitions, not by the
    rule.
    """
    rule = block.rule
    if rule is not None:
        _check_rule(rule)
    times = block.times
    if not times:
        return
    if any(later < earlier for earlier, later in itertools.pairwise(times)):
        raise _Unusable(_DESCENDING)
    if times[-1] > _LAST - _CYCLE:
        raise _Unusable(_LATE)
    if times[0] <= _EARLIEST:
        raise _Unusable(_EARLY)
    # zoneinfo's C module takes the first type that is not daylight time, or
    # type 0 where every type is
    standard = next((index for index, flag in enumerate(block.daylight) if not flag), 0)
    if block.offsets[standard] != block.offsets[0]:
        raise _Unusable(_DAYLIGHT_FIRST)
    _check_walls(block)
    if any(abs(offset) >= _DAY for offset in _daylight_offsets(block)):
        raise _Unusable(_DAYLIGHT_DAY)
    if rule is not None:
        change = _next_change(rule, max(times[-1], _FIRST))
        if (change is not None) and (change - times[-1] <= _TRANSITION_MARGIN):
            raise _Unusable(_RULE_NEAR)


def _check_rule(rule: _Rule) -> None:
    """Refuse a rule of daylight time ``zoneinfo`` reads otherwise.

    ``zoneinfo``'s C module reads a zero-based day ``n`` one day early, and
    ``J59`` as 29 February in a leap year; it fails at each instant of
    daylight time a day or more from standard time; and it finds the type of
    an instant by the dates of its year in UTC and the offset it writes by
    those of its local year, which give another type where the two dates
    lie within :data:`_RULE_MARGIN` of each other or of an end of the year.
    """
    daylight = rule.daylight
    if daylight is None:
        return
    for change in (daylight.start, daylight.end):
        if change.kind == 'n':
            raise _Unusable(_RULE_DAY)
        if (change.kind == 'J') and (change.day == 59):
            raise _Unusable(_RULE_J59)
    if abs(daylight.offset - rule.offset) >= _DAY:
        raise _Unusable(_RULE_APART)
    start, end = _span(daylight.start), _span(daylight.end)
    start_inside = (start[0] > _RULE_MARGIN) and (start[1] < _YEAR - _RULE_MARGIN)
    end_inside = (end[0] > _RULE_MARGIN) and (end[1] < _YEAR - _RULE_MARGIN)
    inside = start_inside and end_inside
    apart = (start[1] + _RULE_MARGIN < end[0]) or (end[1] + _RULE_MARGIN < start[0])
    if not (inside and apart):
        raise _Unusable(_RULE_MARGIN_REASON)


def _span(change: _Change) -> tuple[int, int]:
    """Return the earliest and the latest second of the year ``change`` falls on, over every year."""
    if change.kind == 'J':
        last_day = change.day if change.day >= 60 else change.day - 1
        days = (change.day - 1, last_day)
    else:
        before = sum(_MONTH_DAYS[: change.day - 1])
        spans = []
        for leap in (0, 1):
            leap_in_month = leap if change.day == 2 else 0
            leap_before_month = leap if change.day > 2 else 0
            length = _MONTH_DAYS[change.day - 1] + leap_in_month
            last = before + leap_before_month
            last += length if change.week == 5 else 7 * change.week
            spans.append((last - 7, last - 1))
        days = (min(span[0] for span in spans), max(span[1] for span in spans))
    return days[0] * _DAY + change.time, days[1] * _DAY + change.time


def _check_walls(block: _Block) -> None:
    """Refuse transitions whose wall-clock times ``zoneinfo``'s tables misread.

    ``zoneinfo``'s C module holds each transition at the larger and at the
    smaller of the offsets before and after it, one table for each fold,
    the offset before the first being type 0's. A transition that sets the
    clock back past the one before puts a table out of order; and where two
    in a row set it back, a local time the first repeats is looked up in
    the table of the second fold if it reaches the second's smaller
    wall-clock time, which finds the type of the second. A local time that
    one transition skips and another repeats is refused too: RFC 8536's
    instants give it no one offset, and the tables give it one. With the
    tables in order, two such transitions are next to each other, so each
    transition is checked against the one before it.
    """
    last = None
    previous = 0
    set_back = False
    set_forward = False
    for time, index in zip(block.times, block.indices):
        one, other = block.offsets[previous], block.offsets[index]
        walls = (time + max(one, other), time + min(one, other))
        if (last is not None) and ((walls[0] < last[0]) or (walls[1] < last[1])):
            raise _Unusable(_SET_BACK)
        sets_back = one > other
        if set_back and sets_back and (last is not None) and (last[0] > walls[1]):
            raise _Unusable(_SET_BACKS)
        sets_forward = one < other
        turns = (set_forward and sets_back) or (set_back and sets_forward)
        if turns and (last is not None) and (walls[1] < last[0]):
            raise _Unusable(_SKIPPED_AND_REPEATED)
        last = walls
        previous = index
        set_back = sets_back
        set_forward = sets_forward


def _daylight_offsets(block: _Block) -> list[int]:
    """Return the offsets from standard time ``zoneinfo`` gives the daylight types transitions find one for.

    As ``utcoff_to_dstoff`` of its C module computes them: at the first
    transition to the type after the first transition, its offset less
    that of the type before it where that is standard time, or else, for
    any type but the last, less that of the type after it where that is.
    Where :data:`_READS_PAST_TRANSITIONS` holds, it also looks for the type
    after the last transition, past the end of the transitions, and such
    data is refused.
    """
    found: dict[int, int] = {}
    indices = block.indices
    for at in range(1, len(indices)):
        index = indices[at]
        if not block.daylight[index] or (index in found):
            continue
        before = indices[at - 1]
        offset = 0
        if not block.daylight[before]:
            offset = block.offsets[index] - block.offsets[before]
        has_next_type = index + 1 < len(block.offsets)
        has_next_transition = at + 1 < len(indices)
        reads_past = (offset == 0) and has_next_type and not has_next_transition
        if reads_past and _READS_PAST_TRANSITIONS:
            raise _Unusable(_READ_PAST)
        if (offset == 0) and has_next_type and has_next_transition:
            after = indices[at + 1]
            if block.daylight[after]:
                continue
            offset = block.offsets[index] - block.offsets[after]
        if offset:
            found[index] = offset
    return list(found.values())
