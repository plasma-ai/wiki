"""Functions for the daily gate job.

The job runs the daily gate unattended, once a day, and writes one result
file. :func:`newest` chooses the commit: the newest of the branch on which
every workflow of CI passed. :func:`run` takes the day from the fetch to the
result file: it builds that commit in the job's own worktree, clones each
corpus checkout copy-on-write into a folder of the day that it keeps, and runs
``gate daily`` on the clones with the harness and the binary of that commit.
Given a stored day, it runs that day again on another build, from the kept
clones, at the stored instant and with the stored seeds.

The job's own code runs from the checkout that holds it, and every step that
reads the commit runs in the job's worktree: the build, the venv, the oracle
and the gate, so the harness that compares is the one the binary was built
with. In the repository the job is given, it fetches, reads CI and the
branch's commits, and registers its worktree; no build or gate runs there.
"""

from __future__ import annotations

import contextlib
import dataclasses
import datetime as dt
import fcntl
import functools
import json
import os
import pathlib
import shutil
import stat
import subprocess
import tempfile
import time
import tomllib
from collections.abc import Callable, Iterator, Mapping, Sequence
from typing import IO, Any, Optional

from . import binary, config, oracle, side, snapshot
from .runner import Corpus

__all__ = []

#: the branch the job takes its commit from, and the remote that holds it
BRANCH = 'v2'
REMOTE = 'origin'
#: the workflows of CI that must all have passed on a commit
WORKFLOWS = ('build', 'docs', 'lint', 'tests')
#: the status of a day: the gate passed, it showed a result that is not the
#: expected one, the job or the gate ended in an error, or nothing ran
PASSED = 'passed'
DIFFERENCES = 'differences'
ERROR = 'error'
SKIPPED = 'skipped'
#: the exit code of the job for each status
CODES = {PASSED: 0, SKIPPED: 0, DIFFERENCES: 1, ERROR: 2}

# the folder of the job below the work root: its worktree, its lock, the
# folder of each day, and the note that the job last found the gate's work
# folder held by another gate
_DAILY = 'daily'
_TREE = 'tree'
_LOCK = 'lock'
_DAYS = 'days'
_HELD = 'gate-held'
# the gate's work folder below the work root, which every gate of a host
# shares: a merge's entry in the cache is keyed on the path it ran at, below it
_GATE = 'gate'
# the parts of a day's folder: the clones and the corpora file that names
# them, the logs of the steps, the gate's results, the work folder a failed
# gate left, and the home of the binary's one run
_CLONES = 'corpora'
_CORPORA = 'corpora.toml'
_LOGS = 'logs'
_RESULTS = 'gate'
_LEFT = 'gate-work'
_HOME = 'home'
# what a rerun adds to the gate: the perturbation at each stored seed and the
# merges of the day, with their work folders
_SEEDED = 'seeded'
_MERGES = 'merges'
_WORK = 'work'
# the folder every merge of a gate runs in, below the gate's work folder
_AT = 'at'
# the layers whose results hold the day's seeds and merges
_PERTURBED = 'perturb-corpus-engine'
_REPLAYED = 'merges-engine'
# how many runs of the branch's pushes the job reads to find the commit
_RUNS = 200
# how nice the job and every process it starts are, at least
_NICE = 10
# the variables that point uv at the job's own venv, which a step run in the
# job's worktree must not inherit
_FOREIGN = ('VIRTUAL_ENV', 'UV_PROJECT_ENVIRONMENT')
# the commands that run the harness of the job's worktree
_HARNESS = ('uv', 'run', '--no-sync', 'python', '-m', 'parity')
# what the result keeps of each layer of the gate, and of each of its steps
_LAYER = ('name', 'part', 'exit', 'seconds', 'cpu')
_STEP = ('name', 'code', 'seconds')
# the errors of a step, or of reading what a tool printed, that end the day
# as an error
_FAILURES = (OSError, RuntimeError, ValueError, KeyError)


