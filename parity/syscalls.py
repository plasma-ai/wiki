"""Functions for the system-call count: what `lint` and `update --check` cost the kernel.

A time needs a quiet machine, and a lost parallel stage or a subprocess per
file can hide inside a time's spread. A count of system calls needs neither:
an extra stat, open or child for each managed file shows as one call more a
file, on any host. :func:`measure` runs each command of :data:`COMMANDS` on a
scale fixture under ``strace -c -f``, which counts the calls of the binary,
its threads and its children; :func:`judge` holds what it counts to the
counts the repository records, in :data:`PATH`.

The calls whose number turns on timing rather than on the work are left out
of the count (:data:`UNSTEADY`): the waits and wake-ups of threads, the
polls of a child, and the memory the allocator maps and returns.
"""

from __future__ import annotations

import dataclasses
import os
import pathlib
import re
import subprocess
import tempfile
import tomllib
from collections.abc import Mapping, Sequence

from .side import Side

__all__ = []

#: the recorded counts, which ``python -m parity syscalls --write`` writes
PATH = pathlib.Path(__file__).with_name('syscalls.toml')
#: each command counted, by its name in the counts file, and its arguments
COMMANDS = {
    'lint': ('lint',),
    'update --check': ('update', '--check'),
}
#: the calls left out of a count, since their number turns on timing: a
#: thread's wait and yield, a child's poll and the pauses between, and the maps
#: of the allocator
UNSTEADY = (
    'futex',
    'sched_yield',
    'nanosleep',
    'clock_nanosleep',
    'wait4',
    'waitid',
    'mmap',
    'munmap',
    'mprotect',
    'madvise',
    'mremap',
    'brk',
)
#: the call each child process makes once, and the run itself once
EXEC = 'execve'

# a row of strace's table: the share of time, seconds, microseconds a call,
# calls, errors where there were any, and the call's name
_ROW = re.compile(r'^\s*[\d.]+\s+[\d.]+\s+\d+\s+(\d+)\s+(?:\d+\s+)?(\w+)\s*$')
# the folders of the runner's own PATH that a count runs with, after git's
_SYSTEM_PATH = ('/usr/bin', '/bin')


@dataclasses.dataclass(frozen=True)
class Count:
    """What one command cost on the fixture.

    Attributes:
        calls: The system calls of the run, its threads and its children,
            but for :data:`UNSTEADY`.
        children: The child processes the run started.

    """

    calls: int
    children: int


@dataclasses.dataclass(frozen=True)
class Recorded:
    """The counts the repository records, and the fixture they are of.

    Attributes:
        files: How many managed files the scale fixture holds.
        seed: The seed the fixture is drawn from.
        allowance: How many calls a file a count may rise above its record
            before the check fails.
        counts: Each command's count, by its name in :data:`COMMANDS`.

    """

    files: int
    seed: int
    allowance: float
    counts: Mapping[str, Count]


def load(path: pathlib.Path = PATH) -> Recorded:
    """Return the counts the file at ``path`` records.

    A file may record no count yet: ``--write`` records the first.

    Raises:
        ValueError: If the file records a count of a command that is not
            one of :data:`COMMANDS`.

    """
    data = tomllib.loads(path.read_text(encoding='utf-8'))
    commands = data.get('commands', {})
    unknown = sorted(set(commands) - set(COMMANDS))
    if unknown:
        raise ValueError(f'{path.name} records {unknown!r}, which no run counts.')
    counts = {
        name: Count(calls=row['calls'], children=row['children'])
        for name, row in commands.items()
    }
    return Recorded(
        files=data['files'],
        seed=data['seed'],
        allowance=data['allowance'],
        counts=counts,
    )


