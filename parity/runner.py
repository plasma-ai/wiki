"""Functions for running the matrix on one corpus."""

from __future__ import annotations

import dataclasses
import hashlib
import json
import logging
import os
import pathlib
import posixpath
import shutil
import subprocess
import time
from collections.abc import Callable, Mapping, Sequence
from typing import Any, Optional

from . import cache, classify, compare, manifest, matrix, ported, side, snapshot
from .cache import CACHE, Names
from .classify import Excused, Judge
from .compare import Difference, Record, Run
from .manifest import Entry
from .matrix import Case, Sample, Stage
from .side import Side

__all__ = []

logger = logging.getLogger('parity')

#: the file that declares a wiki root, relative to it
WIKI_SETTINGS = '.wiki/settings.json'

# the clone of the checkout that every tree of a plan starts from
_SNAPSHOT = 'snapshot'
# the folder every side runs in, one at a time, so absolute paths match
_SLOT = 'slot'
# where the slots a run keeps are moved to
_KEPT = 'kept'
# the three folders of a slot: the clone, the scratch home, the neutral cwd
_TREE = 'tree'
_HOME = 'home'
_CWD = 'cwd'


@dataclasses.dataclass(frozen=True)
class Corpus:
    """One declared wiki inside a checkout.

    Attributes:
        label: Neutral label of the corpus.
        checkout: The repository checkout, or a plain folder, to snapshot.
        root: The wiki root, relative to the checkout.
        stages: Stages of the corpus's own, which run after the matrix's:
            a fixture family names its own pages there.
        alone: Whether the corpus's own stages run without the matrix's.

    """

    label: str
    checkout: pathlib.Path
    root: str
    stages: tuple[Stage, ...] = ()
    alone: bool = False


@dataclasses.dataclass(frozen=True)
class Plan:
    """A snapshot of one corpus and the stages to run on it.

    Attributes:
        corpus: The wiki the snapshot holds.
        work: Folder of the snapshot and of every clone.
        seed: Seed of the sample.
        sample: The folders, pages and words the stages name.
        stages: The stages of the matrix, then the corpus's own, in order.
        manifest: The manifest of the snapshot, keyed as a clone of it is.
        left_out: The folders of the checkout the snapshot leaves out
            (see :func:`parity.snapshot.left_out`).

    """

    corpus: Corpus
    work: pathlib.Path
    seed: int
    sample: Sample
    stages: tuple[Stage, ...]
    manifest: Mapping[str, Entry]
    left_out: tuple[str, ...] = ()

    @property
    def root(self: Plan) -> pathlib.Path:
        """Return the path every side finds the wiki at."""
        return self.work / _SLOT / _TREE / self.corpus.root

    @property
    def kept(self: Plan) -> pathlib.Path:
        """Return the folder that holds the trees a run keeps."""
        return self.work / _KEPT


@dataclasses.dataclass(frozen=True)
class Result:
    """What one matrix run found.

    Attributes:
        differences: Every difference between the sides that no entry of
            the registry explains.
        report: The run as JSON data: the sample, and each case's exit
            code, stream digests and touched count on every run.
        streams: The streams of each case whose streams differ, by a file
            name that carries the stage, the case number and the run.
        excused: The commands whose differences a registry entry explains.
        clean: Every difference of the clean check, the first side against
            itself under another hash seed, apart from the others.
        clean_excused: The commands of the clean check a registry entry
            explains, which no clean check may have.

    """

    differences: tuple[Difference, ...]
    report: Mapping[str, Any]
    streams: Mapping[str, bytes]
    excused: tuple[Excused, ...] = ()
    clean: tuple[Difference, ...] = ()
    clean_excused: tuple[Excused, ...] = ()


