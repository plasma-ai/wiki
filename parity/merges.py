"""Functions for replaying the merges of a repository's history.

A wiki is merged by git, and the engine is part of that merge: git hands
each index both sides changed to the engine's merge driver, and the tree the
merge leaves is one the engine must then take. The trees real merges leave
were written by every older version of the engine, so no generated tree is
as far from converged, in as many ways, as they are.

:func:`prepare` snapshots the repository of a checkout and lists the merge
commits of its history. :func:`run` replays each one on every side: it checks
out the first parent in a repository of the harness's own, merges the other
parents with the side's merge driver, and runs ``update --check``, ``update``
and ``update --check`` again on each wiki the merged tree declares. What the
reference side did on a merge is kept in a cache, so a later run asks it of
the other sides only. An entry of the cache is keyed on what v1 was handed,
and holds what v1 left as its processes left it: a run compares it anew.

The merges that git makes alone often leave a wiki as another merge left
it. Such a wiki's commands run once, at a path its input names, and every
merge that hands a wiki the same input shares that replay.
"""

from __future__ import annotations

import ast
import dataclasses
import datetime as dt
import errno
import hashlib
import json
import logging
import math
import multiprocessing
import os
import pathlib
import pickle
import posixpath
import queue
import resource
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
import traceback
import zlib
from collections.abc import Iterator, Mapping, Sequence
from typing import Any, Optional

from . import cache, classify, compare, manifest, ported, runner, side, snapshot
from .cache import CACHE, Names, View
from .classify import Excused, Judge
from .compare import BASELINE, END, Difference, Record, Run
from .manifest import Entry
from .matrix import Case, Stage
from .oracle import Oracle
from .runner import _CWD, _HOME, _SNAPSHOT, _TREE, WIKI_SETTINGS, Corpus
from .side import TRACE, Outcome, Raw, Side

__all__ = []

logger = logging.getLogger('parity')

#: the stage of the merge itself, and its one case
MERGE = 'merge'
#: the command of the merge driver, which that case names
DRIVER = '_merge'
#: the commands the cases of a merge name: the driver's, and a wiki's own
COMMANDS = (DRIVER, 'update')

# the shape of what an entry holds: the fields of a manifest's content, of a
# cache view and of an entry; it moves when one of them does, so a run reads
# no entry of another shape
_HOLDS = 1
# the folder of the harness's modules, and how the command line of a v1 side
# names it and the oracle checkout in a key: by what they hold and not by
# where they lie
_HARNESS = pathlib.Path(__file__).resolve().parent
_OWN = '<harness>'
_ORACLE = '<oracle>'
# the run that stands for what the cache holds of a merge replayed whole,
# and what the name of a run ends with that stands for an earlier replay of
# the same input
_CACHED = 'cache'
_EARLIER = 'earlier'
# the folder of a plan's work folder that keeps each side's replays of an
# input, for the merges of the run that share them
_REPLAYS = 'replays'
# seconds between two looks at the path of an input another worker stands at
_TURN = 0.05
# the git commands that make a worker's repository, its `init` first
_REPOSITORY = (
    ('init', '-q'),
    ('config', 'gc.auto', '0'),
    ('config', 'maintenance.auto', 'false'),
)
# the files the home of a pass holds before a command runs
_HOME_FILES = {'.gitconfig': b''}
# the folder of a wiki that declares it, and the names a command on a wiki
# reads in a folder above it: git's ignore rules, its attributes, its list of
# submodules and its mark of a repository, and the index and the folder that
# would make a wiki of the folder above
_MARKER = posixpath.dirname(WIKI_SETTINGS)
_ABOVE = frozenset(
    {
        '.gitignore',
        '.gitattributes',
        '.gitmodules',
        '.git',
        '_index.md',
        _MARKER,
    },
)
# the repository of a worker while it replays no merge
_WORKER = 'worker-{index}'
# the home its judge runs under
_JUDGE = 'judge-{index}'
# how many merges a worker takes at once, at most: neighbors, whose trees are
# close, and few enough that the workers end together though the merges of a
# history differ in what they cost
_NEIGHBORS = 8
# seconds between two looks at the workers while no merge has ended
_PATIENCE = 5
# the name and the driver git holds for the attribute `merge=wiki`
_DRIVER_NAME = 'wiki merge (auto-resolve generated sections)'
_DRIVER_ARGS = f'{DRIVER} %O %A %B %L %P'
# who commits a merge that ends clean
_IDENTITY = {
    'GIT_AUTHOR_NAME': 'parity',
    'GIT_AUTHOR_EMAIL': 'parity@example.invalid',
    'GIT_COMMITTER_NAME': 'parity',
    'GIT_COMMITTER_EMAIL': 'parity@example.invalid',
}
# the exit codes of a merge: clean, or left with conflicts
_MERGED = frozenset({0, 1})
# the exit codes of the commands on a merged tree: such a tree may hold
# anything, conflict markers among it, which every command refuses with 2
_CHECKED = frozenset({0, 1, 2})
_UPDATED = frozenset({0, 2})
# the file of the oracle that holds its version, and the line that states it
_VERSION_FILE = 'wiki/__init__.py'
_VERSION_LINE = b'__version__'
# the folder of the oracle's engine files, and the one below it that holds
# no engine file
_ENGINE = 'wiki'
_SKILLS = 'wiki/skills/'


@dataclasses.dataclass(frozen=True)
class History:
    """The history of one checkout, with the wikis the corpora declare in it.

    Attributes:
        label: Neutral label of the history: the labels of its corpora.
        checkout: The repository checkout whose history is replayed.
        roots: The wiki roots the corpora declare, relative to the checkout.

    """

    label: str
    checkout: pathlib.Path
    roots: tuple[str, ...]


@dataclasses.dataclass(frozen=True)
class Merge:
    """One merge commit.

    Attributes:
        commit: The commit.
        parents: Its parents, the first one first.

    """

    commit: str
    parents: tuple[str, ...]


@dataclasses.dataclass(frozen=True)
class Plan:
    """A snapshot of one repository and the merges to replay from it.

    Attributes:
        history: The history the snapshot holds.
        work: Folder of the snapshot and of the workers' repositories.
        at: Folder every merge is replayed in, each below its commit.
        head: The commit the snapshot's ``HEAD`` names.
        merges: Every merge commit ``HEAD`` reaches, oldest first.

    """

    history: History
    work: pathlib.Path
    at: pathlib.Path
    head: str
    merges: tuple[Merge, ...]

    @property
    def objects(self: Plan) -> pathlib.Path:
        """Return the object store of the snapshot."""
        return self.work / _SNAPSHOT / '.git' / 'objects'


@dataclasses.dataclass(frozen=True)
class Stamp:
    """What a cache entry is keyed on beside its merge.

    Attributes:
        engine: Digest of the oracle's engine files: every file under
            ``wiki/`` outside ``wiki/skills``, with the version line left
            out, so a release that changes no engine file keeps the cache.
        constraints: Digest of the file that pins the packages of the
            reference side's venv.
        python: Version of the reference side's interpreter.
        git: What ``git --version`` prints.
        system: Digest of git's system config, which the git commands of a
            v1 side read.
        umask: The file mode mask every command of the run starts under.
        launch: The command line a v1 command starts with, the oracle
            checkout and the harness's folder named by what they hold.
        launcher: Digest of the harness's files that command line names,
            each as the interpreter parses it.
        side: The v1 side whose passes the cache holds: every command of an
            entry ran under its variables.

    """

    engine: str
    constraints: str
    python: str
    git: str
    system: str
    umask: int
    launch: tuple[str, ...]
    launcher: str
    side: Side

    @property
    def keyed(self: Stamp) -> dict[str, Any]:
        """Return the stamp as an entry is keyed on it: all but the side itself.

        The side's command line counts as :attr:`launch` and its variables
        as the environment of each command, which a key holds whole.
        """
        return {
            'engine': self.engine,
            'constraints': self.constraints,
            'python': self.python,
            'git': self.git,
            'system': self.system,
            'umask': self.umask,
            'launch': list(self.launch),
            'launcher': self.launcher,
        }


@dataclasses.dataclass(frozen=True)
class Replayed:
    """One merge, as a run found it.

    Attributes:
        commit: The merge commit.
        differences: Every difference between the sides that no entry of
            the registry explains.
        excused: The commands whose differences a registry entry explains.
        report: The merge as JSON data.
        streams: The streams of each case whose streams differ, by a file
            name that carries the stage, the case number and the run.
        cached: Whether the reference side's part was read from the cache.
        error: The error that ended the replay, or ``None``.

    """

    commit: str
    differences: tuple[Difference, ...] = ()
    excused: tuple[Excused, ...] = ()
    report: Mapping[str, Any] = dataclasses.field(default_factory=dict)
    streams: Mapping[str, bytes] = dataclasses.field(default_factory=dict)
    cached: bool = False
    error: Optional[str] = None


@dataclasses.dataclass(frozen=True)
class _Pass:
    """One side's pass over one merge.

    Attributes:
        runs: The run of the merge stage, then of each wiki's stage.
        stages: The stages, one for each run.
        digest: Digest of the tree the merge started from: the first
            parent, as git checks it out.
        unmerged: The entries of the index that the merge left unmerged.
        calls: How often git called the merge driver, where the side's
            identity records count it.
        stray: The paths a command changed outside the wiki it ran on.
        seconds: How long the pass took.
        cpu: The processor seconds the side's own processes took: the
            merge with its driver, and the commands.
        raws: What the process of each command of each run left; empty for
            a pass the cache holds.
        inputs: For each run, the digest of the input its wiki shares a
            replay on (:func:`_input`); ``None`` for the merge, and for a
            wiki whose commands ran at the merge's own path.
        shared: For each run, whether its commands were taken from a replay
            of the same input, and none ran here.
        earlier: For each run of a merge replayed whole, the replay of the
            same input the run held before this one, as a run beside it;
            ``None`` where it held none.

    """

    runs: tuple[Run, ...]
    stages: tuple[Stage, ...]
    digest: str
    unmerged: tuple[str, ...]
    calls: Optional[int]
    stray: tuple[str, ...]
    seconds: float
    cpu: float
    raws: tuple[tuple[Raw, ...], ...]
    inputs: tuple[Optional[str], ...]
    shared: tuple[bool, ...]
    earlier: tuple[Optional[Run], ...]