def newest(runs: Sequence[Mapping[str, Any]], commits: Sequence[str]) -> Optional[str]:
    """Return the first of ``commits`` on which every workflow of CI passed.

    A workflow passed on a commit when its newest run there is completed and
    succeeded. A run that is queued or in progress has no conclusion yet, so a
    commit with one is not passing, and neither is a commit a workflow has
    not run on.

    Args:
        runs: The runs, as ``gh run list --json`` lists them, with
            ``headSha``, ``workflowName``, ``status``, ``conclusion`` and
            ``createdAt``.
        commits: The commits of the branch, newest first.

    Returns:
        The commit, or ``None`` when no commit passed.

    """
    latest: dict[tuple[str, str], Mapping[str, Any]] = {}
    for row in runs:
        key = (row['headSha'], row['workflowName'])
        if (key not in latest) or (row['createdAt'] > latest[key]['createdAt']):
            latest[key] = row
    for commit in commits:
        rows = [latest.get((commit, name), {}) for name in WORKFLOWS]
        ends = {(row.get('status'), row.get('conclusion')) for row in rows}
        if ends == {('completed', 'success')}:
            return commit
    return None


def run(
    *,
    repo: pathlib.Path,
    cache: pathlib.Path,
    work: pathlib.Path,
    out: pathlib.Path,
    engine: str,
    now: str,
    corpora: Optional[pathlib.Path] = None,
    rerun: Optional[pathlib.Path] = None,
    commit: Optional[str] = None,
    jobs: Optional[int] = None,
) -> dict[str, Any]:
    """Run one day of the job and return its result.

    A fresh day takes the newest commit of :data:`BRANCH` that passed CI,
    or the one it took the day before when none is newer, and fresh clones
    of the corpora. A rerun takes ``commit`` and the clones, the instant and
    the seeds of the day ``rerun`` stored. The result file at ``out`` is
    written after each step, so a job that is cut short leaves the steps it
    ran.

    Args:
        repo: The repository the job fetches, reads CI and the branch's
            commits in, and registers its worktree in. No build or gate runs
            there.
        cache: Folder of the cache of the merge history.
        work: The work root: it holds the job's worktree, its lock, the
            folder of each day, and the gate's work folder.
        out: The result file. Its name without the suffix names the day.
        engine: Name of the side compared against v1: the Rust side.
        now: RFC 3339 instant every side runs at.
        corpora: The corpora file of a fresh day, whose checkouts the day
            clones.
        rerun: The result file of a stored day to run again.
        commit: The commit a rerun builds.
        jobs: How many steps of a layer run at once, and how many trees or
            merges a step runs at once. ``None`` leaves each its default.

    Returns:
        The result, as the result file holds it.

    Raises:
        ValueError: If the job refuses its paths before a step runs: a work
            root that is no folder or that others can read, a work root, a
            cache or a result file inside a corpus checkout or inside the
            repository, a result file or a day that exists, a stored day
            outside the work root's days, one that kept no clones or whose
            corpora are not its clones, or a lock another job holds.

    """
    root = work.resolve()
    day = root / _DAILY / _DAYS / out.stem
    stored = None if rerun is None else json.loads(rerun.read_text(encoding='utf-8'))
    declared = _corpora(stored, corpora)
    _refuse(
        work=work,
        repo=repo.resolve(),
        cache=cache.resolve(),
        out=out,
        day=day,
        corpora=declared,
    )
    if stored is not None:
        _refuse_clones(stored, declared, days=root / _DAILY / _DAYS)
    with _locked(root / _DAILY / _LOCK):
        _renice()
        document = {
            'job': 'daily' if stored is None else 'rerun',
            'status': ERROR,
            'reason': 'the job had not ended when this file was written',
            'started': _instant(),
            'ended': None,
            'engine': engine,
            'now': now,
            'commit': None,
            'build': None,
            'oracle': None,
            'day': f'{day}',
            'corpora': None,
            'clones': {},
            'seeds': {},
            'merges': {},
            'results': f'{day / _RESULTS}',
            'cache': f'{cache.resolve()}',
            'kept': [],
            'rerun_of': None if rerun is None else f'{rerun.resolve()}',
            'steps': [],
            'layers': [],
            'differences': 0,
            'disk': {},
        }
        job = _Job(root=root, day=day, out=out, document=document)
        free = shutil.disk_usage(root).free
        job.day.mkdir(parents=True)
        (job.day / _LOGS).mkdir()
        if stored is not None:
            for name in ('now', 'corpora', 'clones', 'seeds', 'merges'):
                job.document[name] = stored[name]
        # NOTE: the job runs unattended, so what a tool printed that the job
        #   cannot read ends the day as an error with a result file, not as
        #   a traceback with none
        try:
            _day(
                job,
                repo=repo.resolve(),
                corpora=declared,
                cache=cache.resolve(),
                engine=engine,
                commit=commit,
                jobs=jobs,
            )
        except _FAILURES as e:
            job.end(ERROR, f'{type(e).__name__}: {e}')
        job.document['ended'] = _instant()
        job.document['disk']['days'] = _size(root / _DAILY / _DAYS)
        job.document['disk']['taken_day'] = free - shutil.disk_usage(root).free
        job.write()
    return job.document


