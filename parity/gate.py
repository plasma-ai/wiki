"""Functions for running a gate.

A gate is the harness run whole on real wikis: its layers, one after the
other, each a set of harness commands. :func:`layers` names the commands
of a full gate and of a daily one, and :func:`run` runs them, each as a
process of its own, and times each layer: the processor time its processes
took, the time on the clock, and how many processors that comes to.
"""

from __future__ import annotations

import concurrent.futures
import dataclasses
import functools
import os
import pathlib
import re
import subprocess
import sys
import time
import tomllib
from collections.abc import Iterator, Mapping, Sequence
from typing import Optional

from . import manifest, reach, suite

__all__ = []

#: the two gates
FULL = 'full'
DAILY = 'daily'
#: the record of the comparison code the doctored checks last passed on
#: every corpus with
PROVEN = pathlib.Path(__file__).with_name('doctored.toml')

# the parts of a gate: the oracle file level with v1, the harness checked
# with v1 alone, two engines on the corpora, and the merge history
_ORACLE = 'oracle'
_SELF = 'self-check'
_CORPUS = 'corpora'
_HISTORY = 'history'
# the folder every merge of a gate is replayed in, below the gate's work
# folder: one for every step that replays merges, since a cache entry is keyed
# on the path its merge ran at. No layer has this name
_AT = 'at'
# the folder that holds the harness, which every step runs from
_ROOT = pathlib.Path(__file__).resolve().parent.parent
# the definitions the doctored checks run: the snapshot they run on, the
# clean check's records, the checks, and v1's side, whose programs (the
# launcher, the judge) run each command and answer the classifiers; what
# they reach in the harness (`parity.reach`) is the code a check proves
_DOCTORED = ('runner.prepare', 'selfcheck._recorder', 'selfcheck.checks', 'oracle.side')


@dataclasses.dataclass(frozen=True)
class Step:
    """One harness command of a layer.

    Attributes:
        name: Label of the step, unique in its layer: a corpus, or the
            layer's own name.
        argv: The arguments of ``python -m parity``, whole.
        log: The file that takes what the command prints.

    """

    name: str
    argv: tuple[str, ...]
    log: pathlib.Path


@dataclasses.dataclass(frozen=True)
class Layer:
    """The steps of one layer, which run side by side.

    Attributes:
        name: Label of the layer.
        part: The part of the gate it belongs to.
        steps: The commands.

    """

    name: str
    part: str
    steps: tuple[Step, ...]


@dataclasses.dataclass(frozen=True)
class Timed:
    """One step, as it ran.

    Attributes:
        name: Label of the step.
        code: The exit code of its command; the negated signal number for
            a command a signal ended.
        seconds: How long the command took.
        cpu: The processor seconds the command and every process it
            waited for took.

    """

    name: str
    code: int
    seconds: float
    cpu: float


@dataclasses.dataclass(frozen=True)
class Done:
    """One layer, as it ran.

    Attributes:
        layer: The layer.
        steps: Its steps, as they ran.
        seconds: How long the layer took, from its first step's start to
            its last step's end.
        load: The load average of the host when the layer started.
        load_end: The load average of the host when the layer ended.

    """

    layer: Layer
    steps: tuple[Timed, ...]
    seconds: float
    load: float
    load_end: float

    @property
    def cpu(self: Done) -> float:
        """Return the processor seconds the layer's steps took together."""
        return round(sum(step.cpu for step in self.steps), 1)

    @property
    def parallelism(self: Done) -> float:
        """Return how many processors the layer kept busy, on average."""
        if not self.seconds:
            return 0.0
        return round(self.cpu / self.seconds, 2)

    @property
    def code(self: Done) -> int:
        """Return the exit code of the layer.

        ``0`` when every step exited 0, ``1`` when a step exited 1 and none
        ended any other way, and ``2`` otherwise: a step that a signal
        ended has a negative code, which is an error like any code above 1.
        """
        codes = {step.code for step in self.steps}
        if codes - {0, 1}:
            return 2
        return max(codes)