@dataclasses.dataclass(frozen=True)
class _Wiki:
    """The commands of one wiki on one side of one merge.

    Attributes:
        run: The run of the wiki's stage.
        raws: What the process of each command left.
        entries: The manifest of the slot after the last command.
        cpu: The processor seconds the commands took here.
        shared: Whether the commands were taken from a replay of the same
            input, and none ran here.
        earlier: Of a merge replayed whole, the replay of the same input
            the run held before this one, as a run beside it.

    """

    run: Run
    raws: tuple[Raw, ...]
    entries: dict[str, Entry]
    cpu: float
    shared: bool
    earlier: Optional[Run]


def histories(corpora: Sequence[Corpus]) -> list[History]:
    """Return the histories ``corpora`` lie in, one for each checkout.

    Raises:
        ValueError: If a checkout is no repository: it has no history.

    """
    grouped: dict[pathlib.Path, list[Corpus]] = {}
    for corpus in corpora:
        if not os.path.isdir(corpus.checkout / '.git'):
            raise ValueError(
                f'Corpus {corpus.label!r} lies in no repository, so it has no'
                f' history to replay.'
            )
        grouped.setdefault(corpus.checkout.resolve(), []).append(corpus)
    # the label and the roots are sorted: a cache entry is keyed on the roots,
    # whatever order a run names the corpora in
    return [
        History(
            label='+'.join(sorted(corpus.label for corpus in held)),
            checkout=checkout,
            roots=tuple(sorted({corpus.root for corpus in held})),
        )
        for checkout, held in grouped.items()
    ]


def validate(history: History, *, work: pathlib.Path) -> None:
    """Refuse a history that :func:`prepare` cannot snapshot into ``work``.

    Raises:
        ValueError: If ``work`` exists, or if the checkout cannot be
            snapshotted (see :func:`parity.snapshot.validate`).

    """
    if os.path.lexists(work):
        raise ValueError(f'Work folder {work} exists; the harness makes it new.')
    return snapshot.validate(history.checkout, work / _SNAPSHOT)


def prepare(history: History, *, work: pathlib.Path, at: pathlib.Path) -> Plan:
    """Snapshot the repository of ``history`` into the new folder ``work``.

    Only the repository is cloned, not the files of the checkout: a replay
    checks out trees of the history, and nothing of the tree the checkout
    stands at today.

    Args:
        history: The history to replay.
        work: New folder for the snapshot and the workers' repositories.
        at: Folder every merge is replayed in, each below its commit.

    Returns:
        The plan to hand to :func:`run`.

    Raises:
        ValueError: If :func:`validate` refuses the history or the folder.

    """
    validate(history, work=work)
    (work / _SNAPSHOT).mkdir(parents=True)
    held = work / _SNAPSHOT / '.git'
    snapshot.clone(history.checkout / '.git', held)
    head = snapshot._git(['--git-dir', f'{held}', 'rev-parse', 'HEAD'], env=_plain())
    merges = tuple(listed(held))
    return Plan(history=history, work=work, at=at, head=head, merges=merges)


def listed(repository: pathlib.Path) -> list[Merge]:
    """Return every merge commit that ``HEAD`` reaches, oldest first.

    The command reads the repository and writes nothing there, so a run may
    ask it of a checkout before it snapshots one.

    Args:
        repository: The ``.git`` folder of a repository.

    """
    listing = snapshot._git(
        [
            '--git-dir',
            f'{repository}',
            'rev-list',
            '--merges',
            '--parents',
            '--topo-order',
            '--reverse',
            'HEAD',
        ],
        env=_plain(),
    )
    merges = []
    for line in listing.splitlines():
        commit, *parents = line.split()
        merges.append(Merge(commit=commit, parents=tuple(parents)))
    return merges


def sample(merges: Sequence[Merge], one_in: int) -> list[Merge]:
    """Return the merges of the fixed sample: one in ``one_in``, by commit.

    A merge is in the sample when its commit, read as a number, is a
    multiple of ``one_in``. So a merge is in the sample of every run or of
    none, however far the history has grown.
    """
    return [merge for merge in merges if int(merge.commit, 16) % one_in == 0]


def stamp(oracle: Oracle, name: str, kept: Side) -> Stamp:
    """Return what the cache is keyed on, of the oracle, the host and the side.

    Args:
        oracle: What ``oracle.toml`` names.
        name: Name of the v1 side of ``oracle.toml`` that ``kept`` runs.
        kept: The side whose passes the cache holds, as the run hands it
            its commands.

    Returns:
        The digests of the engine files and of the side's constraints
        file, the side's interpreter, the host's git with its system
        config, the file mode mask, and the side's command line with the
        digest of the harness's files it names.

    """
    env = _plain()
    checkout = oracle.checkout
    listing = snapshot._git(
        ['ls-tree', '-r', '-z', oracle.commit, '--', _ENGINE],
        cwd=checkout,
        env=env,
    )
    digest = hashlib.sha256()
    for row in listing.split('\0'):
        if not row:
            continue
        held, relpath = row.split('\t', 1)
        if relpath.startswith(_SKILLS):
            continue
        # the file that states the version counts without that line
        if relpath == _VERSION_FILE:
            lines = (checkout / relpath).read_bytes().splitlines(keepends=True)
            stated = [line for line in lines if not line.startswith(_VERSION_LINE)]
            held = hashlib.sha256(b''.join(stated)).hexdigest()
        digest.update(f'{held}\t{relpath}\0'.encode('utf-8', 'surrogateescape'))
    build = oracle.builds[name]
    # NOTE: a v1 side drops the variables that keep git from its system
    #   config, so its git commands read that file: it is read here as they
    #   read it, under no variable of git's own
    bare = {key: value for key, value in os.environ.items() if key[:4] != 'GIT_'}
    system = snapshot._git(['config', '--system', '--list'], env=bare, check=False)
    launch, launcher = _launch(kept, oracle)
    mask = os.umask(0)
    os.umask(mask)
    return Stamp(
        engine=digest.hexdigest(),
        constraints=hashlib.sha256(build.constraints.read_bytes()).hexdigest(),
        python=build.python,
        git=snapshot._git(['--version'], env=env),
        system=hashlib.sha256((system or '').encode('utf-8')).hexdigest(),
        umask=mask,
        launch=launch,
        launcher=launcher,
        side=kept,
    )


def fingerprint(stamped: Stamp) -> str:
    """Return a digest that moves whenever the keys of the cache do.

    It is taken of the key of a merge and the key of an input that no
    history holds, at a path and an instant of no run. So it moves with the
    stamp and with every value of the harness a key is made of, and with
    nothing else: two checkouts of the harness whose fingerprints agree on
    one host read each other's entries.
    """
    told = History(label='', checkout=pathlib.Path('/'), roots=('wiki',))
    plan = Plan(
        history=told,
        work=pathlib.Path('/work'),
        at=pathlib.Path('/at'),
        head='',
        merges=(),
    )
    merge = Merge(commit='0' * 40, parents=('1' * 40, '2' * 40))
    now = '2000-01-01T00:00:00Z'
    keys = [
        _key(plan, merge, stamped, now=now),
        _input_key(plan, 'wiki', '3' * 64, stamped, now=now),
    ]
    text = json.dumps(keys, sort_keys=True)
    return hashlib.sha256(text.encode('utf-8')).hexdigest()


def stored(
    plan: Plan,
    merges: Sequence[Merge],
    *,
    now: str,
    store: pathlib.Path,
    stamped: Stamp,
) -> list[Merge]:
    """Return the merges of ``merges`` whose reference pass the cache holds.

    A pass is held whole: the entry of its merge, and the entry of each
    input a wiki of it shares a replay on.
    """
    return [
        merge
        for merge in merges
        if _load_merge(store, plan, merge, stamped, now=now) is not None
    ]


