"""Test the ``wiki.core._tzif`` module.

A zone file writes stamps only where ``zoneinfo`` reads it as RFC 8536
specifies and a strict reader of the RFC reads it at all; every other file
is a settings error that names the zone and why its file cannot be used.
Each case builds its TZif data here, on a search path of its own.
"""

from __future__ import annotations

import calendar
import json
import os
import pathlib
import zoneinfo
from collections.abc import Iterator

import pytest
import tzdata

import wiki.core._tzif
import wiki.core.wiki
from tests._helpers import _needs_unprivileged, _tzif
from wiki.core.wiki import Wiki

from ._helpers import _make_wiki

__all__ = [
    'test_zone_file_that_cannot_write_stamps_is_a_settings_error',
    'test_footer_rule_outside_the_grammar_is_a_settings_error',
    'test_zone_file_that_does_not_read_is_a_settings_error',
    'test_key_that_names_no_zone_file_is_an_unknown_zone',
    'test_zone_file_read_as_rfc_8536_writes_stamps',
    'test_every_zone_of_the_iana_database_writes_stamps',
]

# the key every built zone file is written under
_KEY = 'Built/Zone'
# 2020-03-06T00:00:00Z: two days before the second Sunday of March 2020, the
# start of daylight time by the rule M3.2.0
_MARCH_6 = calendar.timegm((2020, 3, 6, 0, 0, 0))
# 2020-01-01T00:00:00Z
_NEW_YEAR = calendar.timegm((2020, 1, 1, 0, 0, 0))
# the start and the end of Eastern daylight time in 2020,
# 2020-03-08T07:00:00Z and 2020-11-01T06:00:00Z
_MARCH_8 = calendar.timegm((2020, 3, 8, 7, 0, 0))
_NOVEMBER_1 = calendar.timegm((2020, 11, 1, 6, 0, 0))
# a day, in seconds
_DAY = 86_400
# Eastern Standard Time, its abbreviation starting the abbreviations
_EST = (-18_000, 0, 0)
# 2001-09-09T01:46:40Z: the instant of a transition with no other meaning
_TRANSITION = 1_000_000_000
# 9599-12-30T22:00:00Z: the last instant a transition may come at, 400 years
# before the last instant the strict reader holds
_LAST_TRANSITION = 240_779_426_400
# the first instant a first transition may come at, 2**63 - 1 seconds before
# the last second of 9999
_FIRST_TRANSITION = -(2**63) + 253_402_300_800
# -10000-07-01T00:00:00Z: a summer before the strict reader's first year
_BEFORE_THE_FIRST_YEAR = -377_721_014_400
# a rule of daylight time an hour east of UTC from the 100th to the 200th day
# of the year, named as every type of the data that goes with it is
_SUMMER_RULE = b'\nXYZ0ABC,J100/0,J200/0\n'
# 2001-07-18T23:00:00Z: the end of daylight time by _SUMMER_RULE in 2001
_SUMMER_END = 995_497_200
# the TZif data of a zone file that writes stamps: Eastern time, standard
# from 2020's first instant, then by its rule
_CLEAN = _tzif(
    transitions=[(_NEW_YEAR, 0)],
    types=[_EST],
    chars=b'EST\0',
    footer=b'\nEST5EDT,M3.2.0,M11.1.0\n',
)
# the TZif data of zones whose last transition is the first to a daylight time
# type that is not the last type: from a standard time type at the same
# offset, and from a daylight time type
_LAST_FROM_STANDARD = _tzif(
    transitions=[(_MARCH_6, 2), (_MARCH_6 + 30 * _DAY, 1)],
    types=[(0, 0, 0), (3_600, 1, 4), (3_600, 0, 8)],
    chars=b'AAA\0BBB\0CCC\0',
)
_LAST_FROM_DAYLIGHT = _tzif(
    transitions=[(_MARCH_6, 1), (_MARCH_6 + 30 * _DAY, 2)],
    types=[(0, 0, 0), (3_600, 1, 4), (7_200, 1, 8), (0, 0, 12)],
    chars=b'AAA\0BBB\0CCC\0DDD\0',
)
# gates the tests of those zone files, which a Python without zoneinfo's
# bound check reads past the end of their transitions and a Python with it
# reads by RFC 8536
_needs_python_that_reads_past = pytest.mark.skipif(
    not wiki.core._tzif._READS_PAST_TRANSITIONS,
    reason='requires Python 3.11 to 3.13.12 or 3.14 to 3.14.3',
)
_needs_python_that_stops = pytest.mark.skipif(
    wiki.core._tzif._READS_PAST_TRANSITIONS,
    reason='requires Python 3.13.13, 3.14.4 or later',
)


# ------ fixtures


