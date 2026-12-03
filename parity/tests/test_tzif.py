"""Test the ``parity.tzif`` module.

A drawn zone file is put to the instants :func:`tzif.instants` gives. An
engine that refuses a class of file stops refusing it where its check is
lost, and reads the file as RFC 8536 does; the differential shows that only
at an instant where ``zoneinfo`` reads the file otherwise. So each class is
held to meet such an instant, by the ``zoneinfo`` of the reference side's
interpreter, whose C module is the one v1 runs.
"""

from __future__ import annotations

import bisect
import collections
import datetime as dt
import json
import pathlib
import random
import subprocess
from collections.abc import Sequence
from typing import Optional

from parity import side, tzif

__all__ = [
    'test_each_class_meets_an_instant_zoneinfo_reads_otherwise',
]

# the format of a stamp, which writes the offset; how many keys are drawn,
# and how many files of each class and clean ones are put to `zoneinfo`
_FORMAT = '%Y-%m-%dT%H:%M:%S%z'
_KEYS = 12_000
_FILES = 40
_CLEAN = 300
# the classes `zoneinfo` reads otherwise and v1's judge refuses, beside a
# file of no transition and no rule, where an engine follows `zoneinfo`;
# `descending` has no reading by RFC 8536 for this test to hold it to, and
# v1's judge refuses the other classes as a strict reader of TZif data does
_LAST_TYPE = 'last type'
_MISREAD = (
    'version-one',
    'version-below',
    'daylight-first',
    'set-back',
    'set-backs',
    'daylight-day',
    'late',
    'early',
    'rule-day',
    'rule-j59',
    'rule-apart',
    'rule-margin',
    'rule-near',
    _LAST_TYPE,
)
# the instants a model is held at: from the third year `datetime` holds on,
# where a rule has a year before and after it
_EARLIEST = -62_072_438_400
# what the reference side runs: the stamp `zoneinfo` writes at each instant
# of each file, or null where it raises
_STAMPS = """
import datetime, io, json, sys, zoneinfo
for line in sys.stdin:
    item = json.loads(line)
    zone = zoneinfo.ZoneInfo.from_file(io.BytesIO(bytes.fromhex(item['data'])))
    stamps = []
    for instant in item['instants']:
        try:
            stamps.append(datetime.datetime.fromtimestamp(instant, zone).strftime(item['format']))
        except Exception:
            stamps.append(None)
    print(json.dumps(stamps))
"""


def test_each_class_meets_an_instant_zoneinfo_reads_otherwise(
    engine: side.Side,
) -> None:
    """A file of each class `zoneinfo` reads otherwise meets an instant where it does; a clean file none.

    At each instant of a drawn file, the reference side's ``zoneinfo``
    writes a stamp, and a model writes the one an engine writes where it
    reads the file: RFC 8536's, but the last type of a file of no transition
    and no rule, and at an instant past the engine's last that of the
    instant 400 years before. Some file of each class alone meets an instant
    where the two differ, so an engine that lost its check of the class
    would differ from v1 there. A file of no transition and no rule meets
    one where RFC 8536 reads its first type otherwise, which an engine that
    followed RFC 8536 there would show. A clean file meets none. Every
    instant is one 64 bits hold, as a case asks.
    """
    generator = random.Random('0/tzif')
    files: dict[str, list[str]] = collections.defaultdict(list)
    for _ in range(_KEYS):
        key = tzif.draw(generator)
        assert all(-(2**63) <= instant < 2**63 for instant in tzif.instants(key))
        name = key.split('/')[1]
        if (name == tzif.CLEAN) and _last_type(key):
            name = _LAST_TYPE
        wanted = _CLEAN if name == tzif.CLEAN else _FILES
        if ((name in _MISREAD) or (name == tzif.CLEAN)) and len(files[name]) < wanted:
            files[name].append(key)
    assert set(files) == {*_MISREAD, tzif.CLEAN}
    keys = [key for names in files.values() for key in names]
    stamps = dict(zip(keys, _stamps(pathlib.Path(engine.argv[0]), keys)))
    for name in _MISREAD:
        assert any(
            _misread(key, stamps[key], first=name == _LAST_TYPE) for key in files[name]
        ), name
    for key in files[tzif.CLEAN]:
        assert not _misread(key, stamps[key]), key


# ------ helper functions


def _last_type(key: str) -> bool:
    """Return whether a drawn file has no transition and no rule, and types of another offset first and last."""
    zone = tzif._zone(tzif._number(key))
    rule = tzif._parse(zone.footer) if tzif._wide(zone) else None
    return (
        (not zone.transitions)
        and (rule is None)
        and (zone.types[0][0] != zone.types[-1][0])
    )


def _stamps(python: pathlib.Path, keys: Sequence[str]) -> list[list[Optional[str]]]:
    """Return the stamps the ``zoneinfo`` of ``python`` writes at the instants of each drawn file."""
    lines = []
    for key in keys:
        file = tzif.read(key)
        assert file is not None
        item = {
            'data': file.data.hex(),
            'instants': list(tzif.instants(key)),
            'format': _FORMAT,
        }
        lines.append(json.dumps(item))
    found = subprocess.run(
        [f'{python}', '-I', '-c', _STAMPS],
        input='\n'.join(lines) + '\n',
        capture_output=True,
        encoding='utf-8',
        check=True,
    )
    return [json.loads(line) for line in found.stdout.splitlines()]


def _misread(key: str, stamps: Sequence[Optional[str]], *, first: bool = False) -> bool:
    """Return whether ``zoneinfo`` writes another stamp than the model at an instant of a drawn file.

    The model reads the first type of a file of no transition and no rule
    where ``first``, as RFC 8536 does. An instant where the model writes no
    stamp is passed over.
    """
    zone = tzif._zone(tzif._number(key))
    for instant, stamp in zip(tzif.instants(key), stamps):
        if instant < _EARLIEST:
            continue
        offset = _offset(zone, instant, first=first)
        try:
            wanted = dt.datetime.fromtimestamp(
                instant, dt.timezone(dt.timedelta(seconds=offset))
            ).strftime(_FORMAT)
        except (OverflowError, ValueError):
            continue
        if stamp != wanted:
            return True
    return False


def _offset(zone: tzif._Zone, instant: int, *, first: bool) -> int:
    """Return the offset an engine reads a zone at ``instant`` with, where it reads the zone."""
    transitions = tzif._transitions(zone)
    rule = tzif._parse(zone.footer) if tzif._wide(zone) else None
    if instant > tzif._REACHED:
        instant -= tzif._CYCLE
    if not transitions:
        if rule is not None:
            return _ruled(rule, instant)
        return zone.types[0 if first else -1][0]
    if instant < transitions[0][0]:
        return zone.types[0][0]
    if (instant > transitions[-1][0]) and (rule is not None):
        return _ruled(rule, instant)
    at = bisect.bisect_right([moment for moment, _ in transitions], instant) - 1
    return zone.types[transitions[at][1]][0]


def _ruled(rule: tzif._Rule, instant: int) -> int:
    """Return the offset a rule gives at ``instant``: that of the last of its changes before it."""
    if rule.daylight is None:
        return rule.standard[1]
    year = tzif._year(instant)
    changes = []
    for near in range(year - 1, min(year + 1, 9998) + 1):
        start, end = tzif._changes(rule, near)
        changes.extend([(start, rule.daylight[1]), (end, rule.standard[1])])
    changes.sort()
    at = bisect.bisect_right([moment for moment, _ in changes], instant) - 1
    return changes[at][1]