def run(
    plan: Plan,
    merges: Sequence[Merge],
    sides: Sequence[Side],
    *,
    now: str,
    second: bool = False,
    store: Optional[pathlib.Path] = None,
    stamped: Optional[Stamp] = None,
    jobs: int = 1,
    commands: Optional[Sequence[str]] = None,
    whole: bool = False,
    whole_in: Optional[int] = None,
    lone: Sequence[Side] = (),
    one_in: int = 1,
) -> Iterator[Replayed]:
    """Replay ``merges`` on every side and compare the sides on each.

    A merge runs at a path of its own, which its commit names, so the
    paths in what a side prints are those of every other run of that
    merge. The workers take the merges in runs of neighbors: a worker
    keeps one repository, and the tree of a merge is close to the tree of
    the merge before it. A run is short enough that every worker has one.

    Args:
        plan: The snapshot, from :func:`prepare`.
        merges: The merges to replay, of the plan's.
        sides: The sides; the first is the reference the others are
            compared against.
        now: RFC 3339 instant for ``WIKI_FREEZE_TIME``.
        second: Whether a side is a second engine. Its merges take the
            reference side's part from the cache where the cache holds
            it, and what the registry excuses is listed apart. Without
            one, a merge the cache holds is not replayed at all, and a
            merge that shows no difference is stored.
        store: Folder of the cache. ``None`` reads and stores nothing.
        stamped: What the cache is keyed on, from :func:`stamp`; needed
            with ``store``.
        jobs: How many merges are replayed at once.
        commands: The ported commands, as :func:`parity.ported.load` reads
            them, where the later sides are an engine that holds only
            those. Such a side makes the merge if it holds the driver's
            command and runs the commands of a wiki that an entry takes;
            the first side does the rest of its pass, on its
            repository. ``None`` hands every side its whole pass.
        whole: Whether every side replays every command of every merge:
            no wiki's commands are taken from a replay of the same input,
            and without a second engine a merge the cache holds is
            replayed too. What the cache held of the merge or of an input,
            and what the run held of an input, is then compared with the
            replay.
        whole_in: The fixed sample (:func:`sample`) whose merges are
            replayed whole, as ``whole`` replays every merge; ``None`` for
            none beyond those.
        lone: Sides that replay only the merges of the fixed sample
            ``one_in``, each compared against the reference as the later
            sides are.
        one_in: The fixed sample the sides of ``lone`` replay: one merge
            in this many (:func:`sample`). ``1`` is every merge.

    Yields:
        Each merge as the run found it: the ones the cache answers alone
        first, then the others as each ends.

    Raises:
        ValueError: If two sides share a name, or if a run that stores
            its passes has another first side than the stamp's.
        RuntimeError: If the workers end before every merge has.

    """
    names = [item.name for item in (*sides, *lone)]
    if len(set(names)) != len(names):
        raise ValueError(f'Sides must have different names, got {names!r}.')
    # an entry is keyed on the side that made it, so a run that makes
    # entries runs that side
    if (store is not None) and (stamped is not None) and not second:
        if sides[0] != stamped.side:
            raise ValueError(
                f'The cache is keyed on side {stamped.side.name!r}, and the run'
                f' stores the passes of {sides[0].name!r}.'
            )
    # answer from the cache alone where no side has to run
    waiting = []
    for merge in merges:
        entry = None
        entire = whole or bool(whole_in and sample([merge], whole_in))
        if (store is not None) and (stamped is not None) and not (second or entire):
            entry = _load_merge(store, plan, merge, stamped, now=now)
            if entry is not None:
                # the report is made anew from what the entry holds
                held = _restored(plan, merge, entry, stamped.side, sides[0].name, {})
                stages = [(stage, [ran]) for stage, ran in zip(held.stages, held.runs)]
                report = _report(merge, [held], stages, [], [], commands=commands)
                yield Replayed(commit=merge.commit, report=report, cached=True)
        if entry is None:
            waiting.append(merge)
    if not waiting:
        return
    # deal the others out in runs of neighbors, which the workers take in turn
    size = min(_NEIGHBORS, math.ceil(len(waiting) / jobs))
    runs = [waiting[start : start + size] for start in range(0, len(waiting), size)]
    count = min(jobs, len(runs))
    # NOTE: a worker is a process started from nothing: the harness holds
    #   threads, and a forked copy of a process with threads may hang
    context = multiprocessing.get_context('spawn')
    tasks = context.Queue()
    results = context.Queue()
    for item in (*runs, *[None] * count):
        tasks.put(item)
    workers = [
        context.Process(
            target=_work,
            args=(plan, index, tasks, results, sides),
            kwargs={
                'now': now,
                'second': second,
                'store': store,
                'stamped': stamped,
                'commands': commands,
                'whole': whole,
                'whole_in': whole_in,
                'lone': lone,
                'one_in': one_in,
            },
        )
        for index in range(count)
    ]
    # each worker scans one tree at a time, in its share of the hashing
    with manifest.share(count):
        for worker in workers:
            worker.start()
    left = len(waiting)
    while left:
        try:
            done = results.get(timeout=_PATIENCE)
        except queue.Empty:
            # a worker that died took its merges with it, and may have left
            # its slot at the path of an input another worker waits for
            died = any(worker.exitcode not in (None, 0) for worker in workers)
            ended = not any(worker.is_alive() for worker in workers)
            if died or (ended and results.empty()):
                for worker in workers:
                    worker.terminate()
                raise RuntimeError(
                    f'The workers ended with {left} merges left.'
                ) from None
            continue
        left -= 1
        yield done
    for worker in workers:
        worker.join()


def summary(replayed: Sequence[Replayed]) -> dict[str, int]:
    """Return how much a run of merges replayed, and what the merges were.

    Returns:
        How many merges ran, how many of them came from the cache, ended in
        an error, differ or hold an excused command, and of those with a
        report: how many reached the merge driver, were left with
        conflicts, held a wiki that ``update`` refused, and held one that
        one ``update`` did not converge; then how many wikis they held and
        on how many of those no side ran a command, each side taking them
        from a replay of the same input; then how many cases they ran, and
        how many of those a second engine that holds only the ported
        commands took.

    """
    names = (
        'merges',
        'cached',
        'errors',
        'differing',
        'excused',
        'driven',
        'conflicted',
        'refused',
        'unconverged',
        'wikis',
        'shared',
        'cases',
        'taken',
    )
    counts: dict[str, int] = dict.fromkeys(names, 0)
    for item in replayed:
        counts['merges'] += 1
        counts['cached'] += item.cached
        counts['errors'] += item.error is not None
        counts['differing'] += bool(item.differences)
        counts['excused'] += bool(item.excused)
        report = item.report
        if not report:
            continue
        counts['driven'] += bool(report['driver_calls'])
        counts['conflicted'] += bool(report['unmerged'])
        counts['refused'] += bool(report['refused'])
        counts['unconverged'] += bool(report['unconverged'])
        for stage in report['stages']:
            held = stage.get('engine', {'took': 0, 'left': ()})
            counts['cases'] += len(stage['cases'])
            counts['taken'] += held['took']
            if stage['name'] != MERGE:
                counts['wikis'] += 1
                counts['shared'] += len(stage['shared']) == len(stage['runs'])
    return counts


# ------ helper functions


def _plain() -> dict[str, str]:
    """Return the environment of a git command of the harness's own.

    The caller's variables, under no config but a repository's own: the
    user's and the system's would add hooks, filters and drivers.
    """
    env = dict(os.environ)
    env['GIT_CONFIG_GLOBAL'] = os.devnull
    env['GIT_CONFIG_NOSYSTEM'] = '1'
    return env


def _launch(kept: Side, oracle: Oracle) -> tuple[tuple[str, ...], str]:
    """Return the command line of ``kept`` by what it names, and what it names of the harness.

    A part below the harness's folder or the oracle checkout is named from
    that folder, so a checkout that moves keeps its entries. A file of the
    harness counts as the source Python writes back from it: v1's process
    runs it, and a comment or a layout changes nothing it runs.

    Returns:
        The command line, and a digest of the harness's files it names.

    """
    line = []
    digest = hashlib.sha256()
    for part in kept.argv:
        path = pathlib.Path(part)
        if path.is_absolute() and path.is_relative_to(_HARNESS) and path.is_file():
            relpath = path.relative_to(_HARNESS).as_posix()
            source = ast.unparse(ast.parse(path.read_text(encoding='utf-8')))
            digest.update(f'{relpath}\0{source}\0'.encode())
            line.append(f'{_OWN}/{relpath}')
        elif path.is_absolute() and path.is_relative_to(oracle.checkout):
            relpath = path.relative_to(oracle.checkout).as_posix()
            line.append(f'{_ORACLE}/{relpath}')
        else:
            line.append(part)
    return tuple(line), digest.hexdigest()


def _key(plan: Plan, merge: Merge, stamped: Stamp, *, now: str) -> dict[str, Any]:
    """Return what the cache entry of ``merge`` is keyed on.

    Beside the stamp it holds everything a pass of the stamp's side hands
    git and v1 on the merge: the commands that make the repository and the
    tree the merge starts from, the driver's line, the merge's command and
    variables, and what each wiki's commands are handed at the merge's own
    path. Each is the value the pass itself runs with (:func:`_pass`), so
    a change to what v1 is handed moves the key, and a change to anything
    else of the harness leaves it.
    """
    slot = plan.at / merge.commit
    first, *rest = merge.parents
    env = side.environment(stamped.side, slot / _HOME, now=now)
    return {
        'holds': _HOLDS,
        **stamped.keyed,
        'platform': sys.platform,
        'now': now,
        'commit': merge.commit,
        'parents': list(merge.parents),
        'roots': list(plan.history.roots),
        'repository': [list(step) for step in _REPOSITORY],
        'checkout': [list(step) for step in _checkout(first)],
        'driver': [list(step) for step in _registered(stamped.launch)],
        'merge': {'argv': _merge_command(rest), 'env': _merge_env(env, now=now)},
        'wikis': [
            _handed(stamped.side, slot, root, now=now) for root in plan.history.roots
        ],
    }


def _input_key(
    plan: Plan,
    root: str,
    digest: str,
    stamped: Stamp,
    *,
    now: str,
) -> dict[str, Any]:
    """Return what the cache entry of the input ``digest`` of a wiki is keyed on.

    The digest stands for the tree and the git state the wiki's commands
    read (:func:`_input`), and names the path they run at; the rest is the
    stamp, the config of the repository their git commands read, and what
    the commands are handed there.
    """
    return {
        'holds': _HOLDS,
        **stamped.keyed,
        'platform': sys.platform,
        'now': now,
        'input': digest,
        'repository': [list(step) for step in _REPOSITORY],
        'driver': [list(step) for step in _registered(stamped.launch)],
        **_handed(stamped.side, plan.at / digest, root, now=now),
    }