def prepare(
    corpus: Corpus,
    *,
    work: pathlib.Path,
    seed: int = 0,
    change: Optional[Callable[[pathlib.Path], Sequence[str]]] = None,
) -> Plan:
    """Snapshot ``corpus`` into the new folder ``work`` and plan its matrix.

    Args:
        corpus: The wiki to run on.
        work: New folder for the snapshot and the clones.
        seed: Seed of the matrix sample.
        change: A change the snapshot takes before the sample is drawn: a
            function that is handed the snapshot. The matrix then runs on
            the changed tree, and the checkout stays as it is. It returns
            the folders it put into the wiki that the wiki refuses, as
            :func:`parity.matrix.sample` takes them.

    Returns:
        The plan to hand to :func:`run`, and to :func:`discard` at the end.

    Raises:
        ValueError: If :func:`validate` refuses the corpus or the folder.

    """
    validate(corpus, work=work)
    work.mkdir(parents=True)
    source = work / _SNAPSHOT
    # the snapshot judges the checkout again as it copies it: a live wiki can
    # change between a check and the copy
    left = snapshot.slim(corpus.checkout, source, root=corpus.root)
    refused: Sequence[str] = ()
    if change is not None:
        refused = change(source)
    # a folder the repository ignores is no scope any side takes
    folders = matrix.folders(source / corpus.root)
    paths = {
        posixpath.normpath(posixpath.join(corpus.root, folder)): folder
        for folder in folders
    }
    ignored = [paths[path] for path in snapshot.ignored(source, list(paths))]
    wiki = source / corpus.root
    drawn = matrix.sample(wiki, seed=seed, refused=refused, ignored=ignored)
    # hash the snapshot once: every clone of it starts from these digests
    entries = manifest.scan(source, skip=frozenset({'.git'}))
    stages = corpus.stages
    if not corpus.alone:
        stages = (*matrix.stages(drawn), *stages)
    return Plan(
        corpus=corpus,
        work=work,
        seed=seed,
        sample=drawn,
        stages=stages,
        manifest={f'{_TREE}/{relpath}': entry for relpath, entry in entries.items()},
        left_out=left,
    )


def validate(corpus: Corpus, *, work: pathlib.Path) -> None:
    """Refuse a corpus that :func:`prepare` cannot snapshot into ``work``.

    The check copies nothing and makes no folder, so a caller with several
    corpora can refuse them all before it runs the first.

    Raises:
        ValueError: If a folder above ``work`` declares a wiki (a side runs
            under a scratch home, so even the user's own ``~/.wiki`` reads
            as one, and a command run from inside the snapshot's wiki
            would be refused as nested in it), if ``work`` exists, if the
            checkout cannot be snapshotted (see
            :func:`parity.snapshot.validate`), or if the wiki reaches into
            a folder the snapshot leaves out (see
            :func:`parity.snapshot.left_out`).

    """
    for parent in work.resolve().parents:
        if (parent / WIKI_SETTINGS).is_file():
            raise ValueError(
                f'Work folder {work} lies below {parent}, which holds'
                f' {WIKI_SETTINGS}; choose one outside it.'
            )
    if os.path.lexists(work):
        raise ValueError(f'Work folder {work} exists; the harness makes it new.')
    snapshot.validate(corpus.checkout, work / _SNAPSHOT)
    snapshot.left_out(corpus.checkout, root=corpus.root)