# ------ helper classes


@dataclasses.dataclass(frozen=True)
class _Job:
    """One day of the job, as it runs.

    Attributes:
        root: The work root.
        day: The folder of the day.
        out: The result file.
        document: The result, written to ``out`` after each step.
        printed: What each step whose output the job reads printed on
            stdout, by the step's name.

    """

    root: pathlib.Path
    day: pathlib.Path
    out: pathlib.Path
    document: dict[str, Any]
    printed: dict[str, str] = dataclasses.field(default_factory=dict)

    @property
    def tree(self: _Job) -> pathlib.Path:
        """Return the job's worktree."""
        return self.root / _DAILY / _TREE

    @property
    def gate(self: _Job) -> pathlib.Path:
        """Return the gate's work folder."""
        return self.root / _GATE

    def write(self: _Job) -> None:
        """Write the result file as the result now stands, whole or not at all.

        The file is read while the job runs and after a job that was cut
        short, so it is replaced, never written in place.
        """
        self.out.parent.mkdir(parents=True, exist_ok=True)
        text = json.dumps(self.document, indent=2)
        with tempfile.NamedTemporaryFile(
            mode='w',
            encoding='utf-8',
            dir=self.out.parent,
            delete=False,
        ) as handle:
            handle.write(text + '\n')
        os.replace(handle.name, self.out)

    def end(self: _Job, status: str, reason: Optional[str] = None) -> None:
        """Set the status of the day and why it is that."""
        self.document['status'] = status
        self.document['reason'] = reason

    def step(
        self: _Job,
        name: str,
        act: Callable[[IO[bytes]], int],
        **recorded: Any,
    ) -> int:
        """Run one step, log it, record it and return its exit code.

        ``act`` writes what the step prints to the log it is handed and
        returns the step's exit code; an error it raises is logged, and the
        step then exits 2. ``recorded`` joins the step's row.
        """
        log = self.day / _LOGS / f'{name}.txt'
        started = _instant()
        clock = time.monotonic()
        with open(log, 'wb') as handle:
            try:
                code = act(handle)
            except _FAILURES as e:
                handle.write(f'{type(e).__name__}: {e}\n'.encode())
                code = 2
        seconds = round(time.monotonic() - clock, 1)
        row = {
            'name': name,
            'started': started,
            'ended': _instant(),
            'seconds': seconds,
            'exit': code,
            'log': f'{log}',
            **recorded,
        }
        self.document['steps'].append(row)
        self.write()
        print(f'daily: {name}: exit {code}, {seconds:.0f} s', flush=True)
        return code

    def command(
        self: _Job,
        name: str,
        argv: Sequence[str],
        *,
        cwd: pathlib.Path,
        env: Optional[Mapping[str, str]] = None,
        read: bool = False,
    ) -> int:
        """Run one command as a step, and return its exit code.

        With ``read``, what the command prints on stdout is kept apart from
        what it prints on stderr, for :meth:`output`, and joins the log after
        it: a warning a tool prints is never read as its output.
        """
        environment = _environment()
        if env is not None:
            environment.update(env)

        def act(log: IO[bytes]) -> int:
            """Run the command with its output in the log."""
            line = ' '.join(argv)
            log.write(f'$ {line}\n# in {cwd}\n'.encode())
            log.flush()
            printed = subprocess.PIPE if read else log
            result = subprocess.run(
                argv,
                cwd=cwd,
                env=environment,
                stdin=subprocess.DEVNULL,
                stdout=printed,
                stderr=log,
            )
            if read:
                log.write(result.stdout)
                self.printed[name] = result.stdout.decode()
            return result.returncode

        return self.step(name, act, argv=list(argv), cwd=f'{cwd}')

    def output(self: _Job, name: str) -> str:
        """Return what the step ``name``, run with ``read``, printed on stdout."""
        return self.printed[name]