def _handed(kept: Side, slot: pathlib.Path, root: str, *, now: str) -> dict[str, Any]:
    """Return what the commands of the wiki at ``root`` are handed in ``slot``.

    Returns:
        The arguments of each command after the side's command line, the
        folder they run in, their variables, and the files of their home.

    """
    wiki = slot / _TREE / root
    return {
        'root': root,
        'commands': [_command(case, wiki) for case in _stage(root).cases],
        'cwd': f'{slot / _CWD}',
        'env': side.environment(kept, slot / _HOME, now=now),
        'home': {
            name: hashlib.sha256(data).hexdigest() for name, data in _HOME_FILES.items()
        },
    }


def _entry_path(store: pathlib.Path, key: Mapping[str, Any]) -> pathlib.Path:
    """Return the file of the cache entry keyed on ``key``."""
    text = json.dumps(key, sort_keys=True)
    name = hashlib.sha256(text.encode('utf-8')).hexdigest()
    return store / name[:2] / name


def _load(store: pathlib.Path, key: Mapping[str, Any]) -> Optional[dict[str, Any]]:
    """Return the cache entry keyed on ``key``, or ``None``."""
    path = _entry_path(store, key)
    if not path.is_file():
        return None
    # NOTE: an entry is the harness's own: `_write` wrote it, into a folder
    #   the run names, and it holds values of the built-in types alone
    entry = pickle.loads(zlib.decompress(path.read_bytes()))  # noqa: S301
    if entry['key'] != key:
        return None
    return entry


def _write(store: pathlib.Path, entry: Mapping[str, Any]) -> None:
    """Write a cache entry, whole or not at all."""
    path = _entry_path(store, entry['key'])
    _replace(path, zlib.compress(pickle.dumps(dict(entry))))


def _load_merge(
    store: pathlib.Path,
    plan: Plan,
    merge: Merge,
    stamped: Stamp,
    *,
    now: str,
) -> Optional[dict[str, Any]]:
    """Return the cache entry of ``merge`` with the cases of every wiki, or ``None``.

    A wiki that shares a replay keeps its cases in the entry of its input.
    A merge whose entry names an input the cache does not hold is not held.
    """
    entry = _load(store, _key(plan, merge, stamped, now=now))
    if entry is None:
        return None
    stages = []
    for row in entry['stages']:
        cases = row['cases']
        if cases is None:
            key = _input_key(plan, row['root'], row['input'], stamped, now=now)
            held = _load(store, key)
            if held is None:
                return None
            cases = held['cases']
        stages.append({**row, 'cases': cases})
    return {**entry, 'stages': tuple(stages)}


def _save(
    store: pathlib.Path,
    plan: Plan,
    merge: Merge,
    stamped: Stamp,
    done: _Pass,
    *,
    now: str,
) -> None:
    """Store one pass of the reference side: its merge, and each input it replayed.

    The entry of an input the cache holds stays as it is. The entry of the
    merge is written last, so a merge the cache holds names only inputs it
    holds too.
    """
    rows = []
    for index in range(1, len(done.stages)):
        ran = done.runs[index]
        root = done.stages[index].name
        digest = done.inputs[index]
        cases: Optional[tuple] = tuple(
            _stored(record, left) for record, left in zip(ran.records, done.raws[index])
        )
        if digest is not None:
            key = _input_key(plan, root, digest, stamped, now=now)
            if not _entry_path(store, key).is_file():
                _write(store, {'key': key, 'cases': cases})
            cases = None
        row = {
            'root': root,
            'input': digest,
            'view': dataclasses.asdict(ran.view),
            'cases': cases,
        }
        rows.append(row)
    (record,) = done.runs[0].records
    (left,) = done.raws[0]
    entry = {
        'key': _key(plan, merge, stamped, now=now),
        'merge': _stored(record, left),
        'calls': done.calls,
        'digest': done.digest,
        'unmerged': done.unmerged,
        'stages': tuple(rows),
    }
    _write(store, entry)


def _stored(record: Record, left: Raw) -> dict[str, Any]:
    """Return what an entry holds of one command: what its process and its tree left."""
    return {
        'stdout': left.stdout,
        'stderr': left.stderr,
        'code': left.code,
        'identity': left.identity,
        'touched': record.touched,
        'changes': dict(record.changes),
        'view': dataclasses.asdict(record.view),
        'settings': record.settings,
    }


def _left(held: Mapping[str, Any]) -> Raw:
    """Return what the process of a command an entry holds left."""
    return Raw(
        stdout=held['stdout'],
        stderr=held['stderr'],
        code=held['code'],
        identity=held['identity'],
    )


def _record(
    held: Mapping[str, Any],
    outcome: Outcome,
    name: str,
) -> Record:
    """Return the record of a command an entry holds, read as ``outcome``."""
    return Record(
        outcome=outcome,
        touched=held['touched'],
        changes=held['changes'],
        view=View(**held['view']),
        settings=held['settings'],
        side=name,
    )


def _work(
    plan: Plan,
    index: int,
    tasks: multiprocessing.Queue[Optional[Sequence[Merge]]],
    results: multiprocessing.Queue[Replayed],
    sides: Sequence[Side],
    *,
    now: str,
    second: bool,
    store: Optional[pathlib.Path],
    stamped: Optional[Stamp],
    commands: Optional[Sequence[str]],
    whole: bool,
    whole_in: Optional[int],
    lone: Sequence[Side],
    one_in: int,
) -> None:
    """Replay runs of merges in one repository, as one worker, until none is left.

    Args:
        plan: The snapshot.
        index: The number of the worker, which names its folders.
        tasks: The runs of merges to take; ``None`` ends the worker.
        results: Where each merge goes as the worker found it.
        sides: The sides.
        now: RFC 3339 instant for ``WIKI_FREEZE_TIME``.
        second: Whether a side is a second engine.
        store: Folder of the cache, or ``None``.
        stamped: What the cache is keyed on, or ``None``.
        commands: The ported commands of a run whose later sides hold only
            those, or ``None``.
        whole: Whether every side replays every command of every merge.
        whole_in: The fixed sample whose merges are replayed whole, or
            ``None``.
        lone: The sides that replay only the merges of the fixed sample.
        one_in: That sample: one merge in this many.

    """
    logging.basicConfig(level=logging.INFO, format='%(message)s')
    folder = plan.work / _WORKER.format(index=index)
    _repository(folder / _TREE, plan)
    # the judge: the reference side's interpreter, under the variables its
    # commands get
    judge = None
    if sides[0].judge:
        asked = plan.work / _JUDGE.format(index=index)
        asked.mkdir(exist_ok=True)
        env = side.environment(sides[0], asked, now=now)
        judge = Judge(sides[0].judge, env=env)
    held: dict[str, Entry] = {}
    while (merges := tasks.get()) is not None:
        for merge in merges:
            slot = plan.at / merge.commit
            slot.parent.mkdir(parents=True, exist_ok=True)
            folder.rename(slot)
            taking = sides
            if sample([merge], one_in):
                taking = [*sides, *lone]
            entire = whole or bool(whole_in and sample([merge], whole_in))
            # NOTE: an error must not take the other merges with it: a replay
            #   runs for hours, and one checkout that fails would end it
            failed = False
            try:
                done, held = _replay(
                    plan=plan,
                    merge=merge,
                    sides=taking,
                    slot=slot,
                    held=held,
                    judge=judge,
                    now=now,
                    second=second,
                    store=store,
                    stamped=stamped,
                    commands=commands,
                    whole=entire,
                    declared=[taker.caches for taker in (*sides, *lone)],
                )
            except Exception as e:
                traceback.print_exc()
                done = Replayed(commit=merge.commit, error=f'{type(e).__name__}: {e}')
                failed = True
            finally:
                slot.rename(folder)
            # a pass that was cut short may leave a lock or half a merge behind
            if failed:
                shutil.rmtree(folder)
                _repository(folder / _TREE, plan)
                held = {}
            _log(plan, done)
            results.put(done)
    shutil.rmtree(folder)


def _log(plan: Plan, done: Replayed) -> None:
    """Log how one merge ended."""
    label = plan.history.label
    commit = done.commit[:12]
    if done.error is not None:
        logger.info(f'{label} {commit}: error: {done.error}')
        return
    report = done.report
    count = len(done.differences)
    s = 's' if count != 1 else ''
    seconds = sum(report['seconds'].values())
    cpu = sum(report['cpu'].values())
    message = (
        f'{label} {commit}: {count} difference{s}, {report["driver_calls"]} driver'
        f' calls, {report["unmerged"]} unmerged, {seconds:.1f} s, {cpu:.1f} s of'
        f' the sides'
    )
    logger.info(message)


def _repository(tree: pathlib.Path, plan: Plan) -> None:
    """Make the repository a worker replays merges in.

    It borrows the snapshot's objects and holds nothing else of the
    checkout: no hook, no filter, no local config and no linked worktree,
    each of which a copy of the checkout's own repository would run or
    read. Git packs nothing here behind a worker's back.
    """
    tree.mkdir(parents=True)
    env = _plain()
    made, *rest = _REPOSITORY
    snapshot._git(list(made), cwd=tree, env=env)
    alternates = tree / '.git' / 'objects' / 'info' / 'alternates'
    alternates.write_text(f'{plan.objects}\n', encoding='utf-8')
    for step in rest:
        snapshot._git(list(step), cwd=tree, env=env)