@pytest.fixture
def zone_folder(tmp_path: pathlib.Path) -> Iterator[pathlib.Path]:
    """Yield a folder ``zoneinfo`` searches alone for the files of keys."""
    folder = tmp_path / 'zones'
    folder.mkdir()
    zoneinfo.reset_tzpath(to=[folder])
    yield folder
    zoneinfo.reset_tzpath()
    zoneinfo.ZoneInfo.clear_cache()


# ------ table helpers


def _cut_in_first_block(data: bytes) -> bytes:
    """Return ``data`` cut off a byte before the end of its first block."""
    return data[: data.index(b'TZif', 4) - 1]


def _cut_before_second_version(data: bytes) -> bytes:
    """Return ``data`` cut off before the version byte of its second header."""
    return data[: data.index(b'TZif', 4) + 4]


def _cut_in_second_header(data: bytes) -> bytes:
    """Return ``data`` cut off inside its second header."""
    return data[: data.index(b'TZif', 4) + 30]


# ------ refusals


@pytest.mark.parametrize(
    argnames=('data', 'reason'),
    argvalues=[
        # zoneinfo finds no TZif data
        (b'Not a zone file.\n', 'it holds no TZif data'),
        (b'', 'it holds no TZif data'),
        (_tzif(version=b'x'), 'it holds no TZif data'),
        (_tzif(later=b'x'), 'it holds no TZif data'),
        # zoneinfo reads another block or footer than RFC 8536
        (_tzif(version=b'1'), 'its first header gives version 1 as a digit'),
        (
            _tzif(types=[_EST], chars=b'EST\0', later=b'\0', footer=b'\nEST5\n'),
            'it holds a footer rule after a header of a version below 2',
        ),
        # the strict reader refuses the data
        (b'TZif', 'it is cut short'),
        (b'TZ', 'it is cut short'),
        (_CLEAN[:30], 'it is cut short'),
        (_cut_in_first_block(_CLEAN), 'it is cut short'),
        (_cut_before_second_version(_CLEAN), 'it is cut short'),
        (_cut_in_second_header(_tzif(later=b'\0')), 'it is cut short'),
        (_CLEAN[:100], 'it is cut short'),
        (_tzif(footer=b''), 'it is cut short'),
        (_tzif([(_NEW_YEAR, 1)]), 'it is not valid TZif data'),
        (_tzif(indicators=(b'', b'\0\0')), 'it is not valid TZif data'),
        (_tzif(indicators=(b'\2', b'')), 'it is not valid TZif data'),
        (_tzif(indicators=(b'\0', b'\1')), 'it is not valid TZif data'),
        (_tzif(indicators=(b'', b'\1')), 'it is not valid TZif data'),
        (_tzif(chars=b'UTC'), 'it is not valid TZif data'),
        (_tzif(chars=b'\xffUTC\0'), 'it is not valid TZif data'),
        (_tzif(chars=b'\xc3\xa9UTC\0', types=[(0, 0, 1)]), 'it is not valid TZif data'),
        (_tzif(chars=b'U' * 256 + b'\0'), 'it is not valid TZif data'),
        # Python's datetime holds no offset of a day or more
        (_tzif(types=[(86_400, 0, 0)]), 'a local time type is a day or more from UTC'),
        (_tzif(types=[(-86_400, 0, 0)]), 'a local time type is a day or more from UTC'),
        (_tzif(types=[(93_600, 0, 0)]), 'a local time type is a day or more from UTC'),
        (_tzif(footer=b'\nXXX-24\n'), 'its footer rule is a day or more from UTC'),
        (
            _tzif(footer=b'\nXXX-23YYY,M3.2.0,M11.1.0\n'),
            'its footer rule is a day or more from UTC',
        ),
        (_tzif(footer=b'UTC0\n'), 'its footer is not a valid rule'),
        (_tzif(footer=b'\nUTC0'), 'its footer is not a valid rule'),
        (
            _tzif([(_MARCH_6, 0)], [_EST], b'EST\0', footer=b'\nCET-1\n'),
            'its footer rule disagrees with its last transition',
        ),
        (
            _tzif(
                transitions=[(_MARCH_8, 1)],
                types=[_EST, (-14_400, 2, 4)],
                chars=b'EST\0EDT\0',
                footer=b'\nEST5EDT,M3.2.0,M11.1.0\n',
            ),
            'its footer rule disagrees with its last transition',
        ),
        # zoneinfo reads the transitions otherwise
        (
            _tzif([(_MARCH_6 + 600, 0), (_MARCH_6, 0)]),
            'its transitions are out of order',
        ),
        (
            _tzif([(_MARCH_6 + 1, 0), (_MARCH_6, 0)]),
            'its transitions are out of order',
        ),
        (
            _tzif([(calendar.timegm((9600, 1, 1, 0, 0, 0)), 0)]),
            'a transition comes after 9599-12-30T22:00:00Z',
        ),
        (
            _tzif([(_LAST_TRANSITION + 1, 0)]),
            'a transition comes after 9599-12-30T22:00:00Z',
        ),
        (
            _tzif([(-(2**63), 0)]),
            'its first transition is too early for 64-bit arithmetic',
        ),
        (
            _tzif(
                transitions=[(_FIRST_TRANSITION - 1, 1), (_TRANSITION, 2)],
                types=[(0, 0, 0), (7_200, 0, 4), (3_600, 0, 8)],
                chars=b'AAA\0BBB\0CCC\0',
            ),
            'its first transition is too early for 64-bit arithmetic',
        ),
        (
            _tzif([(_MARCH_6, 1)], [(3_600, 1, 0), (0, 0, 4)], b'XDT\0XST\0'),
            'its first local time type is daylight time at another offset than'
            ' standard time',
        ),
        (
            _tzif(
                transitions=[(_MARCH_6, 1), (_MARCH_6 + 600, 2)],
                types=[(0, 0, 0), (7_200, 0, 4), (-7_200, 0, 8)],
                chars=b'AAA\0BBB\0CCC\0',
            ),
            'a transition sets the clock back past the one before it',
        ),
        (
            _tzif(
                transitions=[(_MARCH_6, 1), (_MARCH_6 + 600, 2)],
                types=[(36_000, 0, 0), (0, 0, 4), (3_600, 0, 8)],
                chars=b'AAA\0BBB\0CCC\0',
            ),
            'a transition sets the clock back past the one before it',
        ),
        (
            _tzif(
                transitions=[(_MARCH_6, 1), (_MARCH_6 + 3_600, 2)],
                types=[(7_200, 0, 0), (3_600, 0, 4), (0, 0, 8)],
                chars=b'AAA\0BBB\0CCC\0',
            ),
            'two transitions in a row set the clock back over the same local times',
        ),
        (
            _tzif(
                transitions=[(_MARCH_6, 1), (_MARCH_6 + 5_400, 2)],
                types=[(7_200, 0, 0), (3_600, 0, 4), (0, 0, 8)],
                chars=b'AAA\0BBB\0CCC\0',
            ),
            'two transitions in a row set the clock back over the same local times',
        ),
        (
            _tzif(
                transitions=[(_MARCH_6, 1), (_MARCH_6 + 1, 2)],
                types=[(0, 0, 0), (3_600, 0, 4), (0, 0, 8)],
                chars=b'AAA\0BBB\0CCC\0',
            ),
            'a local time is both skipped and repeated',
        ),
        (
            _tzif(
                transitions=[(_MARCH_6, 1), (_MARCH_6, 2)],
                types=[(0, 0, 0), (3_600, 0, 4), (0, 0, 8)],
                chars=b'AAA\0BBB\0CCC\0',
            ),
            'a local time is both skipped and repeated',
        ),
        (
            _tzif(
                transitions=[(_MARCH_6, 1), (_MARCH_6 + 3_599, 2)],
                types=[(0, 0, 0), (3_600, 0, 4), (0, 0, 8)],
                chars=b'AAA\0BBB\0CCC\0',
            ),
            'a local time is both skipped and repeated',
        ),
        (
            _tzif(
                transitions=[(_MARCH_6, 1), (_MARCH_6 + 1, 2)],
                types=[(3_600, 0, 0), (0, 0, 4), (3_600, 0, 8)],
                chars=b'AAA\0BBB\0CCC\0',
            ),
            'a local time is both skipped and repeated',
        ),
        (
            _tzif(
                transitions=[
                    (_MARCH_6, 0),
                    (_MARCH_6 + 30 * _DAY, 1),
                    (_MARCH_6 + 60 * _DAY, 0),
                ],
                types=[(-7_200, 0, 0), (79_200, 1, 4)],
                chars=b'AAA\0BBB\0',
            ),
            'a daylight time type is a day or more from standard time',
        ),
        (
            _tzif(
                transitions=[
                    (_MARCH_6, 0),
                    (_MARCH_6 + 30 * _DAY, 1),
                    (_MARCH_6 + 60 * _DAY, 2),
                ],
                types=[(43_200, 0, 0), (43_200, 1, 4), (-43_200, 0, 8)],
                chars=b'AAA\0BBB\0CCC\0',
            ),
            'a daylight time type is a day or more from standard time',
        ),
        pytest.param(
            _LAST_FROM_STANDARD,
            'its last transition is to a daylight time type this Python reads'
            ' past; Python 3.13.13, 3.14.4 and later read it',
            marks=_needs_python_that_reads_past,
        ),
        pytest.param(
            _LAST_FROM_DAYLIGHT,
            'its last transition is to a daylight time type this Python reads'
            ' past; Python 3.13.13, 3.14.4 and later read it',
            marks=_needs_python_that_reads_past,
        ),
        # zoneinfo reads the footer rule otherwise
        (
            _tzif(types=[_EST], chars=b'EST\0', footer=b'\nEST5EDT,59,M11.1.0\n'),
            'its footer rule names a zero-based day',
        ),
        (
            _tzif(
                transitions=[(calendar.timegm((2021, 6, 1, 0, 0, 0)), 0)],
                types=[(-14_400, 1, 0)],
                chars=b'EDT\0',
                footer=b'\nEST5EDT,0,365\n',
            ),
            'its footer rule names a zero-based day',
        ),
        (
            _tzif(
                transitions=[(calendar.timegm((2021, 6, 1, 0, 0, 0)), 0)],
                types=[(-14_400, 1, 0)],
                chars=b'EDT\0',
                footer=b'\nXXX3EDT4,0/0,J365/23\n',
            ),
            'its footer rule names a zero-based day',
        ),
        (
            _tzif(
                transitions=[(_MARCH_6, 1)],
                types=[(0, 0, 0), (3_600, 1, 4)],
                chars=b'+00\0+01\0',
                footer=b'\nXXX-2<+01>-1,0/0,J365/23\n',
            ),
            'its footer rule names a zero-based day',
        ),
        (
            _tzif(
                transitions=[(calendar.timegm((2030, 12, 31, 23, 0, 0)), 1)],
                types=[(3_600, 0, 0), (0, 1, 4)],
                chars=b'+01\0+00\0',
                footer=b'\n<+01>-1<+00>0,0/0,J365/23\n',
            ),
            'its footer rule names a zero-based day',
        ),
        (
            _tzif(types=[_EST], chars=b'EST\0', footer=b'\nEST5EDT,M3.2.0,J59\n'),
            'its footer rule names day J59',
        ),
        (
            _tzif(
                types=[(-43_200, 0, 0)],
                chars=b'AAA\0',
                footer=b'\nAAA12BBB-12,M3.2.0,M11.1.0\n',
            ),
            'its footer rule puts daylight time a day or more from standard time',
        ),
        (
            _tzif(types=[_EST], chars=b'EST\0', footer=b'\nEST5EDT,M1.1.0,M11.1.0\n'),
            'its footer rule changes the clock within three days of another change'
            " or of a year's end",
        ),
        (
            _tzif(
                types=[_EST],
                chars=b'EST\0',
                footer=b'\nEST5EDT,M3.2.0,M12.4.0/0\n',
            ),
            'its footer rule changes the clock within three days of another change'
            " or of a year's end",
        ),
        (
            _tzif(types=[_EST], chars=b'EST\0', footer=b'\nEST5EDT,M3.2.0,M3.3.0\n'),
            'its footer rule changes the clock within three days of another change'
            " or of a year's end",
        ),
        (
            _tzif(
                transitions=[(_MARCH_6, 0)],
                types=[(7_200, 1, 0)],
                chars=b'BBB\0',
                footer=b'\nAAA-1BBB-2,J1/0,J365/26\n',
            ),
            'its footer rule changes the clock within three days of another change'
            " or of a year's end",
        ),
        (
            _tzif(footer=b'\nABC0XYZ,J4/0,J200\n'),
            'its footer rule changes the clock within three days of another change'
            " or of a year's end",
        ),
        (
            _tzif(footer=b'\nABC0XYZ,J100,J361/24\n'),
            'its footer rule changes the clock within three days of another change'
            " or of a year's end",
        ),
        (
            _tzif(footer=b'\nABC0XYZ,J100/0,J104/0\n'),
            'its footer rule changes the clock within three days of another change'
            " or of a year's end",
        ),
        (
            _tzif(
                transitions=[(_MARCH_6, 0)],
                types=[_EST],
                chars=b'EST\0',
                footer=b'\nEST5EDT,M3.2.0,M11.1.0\n',
            ),
            'its footer rule changes the clock within four days of its last transition',
        ),
        (
            _tzif(
                transitions=[(calendar.timegm((1960, 3, 10, 0, 0, 0)), 0)],
                types=[_EST],
                chars=b'EST\0',
                footer=b'\nEST5EDT,M3.2.0,M11.1.0\n',
            ),
            'its footer rule changes the clock within four days of its last transition',
        ),
        (
            _tzif(
                transitions=[(_SUMMER_END - 4 * _DAY, 1)],
                types=[(7_200, 0, 0), (3_600, 1, 0)],
                chars=b'ABC\0',
                footer=_SUMMER_RULE,
            ),
            'its footer rule changes the clock within four days of its last transition',
        ),
    ],
    ids=[
        'no-tzif-data',
        'empty',
        'version-not-a-digit',
        'second-version-not-a-digit',
        'version-one',
        'version-below',
        'cut-before-the-version-byte',
        'cut-in-the-magic',
        'cut-in-its-header',
        'cut-in-its-first-block',
        'cut-before-the-second-version-byte',
        'cut-in-a-second-header-below-version-2',
        'cut-in-its-block',
        'no-footer',
        'transition-of-a-missing-type',
        'ut-indicators-of-another-count',
        'standard-indicator-past-one',
        'ut-indicator-without-a-standard-one',
        'ut-indicator-alone',
        'abbreviation-without-nul',
        'abbreviations-not-utf8',
        'abbreviation-inside-a-character',
        'abbreviation-past-byte-255',
        'offset-a-day-east',
        'offset-a-day-west',
        'offset-26h',
        'rule-a-day-from-utc',
        'rule-daylight-a-day-from-utc',
        'footer-without-a-line-break',
        'footer-without-an-end',
        'footer-disagrees',
        'footer-disagrees-with-a-daylight-byte-of-2',
        'descending',
        'descending-by-a-second',
        'late',
        'late-by-a-second',
        'early',
        'early-by-a-second',
        'daylight-first',
        'set-back',
        'set-back-past-the-larger-wall-clock-time',
        'set-backs-that-meet',
        'set-backs',
        'skipped-and-repeated',
        'skipped-and-repeated-at-one-instant',
        'skipped-and-repeated-for-a-second',
        'repeated-and-skipped',
        'daylight-day',
        'daylight-day-from-the-type-after',
        'read-past-from-standard-time',
        'read-past-from-daylight-time',
        'rule-day',
        'rule-day-past-a-short-year',
        'rule-all-year-west-of-utc',
        'rule-all-year-east-of-utc',
        'rule-all-year-behind-standard-time-from-a-year-end',
        'rule-j59',
        'rule-apart',
        'rule-margin-year-end',
        'rule-margin-at-a-week-4-year-end',
        'rule-margin-dates',
        'rule-margin-all-year',
        'rule-margin-at-a-year-start',
        'rule-margin-at-a-year-end',
        'rule-margin-between-the-dates',
        'rule-near',
        'rule-near-before-1970',
        'rule-near-at-four-days',
    ],
)
def test_zone_file_that_cannot_write_stamps_is_a_settings_error(
    tmp_path: pathlib.Path,
    zone_folder: pathlib.Path,
    data: bytes,
    reason: str,
) -> None:
    """A zone file ``zoneinfo`` reads otherwise than RFC 8536, or a strict reader refuses, stops every policy command.

    The error names the zone and why its file cannot be used, in place of
    a stamp that differs by reader, Python's own error, or the line for a
    zone with no file.
    """
    root = tmp_path / 'wiki'
    _write_zone(zone_folder, data)
    _zoned_wiki(root, {'timezone': _KEY})
    message = (
        f"timestamp.timezone '{_KEY}' names a zone file that cannot be used"
        f' ({reason}) in .wiki/settings.json.'
    )
    with pytest.raises(ValueError) as excinfo:
        Wiki(root).lint()
    assert str(excinfo.value) == message


