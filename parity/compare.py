"""Functions for comparing what two sides did on one stage."""

from __future__ import annotations

import dataclasses
import posixpath
from collections.abc import Mapping, Sequence
from typing import Optional

from . import cache
from .cache import View
from .matrix import Stage
from .side import Outcome

__all__ = []

#: the case a difference carries when the trees differ before any command
BASELINE = '(baseline)'
#: the case a difference carries when a tree changed outside every command
END = '(end)'

# manifest content by path as a replay holds it: None for a path that is gone
_State = dict[str, Optional[tuple]]


@dataclasses.dataclass(frozen=True)
class Record:
    """What one command did on one side.

    Attributes:
        outcome: The streams and the exit code.
        touched: The paths the command touched.
        changes: The manifest content the command changed, by path;
            ``None`` for a path that is gone.
        view: The caches after the command.
        settings: The bytes of the wiki's settings file as the command
            found it; ``None`` for a tree that holds none.
        side: Name of the side that ran the command: the run's own, or
            the reference side where the run's side does not hold the
            command.

    """

    outcome: Outcome
    touched: tuple[str, ...]
    changes: Mapping[str, Optional[tuple]]
    view: View
    settings: Optional[bytes] = None
    side: str = ''


@dataclasses.dataclass(frozen=True)
class Run:
    """One side's pass over a stage.

    Attributes:
        name: Label of the run: the side, and the side whose tree it ran on
            when that is another one.
        baseline: Manifest content before the first command, by path.
        view: The caches before the first command.
        records: One record per case of the stage.
        final: Manifest content after the last command, from a scan that
            hashed every file again.

    """

    name: str
    baseline: Mapping[str, tuple]
    view: View
    records: tuple[Record, ...]
    final: Mapping[str, tuple]


@dataclasses.dataclass(frozen=True, order=True)
class Difference:
    """One thing two sides did differently.

    Attributes:
        stage: Name of the stage.
        run: Name of the run that differs from the stage's first run, or
            that breaks a rule on its own.
        case: Name of the case, or :data:`BASELINE` or :data:`END`.
        aspect: ``stdout``, ``stderr``, ``exit``, ``tree`` (manifest
            content), ``touched`` (the touched set), ``wrote`` (a read-only
            command touched a path outside the cache folder), ``cache``,
            ``unexpected`` (an exit code the case does not allow),
            ``notice`` (a side that prints the notice printed none, or
            printed one on a command that reads no clock) or ``identity``
            (a side did not prove it is the engine it names).
        detail: The path or the cache key that differs, or the exit code
            the case does not allow; empty for a stream, a pair of exit
            codes, a notice or an identity.

    """

    stage: str
    run: str
    case: str
    aspect: str
    detail: str = ''


def stage(stage: Stage, runs: Sequence[Run], *, folder: str) -> list[Difference]:
    """Compare the first run of a stage against each of the others.

    Args:
        stage: The stage the runs covered.
        runs: The runs, each over a tree at the same absolute path.
        folder: The wiki's cache folder, as a manifest path.

    Returns:
        Every difference: each later run against the first, then each run
        by itself, in case order within each.

    """
    result = []
    for other in runs[1:]:
        result.extend(_pair(stage, runs[0], other, folder=folder))
    for run in runs:
        result.extend(_alone(stage, run, folder=folder))
    return result


# ------ helper functions


def _pair(stage: Stage, first: Run, second: Run, *, folder: str) -> list[Difference]:
    """Compare two runs of one stage, command by command."""
    found: list[tuple[str, str, str]] = []
    # compare the trees and caches both sides start from
    states: tuple[_State, _State] = (dict(first.baseline), dict(second.baseline))
    for relpath in sorted(set(states[0]) | set(states[1])):
        if _differs(states, relpath, folder=folder):
            found.append((BASELINE, 'tree', relpath))
    # NOTE: a tree another stage wrote holds pages each side stamped at its own
    #   moment, so the bytes of the counts cache are compared on a snapshot only
    wrote = stage.base is not None
    for detail in cache.compare(first.view, second.view, raw=not wrote):
        found.append((BASELINE, 'cache', detail))
    for case, one, two in zip(stage.cases, first.records, second.records):
        # compare streams and exit code
        if one.outcome.stdout != two.outcome.stdout:
            found.append((case.name, 'stdout', ''))
        if one.outcome.stderr != two.outcome.stderr:
            found.append((case.name, 'stderr', ''))
        if one.outcome.code != two.outcome.code:
            found.append((case.name, 'exit', ''))
        # compare the manifest content of every path either side changed
        states[0].update(one.changes)
        states[1].update(two.changes)
        for relpath in sorted(set(one.changes) | set(two.changes)):
            if _differs(states, relpath, folder=folder):
                found.append((case.name, 'tree', relpath))
        # compare the touched sets
        for relpath in sorted(set(one.touched) ^ set(two.touched)):
            found.append((case.name, 'touched', relpath))
        # compare the caches, whenever either side wrote anything at all
        for record in (one, two):
            if any(not _within(relpath, folder) for relpath in record.touched):
                wrote = True
        if one.touched or two.touched or one.changes or two.changes:
            for detail in cache.compare(one.view, two.view, raw=not wrote):
                found.append((case.name, 'cache', detail))
    return [Difference(stage.name, second.name, *item) for item in found]


def _alone(stage: Stage, run: Run, *, folder: str) -> list[Difference]:
    """Check one run against the rules that need no second side."""
    found: list[tuple[str, str, str]] = []
    state: _State = dict(run.baseline)
    # the folder the cache folder goes in
    holder = posixpath.dirname(folder)
    for case, record in zip(stage.cases, run.records):
        held = state.get(holder) is not None
        state.update(record.changes)
        # the command ran: it ended as its case is built to, under a fixed clock,
        # on the engine the side names
        if record.outcome.code not in case.codes:
            found.append((case.name, 'unexpected', f'exit {record.outcome.code}'))
        if not record.outcome.notice:
            found.append((case.name, 'notice', ''))
        if not record.outcome.identity:
            found.append((case.name, 'identity', ''))
        # a read-only command writes nothing outside the caches; where the
        # folder its cache folder goes in is missing, it may make that folder
        if case.writes:
            continue
        made = state.get(holder)
        for relpath in record.touched:
            fresh = (relpath == holder) and not held
            if fresh and (made is not None) and (made[0] == 'dir'):
                continue
            if not _within(relpath, folder):
                found.append((case.name, 'wrote', relpath))
    # the tree holds what the commands left: the scans between commands hash
    # only the files whose stat changed, and the last scan hashes them all
    live = {
        relpath: content for relpath, content in state.items() if content is not None
    }
    for relpath in sorted(set(live) | set(run.final)):
        if live.get(relpath) != run.final.get(relpath):
            found.append((END, 'tree', relpath))
    return [Difference(stage.name, run.name, *item) for item in found]


def _within(relpath: str, folder: str) -> bool:
    """Return whether ``relpath`` is the cache folder or lies below it."""
    return (relpath == folder) or relpath.startswith(f'{folder}/')


def _differs(
    states: tuple[_State, _State],
    relpath: str,
    *,
    folder: str,
) -> bool:
    """Return whether two trees hold ``relpath`` differently, outside the caches."""
    if _within(relpath, folder):
        return False
    return states[0].get(relpath) != states[1].get(relpath)