def _replay(
    plan: Plan,
    merge: Merge,
    sides: Sequence[Side],
    *,
    slot: pathlib.Path,
    held: dict[str, Entry],
    judge: Optional[Judge],
    now: str,
    second: bool,
    store: Optional[pathlib.Path],
    stamped: Optional[Stamp],
    commands: Optional[Sequence[str]],
    whole: bool,
    declared: Sequence[Names],
) -> tuple[Replayed, dict[str, Entry]]:
    """Replay one merge on every side, compare the sides, and use the cache.

    Returns:
        The merge as the run found it, and the manifest the slot ended
        with, for the next merge of the worker.

    """
    # read the reference side's part from the cache: with a second engine it
    # stands for that side, and a merge replayed whole is held against it
    entry = None
    if (store is not None) and (stamped is not None) and (second or whole):
        entry = _load_merge(store, plan, merge, stamped, now=now)
    stands = (entry is not None) and second
    reference, *others = sides
    passes = {}
    # whether git calls the driver on a merge does not hang on which driver
    # is registered, so the count of the reference side, or of its entry,
    # stands for a side that leaves no identity record to count by
    counted = entry['calls'] if stands else None
    for item in others if stands else sides:
        routed = None if item is reference else commands
        # a pass of v1 takes a wiki's commands from the cache too, where the
        # cache holds the wiki's input and the merge is not replayed whole
        kept = None
        if (store is not None) and (stamped is not None) and not whole:
            if (item is reference) or not second:
                kept = (store, stamped)
        passes[item.name], held = _pass(
            plan=plan,
            merge=merge,
            item=item,
            slot=slot,
            held=held,
            now=now,
            reference=reference,
            commands=routed,
            declared=declared,
            whole=whole,
            kept=kept,
            counted=counted,
        )
        if item is reference:
            counted = passes[item.name].calls
    # stand the cached pass beside the others, on the trees they started from
    names = [item.name for item in sides]
    if (entry is not None) and (stamped is not None) and second:
        first = passes[others[0].name]
        baseline = first.runs[0].baseline
        restored = _restored(plan, merge, entry, stamped.side, reference.name, baseline)
        passes[reference.name] = restored
    done = [passes[name] for name in names]
    differences, excused, stages = _compare(done, judge=judge)
    if (entry is not None) and second:
        differences.extend(_moved(entry, done[1], reference.name))
    # hold what the cache held of the merge against the replay of v1: the
    # two are one side at two moments, and nothing is registered between them
    if (entry is not None) and (stamped is not None) and not second:
        baseline = done[0].runs[0].baseline
        stood = _restored(plan, merge, entry, stamped.side, _CACHED, baseline)
        found, _, beside = _compare([done[0], stood], judge=None, registered=False)
        found = [item for item in found if item.run == _CACHED]
        differences.extend(found)
        differences.extend(_moved(entry, done[0], _CACHED))
        _join(stages, beside, found)
    # a merge the cache does not hold may share an input it holds, whose entry
    # is held against v1's replay as well: a store would keep that entry
    if (entry is None) and whole and (store is not None) and (stamped is not None):
        first = done[0]
        roots = [stage.name for stage in first.stages[1:]]
        for stage, ran, digest in zip(first.stages, first.runs, first.inputs):
            if digest is None:
                continue
            key = _input_key(plan, stage.name, digest, stamped, now=now)
            recorded = _load(store, key)
            if recorded is None:
                continue
            stood = _input_run(
                plan=plan,
                recorded=recorded,
                kept=stamped.side,
                ran=ran,
                root=stage.name,
                digest=digest,
                roots=roots,
            )
            folder = f'{_TREE}/{stage.name}/{CACHE}'
            found = compare.stage(stage, [ran, stood], folder=folder)
            found = [item for item in found if item.run == _CACHED]
            differences.extend(found)
            _join(stages, [(stage, [stood])], found)
    streams = {}
    for stage, runs in stages:
        streams.update(runner._differing_streams(stage, runs))
    report = _report(merge, done, stages, differences, excused, commands=commands)
    # store what the reference side did, once nothing stands against it
    clean = not (second or differences or excused)
    if clean and (entry is None) and (store is not None) and (stamped is not None):
        _save(store, plan, merge, stamped, done[0], now=now)
    replayed = Replayed(
        commit=merge.commit,
        differences=tuple(differences),
        excused=tuple(excused),
        report=report,
        streams=streams,
        cached=stands,
    )
    return replayed, held


def _pass(
    plan: Plan,
    merge: Merge,
    item: Side,
    slot: pathlib.Path,
    held: dict[str, Entry],
    *,
    now: str,
    reference: Side,
    commands: Optional[Sequence[str]] = None,
    declared: Sequence[Names] = (),
    whole: bool = False,
    kept: Optional[tuple[pathlib.Path, Stamp]] = None,
    counted: Optional[int] = None,
) -> tuple[_Pass, dict[str, Entry]]:
    """Replay one merge on one side.

    Args:
        plan: The snapshot.
        merge: The merge.
        item: The side.
        slot: The folder the merge runs in; its tree is the repository.
        held: The manifest the slot ended the last pass with.
        now: RFC 3339 instant for ``WIKI_FREEZE_TIME``.
        reference: The side that does what ``item`` does not hold.
        commands: The ported commands, where ``item`` holds only those:
            its driver makes the merge if an entry takes the driver's
            command, and it runs the commands of a wiki that an entry
            takes. ``None`` hands it the whole pass.
        declared: The names of the cache files of every side. A wiki of
            the pass keeps its caches under the names of ``item``, and a
            command of ``reference`` is lent them.
        whole: Whether the commands of every wiki run here, whatever
            replay of the same input the run holds.
        kept: The folder of the cache and what it is keyed on, where the
            pass may take a wiki's commands from the entry of its input.
        counted: How often git called the driver on the merge, as the
            reference side counted it, for a side whose own calls cannot
            be counted; ``None`` where no side counted them.

    Returns:
        The pass, and the manifest the slot ended with.

    Raises:
        RuntimeError: If git cannot check out the first parent.

    """
    started = time.monotonic()
    tree = slot / _TREE
    plain = _plain()
    # check out the first parent, and nothing else
    first, *rest = merge.parents
    for step in _checkout(first):
        snapshot._git(list(step), cwd=tree, env=plain)
    _reset(slot)
    # register the merge driver of the side that holds it, as an engine
    # registers its own
    merger = _taker(item, reference, commands, [DRIVER])
    for step in _registered(merger.argv):
        snapshot._git(list(step), cwd=tree, env=plain)
    skip = frozenset({f'{_TREE}/.git'})
    before = manifest.scan(slot, skip=skip, previous=held)
    state: dict[str, Optional[tuple]] = {
        relpath: entry.content for relpath, entry in before.items()
    }
    # merge the other parents: git commits a merge that ends clean
    spent = _spent()
    env = side.environment(merger, slot / _HOME, now=now)
    left, calls = _merge(merger, rest, tree=tree, env=env, now=now)
    cpu = _spent() - spent
    listing = snapshot._git(['ls-files', '-u', '-z'], cwd=tree, env=plain)
    unmerged = tuple(row for row in listing.split('\0') if row)
    after = manifest.scan(slot, skip=skip, previous=before)
    none = cache.view(slot / _CWD, {})
    outcome = Outcome(
        stdout=left.stdout,
        stderr=left.stderr,
        code=left.code,
        identity=left.identity,
    )
    record = Record(
        outcome=outcome,
        touched=tuple(manifest.touched(before, after)),
        changes=manifest.changes(before, after),
        view=none,
        side=merger.name,
    )
    stages = [_merging()]
    digest = _digest(state)
    baseline = _live(state)
    state.update(record.changes)
    roots = [
        root for root in plan.history.roots if (tree / root / WIKI_SETTINGS).is_file()
    ]
    merged = Run(
        name=item.name,
        baseline=baseline,
        view=none,
        records=(record,),
        final=_live(state),
        names=item.caches,
    )
    runs = [merged]
    raws: list[tuple[Raw, ...]] = [(left,)]
    inputs: list[Optional[str]] = [None]
    shared = [False]
    earlier: list[Optional[Run]] = [None]
    # a merge that git made alone, each of its wikis apart from the others,
    # shares the replays of its wikis; one that reached the driver or was
    # left with a conflict runs every command at its own path
    driven = calls if calls is not None else counted
    alone = (driven == 0) and (not unmerged) and (left.code == 0) and _apart(roots)
    # run the commands on each wiki the merged tree declares: git checked the
    # tree out with no cache, so a side has none to be handed
    for root in roots:
        # each wiki starts from the home and the neutral folder of a new pass
        _reset(slot)
        old, new, after = runner._rescan(slot, after, (_HOME, _CWD))
        state.update(manifest.changes(old, new))
        named = _input(slot, root, after) if alone else None
        ran = _wiki(
            plan=plan,
            slot=slot,
            root=root,
            item=item,
            entries=after,
            state=state,
            roots=roots,
            now=now,
            reference=reference,
            commands=commands,
            declared=declared,
            digest=named,
            whole=whole,
            kept=kept,
        )
        after = ran.entries
        cpu += ran.cpu
        stages.append(_stage(root))
        runs.append(ran.run)
        raws.append(ran.raws)
        inputs.append(named)
        shared.append(ran.shared)
        earlier.append(ran.earlier)
    # scan the whole slot once more: a command writes in its own wiki only
    final = manifest.scan(slot, skip=skip, previous=after)
    stray = sorted({*manifest.touched(after, final), *manifest.changes(after, final)})
    done = _Pass(
        runs=tuple(runs),
        stages=tuple(stages),
        digest=digest,
        unmerged=unmerged,
        calls=calls,
        stray=tuple(stray),
        seconds=round(time.monotonic() - started, 1),
        cpu=round(cpu, 1),
        raws=tuple(raws),
        inputs=tuple(inputs),
        shared=tuple(shared),
        earlier=tuple(earlier),
    )
    return done, final