@pytest.mark.parametrize(
    argnames='rule',
    argvalues=[
        b'UTC',
        b'UT0',
        b'<UT>0',
        b'<UTC0',
        b'U' * 256 + b'0',
        b'UTC25',
        b'UTC5:6',
        b'UTC5:60',
        b'UTC5:30:',
        b'UTC0 ',
        b'EST5EDT',
        b'EST5EDT4',
        b'EST5EDT,M3.2.0',
        b'EST5EDT,M3.2.0,',
        b'EST5EDT,J0,M11.1.0',
        b'EST5EDT,J366,M11.1.0',
        b'EST5EDT,366,M11.1.0',
        b'EST5EDT,M13.1.0,M11.1.0',
        b'EST5EDT,M3.0.0,M11.1.0',
        b'EST5EDT,M3.6.0,M11.1.0',
        b'EST5EDT,M3.2.7,M11.1.0',
        b'EST5EDT,M3.2,M11.1.0',
        b'EST5EDT,X3,M11.1.0',
        b'EST5EDT,M3.2.0/168,M11.1.0',
        b'EST5EDT,M3.2.0/,M11.1.0',
        b'EST5EDT,M3.2.0,M11.1.0x',
    ],
    ids=[
        'no-offset',
        'abbreviation-of-two-letters',
        'quoted-abbreviation-of-two-characters',
        'quoted-abbreviation-left-open',
        'abbreviation-past-255-letters',
        'offset-past-24-hours',
        'minutes-of-one-digit',
        'minutes-past-59',
        'colon-with-no-seconds',
        'trailing-space',
        'daylight-time-with-no-dates',
        'daylight-offset-with-no-dates',
        'one-date',
        'comma-with-no-second-date',
        'julian-day-0',
        'julian-day-past-365',
        'zero-based-day-past-365',
        'month-past-december',
        'week-0',
        'week-past-5',
        'weekday-past-6',
        'month-and-week-alone',
        'no-form-of-date',
        'time-past-167-hours',
        'slash-with-no-time',
        'text-after-the-dates',
    ],
)
def test_footer_rule_outside_the_grammar_is_a_settings_error(
    tmp_path: pathlib.Path,
    zone_folder: pathlib.Path,
    rule: bytes,
) -> None:
    """A footer rule outside the grammar POSIX gives the ``TZ`` variable, with the IANA hours of a change, cannot write stamps.

    ``zoneinfo`` reads some of these rules, and a strict reader refuses
    every one.
    """
    root = tmp_path / 'wiki'
    _write_zone(zone_folder, _tzif(footer=b'\n' + rule + b'\n'))
    _zoned_wiki(root, {'timezone': _KEY})
    message = (
        f"timestamp.timezone '{_KEY}' names a zone file that cannot be used"
        ' (its footer is not a valid rule) in .wiki/settings.json.'
    )
    with pytest.raises(ValueError) as excinfo:
        Wiki(root).lint()
    assert str(excinfo.value) == message