def run(
    plan: Plan,
    sides: Sequence[Side],
    *,
    now: str,
    only: Optional[Sequence[str]] = None,
    keep: bool = False,
    each: Optional[Callable[[Stage, Sequence[Run]], None]] = None,
    commands: Optional[Sequence[str]] = None,
    again: Optional[Side] = None,
    reused: Optional[Mapping[str, Run]] = None,
) -> Result:
    """Run stages of the plan on every side and compare the sides.

    Every side runs every stage on its own clone of the snapshot, one side
    at a time at the same absolute path, so absolute paths in output match.
    A difference that an entry of the registry explains is excused, by the
    word of the first side's judge where the entry needs it.

    With ``commands`` the later sides are a second engine that holds those
    commands alone. Such a side runs the cases an entry takes, and the
    first side runs every other case on that side's clone: the tree and
    the caches a later case of the engine reads are then the ones v1 left
    there, as on a wiki where both versions are in use.

    With ``again`` the run also holds the clean check: the first side
    against itself under another hash seed. That side runs every case
    itself, and its runs are compared with the first side's alone: in a
    stage that continues another it runs on the first side's tree and its
    own, and the first side alone runs on its tree. So each other side is
    compared on exactly the runs it would be without it.

    Args:
        plan: The snapshot and its stages, from :func:`prepare`.
        sides: The sides; the first is the reference the others are
            compared against.
        now: RFC 3339 instant for ``WIKI_FREEZE_TIME``.
        only: Names of the stages to run; a stage named here brings the
            stage it continues from. ``None`` runs them all.
        keep: Whether to leave the tree of every run in the plan's
            :attr:`~Plan.kept` folder, as ``<stage>/<run>``.
        each: A function that is handed each stage with the runs of
            ``sides``, once the stage is compared. A run holds the manifest
            of a whole slot, so the result carries none.
        commands: The ported commands, as :func:`parity.ported.load` reads
            them, for a run whose later sides hold only those. ``None``
            hands every side every case.
        again: The first side under another hash seed, for the clean
            check, whose differences and excused commands the result holds
            apart. ``None`` runs no clean check.
        reused: Runs of the first side to compare against in place of
            running it again, by the name of their stage: each one it made
            of that stage on this plan, at ``now``. Each must be the first
            side's own, so that no side is compared with a record of itself.

    Returns:
        The differences and the report.

    Raises:
        ValueError: If two sides share a name (a kept tree is filed under
            it), if ``only`` names no stage of the plan (a run of no stage
            would report no difference), if ``reused`` holds a run of
            another side, of a stage the run does not run, or of a stage
            that continues another or that another continues (its tree is
            gone), or if the settings file a stage writes leads out of its
            tree (see :func:`parity.snapshot.confine`).

    """
    # refuse sides that share a name
    everyone = [*sides, again] if again is not None else list(sides)
    names = [runner.name for runner in everyone]
    if len(set(names)) != len(names):
        raise ValueError(f'Sides must have different names, got {names!r}.')
    # resolve the stages to run: each named one and the stage it continues
    stages = plan.stages
    if only is not None:
        known = [stage.name for stage in stages]
        unknown = sorted(set(only) - set(known))
        if unknown:
            raise ValueError(
                f'No stage is named {unknown!r}; the stages are {known!r}.'
            )
        bases = {stage.base for stage in stages if stage.name in only}
        stages = tuple(stage for stage in stages if stage.name in {*only, *bases})
    continued = {stage.base for stage in stages}
    # refuse a reused run the stage cannot take
    reused = reused or {}
    running = {stage.name: stage for stage in stages}
    for name, given in reused.items():
        if given.name != sides[0].name:
            raise ValueError(
                f'A reused run must be {sides[0].name!r}, got {given.name!r}.',
            )
        if name not in running:
            raise ValueError(f'The run holds no stage {name!r} to reuse a run of.')
        if (running[name].base is not None) or (name in continued):
            raise ValueError(f'Stage {name!r} continues or is continued, so it reruns.')
    slot = plan.work / _SLOT
    kept = plan.kept
    # the manifest each kept tree ended with, for the stage that continues it
    ended: dict[tuple[str, str], Mapping[str, Entry]] = {}
    # build the judge: the reference side's interpreter, under the variables
    # its commands get
    judge = None
    if sides and sides[0].judge:
        env = side.environment(sides[0], slot / _HOME, now=now)
        judge = Judge(sides[0].judge, env=env)
    differences = []
    excused = []
    clean = []
    clean_excused = []
    streams = {}
    report = []
    for stage in stages:
        # each side on the snapshot, or on the tree each side left: the side
        # of the clean check on the first side's and its own, and only the
        # first side on its tree
        planned: list[tuple[Side, Optional[Side]]] = []
        for runner in everyone:
            producers: list[Optional[Side]] = [None]
            if stage.base is not None:
                producers = list(sides)
                if runner is again:
                    producers = [sides[0], again]
                elif (runner is sides[0]) and (again is not None):
                    producers.insert(1, again)
            planned.extend((runner, producer) for producer in producers)
        # the first side's runs, the other sides', and the clean check's
        runs = []
        checked = []
        strays = {}
        for runner, producer in planned:
            # take the caller's run, or resolve the tree the run starts from
            if (runner is sides[0]) and (stage.name in reused):
                runs.append(reused[stage.name])
                strays[reused[stage.name].name] = ()
                continue
            name = runner.name
            origin = plan.work / _SNAPSHOT
            entries = plan.manifest
            if (producer is not None) and (stage.base is not None):
                name = f'{runner.name} on {producer.name}'
                origin = kept / stage.base / producer.name
                entries = ended[(stage.base, producer.name)]
            # run the stage and log how it ended
            routed = None if (runner is sides[0]) or (runner is again) else commands
            started = time.monotonic()
            done, last, stray = _run_stage(
                stage=stage,
                runner=runner,
                name=name,
                origin=origin,
                entries=entries,
                plan=plan,
                now=now,
                reference=sides[0],
                commands=routed,
                declared=[item.caches for item in everyone],
            )
            seconds = time.monotonic() - started
            label = plan.corpus.label
            exits = _exits(done)
            message = (
                f'{label} {stage.name} {name}: {seconds:.1f} s, exit codes {exits}'
            )
            logger.info(message)
            # keep the slot for a later stage or the caller, or remove it
            if (again is not None) and ((runner is again) or (producer is again)):
                checked.append(done)
            else:
                runs.append(done)
            strays[name] = stray
            if stage.name in continued:
                ended[(stage.name, name)] = last
            if keep or (stage.name in continued):
                (kept / stage.name).mkdir(parents=True, exist_ok=True)
                slot.rename(kept / stage.name / name)
            else:
                shutil.rmtree(slot)
        # compare the runs of the stage, and the clean check's apart
        found, explained = _compared(stage, runs, strays, plan=plan, judge=judge)
        differences.extend(found)
        excused.extend(explained)
        streams.update(_differing_streams(stage, runs))
        row = _stage_report(stage, runs, found, explained, commands=commands)
        if again is not None:
            pair = [runs[0], *checked]
            # the first side's own run belongs to the comparison of the sides
            ours = {run.name for run in checked}
            found, explained = _compared(stage, pair, strays, plan=plan, judge=judge)
            found = [difference for difference in found if difference.run in ours]
            clean.extend(found)
            clean_excused.extend(explained)
            streams.update(_differing_streams(stage, pair))
            held = _stage_report(stage, pair, found, explained)
            row['clean'] = {
                key: held[key] for key in ('runs', 'exits', 'differences', 'excused')
            }
            for case, again_case in zip(row['cases'], held['cases']):
                case['runs'].update(again_case['runs'])
        report.append(row)
        if each is not None:
            each(stage, runs)
    # remove the kept trees and build the report
    if kept.exists() and not keep:
        shutil.rmtree(kept)
    document: dict[str, Any] = {
        'corpus': plan.corpus.label,
        'seed': plan.seed,
        'sample': dataclasses.asdict(plan.sample),
        'snapshot_left_out': list(plan.left_out),
        'stages': report,
    }
    if commands is not None:
        document['ported'] = list(commands)
    return Result(
        differences=tuple(differences),
        report=document,
        streams=streams,
        excused=tuple(excused),
        clean=tuple(clean),
        clean_excused=tuple(clean_excused),
    )