def _wiki(
    plan: Plan,
    slot: pathlib.Path,
    root: str,
    item: Side,
    *,
    entries: dict[str, Entry],
    state: dict[str, Optional[tuple]],
    roots: Sequence[str],
    now: str,
    reference: Side,
    commands: Optional[Sequence[str]],
    declared: Sequence[Names],
    digest: Optional[str],
    whole: bool,
    kept: Optional[tuple[pathlib.Path, Stamp]],
) -> _Wiki:
    """Run the commands of the wiki at ``root`` on one side, or take them from a replay.

    A wiki with an input digest runs at the path the digest names,
    ``<at>/<digest>``: the worker moves its slot there for the commands and
    back. So every replay of one input is handed the same arguments, folder
    and variables, and the first one stands for the others. A worker that
    finds another at that path waits for it, and then takes what it left.
    A wiki without a digest runs where its merge ran.

    Args:
        plan: The snapshot.
        slot: The folder the merge ran in.
        root: The wiki root, relative to the tree.
        item: The side.
        entries: The manifest of the slot as the wiki's commands find it.
        state: The manifest content of the slot, which takes the changes of
            the commands, whether they ran here or not.
        roots: The wiki roots the merged tree declares.
        now: RFC 3339 instant for ``WIKI_FREEZE_TIME``.
        reference: The side that runs what ``item`` does not hold.
        commands: The ported commands, where ``item`` holds only those.
        declared: The names of the cache files of every side.
        digest: The digest of the wiki's input, or ``None`` for a wiki
            that shares no replay.
        whole: Whether the commands run here whatever replay the run holds.
        kept: The folder of the cache and what it is keyed on, where the
            cache may answer for the commands.

    Returns:
        The wiki's run, with the manifest the slot ended with.

    Raises:
        RuntimeError: If the path of the input stays taken for longer than
            its commands may run.

    """
    stage = _stage(root)
    prefix = f'{_TREE}/{root}/'
    others = cache.foreign(item.caches, declared)
    baseline = _held(state, roots, root)
    view = cache.view(
        wiki=slot / _TREE / root,
        entries=_below(entries, prefix),
        names=item.caches,
        others=others,
    )

    def stood(records: Sequence[Record], name: str) -> Run:
        """Return the run that ``records`` make of the tree the wiki started from."""
        ended = dict(state)
        for record in records:
            ended.update(record.changes)
        return Run(
            name=name,
            baseline=baseline,
            view=view,
            records=tuple(records),
            final=_held(ended, roots, root),
            names=item.caches,
        )

    # take the path the input names, unless a replay of the input is held
    place = slot
    found = None
    if digest is not None:
        place = plan.at / digest
        waited = 0.0
        while True:
            found = _recalled(plan, item, root, digest, now=now, kept=kept)
            if (found is not None) and not whole:
                break
            try:
                slot.rename(place)
            except OSError as e:
                # another worker stands there, replaying the same input
                if e.errno not in (errno.ENOTEMPTY, errno.EEXIST):
                    raise
                if waited > len(stage.cases) * side.TIMEOUT:
                    message = f'The path of input {digest} stayed taken: {place}.'
                    raise RuntimeError(message) from e
                time.sleep(_TURN)
                waited += _TURN
                continue
            break
    if (found is not None) and not whole:
        records, raws = found
        ran = stood(records, item.name)
        for record in records:
            state.update(record.changes)
        return _Wiki(
            run=ran,
            raws=raws,
            entries=entries,
            cpu=0.0,
            shared=True,
            earlier=None,
        )
    try:
        records, raws, entries, cpu = _commands(
            place=place,
            root=root,
            item=item,
            entries=entries,
            view=view,
            now=now,
            reference=reference,
            commands=commands,
            others=others,
        )
    finally:
        if place != slot:
            place.rename(slot)
    # keep the first replay of an input for the merges that share it, and
    # stand it beside a later one
    earlier = None
    if found is not None:
        earlier = stood(found[0], f'{item.name} {_EARLIER}')
    elif digest is not None:
        _remember(plan, item.name, digest, records, raws)
    ran = stood(records, item.name)
    for record in records:
        state.update(record.changes)
    return _Wiki(
        run=ran,
        raws=raws,
        entries=entries,
        cpu=cpu,
        shared=False,
        earlier=earlier,
    )


def _commands(
    place: pathlib.Path,
    root: str,
    item: Side,
    *,
    entries: dict[str, Entry],
    view: View,
    now: str,
    reference: Side,
    commands: Optional[Sequence[str]],
    others: frozenset[str],
) -> tuple[tuple[Record, ...], tuple[Raw, ...], dict[str, Entry], float]:
    """Run the commands of the wiki at ``root`` in the slot at ``place``.

    Returns:
        The record of each command, what its process left, the manifest
        the slot ended with, and the processor seconds the commands took.

    """
    tree = place / _TREE
    prefix = f'{_TREE}/{root}/'
    envs = {
        taker.name: side.environment(taker, place / _HOME, now=now)
        for taker in (reference, item)
    }
    records = []
    raws = []
    cpu = 0.0
    for case in _stage(root).cases:
        settings = (tree / root / WIKI_SETTINGS).read_bytes()
        taker = _taker(item, reference, commands, case.args)
        spent = _spent()
        with cache.lent(tree / root, item.caches, taker.caches):
            left = side.raw(
                side=taker,
                args=_command(case, tree / root),
                cwd=place / _CWD,
                env=envs[taker.name],
            )
        cpu += _spent() - spent
        # scan where the command may write: its wiki, the home and
        # the neutral folder
        parts = (f'{_TREE}/{root}', _HOME, _CWD)
        old, new, entries = runner._rescan(place, entries, parts)
        touched = manifest.touched(old, new)
        changes = manifest.changes(old, new)
        if touched or changes:
            view = cache.view(
                wiki=tree / root,
                entries=_below(entries, prefix),
                names=item.caches,
                others=others,
                previous=view,
            )
        ran = Record(
            outcome=side.outcome(taker, left, roots=[tree / root]),
            touched=tuple(touched),
            changes=changes,
            view=view,
            settings=settings,
            side=taker.name,
        )
        records.append(ran)
        raws.append(left)
    return tuple(records), tuple(raws), entries, cpu


def _recalled(
    plan: Plan,
    item: Side,
    root: str,
    digest: str,
    *,
    now: str,
    kept: Optional[tuple[pathlib.Path, Stamp]],
) -> Optional[tuple[tuple[Record, ...], tuple[Raw, ...]]]:
    """Return the replay of the input ``digest`` that the run or the cache holds.

    The run's own replay on the side comes first. With ``kept`` the cache
    answers where the run holds none: the entry of the input, read as the
    commands of ``item``.

    Returns:
        The record of each command and what its process left, or ``None``.

    """
    path = _replay_path(plan, item.name, digest)
    if path.is_file():
        # NOTE: the file is the run's own: `_remember` wrote it into the
        #   run's work folder
        return pickle.loads(path.read_bytes())  # noqa: S301
    if kept is None:
        return None
    store, stamped = kept
    entry = _load(store, _input_key(plan, root, digest, stamped, now=now))
    if entry is None:
        return None
    wiki = plan.at / digest / _TREE / root
    raws = tuple(_left(case) for case in entry['cases'])
    records = tuple(
        _record(case, side.outcome(item, left, roots=[wiki]), item.name)
        for case, left in zip(entry['cases'], raws)
    )
    return records, raws


def _remember(
    plan: Plan,
    name: str,
    digest: str,
    records: Sequence[Record],
    raws: Sequence[Raw],
) -> None:
    """Keep a side's replay of the input ``digest`` for the run, whole or not at all."""
    path = _replay_path(plan, name, digest)
    _replace(path, pickle.dumps((tuple(records), tuple(raws))))


def _replace(path: pathlib.Path, data: bytes) -> None:
    """Write ``data`` to ``path``, whole or not at all.

    Another worker, or another run on the same cache, may read the file
    while it is written: a file written in place would be read half made.
    So the data goes to a temporary file in the same folder, which then
    takes the file's name, and a write that fails leaves no temporary file.
    """
    path.parent.mkdir(parents=True, exist_ok=True)
    handle, temporary = tempfile.mkstemp(dir=path.parent)
    try:
        with os.fdopen(handle, 'wb') as stream:
            stream.write(data)
        os.replace(temporary, path)
    finally:
        if os.path.lexists(temporary):
            os.unlink(temporary)


def _replay_path(plan: Plan, name: str, digest: str) -> pathlib.Path:
    """Return the file of the run that keeps the replay of ``digest`` on side ``name``."""
    text = json.dumps([name, digest])
    return plan.work / _REPLAYS / hashlib.sha256(text.encode('utf-8')).hexdigest()