# ------ helper functions


def _day(
    job: _Job,
    *,
    repo: pathlib.Path,
    corpora: dict[str, Corpus],
    cache: pathlib.Path,
    engine: str,
    commit: Optional[str],
    jobs: Optional[int],
) -> None:
    """Run the steps of the day, and set its status."""
    fresh = job.document['rerun_of'] is None
    # fetch the branch, and choose the commit
    if job.command('fetch', ['git', 'fetch', REMOTE], cwd=repo):
        return job.end(ERROR, 'the fetch failed')
    if fresh:
        listed = [
            'gh',
            'run',
            'list',
            '--branch',
            BRANCH,
            '--event',
            'push',
            '--limit',
            f'{_RUNS}',
            '--json',
            'headSha,workflowName,status,conclusion,createdAt',
        ]
        if job.command('runs', listed, cwd=repo, read=True):
            return job.end(ERROR, 'gh could not list the runs of CI')
        history = ['git', 'rev-list', f'{REMOTE}/{BRANCH}']
        if job.command('commits', history, cwd=repo, read=True):
            return job.end(ERROR, f'git could not list the commits of {BRANCH}')
        commit = newest(json.loads(job.output('runs')), job.output('commits').split())
        if commit is None:
            reason = f'no commit of {BRANCH} passed every workflow of CI'
            return job.end(SKIPPED, reason)
    else:
        resolved = ['git', 'rev-parse', '--verify', f'{commit}^{{commit}}']
        if job.command('commits', resolved, cwd=repo, read=True):
            return job.end(ERROR, f'{commit} names no commit')
        commit = job.output('commits').strip()
    job.document['commit'] = commit
    # another gate holds the work folder every gate of the host shares
    if os.path.lexists(job.gate):
        return _held(job)
    (job.root / _DAILY / _HELD).unlink(missing_ok=True)
    # check the commit out in the job's worktree and build it there
    if job.step('checkout', functools.partial(_checkout, repo, job.tree, commit)):
        return job.end(ERROR, f'the job could not check {commit} out')
    build = ['cargo', 'build', '--release', '--locked']
    if job.command('build', build, cwd=job.tree):
        return job.end(ERROR, f'the build of {commit} failed')
    differs = binary.changed(job.tree)
    if differs:
        return job.end(ERROR, f'{job.tree} differs from {commit} at {differs!r}')
    built = job.tree / 'target' / 'release' / 'wiki'
    probe = [f'{built}', '--version']
    trace = job.day / 'trace.jsonl'
    (job.day / _HOME).mkdir()
    places = {side.TRACE: f'{trace}', 'HOME': f'{job.day / _HOME}'}
    if job.command('version', probe, cwd=job.day, env=places):
        return job.end(ERROR, 'the binary did not print its version')
    record = json.loads(trace.read_text(encoding='utf-8').splitlines()[-1])
    job.document['build'] = record['build']
    # make the harness's venv and the oracle's, then clone the corpora
    if job.command('sync', ['uv', 'sync', '--only-group', 'parity'], cwd=job.tree):
        return job.end(ERROR, 'uv could not make the venv of the harness')
    if job.command('oracle', [*_HARNESS, 'oracle', 'ensure'], cwd=job.tree):
        return job.end(ERROR, 'oracle ensure failed')
    held = tomllib.loads((job.tree / 'parity' / 'oracle.toml').read_text('utf-8'))
    job.document['oracle'] = held['commit']
    if fresh:
        if job.step('clone', functools.partial(_clone, job, corpora)):
            return job.end(ERROR, 'the corpora could not be cloned')
    # another gate may have taken the work folder while the day built
    if os.path.lexists(job.gate):
        return _held(job)
    # run the gate, and keep the trees of one that failed
    pace = [] if jobs is None else ['--jobs', f'{jobs}']
    gated = [
        *_HARNESS,
        'gate',
        'daily',
        '--engine',
        engine,
        '--corpora',
        job.document['corpora'],
        '--cache',
        f'{cache}',
        '--now',
        job.document['now'],
        *pace,
        '--work',
        f'{job.gate}',
        '--out',
        f'{job.day / _RESULTS}',
    ]
    codes = [job.command('gate', gated, cwd=job.tree)]
    _keep(job, results=_RESULTS, left=_LEFT)
    if fresh:
        job.document['seeds'] = _seeds(job.day / _RESULTS)
        job.document['merges'] = _merges(job.day / _RESULTS)
    # a rerun holds the build to the day's own seeds and merges too
    else:
        codes += _again(job, cache=cache, engine=engine, jobs=jobs)
    # keep the gate's layers, as its own result file holds them
    path = job.day / _RESULTS / 'gate.json'
    rows = []
    if path.is_file():
        rows = json.loads(path.read_text(encoding='utf-8'))['layers']
    for row in rows:
        kept = {key: row[key] for key in _LAYER}
        kept['steps'] = [{key: step[key] for key in _STEP} for step in row['steps']]
        job.document['layers'].append(kept)
    job.document['differences'] = _count(job.day)
    job.document['disk']['day'] = _size(job.day)
    # a step that a signal ended has a negative code, which is an error like
    # any code above 1, as a layer of the gate counts it
    if set(codes) - {0, 1}:
        return job.end(ERROR, 'a layer or a step ended in an error')
    if 1 in codes:
        reason = 'a layer showed a result that is not the expected one'
        return job.end(DIFFERENCES, reason)
    return job.end(PASSED)