@_needs_unprivileged
def test_zone_file_that_does_not_read_is_a_settings_error(
    tmp_path: pathlib.Path,
    zone_folder: pathlib.Path,
) -> None:
    """A zone file the user cannot read stops every policy command with the cause, not Python's error."""
    root = tmp_path / 'wiki'
    _write_zone(zone_folder, _CLEAN)
    (zone_folder / _KEY).chmod(0)
    _zoned_wiki(root, {'timezone': _KEY})
    message = (
        f"timestamp.timezone '{_KEY}' names a zone file that cannot be used"
        ' (it cannot be read: Permission denied) in .wiki/settings.json.'
    )
    with pytest.raises(ValueError) as excinfo:
        Wiki(root).lint()
    assert str(excinfo.value) == message


@pytest.mark.parametrize(
    argnames='key',
    argvalues=['America', 'A' * 300, f'../_/{_KEY}'],
    ids=['a-folder', 'a-name-too-long-for-a-file', 'outside-the-zone-folder'],
)
def test_key_that_names_no_zone_file_is_an_unknown_zone(
    tmp_path: pathlib.Path,
    zone_folder: pathlib.Path,
    key: str,
) -> None:
    """Only a zone file on the search path counts, even if the key names a file outside it."""
    root = tmp_path / 'wiki'
    _write_zone(zone_folder.parent / '_', _CLEAN)
    _zoned_wiki(root, {'timezone': key})
    message = f'Unknown timestamp.timezone {key!r} in .wiki/settings.json.'
    with pytest.raises(ValueError) as excinfo:
        Wiki(root).lint()
    assert str(excinfo.value) == message