def _input(
    slot: pathlib.Path,
    root: str,
    entries: Mapping[str, Entry],
) -> Optional[str]:
    """Return a digest of all that a command on the wiki at ``root`` reads of a merge.

    Two merges that hand a wiki the same digest hand its commands the same
    input, whatever else their trees and their histories hold. The digest
    covers what ``update`` reads on a tree git merged alone, in v1 and in
    an engine that follows it:

    - the wiki's own path in the tree, and every path below it: kind, mode,
      size, content and link target, as a manifest holds them;
    - in each folder above the wiki, up to the top of the tree: the entries
      a command reads there (:data:`_ABOVE`), with everything below the
      folder that would declare a wiki. Git reads the ``.gitignore`` and
      ``.gitattributes`` of those folders, its ``.gitmodules`` and a
      ``.git`` that marks a repository, and a command looks for the index
      and the settings marker of a folder above its root. A name is matched
      in any case, as a file system that ignores case finds it;
    - what git holds of the wiki: the tree ``HEAD`` names at its path, and
      the index entries below it. The commands ask git for the paths it
      ignores, the files that differ from ``HEAD`` and the text ``HEAD``
      holds of them, each below the wiki alone.

    The rest of what a command reads is the same for every merge of a run:
    the repository's config and its ``info/exclude``, which the commands
    that make the repository write (:data:`_REPOSITORY`) and the key of an
    input names (:func:`_input_key`); the home and the neutral folder,
    which are new for each wiki; and the path, the arguments and the
    variables, which the digest names.
    File times are no part of it, as they are none of a cache entry.

    Returns:
        The digest, or ``None`` for a wiki that shares no replay: one
        reached through a symbolic link, one that holds a link or a path
        that is neither file nor folder among what the digest reads, and
        one that a link elsewhere in the tree leads into, since a link is
        read through to a path the digest does not hold.

    """
    place = posixpath.normpath(posixpath.join(_TREE, root))
    real = os.path.realpath(slot / place)
    if real != os.path.join(os.path.realpath(slot), *place.split('/')):
        return None
    # paths are matched case-folded: a file system that ignores case reads
    # a name in any case, and on one that does not the digest reads more
    folded = place.casefold()
    folders = set()
    folder = folded
    while folder != _TREE:
        folder = posixpath.dirname(folder)
        folders.add(folder)
    marked = tuple(f'{folder}/{_MARKER}/' for folder in folders)
    below = f'{folded}/'
    rows = []
    for relpath, entry in entries.items():
        matched = relpath.casefold()
        read = (matched == folded) or matched.startswith(below)
        if not read:
            above, _, name = matched.rpartition('/')
            beside = (above in folders) and (name in _ABOVE)
            read = beside or matched.startswith(marked)
        if read:
            if entry.kind not in ('file', 'dir'):
                return None
            rows.append(f'{relpath}\0{entry.content!r}\0')
        elif entry.kind == 'link':
            target = os.path.realpath(slot / relpath)
            if (target == real) or target.startswith(f'{real}{os.sep}'):
                return None
    # what git holds of the wiki, read with no lock and no write
    tree = slot / _TREE
    within = posixpath.relpath(place, _TREE)
    named = 'HEAD^{tree}' if within == '.' else f'HEAD:{within}'
    head = _asked(tree, ['rev-parse', '--verify', '--quiet', named], codes=(0, 1))
    listing = ['--no-optional-locks', '--literal-pathspecs', 'ls-files', '-s', '-z']
    index = _asked(tree, [*listing, '--', within])
    digest = hashlib.sha256()
    digest.update(f'{place}\0'.encode('utf-8', 'surrogateescape'))
    for row in sorted(rows):
        digest.update(row.encode('utf-8', 'surrogateescape'))
    digest.update(head)
    digest.update(hashlib.sha256(index).digest())
    return digest.hexdigest()


def _asked(
    tree: pathlib.Path,
    cmd: Sequence[str],
    *,
    codes: Sequence[int] = (0,),
) -> bytes:
    """Return what a git command of the harness's own prints in ``tree``, as bytes.

    A path of a tree is bytes in any encoding, which a listing read as text
    would refuse.

    Raises:
        RuntimeError: If git exits with a code that is none of ``codes``.

    """
    result = subprocess.run(
        ['git', '-C', f'{tree}', *cmd],
        env=_plain(),
        capture_output=True,
    )
    if result.returncode not in codes:
        cmd_string = ' '.join(cmd)
        code = result.returncode
        raise RuntimeError(f'git {cmd_string} failed (exit {code}): {result.stderr!r}')
    return result.stdout


def _apart(roots: Sequence[str]) -> bool:
    """Return whether no wiki of ``roots`` lies inside another.

    A command writes below its own wiki alone, so where the wikis lie apart
    none changes what another one reads, whether its commands ran in the
    tree or were taken from a replay.
    """
    places = [posixpath.normpath(posixpath.join(_TREE, root)) for root in roots]
    inside = [
        other for place in places for other in places if other.startswith(f'{place}/')
    ]
    return not inside


def _reset(slot: pathlib.Path) -> None:
    """Make the home and the neutral folder of ``slot`` anew."""
    for folder in (_HOME, _CWD):
        if (slot / folder).exists():
            shutil.rmtree(slot / folder)
        (slot / folder).mkdir()
    for name, data in _HOME_FILES.items():
        (slot / _HOME / name).write_bytes(data)


def _checkout(first: str) -> tuple[tuple[str, ...], ...]:
    """Return the git commands that leave the tree at the commit ``first`` alone."""
    return (
        ('checkout', '-q', '-f', '--detach', first),
        ('clean', '-ffdxq'),
    )


def _registered(argv: Sequence[str]) -> tuple[tuple[str, ...], ...]:
    """Return the git commands that register the merge driver of a side.

    Args:
        argv: The side's command line, which the driver's line opens with.

    """
    driver = ' '.join(shlex.quote(part) for part in argv)
    return (
        ('config', 'merge.wiki.name', _DRIVER_NAME),
        ('config', 'merge.wiki.driver', f'{driver} {_DRIVER_ARGS}'),
    )


def _taker(
    item: Side,
    reference: Side,
    commands: Optional[Sequence[str]],
    args: Sequence[str],
) -> Side:
    """Return the side that runs a command of the pass of ``item``.

    It is the reference side for a command no entry of ``commands`` takes,
    where ``item`` holds only those.
    """
    if (commands is not None) and (ported.takes(commands, args) is None):
        return reference
    return item


def _merge_command(parents: Sequence[str]) -> list[str]:
    """Return the git command that merges ``parents`` into ``HEAD``."""
    return [
        'merge',
        '--no-ff',
        '--no-edit',
        '--no-stat',
        '--allow-unrelated-histories',
        *parents,
    ]


def _merge_env(env: Mapping[str, str], *, now: str) -> dict[str, str]:
    """Return the variables of a merge under the side's variables ``env``.

    A clean merge is committed at the run's instant, by a fixed identity.
    """
    instant = dt.datetime.fromisoformat(now).timestamp()
    date = f'@{int(instant)} +0000'
    return {
        **env,
        **_IDENTITY,
        'GIT_AUTHOR_DATE': date,
        'GIT_COMMITTER_DATE': date,
        'GIT_MERGE_AUTOEDIT': 'no',
    }


def _merge(
    item: Side,
    parents: Sequence[str],
    *,
    tree: pathlib.Path,
    env: Mapping[str, str],
    now: str,
) -> tuple[Raw, Optional[int]]:
    """Merge ``parents`` into the tree's ``HEAD`` with the side's driver.

    Returns:
        What git printed and returned, and how often it called the driver:
        each call leaves the side's identity record. ``None`` for a side
        that leaves none.

    """
    env = _merge_env(env, now=now)
    calls = None
    identity = True
    with tempfile.TemporaryDirectory() as folder:
        trace = pathlib.Path(folder) / 'trace'
        if item.identity:
            env[TRACE] = f'{trace}'
        result = subprocess.run(
            ['git', *_merge_command(parents)],
            cwd=tree,
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=side.TIMEOUT,
        )
        # every call of the driver is the engine the side names
        if item.identity:
            lines = trace.read_bytes().splitlines() if trace.is_file() else []
            calls = len(lines)
            identity = all(_identified(line, item.identity) for line in lines)
    left = Raw(
        stdout=result.stdout,
        stderr=result.stderr,
        code=result.returncode,
        identity=identity,
    )
    return left, calls


def _identified(line: bytes, expected: Mapping[str, str]) -> bool:
    """Return whether ``line`` of a trace file is the identity record ``expected``."""
    try:
        record = json.loads(line)
    except ValueError:
        return False
    return record == dict(expected)


def _merging() -> Stage:
    """Return the stage of the merge itself."""
    case = Case(name=MERGE, args=(DRIVER,), codes=_MERGED, writes=True)
    return Stage(name=MERGE, cases=(case,))


def _stage(root: str) -> Stage:
    """Return the stage of the wiki at ``root`` on a merged tree."""
    cases = (
        Case(
            name='update --check --full',
            args=('update', '--check', '--full'),
            codes=_CHECKED,
        ),
        Case(
            name='update --full',
            args=('update', '--full'),
            codes=_UPDATED,
            writes=True,
        ),
        Case(name='update --check', args=('update', '--check'), codes=_CHECKED),
    )
    return Stage(name=root, cases=cases, base=MERGE)


def _command(case: Case, wiki: pathlib.Path) -> list[str]:
    """Return the arguments of ``case`` on the wiki at ``wiki``."""
    return [*case.args, '--path', f'{wiki}']


def _below(entries: Mapping[str, Entry], prefix: str) -> dict[str, Entry]:
    """Return the entries below ``prefix``, keyed by path relative to it."""
    return {
        relpath[len(prefix) :]: entry
        for relpath, entry in entries.items()
        if relpath.startswith(prefix)
    }


def _live(state: Mapping[str, Optional[tuple]]) -> dict[str, tuple]:
    """Return the manifest content of the paths ``state`` still holds."""
    return {
        relpath: content for relpath, content in state.items() if content is not None
    }


def _held(
    state: Mapping[str, Optional[tuple]],
    roots: Sequence[str],
    root: str,
) -> dict[str, tuple]:
    """Return the tree the stage of the wiki at ``root`` is compared on.

    The caches of the other wikis are left out: each side wrote them at its
    own moment, and they are compared by the cache rule in the stage of
    the wiki they belong to.
    """
    others = tuple(f'{_TREE}/{other}/{CACHE}/' for other in roots if other != root)
    return {
        relpath: content
        for relpath, content in state.items()
        if (content is not None) and not relpath.startswith(others)
    }


def _spent() -> float:
    """Return the processor seconds the processes this one waited for have taken."""
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    return usage.ru_utime + usage.ru_stime


def _digest(state: Mapping[str, Optional[tuple]]) -> str:
    """Return a digest of the manifest content of a whole tree."""
    digest = hashlib.sha256()
    for relpath in sorted(state):
        content = state[relpath]
        if content is not None:
            row = f'{relpath}\0{content!r}\0'
            digest.update(row.encode('utf-8', 'surrogateescape'))
    return digest.hexdigest()