def _again(
    job: _Job,
    *,
    cache: pathlib.Path,
    engine: str,
    jobs: Optional[int],
) -> list[int]:
    """Run the stored day's perturbation seeds and merges; return the exit codes.

    The gate draws a fresh seed for each corpus and replays only the merges
    its cache does not hold, so it would hold a new build to neither. Each
    seed therefore runs as a command of its own, and the merges of the day
    run on the engine against the entries the day's gate stored. The merges
    run in the gate's work folder, where the cache finds them; while another
    gate holds it, they do not run, and their step ends in an error.
    """
    codes = []
    shared = ['--corpora', job.document['corpora'], '--now', job.document['now']]
    for label, seed in job.document['seeds'].items():
        argv = [
            *_HARNESS,
            'perturb',
            'corpus',
            '--engine',
            engine,
            *shared,
            '--corpus',
            label,
            '--seed',
            f'{seed}',
            '--work',
            f'{job.day / _WORK / label}',
            '--out',
            f'{job.day / _SEEDED / label}',
        ]
        codes.append(job.command(f'seeded-{label}', argv, cwd=job.tree))
    commits = [commit for rows in job.document['merges'].values() for commit in rows]
    if commits and os.path.lexists(job.gate):

        def held(log: IO[bytes]) -> int:
            """Log that another gate holds the work folder; return 2."""
            log.write(f'{job.gate} exists: another gate holds it\n'.encode())
            return 2

        codes.append(job.step(_MERGES, held))
    elif commits:
        pace = [] if jobs is None else ['--jobs', f'{jobs}']
        argv = [
            *_HARNESS,
            'merges',
            '--engine',
            engine,
            *shared,
            '--cache',
            f'{cache}',
            *(part for commit in commits for part in ('--commit', commit)),
            *pace,
            '--at',
            f'{job.gate / _AT}',
            '--work',
            f'{job.day / _WORK / _MERGES}',
            '--out',
            f'{job.day / _MERGES}',
        ]
        codes.append(job.command(_MERGES, argv, cwd=job.tree))
        _keep(job, results=_MERGES, left=f'{_MERGES}-work')
    return codes