def tap(
    plan: Plan,
    runner: Side,
    *,
    now: str,
    stage: Optional[Stage] = None,
) -> dict[str, Any]:
    """Return what the tap of ``runner`` prints on a fresh tree of the plan.

    The tree is a clone of the snapshot at the path every side runs at,
    changed as ``stage`` changes its trees. The tap writes to it, and no
    run is compared on it.

    Args:
        plan: The snapshot, from :func:`prepare`.
        runner: A side that has a tap.
        now: RFC 3339 instant for ``WIKI_FREEZE_TIME``.
        stage: The stage whose change the tree takes. ``None`` leaves the
            tree as the snapshot is.

    Returns:
        The JSON object the tap printed.

    Raises:
        RuntimeError: If the tap fails.

    """
    slot = plan.work / _SLOT
    slot.mkdir()
    snapshot.clone(plan.work / _SNAPSHOT, slot / _TREE)
    (slot / _HOME).mkdir()
    (slot / _HOME / '.gitconfig').write_bytes(b'')
    (slot / _CWD).mkdir()
    if (stage is not None) and (stage.change is not None):
        stage.change(slot / _TREE)
    env = side.environment(runner, slot / _HOME, now=now)
    snapshot.refresh(slot / _TREE, env=env)
    result = subprocess.run(
        [*runner.tap, f'{plan.root}'],
        cwd=slot / _CWD,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        encoding='utf-8',
        errors='replace',
    )
    shutil.rmtree(slot)
    if result.returncode != 0:
        error = result.stderr.strip()
        raise RuntimeError(f'tap failed (exit {result.returncode}): {error!r}')
    return json.loads(result.stdout)