def _compare(
    passes: Sequence[_Pass],
    *,
    judge: Optional[Judge],
    registered: bool = True,
) -> tuple[list[Difference], list[Excused], list[tuple[Stage, list[Run]]]]:
    """Compare the first pass of a merge against each of the others.

    Args:
        passes: The passes.
        judge: The judge the classifiers ask, or ``None``.
        registered: Whether the registry is asked about a wiki's commands.
            Two passes of one side have nothing registered between them.

    Returns:
        The differences no registry entry explains, the commands one
        does, and each stage of the first pass with its runs.

    """
    first, *others = passes
    differences = []
    excused = []
    stages = []
    for index, stage in enumerate(first.stages):
        # a later pass ran the stage only if its merged tree declares the wiki
        runs = [first.runs[index]]
        for other in others:
            names = [item.name for item in other.stages]
            if stage.name in names:
                runs.append(other.runs[names.index(stage.name)])
            else:
                differences.append(_undeclared(stage, other))
        folder = ''
        if stage.name != MERGE:
            folder = f'{_TREE}/{stage.name}/{CACHE}'
        found = compare.stage(stage, runs, folder=folder)
        # no entry of the registry speaks of a merge
        explained: list[Excused] = []
        if registered and (stage.name != MERGE):
            found, explained = classify.apply(stage, runs, found, judge=judge)
        differences.extend(found)
        excused.extend(explained)
        stages.append((stage, runs))
    # a wiki only a later pass's merged tree declares
    held = {stage.name for stage in first.stages}
    for other in others:
        for stage in other.stages:
            if stage.name not in held:
                differences.append(_undeclared(stage, other))
    # the index entries a merge left unmerged, and what a pass broke alone
    for other in others:
        name = other.runs[0].name
        for row in sorted(set(first.unmerged) ^ set(other.unmerged)):
            _, _, relpath = row.partition('\t')
            detail = f'{_TREE}/{relpath}'
            differences.append(Difference(MERGE, name, MERGE, 'unmerged', detail))
    for done in passes:
        last = done.stages[-1].name
        name = done.runs[0].name
        for relpath in done.stray:
            differences.append(Difference(last, name, END, 'tree', relpath))
    # a replay of an input the run had replayed before is that replay again:
    # the earlier one stands beside it as a run of its own
    for done in passes:
        for stage, ran, earlier in zip(done.stages, done.runs, done.earlier):
            if earlier is None:
                continue
            folder = f'{_TREE}/{stage.name}/{CACHE}'
            found = compare.stage(stage, [ran, earlier], folder=folder)
            found = [item for item in found if item.run == earlier.name]
            differences.extend(found)
            _join(stages, [(stage, [earlier])], found)
    return differences, excused, stages


def _join(
    stages: Sequence[tuple[Stage, list[Run]]],
    beside: Sequence[tuple[Stage, Sequence[Run]]],
    found: Sequence[Difference],
) -> None:
    """Add to ``stages`` each run of ``beside`` that a difference of ``found`` names.

    A run compared apart from the sides, such as what the cache or an
    earlier replay held, then stands in its stage's report and streams
    where it differs, so a failed proof shows what each run printed.
    """
    named = {(item.stage, item.run) for item in found}
    held = {stage.name: runs for stage, runs in stages}
    for stage, runs in beside:
        for ran in runs:
            if ((stage.name, ran.name) in named) and (stage.name in held):
                held[stage.name].append(ran)


def _undeclared(stage: Stage, done: _Pass) -> Difference:
    """Return the difference of a wiki that one pass's merged tree alone declares."""
    relpath = f'{_TREE}/{stage.name}/{WIKI_SETTINGS}'
    return Difference(stage.name, done.runs[0].name, BASELINE, 'tree', relpath)


def _restored(
    plan: Plan,
    merge: Merge,
    entry: Mapping[str, Any],
    kept: Side,
    name: str,
    baseline: Mapping[str, tuple],
) -> _Pass:
    """Return the pass a cache entry holds, on the tree ``baseline``.

    An entry holds what the reference side's processes and trees left, and
    of the tree the merge started from only the digest. So the pass stands
    on the tree a pass beside it started the merge from, and each later
    stage on what the entry's own commands made of that tree;
    :func:`_moved` reports a tree whose digest is not the entry's. What a
    process left is read here as a command of ``kept`` at the path it ran
    at, so the pass is compared as a pass of this run is.

    Args:
        plan: The snapshot.
        merge: The merge.
        entry: The entry, from :func:`_load_merge`.
        kept: The side whose pass the entry holds.
        name: The name of the pass's runs.
        baseline: The tree the merge started from; empty where only the
            records are read.

    """
    state: dict[str, Optional[tuple]] = dict(baseline)
    roots = [row['root'] for row in entry['stages']]
    # the merge is compared on the whole tree, as a live pass is
    held = entry['merge']
    left = _left(held)
    outcome = Outcome(
        stdout=left.stdout,
        stderr=left.stderr,
        code=left.code,
        identity=left.identity,
    )
    record = _record(held, outcome, name)
    before = _live(state)
    state.update(record.changes)
    merged = Run(
        name=name,
        baseline=before,
        view=record.view,
        records=(record,),
        final=_live(state),
    )
    runs = [merged]
    for row in entry['stages']:
        root = row['root']
        slot = plan.at / (row['input'] or merge.commit)
        before = _held(state, roots, root)
        records = []
        for case in row['cases']:
            outcome = side.outcome(kept, _left(case), roots=[slot / _TREE / root])
            records.append(_record(case, outcome, name))
            state.update(case['changes'])
        ran = Run(
            name=name,
            baseline=before,
            view=View(**row['view']),
            records=tuple(records),
            final=_held(state, roots, root),
        )
        runs.append(ran)
    count = len(runs)
    return _Pass(
        runs=tuple(runs),
        stages=(_merging(), *[_stage(root) for root in roots]),
        digest=entry['digest'],
        unmerged=entry['unmerged'],
        calls=entry['calls'],
        stray=(),
        seconds=0.0,
        cpu=0.0,
        raws=(),
        inputs=(None, *[row['input'] for row in entry['stages']]),
        shared=(False,) * count,
        earlier=(None,) * count,
    )


def _input_run(
    plan: Plan,
    recorded: Mapping[str, Any],
    kept: Side,
    ran: Run,
    *,
    root: str,
    digest: str,
    roots: Sequence[str],
) -> Run:
    """Return the run the entry ``recorded`` of an input holds, as the run ``cache``.

    It stands on the tree ``ran`` started from, with that run's view, and
    each command's changes are made on that tree. What a process left is
    read as a command of ``kept`` at the path of the input, as
    :func:`_recalled` reads it.

    Args:
        plan: The snapshot.
        recorded: The entry of the input.
        kept: The side whose replay the entry holds.
        ran: The run of the wiki's stage that a pass of this run made.
        root: The wiki root, relative to the tree.
        digest: The digest of the input.
        roots: The wiki roots the merged tree declares.

    """
    wiki = plan.at / digest / _TREE / root
    ended: dict[str, Optional[tuple]] = dict(ran.baseline)
    records = []
    for case in recorded['cases']:
        outcome = side.outcome(kept, _left(case), roots=[wiki])
        records.append(_record(case, outcome, _CACHED))
        ended.update(case['changes'])
    return Run(
        name=_CACHED,
        baseline=ran.baseline,
        view=ran.view,
        records=tuple(records),
        final=_held(ended, roots, root),
        names=ran.names,
    )


def _moved(entry: Mapping[str, Any], beside: _Pass, name: str) -> list[Difference]:
    """Return a difference if the merge started from another tree than the entry's.

    The tree a merge starts from is git's work: the first parent, checked
    out. Where its digest is not the one the entry holds, the entry is of
    another tree than this run's, and no path names where.
    """
    if entry['digest'] == beside.digest:
        return []
    return [Difference(MERGE, name, BASELINE, 'tree')]


def _report(
    merge: Merge,
    passes: Sequence[_Pass],
    stages: Sequence[tuple[Stage, list[Run]]],
    differences: Sequence[Difference],
    excused: Sequence[Excused],
    *,
    commands: Optional[Sequence[str]] = None,
) -> dict[str, Any]:
    """Return one merge as JSON data."""
    first, *_ = passes
    rows = []
    for index, (stage, runs) in enumerate(stages):
        found = [item for item in differences if item.stage == stage.name]
        explained = [item for item in excused if item.stage == stage.name]
        row = runner._stage_report(stage, runs, found, explained, commands=commands)
        # the input a wiki shares a replay on, and the runs that took their
        # commands from a replay of it
        if stage.name != MERGE:
            row['input'] = first.inputs[index]
            row['shared'] = [
                done.runs[0].name
                for done in passes
                for held, shared in zip(done.stages, done.shared)
                if shared and (held.name == stage.name)
            ]
        rows.append(row)
    # the wikis whose update refused the merged tree, and those one update
    # left with something to do, on the reference side
    refused = []
    unconverged = []
    for stage, run in zip(first.stages[1:], first.runs[1:]):
        _, updated, checked = (record.outcome.code for record in run.records)
        if updated == 2:
            refused.append(stage.name)
        elif checked != 0:
            unconverged.append(stage.name)
    return {
        'commit': merge.commit,
        'parents': len(merge.parents),
        'driver_calls': first.calls,
        'unmerged': len(first.unmerged),
        'refused': refused,
        'unconverged': unconverged,
        'seconds': {done.runs[0].name: done.seconds for done in passes},
        'cpu': {done.runs[0].name: done.cpu for done in passes},
        'stages': rows,
        'differences': [dataclasses.asdict(item) for item in differences],
        'excused': [dataclasses.asdict(item) for item in excused],
    }
