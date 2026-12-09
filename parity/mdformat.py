"""Functions for holding ``update`` and the Markdown formatter to a fixed point.

A wiki in a repository whose hooks run a Markdown formatter has two writers.
They settle when ``update`` reads back what the formatter made of a file and
writes it again only to stamp it. :func:`build` makes the formatter's venv,
:func:`run` runs ``update``, the formatter and ``update`` again on two trees of
a corpus and holds every run to the rules, and :func:`control` proves that the
rules report an ``update`` that undoes the formatter.
"""

from __future__ import annotations

import dataclasses
import functools
import hashlib
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import time
from collections.abc import Callable, Mapping, Sequence
from typing import Any, Optional

from . import fixtures, matrix, oracle, perturb, runner, selfcheck, snapshot
from .cache import CACHE
from .compare import Difference, Record, Run
from .fixtures import Family
from .matrix import Stage
from .runner import _SLOT, _TREE, Corpus, Plan
from .side import Side

__all__ = []

#: the committed file that pins every package of the formatter's venv
CONSTRAINTS = pathlib.Path(__file__).with_name('constraints') / 'mdformat.txt'
#: the arguments the repository's hook runs the formatter with
ARGS = ('--wrap', '80', '--number')
#: the findings of a run of a formatted tree, in the order the rules state them
FINDINGS = ('undone', 'unchecked', 'unformatted', 'overwritten', 'unsettled')
#: the writes of ``update --full`` to a file the formatter changed that the
#: result lists apart and that fail nothing; a write of a kind left out of
#: here is ``undone`` or ``overwritten``
LISTED = ('restamped', 'retitled')

# the v1 side whose interpreter the formatter's venv takes
_SIDE = 'oracle'
# the driver of the formatter, and the doctored side of the control
_DRIVER = pathlib.Path(__file__).with_name('formatter.py')
_UNWRAP = pathlib.Path(__file__).with_name('unwrap.py')
# the folders of the formatter: its venv, and what it wrote, by digest
_VENV = 'venv'
_ANSWERS = 'answers'
# the files the formatter takes, and how the folders it leaves out open
_SUFFIX = '.md'
_DOT = '.'
# the fence of a frontmatter block, and how the line a restamp writes opens
_FENCE = b'---'
_STAMP = b'updated:'
# how v1 reads a page's heading: the fences that open and close a code block,
# and the line of a heading, each on one line of the body
_CODE_OPEN = re.compile(r'^ {0,3}(`{3,}(?=[^`]*$)|~{3,})')
_CODE_CLOSE = re.compile(r'^ {0,3}(`+|~+)[ \t]*$')
_HEADING = re.compile(r'^ {0,3}# (.+)$')
# the stages of a corpus: `update` on each tree, then each side's commands on
# each tree the formatter changed
_UPDATE = 'update'
_FIXED = 'fixed'
_UNINDEXED = 'unindexed'
_UNINDEXED_FIXED = 'unindexed fixed'
# the case the doctored side of the control changes
_FULL = 'update --full'
# the control: the example wiki and one more page, whose desc makes its row in
# the root index longer than the 80 columns the formatter wraps at
_CONTROL = 'control'
_ROOT = perturb.EXAMPLE
_INDEX = '_index.md'
_LONG = f'{_ROOT}/long.md'
_LONG_TEXT = """\
---
name: long
title: Long
desc: A page whose desc runs past the eighty columns at which the formatter wraps a row.
tags: []
sources: []
created: 2026-07-16T00:31:34Z
updated: 2026-07-16T00:31:34Z
---

# Long

A page of the formatter's control.
"""
# the name of the control's doctored side, and the folder of its trial
_DOCTORED = 'doctored formatter'
_RUNS = 'runs'