def discard(plan: Plan) -> None:
    """Remove the plan's work folder: the snapshot and every tree kept in it."""
    return shutil.rmtree(plan.work)


def manifest_path(corpus: Corpus, relpath: str) -> str:
    """Return the manifest path of ``relpath``, a path below the wiki root."""
    return f'{_TREE}/{corpus.root}/{relpath}'


def command(case: Case, root: pathlib.Path) -> list[str]:
    """Return the wiki arguments of ``case`` for the wiki at ``root``.

    A case that runs from a neutral folder names the wiki with ``--path``;
    one that runs from inside the wiki names nothing.
    """
    if case.inside is not None:
        return list(case.args)
    return [*case.args, '--path', f'{root}']


# ------ helper functions


def _run_stage(
    stage: Stage,
    runner: Side,
    *,
    name: str,
    origin: pathlib.Path,
    entries: Mapping[str, Entry],
    plan: Plan,
    now: str,
    reference: Side,
    commands: Optional[Sequence[str]] = None,
    declared: Sequence[Names] = (),
) -> tuple[Run, dict[str, Entry], tuple[str, ...]]:
    """Run every case of ``stage`` on a fresh clone of ``origin``.

    With ``commands`` the runner takes the cases an entry of them takes,
    and ``reference`` runs every other case on the clone. The clone keeps
    its caches under the runner's names, of ``declared``, the names of
    every side: it starts with the caches its tree came with, and a case
    of ``reference`` is lent them.

    The whole slot is scanned before the first case. After each case only
    the folders a command can write in are scanned (:func:`_parts`), and
    after the last the whole slot is checked once more by the stat of each
    path, a folder's included, which no write leaves as it was.

    Returns:
        The run, the manifest the clone ended with, and the paths that
        changed outside the folders scanned after each case.

    Raises:
        ValueError: If the settings file the stage writes leads out of the
            clone.

    """
    slot = plan.work / _SLOT
    # a snapshot becomes the slot's tree; a tree a stage left is a whole slot
    if stage.base is None:
        slot.mkdir()
        snapshot.clone(origin, slot / _TREE)
        (slot / _HOME).mkdir()
        (slot / _HOME / '.gitconfig').write_bytes(b'')
        (slot / _CWD).mkdir()
    else:
        snapshot.clone(origin, slot)
    if stage.settings is not None:
        snapshot.confine(plan.root / WIKI_SETTINGS, slot / _TREE)
        (plan.root / WIKI_SETTINGS).write_text(stage.settings, encoding='utf-8')
    if stage.change is not None:
        stage.change(slot / _TREE)
    envs = {
        item.name: {**side.environment(item, slot / _HOME, now=now), **stage.env}
        for item in (reference, runner)
    }
    env = envs[runner.name]
    snapshot.refresh(slot / _TREE, env=env)
    if stage.cold and (plan.root / CACHE).exists():
        shutil.rmtree(plan.root / CACHE)
    cache.seed(plan.root, runner.caches, declared)
    others = cache.foreign(runner.caches, declared)
    # scan the whole slot, the clone's own repository aside; a tree the stage
    # changed holds files no manifest answers for
    skip = frozenset({f'{_TREE}/.git'})
    known = entries if stage.change is None else None
    before = manifest.scan(slot, skip=skip, origin=known)
    baseline = {relpath: entry.content for relpath, entry in before.items()}
    view = cache.view(
        wiki=plan.root,
        entries=_below(before, plan.corpus),
        names=runner.caches,
        others=others,
    )
    first = view
    records = []
    scanned: set[str] = set()
    for case in stage.cases:
        cwd = slot / _CWD
        if case.inside is not None:
            cwd = plan.root / case.inside
        settings = None
        if (plan.root / WIKI_SETTINGS).is_file():
            settings = (plan.root / WIKI_SETTINGS).read_bytes()
        parts = _parts(plan.corpus, settings)
        scanned.update(parts)
        args = command(case, plan.root)
        # the reference side runs a case the runner does not hold
        taker = runner
        if (commands is not None) and (ported.takes(commands, case.args) is None):
            taker = reference
        with cache.lent(plan.root, runner.caches, taker.caches):
            outcome = side.run(
                side=taker,
                args=args,
                cwd=cwd,
                env=envs[taker.name],
                notice=case.notice,
                roots=[plan.root],
            )
        # scan where a command can write
        old, new, after = _rescan(slot, before, parts)
        touched = manifest.touched(old, new)
        changes = manifest.changes(old, new)
        # a write that kept a file's times still changed its content
        if touched or changes:
            view = cache.view(
                wiki=plan.root,
                entries=_below(after, plan.corpus),
                names=runner.caches,
                others=others,
                previous=view,
            )
        record = Record(
            outcome=outcome,
            touched=tuple(touched),
            changes=changes,
            view=view,
            settings=settings,
            side=taker.name,
        )
        records.append(record)
        before = after
    # check the whole slot once more: a write anywhere moves the stat of a
    # path or of its folder, but for the folders scanned after each case,
    # whose own times move with every entry a command makes in them
    last = manifest.scan(slot, skip=skip, previous=before)
    held = {*manifest.touched(before, last), *manifest.changes(before, last)}
    moved = set(manifest.moved(before, last)) - scanned
    stray = sorted(held | moved)
    done = Run(
        name=name,
        baseline=baseline,
        view=first,
        records=tuple(records),
        final={relpath: entry.content for relpath, entry in last.items()},
        names=runner.caches,
    )
    return done, last, tuple(stray)


