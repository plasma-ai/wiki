"""Functions for the argv table: command lines compared on v1 and a second engine.

Two argument parsers can read one command line two ways and both answer
something plausible. The argv table holds command lines that put the
parser to work: the root's options, each ported command's options, and the
shapes in which two parsers are known to part. Each case runs on every side
on one small wiki at one path, from a fresh copy of it, and the sides are
compared on both streams, the exit code and the tree the command leaves.
"""

from __future__ import annotations

import dataclasses
import hashlib
import json
import pathlib
import shlex
import shutil
import sys
import tomllib
from collections.abc import Mapping, Sequence
from typing import Any, Optional

from . import cache, classify, doctor, manifest, matrix, side, snapshot
from .classify import Excused, Judge
from .compare import Difference, Record, Run
from .registry import Entry
from .runner import WIKI_SETTINGS
from .side import Outcome, Side

__all__ = []

#: the committed file that holds the argv table
PATH = pathlib.Path(__file__).parent / 'argv.toml'
#: the name of the table in a difference, where a matrix names a stage
STAGE = 'argv'
#: the instant every side's clock is fixed at
NOW = '2026-09-18T12:34:56Z'

# the key of the file's rows, and the fields of a row
_CASE = 'case'
_FIELDS = ('args', 'exit', 'entry')
# the wiki and the home every command runs in, below the folder of a run
_ROOT = pathlib.PurePath('tree', 'wiki')
_HOME = 'home'
# the wiki's one page: lines, words and characters for a slice to count,
# with white space around the body and between its words
_PAGE = 'page.md'
_PAGE_TEXT = (
    b'---\nname: page\ndesc: A page.\n---\n\n# page\n\n'
    b'one two  three\nfour\tfive\n\nsix\n\n'
)
# the folders of the trees, below the work folder: the wiki as v1 made it,
# and the one path every command runs at
_PRISTINE = 'pristine'
_SLOT = 'slot'
# the streams the sides are compared on
_STREAMS = ('stdout', 'stderr')


@dataclasses.dataclass(frozen=True)
class Case:
    """One command line of the table.

    Attributes:
        args: The wiki arguments, exactly as the command line holds them.
        exit: The exit code v1 ends the command with. ``None`` for a case
            that pins a clause of a registry entry, where v1's code turns
            on the host.
        entry: For a case that pins a clause of a registry entry that no
            classifier holds, the entry's id: a second engine must refuse
            the command line as a usage error. Empty for every other case.

    """

    args: tuple[str, ...]
    exit: Optional[int]
    entry: str = ''

    @property
    def name(self: Case) -> str:
        """Return the command line, as a shell would spell it."""
        return shlex.join(['wiki', *self.args])


@dataclasses.dataclass(frozen=True)
class Result:
    """What one run of the table found.

    Attributes:
        differences: Every difference no registry entry explains: each
            later side against the first, and every rule a side broke by
            itself.
        excused: The commands whose differences a registry entry explains.
        report: Each case as JSON data: its arguments, and on each side the
            exit code and the size and digest of both streams.
        streams: Both streams of each side on each case that differs, by a
            file name that carries the case's number and the side.

    """

    differences: tuple[Difference, ...]
    excused: tuple[Excused, ...]
    report: Sequence[Mapping[str, Any]]
    streams: Mapping[str, bytes]


@dataclasses.dataclass(frozen=True)
class _Pass:
    """What one side did on one case.

    Attributes:
        name: Name of the side.
        outcome: The streams and the exit code.
        shown: stdout as it is compared: a side's version stands for every
            version.
        before: The manifest of the run's folder before the command.
        after: The manifest after it.

    """

    name: str
    outcome: Outcome
    shown: bytes
    before: Mapping[str, manifest.Entry]
    after: Mapping[str, manifest.Entry]