def write(recorded: Recorded, path: pathlib.Path = PATH) -> None:
    """Write ``recorded`` to the file at ``path``, which keeps its opening comment."""
    lines = []
    for line in path.read_text(encoding='utf-8').splitlines():
        if not line.startswith('#'):
            break
        lines.append(line)
    lines += [
        '',
        '# the scale fixture the commands run on',
        f'files = {recorded.files}',
        f'seed = {recorded.seed}',
        '# how many calls a file a count may rise above its record',
        f'allowance = {recorded.allowance}',
    ]
    for name, count in recorded.counts.items():
        lines += [
            '',
            f'[commands.{_key(name)}]',
            f'calls = {count.calls}',
            f'children = {count.children}',
        ]
    path.write_text('\n'.join(lines) + '\n', encoding='utf-8')


def measure(engine: Side, root: pathlib.Path) -> dict[str, Count]:
    """Count each command of :data:`COMMANDS` run by ``engine`` on the wiki at ``root``.

    Each command runs once under ``strace -c -f``, from a scratch home and
    with git on its PATH, as a run on a converged wiki that exits 0.

    Raises:
        RuntimeError: If strace cannot run, or a command does not exit 0.

    """
    git = subprocess.run(['which', 'git'], capture_output=True, text=True)
    folders = [os.path.dirname(git.stdout.strip()), *_SYSTEM_PATH]
    result = {}
    with tempfile.TemporaryDirectory(prefix='syscalls-') as scratch:
        home = pathlib.Path(scratch)
        env = {'HOME': f'{home}', 'PATH': os.pathsep.join(folders), 'LANG': 'C.UTF-8'}
        for name, args in COMMANDS.items():
            table = home / 'strace.txt'
            cmd = ['strace', '-c', '-f', '-o', f'{table}', '--']
            cmd += [*engine.argv, *args, '--path', f'{root}']
            try:
                done = subprocess.run(
                    args=cmd,
                    env=env,
                    cwd=home,
                    capture_output=True,
                    text=True,
                )
            except FileNotFoundError as e:
                raise RuntimeError(f'strace cannot run: {e}') from e
            if done.returncode != 0:
                error = done.stderr.strip()
                raise RuntimeError(
                    f'{name} exited {done.returncode} under strace: {error!r}',
                )
            result[name] = count(table.read_text(encoding='utf-8'))
    return result


def count(table: str) -> Count:
    """Return the count of a run from ``table``, the summary ``strace -c`` writes."""
    calls = {}
    for line in table.splitlines():
        row = _ROW.match(line)
        if row is not None and row.group(2) != 'total':
            calls[row.group(2)] = int(row.group(1))
    steady = sum(n for name, n in calls.items() if name not in UNSTEADY)
    # the run's own exec is the first, and each child's is one more
    return Count(calls=steady, children=calls.get(EXEC, 0) - 1)


def judge(recorded: Recorded, measured: Mapping[str, Count]) -> list[str]:
    """Return a line for each count of ``measured`` that rose above its record.

    A count of calls fails once it holds more than ``allowance`` calls a
    file above the record; a count of children fails at one child more; a
    command the record holds no count of fails.
    """
    findings = []
    for name, count in measured.items():
        held = recorded.counts.get(name)
        if held is None:
            findings.append(f'{name}: no recorded count; --write records one')
            continue
        risen = (count.calls - held.calls) / recorded.files
        if risen > recorded.allowance:
            findings.append(
                f'{name}: {count.calls} calls, {risen:.2f} a file above the'
                f' recorded {held.calls} (allowance {recorded.allowance})'
            )
        if count.children > held.children:
            findings.append(
                f'{name}: {count.children} children, above the recorded {held.children}',
            )
    return findings


def lines(recorded: Recorded, measured: Mapping[str, Count]) -> Sequence[str]:
    """Return a line for each command of ``measured``, beside its record."""
    shown = []
    for name, count in measured.items():
        each = count.calls / recorded.files
        line = f'{name}: {count.calls} calls ({each:.2f} a file)'
        line += f', {count.children} children'
        held = recorded.counts.get(name)
        if held is not None:
            line += f'; recorded {held.calls} calls, {held.children} children'
        shown.append(line)
    return shown


# ------ helper functions


def _key(name: str) -> str:
    """Return ``name`` as a key of a TOML table header, quoted where it must be."""
    return name if re.fullmatch(r'[A-Za-z0-9_-]+', name) else f'"{name}"'