def _compared(
    stage: Stage,
    runs: Sequence[Run],
    strays: Mapping[str, Sequence[str]],
    *,
    plan: Plan,
    judge: Optional[Judge],
) -> tuple[list[Difference], list[Excused]]:
    """Compare the runs of a stage with the first, and excuse what an entry explains.

    ``strays`` holds, by run, the paths that changed outside the folders
    scanned after each case: each is a difference at the end of the stage,
    on the run that made it.
    """
    folder = manifest_path(plan.corpus, CACHE)
    found = compare.stage(stage, runs, folder=folder)
    for ran in runs:
        for relpath in strays[ran.name]:
            difference = Difference(
                stage=stage.name,
                run=ran.name,
                case=compare.END,
                aspect='tree',
                detail=relpath,
            )
            if difference not in found:
                found.append(difference)
    return classify.apply(stage, runs, found, judge=judge)


def _parts(corpus: Corpus, settings: Optional[bytes]) -> tuple[str, ...]:
    """Return the folders of the slot a command on the wiki of ``corpus`` can write in.

    They are the wiki root, the folders its ``links.external`` names inside
    the clone, the home and the neutral folder, as slot paths, none of them
    inside another. ``settings`` is the settings file as the command finds
    it; one that names no folder, or that a wiki refuses, adds none. No
    command of the matrix writes elsewhere; ``init`` and ``config`` also
    write the ``.gitattributes`` at the top of the repository, so a stage
    that runs one must scan that file after each case too.
    """
    root = posixpath.normpath(posixpath.join(_TREE, corpus.root))
    found = [root, _HOME, _CWD]
    try:
        external = json.loads(settings or b'')['links']['external']
    except (ValueError, KeyError, TypeError):
        external = []
    for entry in external if isinstance(external, list) else []:
        if isinstance(entry, str):
            folder = posixpath.normpath(posixpath.join(root, entry))
            if folder.startswith(f'{_TREE}/'):
                found.append(folder)
    # a folder inside another is scanned with it
    kept = {
        folder
        for folder in found
        if not any(folder.startswith(f'{other}/') for other in found)
    }
    return tuple(sorted(kept))