# ------ stamps


@pytest.mark.parametrize(
    argnames=('data', 'instant', 'stamp'),
    argvalues=[
        (_CLEAN, '2020-02-01T12:00:00Z', '2020-02-01 07:00-0500'),
        (_CLEAN, '2020-07-01T12:00:00Z', '2020-07-01 08:00-0400'),
        (
            _tzif(
                transitions=[(_NEW_YEAR, 0), (_MARCH_8, 1), (_NOVEMBER_1, 0)],
                types=[_EST, (-14_400, 1, 4)],
                chars=b'EST\0EDT\0',
                version=b'\0',
            ),
            '2020-07-01T12:00:00Z',
            '2020-07-01 08:00-0400',
        ),
        (
            _tzif(
                transitions=[(_NEW_YEAR, 0)],
                types=[(10_800, 0, 0)],
                chars=b'+03\0',
                footer=b'\n<+03>-3\n',
            ),
            '2020-07-01T12:00:00Z',
            '2020-07-01 15:00+0300',
        ),
        (
            _tzif(
                transitions=[(_MARCH_6, 1), (_MARCH_6, 2)],
                types=[(0, 0, 0), (3_600, 0, 4), (7_200, 0, 8)],
                chars=b'AAA\0BBB\0CCC\0',
            ),
            '2020-03-06T00:00:00Z',
            '2020-03-06 02:00+0200',
        ),
        (
            _tzif(
                transitions=[(_MARCH_6, 1), (_MARCH_6 + 7_200, 2)],
                types=[(7_200, 0, 0), (3_600, 0, 4), (0, 0, 8)],
                chars=b'AAA\0BBB\0CCC\0',
            ),
            '2020-03-06T00:30:00Z',
            '2020-03-06 01:30+0100',
        ),
        (
            _tzif(
                transitions=[(_MARCH_6, 1), (_MARCH_6 + 3_600, 2)],
                types=[(0, 0, 0), (3_600, 0, 4), (0, 0, 8)],
                chars=b'AAA\0BBB\0CCC\0',
            ),
            '2020-03-06T00:30:00Z',
            '2020-03-06 01:30+0100',
        ),
        (
            _tzif(
                transitions=[(_LAST_TRANSITION, 1)],
                types=[(0, 0, 0), (-3_600, 0, 4)],
                chars=b'AAA\0BBB\0',
            ),
            '9600-01-01T00:00:00Z',
            '9599-12-31 23:00-0100',
        ),
        (
            _tzif(
                transitions=[(_FIRST_TRANSITION, 1), (_TRANSITION, 2)],
                types=[(0, 0, 0), (7_200, 0, 4), (3_600, 0, 8)],
                chars=b'AAA\0BBB\0CCC\0',
            ),
            '2001-09-09T01:16:40Z',
            '2001-09-09 03:16+0200',
        ),
        (
            _tzif(types=[(86_399, 0, 0)]),
            '2020-07-01T12:00:00Z',
            '2020-07-02 11:59+235959',
        ),
        (
            _tzif(
                transitions=[
                    (_MARCH_6, 0),
                    (_MARCH_6 + 30 * _DAY, 1),
                    (_MARCH_6 + 60 * _DAY, 0),
                ],
                types=[(-7_200, 0, 0), (79_199, 1, 4)],
                chars=b'AAA\0BBB\0',
            ),
            '2020-04-15T00:00:00Z',
            '2020-04-15 21:59+215959',
        ),
        (
            _tzif(
                transitions=[(_MARCH_6, 1), (_MARCH_6 + 30 * _DAY, 0)],
                types=[(-43_200, 0, 0), (43_200, 1, 4)],
                chars=b'AAA\0BBB\0',
            ),
            '2020-03-07T00:00:00Z',
            '2020-03-07 12:00+1200',
        ),
        (
            _tzif(
                transitions=[
                    (_MARCH_6, 2),
                    (_MARCH_6 + 30 * _DAY, 1),
                    (_MARCH_6 + 60 * _DAY, 2),
                ],
                types=[(0, 0, 0), (43_200, 1, 4), (-43_200, 1, 8)],
                chars=b'AAA\0BBB\0CCC\0',
            ),
            '2020-04-15T00:00:00Z',
            '2020-04-15 12:00+1200',
        ),
        (
            _tzif(
                transitions=[
                    (_MARCH_6, 1),
                    (_MARCH_6 + 30 * _DAY, 2),
                    (_MARCH_6 + 60 * _DAY, 0),
                ],
                types=[(-43_200, 0, 0), (-39_600, 1, 4), (43_200, 1, 8)],
                chars=b'AAA\0BBB\0CCC\0',
            ),
            '2020-04-15T00:00:00Z',
            '2020-04-15 12:00+1200',
        ),
        pytest.param(
            _LAST_FROM_STANDARD,
            '2020-07-01T12:00:00Z',
            '2020-07-01 13:00+0100',
            marks=_needs_python_that_stops,
        ),
        pytest.param(
            _LAST_FROM_DAYLIGHT,
            '2020-07-01T12:00:00Z',
            '2020-07-01 14:00+0200',
            marks=_needs_python_that_stops,
        ),
        (
            _tzif(
                transitions=[(_MARCH_6, 1), (_MARCH_6 + 30 * _DAY, 2)],
                types=[(0, 0, 0), (3_600, 0, 4), (3_600, 1, 8)],
                chars=b'AAA\0BBB\0CCC\0',
            ),
            '2020-07-01T12:00:00Z',
            '2020-07-01 13:00+0100',
        ),
        (
            _tzif(
                transitions=[(_MARCH_6, 2), (_MARCH_6 + 30 * _DAY, 1)],
                types=[(0, 0, 0), (3_600, 1, 4), (0, 0, 8)],
                chars=b'AAA\0BBB\0CCC\0',
            ),
            '2020-07-01T12:00:00Z',
            '2020-07-01 13:00+0100',
        ),
        (
            _tzif(footer=b'\nABC0XYZ,J4/0:00:01,J200\n'),
            '2020-01-05T00:00:00Z',
            '2020-01-05 01:00+0100',
        ),
        (
            _tzif(footer=b'\nABC0XYZ,J4,J200\n'),
            '2020-01-05T00:00:00Z',
            '2020-01-05 01:00+0100',
        ),
        (
            _tzif(footer=b'\nABC0XYZ,J100,J361/23:59:59\n'),
            '2020-12-26T12:00:00Z',
            '2020-12-26 13:00+0100',
        ),
        (
            _tzif(
                types=[_EST],
                chars=b'EST\0',
                footer=b'\nEST5EDT,M3.2.0,M12.4.0/-0:00:01\n',
            ),
            '2020-12-26T12:00:00Z',
            '2020-12-26 08:00-0400',
        ),
        (
            _tzif(footer=b'\nABC0XYZ,J100/0,J104/0:00:01\n'),
            '2020-04-12T00:00:00Z',
            '2020-04-12 01:00+0100',
        ),
        (
            _tzif(
                transitions=[(_SUMMER_END - 4 * _DAY - 1, 1)],
                types=[(7_200, 0, 0), (3_600, 1, 0)],
                chars=b'ABC\0',
                footer=_SUMMER_RULE,
            ),
            '2001-07-18T23:30:00Z',
            '2001-07-18 23:30+0000',
        ),
        (
            _tzif(
                transitions=[(_BEFORE_THE_FIRST_YEAR, 0)],
                types=[_EST, (-14_400, 1, 4)],
                chars=b'EST\0EDT\0',
                footer=b'\nEST5EDT,M3.2.0,M11.1.0\n',
            ),
            '2020-07-01T12:00:00Z',
            '2020-07-01 08:00-0400',
        ),
    ],
    ids=[
        'rule-of-standard-time',
        'rule-of-daylight-time',
        'version-1',
        'quoted-rule',
        'transitions-at-one-instant',
        'set-backs-that-do-not-overlap',
        'skip-and-repeat-that-only-meet',
        'transition-at-the-last-instant',
        'first-transition-at-the-first-instant',
        'offset-a-second-short-of-a-day',
        'daylight-a-second-short-of-a-day-from-standard-time',
        'daylight-a-day-from-standard-time-at-the-first-transition',
        'daylight-a-day-from-a-daylight-type-after-it',
        'last-type-of-daylight-a-day-from-standard-time-after-it',
        'last-transition-to-daylight-time-from-standard-time',
        'last-transition-to-daylight-time-from-daylight-time',
        'last-transition-to-the-last-type-of-daylight-time',
        'last-transition-to-daylight-time-from-standard-time-at-another-offset',
        'rule-a-second-past-a-year-start-margin',
        'rule-at-the-default-hour-past-a-year-start-margin',
        'rule-a-second-before-a-year-end-margin',
        'rule-a-second-before-a-week-4-year-end-margin',
        'rule-dates-a-second-past-the-margin',
        'rule-a-second-past-four-days-after-the-last-transition',
        'last-transition-before-the-first-year',
    ],
)
def test_zone_file_read_as_rfc_8536_writes_stamps(
    tmp_path: pathlib.Path,
    zone_folder: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    data: bytes,
    instant: str,
    stamp: str,
) -> None:
    """A zone file both readers read alike writes stamps by its transitions and its rule."""
    root = tmp_path / 'wiki'
    _write_zone(zone_folder, data)
    _zoned_wiki(root, {'timezone': _KEY, 'format': '%Y-%m-%d %H:%M%z'})
    monkeypatch.setenv('WIKI_FREEZE_TIME', instant)
    assert Wiki(root)._utc_now() == stamp