def _corpora(
    stored: Optional[Mapping[str, Any]],
    corpora: Optional[pathlib.Path],
) -> dict[str, Corpus]:
    """Return the corpora of the day: a stored day's clones, or the file's checkouts.

    Raises:
        ValueError: If a stored day kept no corpora file, if a fresh day
            names none, or if a corpora file breaks a rule of
            :func:`parity.config.load_corpora` or declares no corpus.

    """
    path = corpora
    if stored is not None:
        if not stored.get('corpora'):
            raise ValueError('The stored day kept no clones: its gate never ran.')
        path = pathlib.Path(stored['corpora'])
    if path is None:
        raise ValueError('A fresh day takes a corpora file.')
    declared = config.load_corpora(path)
    if not declared:
        raise ValueError(f'{path} declares no corpus.')
    return declared


def _refuse(
    *,
    work: pathlib.Path,
    repo: pathlib.Path,
    cache: pathlib.Path,
    out: pathlib.Path,
    day: pathlib.Path,
    corpora: Mapping[str, Corpus],
) -> None:
    """Refuse the paths of a day before a step runs.

    The job writes below the work root, its worktree, the day and the gate's
    work, the gate writes the cache, and the job writes the result file. So
    the root must be a private folder that is no link, none of them may lie
    in a checkout the job reads, and a day is never written over.

    Raises:
        ValueError: If a path is refused.

    """
    if os.path.islink(work) or not work.is_dir():
        raise ValueError(f'Work root {work} is no folder.')
    root = work.resolve()
    if stat.S_IMODE(root.stat().st_mode) & 0o077:
        raise ValueError(
            f'Work root {root} is open to other users; the corpora are private'
            f' (chmod 700 {root}).'
        )
    checkouts = [repo, *(corpus.checkout.resolve() for corpus in corpora.values())]
    for path in (root, cache, out.resolve()):
        for checkout in checkouts:
            if (path == checkout) or (checkout in path.parents):
                raise ValueError(f'{path} lies in the checkout {checkout}.')
    if os.path.lexists(out):
        raise ValueError(f'Result file {out} exists; a day is never written over.')
    if os.path.lexists(day):
        raise ValueError(f'Day {day} exists; a day is never written over.')


def _refuse_clones(
    stored: Mapping[str, Any],
    corpora: Mapping[str, Corpus],
    *,
    days: pathlib.Path,
) -> None:
    """Refuse a stored day of another work root, or whose corpora are not its clones.

    Raises:
        ValueError: If the stored day is no folder of ``days``, or if a
            corpus's checkout lies outside it.

    """
    day = pathlib.Path(stored['day']).resolve()
    if day.parent != days:
        raise ValueError(
            f'The stored day {day} is no day of the work root, which keeps its'
            f' days in {days}.'
        )
    for corpus in corpora.values():
        if day not in corpus.checkout.resolve().parents:
            raise ValueError(
                f'Corpus {corpus.label!r} of the stored day is {corpus.checkout},'
                f' which is no clone the day kept in {day}.'
            )