def _rescan(
    slot: pathlib.Path,
    held: Mapping[str, Entry],
    parts: Sequence[str],
) -> tuple[dict[str, Entry], dict[str, Entry], dict[str, Entry]]:
    """Scan the folders ``parts`` of the slot again.

    A part a symlink leads to is left to the check at the end of the stage:
    a scan lists a link and follows none.

    Returns:
        What ``held`` lists below the folders, what they hold now, and
        ``held`` with the one in place of the other.

    """
    real = pathlib.Path(os.path.realpath(slot))
    parts = [
        part
        for part in parts
        if pathlib.Path(os.path.realpath(slot / part)) == real / part
    ]
    below = tuple(f'{part}/' for part in parts)
    old = {}
    rest = {}
    for relpath, entry in held.items():
        if relpath.startswith(below):
            old[relpath] = entry
        else:
            rest[relpath] = entry
    new = {}
    for part in parts:
        prefix = f'{part}/'
        known = {
            relpath[len(prefix) :]: entry
            for relpath, entry in old.items()
            if relpath.startswith(prefix)
        }
        scanned = manifest.scan(slot / part, previous=known)
        new.update({f'{prefix}{relpath}': entry for relpath, entry in scanned.items()})
    return old, new, {**rest, **new}


def _below(
    entries: Mapping[str, Entry],
    corpus: Corpus,
) -> dict[str, Entry]:
    """Return the entries of the wiki root, keyed by path relative to it."""
    prefix = manifest_path(corpus, '')
    return {
        relpath[len(prefix) :]: entry
        for relpath, entry in entries.items()
        if relpath.startswith(prefix)
    }


def _exits(run: Run) -> dict[int, int]:
    """Return how many commands of ``run`` ended with each exit code."""
    codes = [record.outcome.code for record in run.records]
    return {code: codes.count(code) for code in sorted(set(codes))}


def _differing_streams(stage: Stage, runs: Sequence[Run]) -> dict[str, bytes]:
    """Return both streams of every run, for each case whose streams differ."""
    result = {}
    for index in range(len(stage.cases)):
        outcomes = [run.records[index].outcome for run in runs]
        pairs = {(outcome.stdout, outcome.stderr) for outcome in outcomes}
        if len(pairs) == 1:
            continue
        for run, outcome in zip(runs, outcomes):
            stem = f'{stage.name}/{index:03d} {run.name}'
            result[f'{stem}.out'] = outcome.stdout
            result[f'{stem}.err'] = outcome.stderr
    return result


def _stage_report(
    stage: Stage,
    runs: Sequence[Run],
    found: Sequence[Difference],
    explained: Sequence[Excused],
    *,
    commands: Optional[Sequence[str]] = None,
) -> dict[str, Any]:
    """Return one stage as JSON data.

    With ``commands``, the ported commands of a run whose later sides
    hold only those, the stage names how many of its cases such a side
    took and which it left to the reference side.
    """
    # record what every run did on each case
    cases = []
    for index, case in enumerate(stage.cases):
        row: dict[str, Any] = {'name': case.name, 'args': list(case.args), 'runs': {}}
        for run in runs:
            record = run.records[index]
            row['runs'][run.name] = {
                'side': record.side,
                'exit': record.outcome.code,
                'stdout': _stream_report(record.outcome.stdout),
                'stderr': _stream_report(record.outcome.stderr),
                'touched': len(record.touched),
            }
        cases.append(row)
    held = {}
    if commands is not None:
        left = [
            case.name
            for case in stage.cases
            if ported.takes(commands, case.args) is None
        ]
        held = {'engine': {'took': len(stage.cases) - len(left), 'left': left}}
    return {
        'name': stage.name,
        **held,
        'runs': [run.name for run in runs],
        'exits': {
            run.name: {f'{code}': count for code, count in _exits(run).items()}
            for run in runs
        },
        'cases': cases,
        'no_hit': [
            case.name
            for index, case in enumerate(stage.cases)
            if case.hits and all(run.records[index].outcome.code == 1 for run in runs)
        ],
        'differences': [dataclasses.asdict(difference) for difference in found],
        'excused': [dataclasses.asdict(item) for item in explained],
    }


def _stream_report(stream: bytes) -> dict[str, Any]:
    """Return the size and digest of one stream."""
    return {'bytes': len(stream), 'sha256': hashlib.sha256(stream).hexdigest()}