def layers(
    kind: str,
    *,
    corpora: pathlib.Path,
    labels: Sequence[str],
    loop: Sequence[str],
    work: pathlib.Path,
    out: pathlib.Path,
    cache: pathlib.Path,
    engine: Optional[str] = None,
    sides: Optional[pathlib.Path] = None,
    fresh: int = 200,
    sample: int = 20,
    jobs: Optional[int] = None,
    now: Optional[str] = None,
    everywhere: Optional[bool] = None,
) -> list[Layer]:
    """Return the layers of a gate, in the order they run.

    A full gate checks the harness with v1 alone first: the registry check,
    the replay of v1's tests, the function differential and a sample of the
    merges, replayed whole against what the cache holds, and with no engine
    also the self-check, the fixture families and the perturbation in both
    modes. With an engine it then compares v1 with the engine over the
    corpora, the families and the perturbation, each run holding v1 against
    itself too, and function by function on the blocks, the indexes and
    every page of the corpora; the doctored checks of the self-check ride on
    the families and on the matrix of the first loop corpus, or of every
    corpus where the comparison code moved since they last passed on every
    corpus. It holds the engine's ``update`` and the Markdown formatter to a
    fixed point on each corpus, and it ends with the merge history. A daily
    gate holds the comparison of the commands with the engine, without the
    loop of fresh seeds and the doctored checks, and the merges the cache
    does not hold yet.

    Args:
        kind: :data:`FULL` or :data:`DAILY`.
        corpora: The corpora file.
        labels: The corpora to run on.
        loop: The corpora whose wikis the loop of fresh seeds runs on.
            The first also takes the registry check, which one corpus
            proves. Empty leaves the loop out.
        work: Folder each step makes its work folder in, and the steps that
            replay merges the one folder the merges run in.
        out: Folder each step writes its results in.
        cache: Folder of the cache of the merge history.
        engine: Name of the side compared against v1. ``None`` leaves out
            every layer that compares two engines.
        sides: The sides file that declares the engine, if one does.
        fresh: How many fresh seeds the loop runs on each of its wikis.
        sample: The fixed sample of the merges: one merge in this many. v1
            replays it whole, and the engine replays it whole and runs it
            on one thread too.
        jobs: How many trees or merges a step runs at once. ``None``
            leaves each command its default.
        now: RFC 3339 instant every side runs at. ``None`` leaves each
            command its default.
        everywhere: Whether a full gate with an engine runs the doctored
            checks on every corpus. ``None`` runs them there when
            :func:`reached` differs from :func:`recorded`.

    Returns:
        The layers. One whose commands take a corpus has a step for each.

    """
    shared = ['--corpora', f'{corpora}']
    chosen = [part for label in labels for part in ('--corpus', label)]
    clock = [] if now is None else ['--now', now]
    pace = [] if jobs is None else ['--jobs', f'{jobs}']
    second = []
    if engine is not None:
        second = ['--engine', engine]
        if sides is not None:
            second += ['--sides', f'{sides}']
    # the engine replays the merges of the sample whole, since what it reads
    # changes with each session, and runs them on one thread as well
    threads = ['--whole-sample', f'{sample}', '--one-thread', f'{sample}']

    def layer(
        name: str,
        part: str,
        argv: Sequence[str],
        *,
        each: bool = False,
        more: Optional[Mapping[str, Sequence[str]]] = None,
    ) -> Layer:
        """Return a layer of one command, or of that command on each corpus.

        ``more`` holds arguments the step of a corpus takes besides.
        """
        steps = []
        for label in labels if each else [name]:
            narrowed = ['--corpus', label] if each else []
            narrowed += (more or {}).get(label, [])
            folder = pathlib.Path(name) / label if each else pathlib.Path(name)
            places = ['--work', f'{work / folder}', '--out', f'{out / folder}']
            steps.append(
                Step(
                    name=label,
                    argv=(*argv, *narrowed, *places),
                    log=out / folder.with_suffix('.txt'),
                )
            )
        return Layer(name=name, part=part, steps=tuple(steps))

    reference = ['--side', suite.REFERENCE]
    looped = [part for label in loop for part in ('--corpus', label)]
    replayed = ['merges', *shared, *chosen, *clock, *pace, '--at', f'{work / _AT}']
    first = loop[0] if loop else labels[0]
    # v2 is level with v1, as the remote-tracking references hold it
    check = Step(name='oracle', argv=('oracle', 'check'), log=out / 'oracle.txt')
    result = [Layer(name='oracle', part=_ORACLE, steps=(check,))]
    # the harness checks itself with v1 alone; with an engine, each run of
    # the corpus layers holds v1 against itself in place of a layer of its own
    if kind == FULL:
        if engine is None:
            result.append(
                layer(
                    'selfcheck',
                    _SELF,
                    ['selfcheck', *reference, *shared, *clock],
                    each=True,
                ),
            )
        proven = ['--corpus', first]
        result.append(
            layer('registry', _SELF, ['registry', *reference, *shared, *proven, *clock])
        )
        result.append(layer('replay', _SELF, ['replay']))
        result.append(layer('probe', _SELF, ['probe', *shared, '--pages', *chosen]))
        if engine is None:
            result.append(layer('fixtures', _SELF, ['fixtures', *clock]))
            perturbed = ['perturb', 'corpus', *shared, *clock]
            result.append(layer('perturb-corpus', _SELF, perturbed, each=True))
            if loop:
                seeds = ['--fresh', f'{fresh}']
                loops = ['perturb', 'loop', *shared, *looped, *seeds, *pace, *clock]
                result.append(layer('perturb-loop', _SELF, loops))
        # v1 on the sample, every command of it: what the cache holds of a
        # merge must be what v1 does there today
        sampled = [*replayed, '--sample', f'{sample}', '--cache', f'{cache}', '--whole']
        result.append(layer('merges-sample', _SELF, sampled))
    # v1 against the engine, on the corpora and on what the harness makes of
    # them; a full gate runs the doctored checks on the families and on the
    # first loop corpus, or on every corpus when the comparison code moved
    if engine is not None:
        doctored = []
        doctoring: dict[str, list[str]] = {}
        if kind == FULL:
            doctored = ['--doctored']
            if everywhere is None:
                everywhere = reached() != recorded()
            doctoring = {
                label: doctored for label in labels if everywhere or (label == first)
            }
        matrix = ['matrix', *second, *shared, *clock]
        result.append(layer('matrix', _CORPUS, matrix, each=True, more=doctoring))
        families = ['fixtures', *second, *clock, *doctored]
        result.append(layer('fixtures-engine', _CORPUS, families))
        perturbed = ['perturb', 'corpus', *second, *shared, *clock]
        result.append(layer('perturb-corpus-engine', _CORPUS, perturbed, each=True))
        if loop and (kind == FULL):
            seeds = ['--fresh', f'{fresh}']
            loops = [
                'perturb',
                'loop',
                *second,
                *shared,
                *looped,
                *seeds,
                *pace,
                *clock,
            ]
            result.append(layer('perturb-loop-engine', _CORPUS, loops))
        # the engine on the cases of the corpora: CI and the nightly job hold
        # it to v1 on the drawn ones
        if kind == FULL:
            functions = ['probe', *second, *shared, '--pages', *chosen, '--cases', '0']
            result.append(layer('probe-engine', _CORPUS, functions))
            formatted = ['mdformat', *second, *shared, *clock]
            result.append(layer('mdformat-engine', _CORPUS, formatted, each=True))
        # the engine on the merges of the day, each against v1 as it runs
        # there; the layer below then keeps what v1 did
        if kind == DAILY:
            newest = [*replayed, *second, *threads, '--cache', f'{cache}', '--new']
            result.append(layer('merges-engine', _HISTORY, newest))
    # v1 on every merge the cache does not hold, then the engine on them all
    result.append(layer('merges', _HISTORY, [*replayed, '--cache', f'{cache}']))
    if (engine is not None) and (kind == FULL):
        held = [*replayed, *second, *threads, '--cache', f'{cache}']
        result.append(layer('merges-engine', _HISTORY, held))
    return result