def load(
    path: Optional[pathlib.Path] = None,
    *,
    entries: Mapping[str, Entry],
) -> tuple[Case, ...]:
    """Return the cases of the table file at ``path``, in its order.

    Args:
        path: The file; the committed one when ``None``.
        entries: The entries of the registry, by id.

    Raises:
        ValueError: If the file holds another key than ``case``, a row
            that is no table or holds a field outside ``args``, ``exit``
            and ``entry``, arguments that are no list of strings or hold a
            null character, an exit code that is no whole number from 0 to
            255, a row with neither or both of ``exit`` and ``entry``, an
            entry the registry does not hold, or one command line twice.

    """
    path = path or PATH
    data = tomllib.loads(path.read_text(encoding='utf-8'))
    unknown = sorted(set(data) - {_CASE})
    if unknown:
        raise ValueError(f'{path.name} has the unknown key {unknown[0]!r}.')
    rows = data.get(_CASE, [])
    if not isinstance(rows, list):
        raise ValueError(f'{path.name}: {_CASE} must be a list of tables.')
    result = []
    for index, row in enumerate(rows, start=1):
        where = f'{path.name}: row {index}'
        result.append(_case(row, where, entries=entries))
    names = [case.name for case in result]
    twice = sorted({name for name in names if names.count(name) > 1})
    if twice:
        raise ValueError(f'{path.name} holds the command line {twice[0]!r} twice.')
    return tuple(result)


def run(
    sides: Sequence[Side],
    *,
    cases: Sequence[Case],
    work: pathlib.Path,
    versions: Mapping[str, str],
    second: bool = False,
    refuses: bool = False,
) -> Result:
    """Run every case on every side, and compare each later side with the first.

    The first side makes the wiki, once, with ``init``. Each command then
    runs from the wiki's root on a fresh copy of it, at one path, with a
    fresh home beside it, so no command finds what another left.

    Args:
        sides: The sides; the first is v1, the reference the others are
            compared against, and its judge answers the classifiers.
        cases: The cases, from :func:`load`.
        work: New folder for the wiki, the copies and the judge's home.
        versions: The version each side states, by its name. A stdout
            that is the side's version line, and nothing else, is compared
            as any version.
        second: Whether the later sides are a second engine, whose
            commands the registry may excuse. Between two builds of v1
            every difference stays one.
        refuses: Whether the later sides are an engine that is no build of
            v1: a case that names a registry entry then holds them to the
            entry's refusal. A build of v1 is compared with v1 on that
            case as on any other.

    Returns:
        The differences, the excused commands and the report.

    Raises:
        RuntimeError: If the first side cannot make the wiki.

    """
    pristine = work / _PRISTINE
    _make(sides[0], pristine)
    settings = (pristine / _ROOT / WIKI_SETTINGS).read_bytes()
    judge = None
    if second and sides[0].judge:
        home = work / 'judge'
        home.mkdir()
        judge = Judge(sides[0].judge, env=side.environment(sides[0], home, now=''))
    differences: list[Difference] = []
    excused: list[Excused] = []
    streams: dict[str, bytes] = {}
    report = []
    slot = work / _SLOT
    for number, case in enumerate(cases, start=1):
        passes = _play(case, sides, pristine=pristine, slot=slot, versions=versions)
        found = _compare(case, passes, refuses=refuses)
        # between two builds of v1 every difference stays one
        kept, explained = list(found), []
        if second:
            kept, explained = _explain(
                case=case,
                passes=passes,
                found=found,
                settings=settings,
                judge=judge,
            )
        differences.extend(kept)
        excused.extend(explained)
        if found:
            for done in passes:
                stem = f'{number:03d} {done.name}'
                streams[f'{stem}.out'] = done.outcome.stdout
                streams[f'{stem}.err'] = done.outcome.stderr
        row: dict[str, Any] = {
            'args': list(case.args),
            'exit': case.exit,
            'entry': case.entry,
            'runs': {done.name: _summary(done.outcome) for done in passes},
        }
        report.append(row)
    return Result(
        differences=tuple(differences),
        excused=tuple(excused),
        report=report,
        streams=streams,
    )