def test_every_zone_of_the_iana_database_writes_stamps() -> None:
    """No zone file of the host's database or of the tzdata package is refused."""
    host = [
        key
        for folder in zoneinfo.TZPATH
        if os.path.isdir(folder)
        for key in _zone_keys(pathlib.Path(folder))
    ]
    for key in host:
        wiki.core.wiki._timestamp_zone(key)
    zoneinfo.reset_tzpath(to=[])
    try:
        package = pathlib.Path(tzdata.__file__).parent / 'zoneinfo'
        packaged = _zone_keys(package)
        for key in packaged:
            wiki.core.wiki._timestamp_zone(key)
    finally:
        zoneinfo.reset_tzpath()
        zoneinfo.ZoneInfo.clear_cache()
    # the tzdata package holds about 600 zone files, so fewer than this means
    # the walk missed them
    least_zones = 500
    packaged_count = len(packaged)
    assert packaged_count > least_zones


# ------ helpers


def _write_zone(folder: pathlib.Path, data: bytes) -> None:
    """Write ``data`` as the zone file of :data:`_KEY` in ``folder``."""
    path = folder / _KEY
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def _zoned_wiki(root: pathlib.Path, timestamp: dict) -> None:
    """Make a wiki at ``root`` whose settings hold the ``timestamp`` block."""
    _make_wiki(root, folders={'core': ['design']})
    settings = root / '.wiki' / 'settings.json'
    settings.write_text(json.dumps({'timestamp': timestamp}), encoding='utf-8')


def _zone_keys(folder: pathlib.Path) -> list[str]:
    """Return the key of every TZif file below ``folder``."""
    keys = []
    for directory, _, names in os.walk(folder):
        for name in names:
            path = pathlib.Path(directory, name)
            with path.open('rb') as stream:
                if stream.read(4) == b'TZif':
                    keys.append(path.relative_to(folder).as_posix())
    return keys