@dataclasses.dataclass(frozen=True)
class Formatter:
    """The formatter of one run: its venv, and every answer it gave.

    An answer depends on a file's path and bytes alone: the formatter reads
    its settings from the folders above the file. So it is kept by both,
    and a tree of the same corpus, which every side runs at one path, that
    holds the same file again takes the answer without running the
    formatter.

    Attributes:
        folder: The folder of the venv and of the files the formatter wrote.
        known: What the formatter answered for each absolute path and digest
            it was handed: the digest of what it wrote, ``None`` where it changed
            nothing, and why it refused the file, ``None`` where it did not.

    """

    folder: pathlib.Path
    known: dict[tuple[str, str], tuple[Optional[str], Optional[str]]] = (
        dataclasses.field(default_factory=dict)
    )

    @property
    def python(self: Formatter) -> pathlib.Path:
        """Return the interpreter of the formatter's venv."""
        return self.folder / _VENV / 'bin' / 'python'

    def written(self: Formatter, digest: str) -> bytes:
        """Return what the formatter wrote, by its digest."""
        return (self.folder / _ANSWERS / digest).read_bytes()


@dataclasses.dataclass(frozen=True)
class Formatted:
    """What the formatter did to one tree.

    Attributes:
        files: How many files it took.
        changed: The digest of what it wrote, by the path of each file whose
            bytes it changed, relative to the wiki root.
        refused: Why it refused each file it left as it was, by the path.

    """

    files: int
    changed: Mapping[str, str]
    refused: Mapping[str, str]


@dataclasses.dataclass(frozen=True, order=True)
class Finding:
    """One way a run of a formatted tree breaks a rule.

    Attributes:
        kind: A name of :data:`FINDINGS`.
        stage: Name of the stage.
        run: Name of the run.
        path: The file, relative to the wiki root; empty for a finding of
            an exit code.

    """

    kind: str
    stage: str
    run: str
    path: str = ''


@dataclasses.dataclass(frozen=True)
class Trial:
    """One corpus, as a run found it.

    Attributes:
        label: Label of the corpus.
        plan: The snapshot and every tree of the run, which the caller
            discards.
        result: What the comparison of the stages found.
        findings: The runs of a formatted tree that break a rule.
        runs: What the formatter did and what each run of a formatted tree
            showed, by stage and by run, as JSON data.
        failed: Whether the sides differ or a finding stands. Between two
            builds of v1 a command the registry excuses fails too.
        seconds: How long the trial took.

    """

    label: str
    plan: Plan
    result: runner.Result
    findings: tuple[Finding, ...]
    runs: Mapping[str, Mapping[str, Any]]
    failed: bool
    seconds: float


def build(folder: pathlib.Path) -> Formatter:
    """Make the formatter's venv in the new folder ``folder``.

    The venv takes the interpreter of the oracle side, which uv fetches,
    and exactly the packages :data:`CONSTRAINTS` pins.

    Raises:
        RuntimeError: If uv fails.

    """
    python = oracle.load().builds[_SIDE].python
    folder.mkdir()
    (folder / _ANSWERS).mkdir()
    formatter = Formatter(folder=folder)
    # a uv-managed interpreter, so no Python of the host's stands in for it
    cmd = ['venv', '--quiet', '--managed-python', '--python', python]
    oracle._uv([*cmd, f'{folder / _VENV}'])
    # the pinned packages and nothing they would pull in besides
    cmd = ['pip', 'install', '--quiet', '--no-deps', '--python', f'{formatter.python}']
    oracle._uv([*cmd, '--requirements', f'{CONSTRAINTS}'])
    return formatter