def control(
    reference: Side,
    *,
    cases: Sequence[Case],
    work: pathlib.Path,
    version: str,
) -> tuple[Optional[str], dict[str, Any]]:
    """Run the table against an engine that runs one case as another.

    The doctored engine is ``reference`` behind a wrapper that runs the
    first case with an exit code in place of the command line of the first
    case that ends with another one. The table must report that case, its
    exit code among what differs, and no other case: the control fails
    otherwise.

    Args:
        reference: The v1 side.
        cases: The cases, from :func:`load`.
        work: New folder for the run.
        version: What ``--version`` prints on ``reference``.

    Returns:
        Why the control failed, or ``None``; and the control as JSON data:
        the case it doctored, the command line it ran in its place, and
        what the table reported.

    """
    held = [case for case in cases if case.exit is not None]
    others = [case for case in held if case.exit != held[0].exit] if held else []
    if not others:
        return 'the table has no two cases that end with other exit codes', {}
    target, other = held[0], others[0]
    # -P keeps the harness's own modules off the wrapper's import path
    argv = (
        sys.executable,
        '-P',
        f'{doctor.__file__}',
        'argv',
        json.dumps(list(target.args)),
        json.dumps(list(other.args)),
        f'{len(reference.argv)}',
        *reference.argv,
    )
    doctored = dataclasses.replace(reference, name='doctored argv', argv=argv)
    result = run(
        sides=[reference, doctored],
        cases=cases,
        work=work,
        versions={reference.name: version, doctored.name: version},
    )
    shown = [(item.case, item.aspect, item.detail) for item in result.differences]
    found = sorted(set(shown))
    report = {'doctored': target.name, 'ran': other.name, 'found': found}
    expected = (target.name, 'unexpected', f'exit {other.exit}')
    if expected not in found:
        return f'{target.name}, doctored, was not reported', report
    if any(case != target.name for case, _, _ in found):
        return 'a case that was not doctored was reported', report
    return None, report


# ------ helper functions


def _case(row: Any, where: str, *, entries: Mapping[str, Entry]) -> Case:
    """Return one row of the table file as a case, refused where it breaks a rule."""
    if not isinstance(row, dict):
        raise ValueError(f'{where} is no table.')
    unknown = sorted(set(row) - set(_FIELDS))
    if unknown:
        raise ValueError(f'{where} has the unknown field {unknown[0]!r}.')
    args = row.get('args')
    if (not isinstance(args, list)) or not all(isinstance(arg, str) for arg in args):
        raise ValueError(f'{where}: args must be a list of strings, got {args!r}.')
    if any('\0' in arg for arg in args):
        raise ValueError(f'{where}: an argument holds a null character.')
    code = row.get('exit')
    entry = row.get('entry', '')
    if (code is None) == (not entry):
        raise ValueError(f'{where} must state exactly one of exit and entry.')
    whole = (type(code) is int) and (0 <= code <= 255)
    if (code is not None) and not whole:
        raise ValueError(f'{where}: exit must be a whole number from 0 to 255.')
    if entry and (entry not in entries):
        raise ValueError(f'{where} names {entry!r}, which the registry does not hold.')
    return Case(args=tuple(args), exit=code, entry=entry)


def _make(reference: Side, folder: pathlib.Path) -> None:
    """Make the table's wiki on ``reference``, and a home beside it.

    ``init`` makes the wiki, and ``update`` takes its page in.

    Raises:
        RuntimeError: If ``init`` or ``update`` fails.

    """
    home = folder / _HOME
    root = folder / _ROOT
    for path in (home, root.parent):
        path.mkdir(parents=True)
    (home / '.gitconfig').write_bytes(b'')
    env = side.environment(reference, home, now=NOW)
    made = side.run(reference, ['init', '--path', f'{root}'], cwd=home, env=env)
    if made.code != 0:
        error = made.stderr.decode('utf-8', 'replace').strip()
        raise RuntimeError(f'init failed (exit {made.code}): {error!r}')
    (root / _PAGE).write_bytes(_PAGE_TEXT)
    made = side.run(reference, ['update', '--path', f'{root}'], cwd=home, env=env)
    if made.code != 0:
        error = made.stderr.decode('utf-8', 'replace').strip()
        raise RuntimeError(f'update failed (exit {made.code}): {error!r}')


def _play(
    case: Case,
    sides: Sequence[Side],
    *,
    pristine: pathlib.Path,
    slot: pathlib.Path,
    versions: Mapping[str, str],
) -> list[_Pass]:
    """Run ``case`` on every side, each on a fresh copy of the wiki at ``slot``.

    The first side's stderr says whether the command reads the clock, and
    each later side is held to print the clock's notice exactly then.
    """
    passes = []
    notice = True
    for index, runner in enumerate(sides):
        if slot.exists():
            shutil.rmtree(slot)
        snapshot.clone(pristine, slot)
        before = manifest.scan(slot)
        env = side.environment(runner, slot / _HOME, now=NOW)
        outcome = side.run(
            side=runner,
            args=case.args,
            cwd=slot / _ROOT,
            env=env,
            notice=notice,
            roots=[slot / _ROOT],
        )
        # the first side's stderr says whether the command read the clock
        if index == 0:
            notice = outcome.notice
            outcome = dataclasses.replace(outcome, notice=True)
        after = manifest.scan(slot)
        shown = side.shown(outcome.stdout, versions.get(runner.name, ''))
        passes.append(_Pass(runner.name, outcome, shown, before, after))
    shutil.rmtree(slot)
    return passes