@contextlib.contextmanager
def _locked(path: pathlib.Path) -> Iterator[None]:
    """Hold the job's lock while the block runs.

    Raises:
        ValueError: If another job holds it.

    """
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, 'a') as handle:
        try:
            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise ValueError(f'Another daily job holds {path}.') from None
        yield


def _renice() -> None:
    """Make the job, and every process it starts, at least :data:`_NICE` nice."""
    current = os.nice(0)
    if current < _NICE:
        os.nice(_NICE - current)


def _checkout(
    repo: pathlib.Path,
    tree: pathlib.Path,
    commit: str,
    log: IO[bytes],
) -> int:
    """Check ``commit`` out detached in the job's worktree; return the exit code.

    The worktree is made from the repository the first time. After that it
    must be one of the repository's worktrees with nothing changed, so a
    build of it is a build of the commit.
    """
    if not tree.exists():
        # NOTE: --force takes the path back when git still lists a worktree
        #   whose folder was deleted
        cmd = ['git', '-C', f'{repo}', 'worktree', 'add', '--force', '--detach']
        return _logged([*cmd, f'{tree}', commit], log)
    common = ['rev-parse', '--path-format=absolute', '--git-common-dir']
    mine = oracle._git(common, cwd=tree)
    theirs = oracle._git(common, cwd=repo)
    if mine != theirs:
        raise ValueError(f'{tree} is no worktree of {repo}.')
    status = ['--no-optional-locks', 'status', '--porcelain', '-uall']
    changed = oracle._git(status, cwd=tree)
    if changed:
        raise ValueError(f'{tree} holds changes:\n{changed}')
    return _logged(['git', '-C', f'{tree}', 'checkout', '--detach', commit], log)


def _clone(job: _Job, corpora: Mapping[str, Corpus], log: IO[bytes]) -> int:
    """Clone each checkout once and write the corpora file of the clones.

    A clone takes the labels of the corpora that share its checkout as its
    name. The size the clones show counts every block they share with their
    checkouts again, so the fall in the volume's free space while they are
    made is recorded beside it: an estimate, since every other process that
    writes to the volume meanwhile counts in it too.
    """
    folder = job.day / _CLONES
    folder.mkdir()
    shared: dict[pathlib.Path, list[str]] = {}
    for label, corpus in corpora.items():
        shared.setdefault(corpus.checkout.resolve(), []).append(label)
    free = shutil.disk_usage(folder).free
    text = []
    for checkout, labels in shared.items():
        target = folder / '+'.join(sorted(labels))
        log.write(f'{checkout} -> {target}\n'.encode())
        snapshot.snapshot(checkout, target)
        for label in labels:
            job.document['clones'][label] = f'{target}'
            relpath = f'{target.relative_to(job.day)}'
            text.append(
                f'[{json.dumps(label)}]\ncheckout = {json.dumps(relpath)}\n'
                f'root = {json.dumps(corpora[label].root)}\n'
            )
    path = job.day / _CORPORA
    path.write_text('\n'.join(text), encoding='utf-8')
    job.document['corpora'] = f'{path}'
    job.document['disk']['clones'] = _size(folder)
    job.document['disk']['taken'] = free - shutil.disk_usage(folder).free
    return 0


def _keep(job: _Job, *, results: str, left: str) -> None:
    """Move what a step left in the gate's work folder into the day's ``left``.

    A gate that passed leaves nothing there, and merges that passed leave
    the folder empty. A step that failed leaves its trees, which the next
    gate would refuse to start beside. The step makes its results folder,
    the day's ``results``, only once it has found no other gate's work
    folder in its way, so the folder is the step's only when that exists: a
    folder another gate made stays where it is.
    """
    if os.path.lexists(job.gate) and (job.day / results).is_dir():
        shutil.move(job.gate, job.day / left)
        job.document['kept'].append(f'{job.day / left}')