def reached() -> str:
    """Return the digest of the comparison code the doctored checks run.

    It is the digest of what they reach in the harness (see
    :func:`parity.reach.digest`): a change to any definition a doctored
    check runs moves it, and a change elsewhere leaves it.
    """
    return reach.digest(_DOCTORED)


def recorded() -> Optional[str]:
    """Return the digest the doctored checks last passed on every corpus with.

    It is the one :data:`PROVEN` records, from a full gate that ran them on
    every corpus and passed: ``None`` while the file records none.

    Raises:
        ValueError: If the file holds another key than ``reached``, or a
            ``reached`` that is no digest.

    """
    data = tomllib.loads(PROVEN.read_text(encoding='utf-8'))
    unknown = sorted(set(data) - {'reached'})
    if unknown:
        raise ValueError(f'{PROVEN.name} has the unknown key {unknown[0]!r}.')
    held = data.get('reached')
    digest = isinstance(held, str) and (re.fullmatch('[0-9a-f]{64}', held) is not None)
    if (held is not None) and not digest:
        raise ValueError(
            f'{PROVEN.name}: reached must be a sha256 digest, got {held!r}.',
        )
    return held


def run(planned: Sequence[Layer], *, jobs: Optional[int] = None) -> Iterator[Done]:
    """Run each layer and time it.

    The layers run one after the other, so a layer's time is its own. The
    steps of a layer run side by side, each as a process of its own that
    prints to the step's log.

    Args:
        planned: The layers, from :func:`layers`.
        jobs: How many steps of a layer run at once. ``None`` runs them all.

    Yields:
        Each layer as it ran, when its last step ends.

    """
    for layer in planned:
        load, *_ = os.getloadavg()
        started = time.monotonic()
        workers = min(jobs or len(layer.steps), len(layer.steps))
        # each step hashes in its share of the jobs, so that the steps that
        # run at once keep no more processors busy than the jobs allow
        env = dict(os.environ)
        if jobs is not None:
            env[manifest.THREADS] = f'{max(1, jobs // workers)}'
        with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
            steps = tuple(pool.map(functools.partial(_step, env=env), layer.steps))
        seconds = round(time.monotonic() - started, 1)
        load_end, *_ = os.getloadavg()
        yield Done(
            layer=layer,
            steps=steps,
            seconds=seconds,
            load=round(load, 2),
            load_end=round(load_end, 2),
        )


# ------ helper functions


def _step(step: Step, *, env: Mapping[str, str]) -> Timed:
    """Run one step to its end, under ``env``, and return how it ran."""
    step.log.parent.mkdir(parents=True, exist_ok=True)
    started = time.monotonic()
    with open(step.log, 'wb') as log:
        process = subprocess.Popen(
            [sys.executable, '-m', 'parity', *step.argv],
            cwd=_ROOT,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=log,
            stderr=subprocess.STDOUT,
        )
        # wait for the process here, to be told what it and the processes
        # it waited for took
        _, status, usage = os.wait4(process.pid, 0)
        process.returncode = os.waitstatus_to_exitcode(status)
    return Timed(
        name=step.name,
        code=process.returncode,
        seconds=round(time.monotonic() - started, 1),
        cpu=round(usage.ru_utime + usage.ru_stime, 1),
    )