def _compare(case: Case, passes: Sequence[_Pass], *, refuses: bool) -> list[Difference]:
    """Return how each later side differs from the first, and each side's own faults.

    Where ``refuses``, a case that pins a clause of a registry entry holds
    the later sides to the entry's refusal, not to v1: exit code 2,
    nothing on stdout, something on stderr, and the tree as it was.
    """
    found: list[tuple[str, str, str]] = []
    first, *later = passes
    for done in later:
        if refuses and case.entry:
            if not _refused(done):
                found.append((done.name, 'refusal', case.entry))
            continue
        pairs = {
            'stdout': (first.shown, done.shown),
            'stderr': (first.outcome.stderr, done.outcome.stderr),
            'exit': (first.outcome.code, done.outcome.code),
        }
        differing = [aspect for aspect, (one, two) in pairs.items() if one != two]
        found.extend((done.name, aspect, '') for aspect in differing)
        paths = _differing(_tree(first.after), _tree(done.after))
        found.extend((done.name, 'tree', relpath) for relpath in paths)
    for done in passes:
        code = done.outcome.code
        if (case.exit is not None) and (code != case.exit):
            found.append((done.name, 'unexpected', f'exit {code}'))
        if not done.outcome.notice:
            found.append((done.name, 'notice', ''))
        if not done.outcome.identity:
            found.append((done.name, 'identity', ''))
    return [
        Difference(STAGE, run, case.name, aspect, detail)
        for run, aspect, detail in found
    ]


def _explain(
    case: Case,
    passes: Sequence[_Pass],
    found: Sequence[Difference],
    *,
    settings: bytes,
    judge: Optional[Judge],
) -> tuple[list[Difference], list[Excused]]:
    """Take the differences a registry entry explains out of ``found``.

    The case is a stage of one command and each side's pass a run of it,
    so the registry judges it as it judges a stage of the matrix.
    """
    command = matrix.Case(name=case.name, args=case.args)
    stage = matrix.Stage(name=STAGE, cases=(command,))
    blank = cache.view(pathlib.Path(), {})
    runs = [
        Run(
            name=done.name,
            baseline={},
            view=blank,
            records=(_record(done, settings),),
            final={},
        )
        for done in passes
    ]
    return classify.apply(stage, runs, found, judge=judge)


def _record(done: _Pass, settings: bytes) -> Record:
    """Return what a side did on a case, as a classifier reads a command."""
    return Record(
        outcome=done.outcome,
        touched=tuple(manifest.touched(done.before, done.after)),
        changes=manifest.changes(done.before, done.after),
        view=cache.view(pathlib.Path(), {}),
        settings=settings,
    )


def _refused(done: _Pass) -> bool:
    """Return whether a side refused a command line as a usage error, writing nothing."""
    outcome = done.outcome
    usage = (outcome.code == 2) and (not outcome.stdout) and bool(outcome.stderr)
    return usage and not _differing(_tree(done.before), _tree(done.after))


def _tree(entries: Mapping[str, manifest.Entry]) -> dict[str, tuple]:
    """Return the manifest content the sides are compared on, by path.

    The caches are left out: each side keeps its own, and the cache rule,
    not the table, compares them.
    """
    caches = f'{_ROOT.as_posix()}/{cache.CACHE}'
    return {
        relpath: entry.content
        for relpath, entry in entries.items()
        if (relpath != caches) and not relpath.startswith(f'{caches}/')
    }


def _differing(first: Mapping[str, tuple], second: Mapping[str, tuple]) -> list[str]:
    """Return the paths whose content differs between two manifests, sorted."""
    paths = set(first) | set(second)
    return sorted(path for path in paths if first.get(path) != second.get(path))


def _summary(outcome: Outcome) -> dict[str, Any]:
    """Return a side's answer to a case as JSON data: its exit code and both streams."""
    result: dict[str, Any] = {'exit': outcome.code}
    for name in _STREAMS:
        stream = getattr(outcome, name)
        result[name] = {
            'bytes': len(stream),
            'sha256': hashlib.sha256(stream).hexdigest(),
        }
    return result