def _held(job: _Job) -> None:
    """End a day whose gate's work folder another gate holds.

    The day is skipped, and a note in the job's folder says so. The next
    check that finds the folder held again ends its day in an error: a gate
    that was cut short leaves the folder for good, and a day skipped for
    that every time would hide that the job no longer gates.
    """
    note = job.root / _DAILY / _HELD
    if note.exists():
        reason = (
            f'{job.gate} exists, as it did when the job last looked: a gate that'
            f' was cut short may have left it'
        )
        return job.end(ERROR, reason)
    note.touch()
    return job.end(SKIPPED, f'{job.gate} exists: another gate holds it')


def _seeds(results: pathlib.Path) -> dict[str, int]:
    """Return the seed the gate's perturbation drew for each corpus."""
    seeds = {}
    for path in sorted((results / _PERTURBED).glob('*/perturb.json')):
        first, *_ = json.loads(path.read_text(encoding='utf-8'))['seeds']
        seeds[path.parent.name] = first
    return seeds


def _merges(results: pathlib.Path) -> dict[str, list[str]]:
    """Return the merges the gate replayed on the engine, by history."""
    merges = {}
    for path in sorted((results / _REPLAYED).glob('*.json')):
        rows = json.loads(path.read_text(encoding='utf-8'))['merges']
        merges[path.stem] = [row['commit'] for row in rows]
    return merges


def _count(day: pathlib.Path) -> int:
    """Return how many differences the result files below ``day`` hold.

    Every result file of the harness lists the differences of a stage, a
    run or a merge under ``differences``; a count under that key sums a
    list another file holds, and is left out. A merge's row lists each
    difference of its stages again, so its stages add none.
    """

    def walk(item: Any) -> int:
        """Return the length of every list of differences in ``item``."""
        if isinstance(item, dict):
            here = item.get('differences')
            if not isinstance(here, list):
                return sum(walk(value) for value in item.values())
            rest = (value for key, value in item.items() if key != 'stages')
            return len(here) + sum(walk(value) for value in rest)
        if isinstance(item, list):
            return sum(walk(value) for value in item)
        return 0

    total = 0
    for name in (_RESULTS, _SEEDED, _MERGES):
        for path in sorted((day / name).rglob('*.json')):
            total += walk(json.loads(path.read_text(encoding='utf-8')))
    return total


def _size(path: pathlib.Path) -> Optional[int]:
    """Return the bytes the files below ``path`` take, by ``du``.

    ``None`` when ``du`` fails, as on a file a test of v1 left unreadable in
    a failed gate's trees: its total would leave that file out, and a
    figure for the disk is no reason to end a day in an error.
    """
    if not path.exists():
        return 0
    result = subprocess.run(['du', '-sk', f'{path}'], capture_output=True, text=True)
    if result.returncode != 0:
        return None
    kibibytes, _ = result.stdout.split(maxsplit=1)
    return int(kibibytes) * 1024


def _environment() -> dict[str, str]:
    """Return the environment of a step: the job's, less what names its venv."""
    return {key: value for key, value in os.environ.items() if key not in _FOREIGN}


def _logged(cmd: Sequence[str], log: IO[bytes]) -> int:
    """Run ``cmd`` with its output in the log, and return its exit code."""
    line = ' '.join(cmd)
    log.write(f'$ {line}\n'.encode())
    log.flush()
    result = subprocess.run(
        cmd,
        env=_environment(),
        stdin=subprocess.DEVNULL,
        stdout=log,
        stderr=subprocess.STDOUT,
    )
    return result.returncode


def _instant() -> str:
    """Return the instant on the clock, in UTC to the second."""
    return dt.datetime.now(dt.UTC).isoformat(timespec='seconds')