def version(formatter: Formatter) -> str:
    """Return what the formatter prints as its version, with its plugins'.

    Raises:
        RuntimeError: If the formatter does not start.

    """
    cmd = [f'{formatter.python}', '-I', '-m', 'mdformat', '--version']
    result = subprocess.run(
        cmd,
        cwd=formatter.folder,
        env={},
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        error = result.stderr.strip()
        raise RuntimeError(f'formatter failed (exit {result.returncode}): {error!r}')
    return result.stdout.strip()


def apply(formatter: Formatter, checkout: pathlib.Path, *, root: str) -> Formatted:
    """Run the formatter over every Markdown file of the wiki at ``root``.

    The formatter takes every regular ``.md`` file below the wiki root,
    outside dot folders, and writes each in place.

    Args:
        formatter: The formatter, from :func:`build`.
        checkout: The clone the wiki lies in.
        root: The wiki root, relative to the checkout.

    Returns:
        What the formatter did.

    Raises:
        ValueError: If the wiki root leads out of the checkout.
        RuntimeError: If the formatter's driver fails.

    """
    wiki = checkout / root
    snapshot.confine(wiki, checkout)
    # list the files the formatter takes, each with its path and digest
    keys = {}
    for folder, folders, names in os.walk(wiki):
        folders[:] = sorted(name for name in folders if not name.startswith(_DOT))
        for name in sorted(names):
            path = os.path.join(folder, name)
            regular = os.path.isfile(path) and not os.path.islink(path)
            if name.endswith(_SUFFIX) and regular:
                relpath = os.path.relpath(path, wiki)
                keys[relpath] = (path, _digest(pathlib.Path(path).read_bytes()))
    # run the formatter on each file it has not answered, and keep what it wrote
    pending = [relpath for relpath, key in keys.items() if key not in formatter.known]
    if pending:
        refused = _drive(formatter, wiki, pending)
        for relpath in pending:
            content = (wiki / relpath).read_bytes()
            digest = _digest(content)
            written = None
            if digest != keys[relpath][1]:
                written = digest
                (formatter.folder / _ANSWERS / digest).write_bytes(content)
            formatter.known[keys[relpath]] = (written, refused.get(relpath))
    # write each answer it gave before, as it writes a file
    ran = set(pending)
    changed, reasons = {}, {}
    for relpath, key in keys.items():
        written, reason = formatter.known[key]
        if reason is not None:
            reasons[relpath] = reason
        if written is None:
            continue
        changed[relpath] = written
        if relpath not in ran:
            (wiki / relpath).write_bytes(formatter.written(written))
    return Formatted(files=len(keys), changed=changed, refused=reasons)


def stages(root: str, *, change: Callable[[pathlib.Path], None]) -> tuple[Stage, ...]:
    """Return the stages of a corpus whose wiki lies at ``root``.

    ``update`` runs on the snapshot, and ``unindexed`` on the snapshot with
    every index deleted. Each formatted stage continues from one of them:
    ``change``, the formatter, runs over each tree a side left, and every
    side then runs ``update --check --full``, ``update --full`` and
    ``update --check`` there.
    """
    update = matrix._named([matrix._case(['update'], writes=True)])
    checked = [
        matrix._case(['update', '--check', '--full']),
        matrix._case(['update', '--full'], writes=True),
        matrix._case(['update', '--check']),
    ]
    fixed = matrix._named(checked)
    return (
        Stage(name=_UPDATE, cases=update),
        Stage(name=_FIXED, cases=fixed, base=_UPDATE, cold=True, change=change),
        Stage(
            name=_UNINDEXED,
            cases=update,
            change=functools.partial(perturb.unindex, root=root),
        ),
        Stage(
            name=_UNINDEXED_FIXED,
            cases=fixed,
            base=_UNINDEXED,
            cold=True,
            change=change,
        ),
    )


def run(
    corpus: Corpus,
    *,
    sides: Sequence[Side],
    formatter: Formatter,
    work: pathlib.Path,
    now: str,
    second: bool,
    commands: Optional[Sequence[str]] = None,
) -> Trial:
    """Run the stages of ``corpus`` on every side and hold each run to the rules.

    Args:
        corpus: The wiki to run on.
        sides: The sides; the first is the reference the others are
            compared against.
        formatter: The formatter, from :func:`build`.
        work: Folder the trial makes ``<label>`` in, for its snapshot and
            its trees.
        now: RFC 3339 instant for ``WIKI_FREEZE_TIME``.
        second: Whether a side is a second engine, so that what the
            registry excuses passes.
        commands: The ported commands, as :func:`parity.ported.load` reads
            them, where the later sides are an engine that holds only
            those (see :func:`parity.runner.run`).

    Returns:
        What the trial found. Its plan stays in ``work``.

    Raises:
        ValueError: If :func:`parity.runner.validate` refuses the corpus or
            the folder, or if the wiki root leads out of the snapshot.
        RuntimeError: If the formatter's driver fails.

    """
    started = time.monotonic()
    formatted: list[Formatted] = []

    def change(checkout: pathlib.Path) -> None:
        """Format a tree, and keep what the formatter did for the stage's judge."""
        formatted.append(apply(formatter, checkout, root=corpus.root))

    planned = stages(corpus.root, change=change)
    staged = dataclasses.replace(corpus, stages=planned, alone=True)
    plan = runner.prepare(staged, work=work / corpus.label)
    # each run of a formatted stage, in the order the stage runs them, and the
    # side whose tree it runs on
    pairs = [(f'{one.name} on {two.name}', two.name) for one in sides for two in sides]
    wrote: dict[tuple[str, str], frozenset[str]] = {}
    findings: list[Finding] = []
    runs: dict[str, dict[str, Any]] = {}

    def judge(stage: Stage, done: Sequence[Run]) -> None:
        """Keep what ``update`` wrote, and hold each formatted run to the rules."""
        if stage.base is None:
            for item in done:
                wrote[(stage.name, item.name)] = _written(item.records[0], plan)
            return
        # the formatter ran once on each run's tree, in the order of the runs
        names = [name for name, _ in pairs]
        if ([item.name for item in done] != names) or (len(formatted) != len(done)):
            raise RuntimeError(f'Stage {stage.name!r} did not run as {names!r}.')
        rows = runs.setdefault(stage.name, {})
        for item, (_, producer), answer in zip(done, pairs, formatted):
            found, row = _judge(
                run=item,
                formatted=answer,
                stage=stage.name,
                wrote=wrote[(stage.base, producer)],
                source=plan.kept / stage.base / producer / _TREE / corpus.root,
                plan=plan,
                formatter=formatter,
            )
            findings.extend(found)
            rows[item.name] = row
        formatted.clear()

    result = runner.run(
        plan=plan,
        sides=sides,
        now=now,
        keep=True,
        each=judge,
        commands=commands,
    )
    failed = bool(result.differences or findings or (result.excused and not second))
    return Trial(
        label=corpus.label,
        plan=plan,
        result=result,
        findings=tuple(findings),
        runs=runs,
        failed=failed,
        seconds=round(time.monotonic() - started, 1),
    )


def control(
    base: Side,
    *,
    formatter: Formatter,
    work: pathlib.Path,
    now: str,
) -> tuple[bool, Trial]:
    """Run ``base`` against a copy of itself whose ``update --full`` undoes the format.

    The tree is the example wiki with one more page, whose desc makes its
    row in the root index longer than the formatter's width. The doctored
    side joins each row of the root index that the formatter wrapped back
    onto one line, in place with the index's old times put back. The
    control must report exactly that: an ``undone`` finding at the root
    index on each run of the doctored side, on both trees, and the index's
    ``tree`` difference on its ``update --full``.

    Args:
        base: The side both sides run, each under its own hash seed.
        formatter: The formatter, from :func:`build`.
        work: New folder for the checkout and the trial; it is removed when
            the control passed.
        now: RFC 3339 instant for ``WIKI_FREEZE_TIME``.

    Returns:
        Whether the control reported exactly what it must, and the trial.

    Raises:
        ValueError: If :func:`parity.fixtures.validate` refuses ``work``.

    """
    fixtures.validate(work)
    work.mkdir(parents=True)
    family = Family(name=_CONTROL, tree=_control_tree)
    fixtures._write(family, work / _CONTROL)
    corpus = Corpus(label=_CONTROL, checkout=work / _CONTROL, root=_ROOT)
    # wrap the second side in the doctor, which acts on the root index every
    # tree of the run holds at one path
    one, two = selfcheck._seeded(base)
    index = work / _RUNS / _CONTROL / _SLOT / _TREE / _ROOT / _INDEX
    argv = (
        sys.executable,
        '-P',
        f'{_UNWRAP}',
        f'{index}',
        f'{len(two.argv)}',
        *two.argv,
    )
    doctored = dataclasses.replace(two, name=_DOCTORED, argv=argv)
    trial = run(
        corpus=corpus,
        sides=[one, doctored],
        formatter=formatter,
        work=work / _RUNS,
        now=now,
        second=False,
    )
    # the doctored side's runs, and nothing else, show the undone index
    findings = []
    differences = []
    path = runner.manifest_path(corpus, _INDEX)
    for stage in (_FIXED, _UNINDEXED_FIXED):
        for producer in (one, doctored):
            name = f'{doctored.name} on {producer.name}'
            findings.append(Finding('undone', stage, name, _INDEX))
            differences.append(Difference(stage, name, _FULL, 'tree', path))
    reported = sorted(trial.findings) == sorted(findings)
    shown = sorted(trial.result.differences) == sorted(differences)
    passed = reported and shown and not trial.result.excused
    if passed:
        shutil.rmtree(work)
    return passed, trial


# ------ helper functions


def _drive(
    formatter: Formatter,
    wiki: pathlib.Path,
    relpaths: Sequence[str],
) -> dict[str, str]:
    """Format each of ``relpaths`` below ``wiki`` in place, and return the refusals.

    The driver runs in the formatter's venv, isolated from the harness's
    variables, from the formatter's folder outside every tree.

    Raises:
        RuntimeError: If the driver fails.

    """
    result = subprocess.run(
        [f'{formatter.python}', '-I', f'{_DRIVER}', f'{wiki}', *ARGS],
        cwd=formatter.folder,
        env={},
        input=json.dumps(relpaths),
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        error = result.stderr.strip()
        raise RuntimeError(f'formatter failed (exit {result.returncode}): {error!r}')
    return json.loads(result.stdout)


def _judge(
    run: Run,
    formatted: Formatted,
    *,
    stage: str,
    wrote: frozenset[str],
    source: pathlib.Path,
    plan: Plan,
    formatter: Formatter,
) -> tuple[list[Finding], dict[str, Any]]:
    """Hold one run of a formatted tree to the rules, and return its row.

    Args:
        run: The run, whose tree the plan keeps as ``<stage>/<run>``.
        formatted: What the formatter did to the run's tree.
        stage: Name of the stage.
        wrote: The files the first ``update`` wrote on that tree, relative
            to the wiki root.
        source: The wiki root of the tree the formatter ran over.
        plan: The plan of the run.
        formatter: The formatter, which holds what it wrote.

    Returns:
        The findings, and the run's row of the result file.

    """
    tree = plan.kept / stage / run.name / _TREE / plan.corpus.root
    changed = set(formatted.changed)
    first, full, last = run.records
    # sort each write of `update --full`: a listed write to a file the
    # formatter changed, or a finding
    findings = []
    listed: dict[str, list[str]] = {kind: [] for kind in LISTED}
    for relpath in sorted(_written(full, plan)):
        path = tree / relpath
        after = None
        if path.is_file() and not path.is_symlink():
            after = path.read_bytes()
        if relpath not in changed:
            findings.append(Finding('unformatted', stage, run.name, relpath))
            continue
        before = formatter.written(formatted.changed[relpath])
        kind = None
        if after is not None:
            kind = _rewrite(before, after, source=(source / relpath).read_bytes())
        if kind in listed:
            listed[kind].append(relpath)
            continue
        kind = 'undone' if relpath in wrote else 'overwritten'
        findings.append(Finding(kind, stage, run.name, relpath))
    # hold the dry runs to their exit codes
    if (changed <= wrote) and (first.outcome.code != 0):
        findings.append(Finding('unchecked', stage, run.name))
    if last.outcome.code != 0:
        findings.append(Finding('unsettled', stage, run.name))
    row = {
        'files': formatted.files,
        'formatted': len(changed),
        'reformatted': sorted(changed & wrote),
        'refused': dict(formatted.refused),
        **listed,
        'findings': [dataclasses.asdict(finding) for finding in findings],
    }
    return findings, row


def _written(record: Record, plan: Plan) -> frozenset[str]:
    """Return the files a command wrote below the wiki root, outside its cache folder.

    A file is written where the command touched it or changed what the
    manifest holds of it.
    """
    prefix = runner.manifest_path(plan.corpus, '')
    paths = {*record.touched, *record.changes}
    relpaths = {path[len(prefix) :] for path in paths if path.startswith(prefix)}
    cached = {path for path in relpaths if f'{path}/'.startswith(f'{CACHE}/')}
    return frozenset(relpaths - cached)


def _rewrite(before: bytes, after: bytes, *, source: bytes) -> Optional[str]:
    """Return the kind of a write that turned ``before`` into ``after``.

    The write is ``restamped`` where the lines that differ are each an
    ``updated`` line of the frontmatter, in both texts. It is ``retitled``
    where one line of the body differs besides: the first heading v1 reads
    in ``before``, a heading in ``after`` too, where the first heading v1
    reads in ``source``, the file before the formatter ran, is absent or
    stands unchanged below it. The formatter made that heading, and
    ``update`` read it as the page's heading and wrote the page's own over
    it.

    Returns:
        The kind, or ``None`` for any other write.

    """
    old, new = before.split(b'\n'), after.split(b'\n')
    if (len(old) != len(new)) or (old[0].strip() != _FENCE):
        return None
    end = next((at for at, line in enumerate(old) if at and line.strip() == _FENCE), 0)
    stamped = {at for at, line in enumerate(old[:end]) if line.startswith(_STAMP)}
    stamped &= {at for at, line in enumerate(new) if line.startswith(_STAMP)}
    differing = {at for at, (one, two) in enumerate(zip(old, new)) if one != two}
    if not differing:
        return None
    body = differing - stamped
    if not body:
        return 'restamped'
    if len(body) > 1:
        return None
    (at,) = body
    made, read = _headings(before), _headings(source)
    if (not made) or (made[0] != at) or (at not in _headings(after)):
        return None
    # the heading update read before the formatter ran, if any, stands below
    if read and (source.split(b'\n')[read[0]] not in {old[line] for line in made[1:]}):
        return None
    return 'retitled'


def _headings(text: bytes) -> list[int]:
    """Return the lines of ``text`` that v1 reads as a heading, in order.

    v1 reads the body below the frontmatter block, as it finds the block,
    and walks it as its ``find_heading`` does: a line ``# Text`` up to
    three spaces in, outside a fenced code block, is a heading, and the
    first is the page's.
    """
    lines = text.decode('utf-8', 'surrogateescape').split('\n')
    start = 0
    if lines[0].lstrip('\ufeff').strip() == '---':
        ends = (at for at, line in enumerate(lines) if at and (line.rstrip() == '---'))
        start = next(ends, -1) + 1
    found = []
    fence = None
    for at, line in enumerate(lines[start:], start=start):
        if fence is not None:
            close = _CODE_CLOSE.match(line)
            if close and close.group(1).startswith(fence):
                fence = None
            continue
        opened = _CODE_OPEN.match(line)
        if opened:
            fence = opened.group(1)
        elif _HEADING.match(line):
            found.append(at)
    return found


def _digest(content: bytes) -> str:
    """Return the sha256 of ``content``."""
    return hashlib.sha256(content).hexdigest()


def _control_tree() -> Mapping[bytes, bytes]:
    """Return the tree of the control: the example wiki and the page with a long row."""
    return {**perturb._example(), _LONG.encode('utf-8'): _LONG_TEXT.encode('utf-8')}
