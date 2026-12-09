"""Test the ``parity.daily`` module.

The job runs on a real repository, with a remote that holds the branch, and
on real checkouts that it clones. ``gh``, ``cargo`` and ``uv`` are stand-ins:
one program, by the name it is called under, that answers from a file the
test writes. Through ``uv`` it is also the harness of the job's worktree, whose
``gate daily`` writes the result files of a gate as the test asks.
"""

from __future__ import annotations

import fcntl
import json
import os
import pathlib
import subprocess
import sys
from collections.abc import Mapping, Sequence
from typing import Any, Optional

import pytest

from parity import __main__ as cli, config, daily

from .conftest import VERSION, _git, _needs_git

__all__ = [
    'test_newest_commit_is_the_first_on_which_every_workflow_passed',
    'test_day_runs_the_gate_on_kept_clones_and_a_rerun_runs_it_again',
    'test_status_of_a_day_follows_every_command_it_ran',
    'test_failed_step_ends_the_day_in_an_error',
    'test_day_with_nothing_to_run_is_skipped',
    'test_job_leaves_a_gate_work_folder_it_did_not_make',
    'test_build_that_is_no_build_of_its_commit_ends_the_day',
    'test_job_refuses_a_path_before_a_step_runs',
]

# the oracle commit the branch's oracle file names
_ORACLE = 'b' * 40
# the seed the stand-in gate draws for the first corpus, one more for each
# corpus after it, and the one merge it replays on the engine
_SEED = 100
_MERGE = 'c' * 40
# the stand-in of gh, cargo and uv: it reads what to answer from the file
# beside it and adds each call to the list beside that; a step is named by
# the tool or by the harness command uv runs (see _answer)
_STANDIN = """#!{python}
import json, os, pathlib, shutil, signal, subprocess, sys, tomllib
here = pathlib.Path(__file__).parent
held = json.loads((here / 'answers.json').read_text())
name = pathlib.Path(sys.argv[0]).name
args = sys.argv[1:]
with open(here / 'calls.jsonl', 'a') as handle:
    handle.write(json.dumps([name, args, os.getcwd()]) + chr(10))
def option(flag):
    return args[args.index(flag) + 1]
if name in ('gh', 'cargo'):
    step = name
else:
    command = args[args.index('parity') + 1:] if args[:1] == ['run'] else args
    step = command[0]
code = held['codes'].get(step, 0)
if step in held['grab']:
    pathlib.Path(held['grab'][step]).mkdir(exist_ok=True)
if step == 'gh':
    print('warning: a notice on stderr', file=sys.stderr)
    print(json.dumps(held['runs']))
    sys.exit(code)
if step == 'cargo':
    built = pathlib.Path('target', 'release')
    built.mkdir(parents=True, exist_ok=True)
    commit = subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
    record = {{'engine': 'rust', 'version': {version!r}, 'build': commit}}
    lines = [
        '#!{python}',
        'import os',
        'trace = open(os.environ["WIKI_TRACE"], "a")',
        f'trace.write({{json.dumps(record)!r}} + chr(10))',
        'print(%r)' % record['version'],
    ]
    (built / 'wiki').write_text(chr(10).join(lines) + chr(10))
    (built / 'wiki').chmod(0o755)
    if held['touch']:
        pathlib.Path('crates', 'touched.rs').write_text('// edited' + chr(10))
    sys.exit(code)
if step in ('sync', 'oracle'):
    sys.exit(code)
out = pathlib.Path(option('--out'))
if step == 'gate':
    # the gate refuses a work folder that exists, and only then makes its
    # results folder; it removes its work folder when it passed
    work = pathlib.Path(option('--work'))
    if os.path.lexists(work):
        print(f'Work folder {{work}} exists; the gate makes it new.', file=sys.stderr)
        sys.exit(2)
    out.mkdir(parents=True, exist_ok=True)
    (work / 'matrix').mkdir(parents=True)
    corpora = pathlib.Path(option('--corpora'))
    labels = list(tomllib.loads(corpora.read_text()))
    layers = []
    for name, part in (('oracle', 'oracle'), ('matrix', 'corpora')):
        step = {{'name': name, 'code': 0, 'seconds': 1.0, 'cpu': 2.0, 'argv': []}}
        ended = code if name == 'matrix' else 0
        layer = {{'name': name, 'part': part, 'exit': ended, 'steps': [step]}}
        layers.append({{**layer, 'seconds': 1.0, 'cpu': 2.0}})
    gate = {{'gate': 'daily', 'layers': layers}}
    (out / 'gate.json').write_text(json.dumps(gate))
    # a summary that counts the differences of a file beside it
    for index, label in enumerate(labels):
        folder = out / 'perturb-corpus-engine' / label
        folder.mkdir(parents=True)
        drawn = {{'seeds': [{seed} + index], 'differences': 9}}
        (folder / 'perturb.json').write_text(json.dumps(drawn))
    found = [{{'path': 'page.md'}}] * held['differences']
    # a merge's row lists the differences of its stages again
    folder = out / 'merges-engine'
    folder.mkdir()
    rows = [{{'differences': found}}]
    row = {{'commit': {merge!r}, 'stages': rows, 'differences': found}}
    (folder / 'history.json').write_text(json.dumps({{'merges': [row]}}))
    stages = {{'stages': [{{'differences': found}}]}}
    folder = out / 'matrix' / labels[0]
    folder.mkdir(parents=True)
    (folder / (labels[0] + '.json')).write_text(json.dumps(stages))
    if held['signal']:
        os.kill(os.getpid(), signal.SIGKILL)
    if code == 0:
        shutil.rmtree(work)
    sys.exit(code)
out.mkdir(parents=True, exist_ok=True)
(out / 'result.json').write_text(json.dumps({{'differences': []}}))
sys.exit(code)
"""


@pytest.mark.parametrize(
    argnames=('runs', 'expected'),
    argvalues=[
        pytest.param(
            [
                *(('new', name, 'completed', 'success', 2) for name in daily.WORKFLOWS),
                *(('old', name, 'completed', 'success', 1) for name in daily.WORKFLOWS),
            ],
            'new',
            id='newest-passed',
        ),
        pytest.param(
            [
                *(
                    ('new', name, 'completed', 'success', 2)
                    for name in daily.WORKFLOWS[1:]
                ),
                ('new', 'build', 'in_progress', '', 2),
                *(('old', name, 'completed', 'success', 1) for name in daily.WORKFLOWS),
            ],
            'old',
            id='newest-still-running',
        ),
        pytest.param(
            [
                *(
                    ('new', name, 'completed', 'success', 2)
                    for name in daily.WORKFLOWS[1:]
                ),
                *(('old', name, 'completed', 'success', 1) for name in daily.WORKFLOWS),
            ],
            'old',
            id='newest-missing-a-workflow',
        ),
        pytest.param(
            [
                *(('new', name, 'completed', 'success', 2) for name in daily.WORKFLOWS),
                ('new', 'lint', 'completed', 'failure', 3),
            ],
            None,
            id='newest-run-of-a-workflow-failed',
        ),
        pytest.param(
            [
                *(('new', name, 'completed', 'success', 2) for name in daily.WORKFLOWS),
                ('new', 'lint', 'completed', 'failure', 1),
            ],
            'new',
            id='failure-run-again-and-passed',
        ),
    ],
)
def test_newest_commit_is_the_first_on_which_every_workflow_passed(
    runs: Sequence[tuple[str, str, str, str, int]],
    expected: str,
) -> None:
    """A commit passes when the newest run of each workflow there succeeded."""
    rows = [
        {
            'headSha': commit,
            'workflowName': name,
            'status': status,
            'conclusion': conclusion,
            'createdAt': f'2026-12-0{hour}T00:00:00Z',
        }
        for commit, name, status, conclusion, hour in runs
    ]
    assert daily.newest(rows, ['new', 'old']) == expected


@_needs_git
def test_day_runs_the_gate_on_kept_clones_and_a_rerun_runs_it_again(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    """A day builds the newest passing commit and gates fresh clones it keeps.

    Each step is recorded with its exit code, in order, and the result holds
    what a rerun needs. The rerun builds another commit and runs the gate on
    the kept clones at the day's instant, then the day's seeds and merges. A
    later day on the same commit takes fresh clones in the same worktree. No
    checkout the job reads is written, and the job runs nice.
    """
    place = _place(tmp_path, monkeypatch)
    old, new = place['commits']
    _answer(place, runs=_passed(old, new))
    before = _listing(place['checkouts'])
    out = tmp_path / 'results' / '2026-12-07.json'
    assert cli.main([*_argv(place), '--out', f'{out}']) == 0
    printed = capsys.readouterr().out
    assert f'daily: passed on {new[:12]}' in printed
    assert 'the stored days hold' in printed
    assert place['niceness'] == [daily._NICE]
    document = json.loads(out.read_text('utf-8'))
    steps = [step['name'] for step in document['steps']]
    ran = ['fetch', 'runs', 'commits', 'checkout', 'build', 'version', 'sync']
    assert steps == [*ran, 'oracle', 'clone', 'gate']
    assert all(step['exit'] == 0 for step in document['steps'])
    assert (document['status'], document['reason']) == (daily.PASSED, None)
    assert (document['commit'], document['build']) == (new, new)
    assert document['oracle'] == _ORACLE
    assert document['now'] == cli._NOW
    assert document['kept'] == []
    # one clone for each checkout, named by the corpora it holds, and a
    # corpora file that names the clones alone
    day = place['root'] / 'daily' / 'days' / '2026-12-07'
    clones = {label: pathlib.Path(path) for label, path in document['clones'].items()}
    shared = day / 'corpora' / 'one+two'
    assert clones == {'one': shared, 'two': shared, 'three': day / 'corpora' / 'three'}
    assert all((path / '.git').is_dir() for path in clones.values())
    declared = config.load_corpora(pathlib.Path(document['corpora']))
    named = {label: corpus.checkout.resolve() for label, corpus in declared.items()}
    assert named == {label: path.resolve() for label, path in clones.items()}
    labels = ['one', 'two', 'three']
    assert document['seeds'] == {label: _SEED + i for i, label in enumerate(labels)}
    assert document['merges'] == {'history': [_MERGE]}
    assert document['layers'][1]['name'] == 'matrix'
    assert document['disk']['clones'] > 0
    # the gate ran the commit's harness in the job's worktree, on the clones
    gate = _calls(place, 'gate')[-1]
    assert gate['cwd'] == f'{place["root"] / "daily" / "tree"}'
    assert _option(gate['args'], '--corpora') == document['corpora']
    assert _option(gate['args'], '--work') == f'{place["root"] / "gate"}'
    assert _option(gate['args'], '--now') == cli._NOW
    assert _listing(place['checkouts']) == before
    # the stored day runs again on the other commit
    again = tmp_path / 'results' / '2026-12-08.json'
    argv = ['--rerun', f'{out}', '--commit', old[:7], '--out', f'{again}']
    assert cli.main([*_argv(place, corpora=False), *argv]) == 0
    rerun = json.loads(again.read_text('utf-8'))
    assert (rerun['job'], rerun['commit'], rerun['build']) == ('rerun', old, old)
    assert rerun['rerun_of'] == f'{out.resolve()}'
    for name in ('now', 'corpora', 'clones', 'seeds', 'merges'):
        assert rerun[name] == document[name]
    steps = [step['name'] for step in rerun['steps']]
    assert steps[-5:] == ['gate', 'seeded-one', 'seeded-three', 'seeded-two', 'merges']
    gate = _calls(place, 'gate')[-1]
    assert _option(gate['args'], '--corpora') == document['corpora']
    assert _option(_calls(place, 'perturb')[0]['args'], '--seed') == f'{_SEED}'
    merges = _calls(place, 'merges')[-1]['args']
    assert _option(merges, '--commit') == _MERGE
    assert _option(merges, '--at') == f'{place["root"] / "gate" / "at"}'
    # a later day on the same commit clones afresh in the same worktree
    later = tmp_path / 'results' / '2026-12-09.json'
    assert cli.main([*_argv(place), '--out', f'{later}']) == 0
    third = json.loads(later.read_text('utf-8'))
    assert (third['status'], third['commit']) == (daily.PASSED, new)
    assert set(third['clones'].values()).isdisjoint(document['clones'].values())


@_needs_git
@pytest.mark.parametrize(
    argnames=('job', 'answers', 'status', 'kept'),
    argvalues=[
        pytest.param(
            'daily',
            {'codes': {'gate': 1}, 'differences': 3},
            daily.DIFFERENCES,
            True,
            id='gate-differences',
        ),
        pytest.param(
            'daily',
            {'codes': {'gate': 2}},
            daily.ERROR,
            True,
            id='gate-error',
        ),
        pytest.param('daily', {'signal': True}, daily.ERROR, True, id='gate-killed'),
        pytest.param(
            'rerun',
            {'signal': True},
            daily.ERROR,
            True,
            id='rerun-gate-killed',
        ),
        pytest.param(
            'rerun',
            {'codes': {'perturb': 1}},
            daily.DIFFERENCES,
            False,
            id='rerun-seed-differences',
        ),
        pytest.param(
            'rerun',
            {'codes': {'merges': 2}},
            daily.ERROR,
            False,
            id='rerun-merges-error',
        ),
    ],
)
def test_status_of_a_day_follows_every_command_it_ran(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    job: str,
    answers: Mapping[str, Any],
    status: str,
    kept: bool,
) -> None:
    """A day is an error when any command ended so, or a signal ended it.

    It shows differences when one exited 1 and none ended otherwise. The
    count sums every list of differences in the result files, here a
    matrix's and a merge's; a count a summary holds, and a merge's stages,
    are not counted again. The trees a failed gate left move
    into the day, so the next day's gate can start.
    """
    place = _place(tmp_path, monkeypatch)
    _answer(place, runs=_passed(*place['commits']))
    out = tmp_path / 'day.json'
    argv = [*_argv(place), '--out', f'{out}']
    if job == 'rerun':
        assert cli.main(argv) == 0
        out = tmp_path / 'rerun.json'
        argv = [*_argv(place, corpora=False), '--out', f'{out}']
        argv += ['--rerun', f'{tmp_path / "day.json"}', '--commit', place['commits'][0]]
    _answer(place, runs=_passed(*place['commits']), **answers)
    assert cli.main(argv) == daily.CODES[status]
    document = json.loads(out.read_text('utf-8'))
    differences = 2 * answers.get('differences', 0)
    assert (document['status'], document['differences']) == (status, differences)
    assert not (place['root'] / 'gate').exists()
    left = place['root'] / 'daily' / 'days' / out.stem / 'gate-work'
    assert document['kept'] == ([f'{left}'] if kept else [])
    assert (left / 'matrix').is_dir() == kept


@_needs_git
@pytest.mark.parametrize(
    argnames=('failed', 'step', 'reason'),
    argvalues=[
        ('fetch', 'fetch', 'the fetch failed'),
        ('gh', 'runs', 'gh could not list the runs of CI'),
        ('cargo', 'build', 'the build of'),
        ('sync', 'sync', 'uv could not make the venv'),
        ('oracle', 'oracle', 'oracle ensure failed'),
    ],
)
def test_failed_step_ends_the_day_in_an_error(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    failed: str,
    step: str,
    reason: str,
) -> None:
    """A step that fails ends the day there, in an error that names it, ungated."""
    place = _place(tmp_path, monkeypatch)
    _answer(place, runs=_passed(*place['commits']), codes={failed: 1})
    if failed == 'fetch':
        missing = tmp_path / 'missing.git'
        _git(place['repo'], 'remote', 'set-url', daily.REMOTE, f'{missing}')
    out = tmp_path / 'day.json'
    assert cli.main([*_argv(place), '--out', f'{out}']) == 2
    document = json.loads(out.read_text('utf-8'))
    assert document['status'] == daily.ERROR
    assert reason in document['reason']
    *_, last = document['steps']
    assert last['name'] == step
    assert last['exit'] != 0


@_needs_git
@pytest.mark.parametrize('held', [False, True], ids=['no-commit-passed', 'gate-held'])
def test_day_with_nothing_to_run_is_skipped(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    held: bool,
) -> None:
    """A day with no passing commit, or whose gate folder another gate holds, skips.

    It builds nothing and clones nothing, and says why. A gate folder still
    held when the job next looks ends that day in an error, since a gate cut
    short leaves its folder for good; once it is gone, the day runs.
    """
    place = _place(tmp_path, monkeypatch)
    old, new = place['commits']
    runs = _passed(old, new) if held else _passed()
    _answer(place, runs=runs)
    if held:
        (place['root'] / 'gate').mkdir()
    out = tmp_path / 'day.json'
    assert cli.main([*_argv(place), '--out', f'{out}']) == 0
    document = json.loads(out.read_text('utf-8'))
    assert document['status'] == daily.SKIPPED
    reason = 'another gate holds it' if held else 'passed every workflow'
    assert reason in document['reason']
    assert [step['name'] for step in document['steps']] == ['fetch', 'runs', 'commits']
    assert not (place['root'] / 'daily' / 'tree').exists()
    # the job looks again on its next day
    again = tmp_path / 'again.json'
    expected = daily.ERROR if held else daily.SKIPPED
    assert cli.main([*_argv(place), '--out', f'{again}']) == daily.CODES[expected]
    assert json.loads(again.read_text('utf-8'))['status'] == expected
    if held:
        (place['root'] / 'gate').rmdir()
        last = tmp_path / 'last.json'
        assert cli.main([*_argv(place), '--out', f'{last}']) == 0
        assert json.loads(last.read_text('utf-8'))['status'] == daily.PASSED


@_needs_git
@pytest.mark.parametrize(
    argnames=('job', 'grabbed', 'status', 'step'),
    argvalues=[
        pytest.param('daily', 'oracle', daily.SKIPPED, 'clone', id='before-the-gate'),
        pytest.param('daily', 'gate', daily.ERROR, 'gate', id='at-the-gate'),
        pytest.param('rerun', 'perturb', daily.ERROR, 'merges', id='before-the-merges'),
    ],
)
def test_job_leaves_a_gate_work_folder_it_did_not_make(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    job: str,
    grabbed: str,
    status: str,
    step: str,
) -> None:
    """A gate that takes the shared work folder while a day runs keeps it.

    The job looks again just before its gate and skips the day; a gate of
    the job that finds the folder taken refuses it and makes no results,
    so the job moves nothing; a rerun runs no merges in it.
    """
    place = _place(tmp_path, monkeypatch)
    gate = place['root'] / 'gate'
    _answer(place, runs=_passed(*place['commits']))
    out = tmp_path / 'day.json'
    argv = [*_argv(place), '--out', f'{out}']
    if job == 'rerun':
        assert cli.main(argv) == 0
        out = tmp_path / 'rerun.json'
        argv = [*_argv(place, corpora=False), '--out', f'{out}']
        argv += ['--rerun', f'{tmp_path / "day.json"}', '--commit', place['commits'][0]]
    _answer(place, runs=_passed(*place['commits']), grab={grabbed: f'{gate}'})
    assert cli.main(argv) == daily.CODES[status]
    document = json.loads(out.read_text('utf-8'))
    assert document['status'] == status
    *_, last = document['steps']
    assert last['name'] == step
    assert gate.is_dir()
    assert document['kept'] == []
    assert not list((place['root'] / 'daily' / 'days' / out.stem).glob('*-work'))
    assert not _calls(place, 'merges')


@_needs_git
@pytest.mark.parametrize(
    argnames=('dirty', 'reason'),
    argvalues=[
        ('build', 'differs from'),
        ('tree', 'could not check'),
    ],
)
def test_build_that_is_no_build_of_its_commit_ends_the_day(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    dirty: str,
    reason: str,
) -> None:
    """A build tree that differs from its commit ends the day in an error, ungated.

    The build may change a file of the crates, or the tree may hold a
    change from before the day: either way the binary is no build of the
    commit the result would name.
    """
    place = _place(tmp_path, monkeypatch)
    old, new = place['commits']
    _answer(place, runs=_passed(old, new), touch=dirty == 'build')
    if dirty == 'tree':
        tree = place['root'] / 'daily' / 'tree'
        _git(place['repo'], 'worktree', 'add', '--detach', f'{tree}', old)
        (tree / 'crates' / 'lib.rs').write_text('// edited\n', encoding='utf-8')
    out = tmp_path / 'day.json'
    assert cli.main([*_argv(place), '--out', f'{out}']) == 2
    document = json.loads(out.read_text('utf-8'))
    assert document['status'] == daily.ERROR
    assert reason in document['reason']
    names = [step['name'] for step in document['steps']]
    assert 'gate' not in names
    assert 'clone' not in names
    if dirty == 'tree':
        *_, last = document['steps']
        log = pathlib.Path(last['log']).read_text('utf-8')
        assert 'holds changes' in log


@_needs_git
@pytest.mark.parametrize(
    argnames=('refusal', 'message'),
    argvalues=[
        ('open-root', 'is open to other users'),
        ('linked-root', 'is no folder'),
        ('root-in-checkout', 'lies in the checkout'),
        ('cache-in-checkout', 'lies in the checkout'),
        ('result-in-checkout', 'lies in the checkout'),
        ('result-exists', 'a day is never written over'),
        ('locked', 'Another daily job holds'),
        ('day-of-another-root', 'is no day of the work root'),
        ('live-rerun', 'which is no clone the day kept'),
    ],
)
def test_job_refuses_a_path_before_a_step_runs(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
    refusal: str,
    message: str,
) -> None:
    """A path the job could write a live checkout or a stored day through is refused.

    The job exits 2 with a message, and runs no step.
    """
    place = _place(tmp_path, monkeypatch)
    _answer(place, runs=_passed(*place['commits']))
    argv = [*_argv(place), '--out', f'{tmp_path / "day.json"}']
    if refusal == 'open-root':
        place['root'].chmod(0o755)
    if refusal == 'linked-root':
        link = tmp_path / 'link'
        link.symlink_to(place['root'])
        argv = [*argv, '--work', f'{link}']
    if refusal == 'root-in-checkout':
        root = place['checkouts'][0] / 'parity-root'
        root.mkdir(mode=0o700)
        argv = [*argv, '--work', f'{root}']
    if refusal == 'cache-in-checkout':
        argv = [*argv, '--cache', f'{place["checkouts"][0] / "cache"}']
    if refusal == 'result-in-checkout':
        argv = [*argv, '--out', f'{place["checkouts"][1] / "day.json"}']
    if refusal == 'result-exists':
        (tmp_path / 'day.json').write_text('{}\n', encoding='utf-8')
    if refusal in ('day-of-another-root', 'live-rerun'):
        # a stored day that names the live checkouts as its corpora: one
        # whose day encloses them, and one kept in the work root
        day = tmp_path
        if refusal == 'live-rerun':
            day = place['root'] / 'daily' / 'days' / 'stored'
        stored = tmp_path / 'stored.json'
        record = {'day': f'{day}', 'corpora': f'{place["corpora"]}'}
        stored.write_text(json.dumps(record), encoding='utf-8')
        argv = [*_argv(place, corpora=False), '--out', f'{tmp_path / "day.json"}']
        argv += ['--rerun', f'{stored}', '--commit', place['commits'][0]]
    lock = place['root'] / 'daily' / 'lock'
    lock.parent.mkdir(parents=True)
    with open(lock, 'a') as handle:
        if refusal == 'locked':
            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        with pytest.raises(SystemExit) as raised:
            cli.main(argv)
    assert raised.value.code == 2
    assert message in capsys.readouterr().err
    assert not (place['root'] / 'daily' / 'days').exists()
    assert not (place['bin'] / 'calls.jsonl').exists()


def _place(tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch) -> dict[str, Any]:
    """Make the repository, its remote, the checkouts, the stand-ins and the root.

    The remote's branch holds two commits, older first, each with a crate
    and the oracle file. Two corpora share one checkout and a third has
    one of its own.
    """
    # the remote, and a clone of it the job fetches in
    origin = tmp_path / 'origin.git'
    subprocess.run(['git', 'init', '-q', '--bare', f'{origin}'], check=True)
    seed = tmp_path / 'seed'
    seed.mkdir()
    _git(seed, 'init', '-q', '-b', daily.BRANCH)
    files = {
        '.gitignore': 'target/\n',
        'Cargo.toml': f'[workspace.package]\nversion = "{VERSION}"\n',
        'crates/lib.rs': '// the crate\n',
        'parity/oracle.toml': f'commit = "{_ORACLE}"\n',
    }
    commits = []
    for index in range(2):
        for relpath, text in files.items():
            path = seed / relpath
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding='utf-8')
        lib = seed / 'crates' / 'lib.rs'
        lib.write_text(f'// version {index}\n', encoding='utf-8')
        _git(seed, 'add', '-A')
        _git(seed, 'commit', '-q', '-m', f'commit {index}')
        commits.append(_git(seed, 'rev-parse', 'HEAD'))
    _git(seed, 'push', '-q', f'{origin}', daily.BRANCH)
    repo = tmp_path / 'repo'
    _git(tmp_path, 'clone', '-q', f'{origin}', f'{repo}')
    # the checkouts of the corpora
    checkouts = []
    for name in ('alpha', 'beta'):
        checkout = tmp_path / name
        (checkout / 'wiki' / '.wiki').mkdir(parents=True)
        (checkout / 'wiki' / '.wiki' / 'settings.json').write_text('{}\n', 'utf-8')
        _git(checkout, 'init', '-q')
        checkouts.append(checkout)
    corpora = tmp_path / 'corpora.toml'
    corpora.write_text(
        f'[one]\ncheckout = "{checkouts[0]}"\nroot = "wiki"\n'
        f'[two]\ncheckout = "{checkouts[0]}"\nroot = "wiki/sub"\n'
        f'[three]\ncheckout = "{checkouts[1]}"\nroot = "wiki"\n',
        encoding='utf-8',
    )
    # the stand-ins, first on the PATH
    folder = tmp_path / 'bin'
    folder.mkdir()
    text = _STANDIN.format(
        python=sys.executable,
        version=VERSION,
        seed=_SEED,
        merge=_MERGE,
    )
    for name in ('gh', 'cargo', 'uv'):
        (folder / name).write_text(text, encoding='utf-8')
        (folder / name).chmod(0o755)
    monkeypatch.setenv('PATH', f'{folder}{os.pathsep}{os.environ["PATH"]}')
    # the job renices its own process, which here is pytest's: a stand-in
    # keeps the niceness it asks for
    niceness = [0]

    def nice(increment: int) -> int:
        """Add ``increment`` to the stand-in niceness and return it."""
        niceness[0] += increment
        return niceness[0]

    monkeypatch.setattr(os, 'nice', nice)
    # the work root, private as the job requires
    root = tmp_path / 'root'
    root.mkdir(mode=0o700)
    return {
        'repo': repo,
        'commits': commits,
        'checkouts': checkouts,
        'corpora': corpora,
        'bin': folder,
        'root': root,
        'cache': tmp_path / 'cache',
        'niceness': niceness,
    }


def _answer(
    place: Mapping[str, Any],
    *,
    runs: Sequence[Mapping[str, str]],
    codes: Optional[Mapping[str, int]] = None,
    differences: int = 0,
    touch: bool = False,
    grab: Optional[Mapping[str, str]] = None,
    signal: bool = False,
) -> None:
    """Write what the stand-ins answer.

    ``codes`` gives the exit code of a step, by the tool or the harness
    command; ``grab`` a folder a step makes as it starts; ``signal`` kills
    the gate once it has written its results.
    """
    held = {
        'runs': runs,
        'codes': dict(codes or {}),
        'differences': differences,
        'touch': touch,
        'grab': dict(grab or {}),
        'signal': signal,
    }
    (place['bin'] / 'answers.json').write_text(json.dumps(held), encoding='utf-8')


def _passed(*commits: str) -> list[dict[str, str]]:
    """Return the runs of CI that pass each of ``commits``."""
    return [
        {
            'headSha': commit,
            'workflowName': name,
            'status': 'completed',
            'conclusion': 'success',
            'createdAt': '2026-12-07T00:00:00Z',
        }
        for commit in commits
        for name in daily.WORKFLOWS
    ]


def _argv(place: Mapping[str, Any], *, corpora: bool = True) -> list[str]:
    """Return the arguments of a day, but its result file."""
    argv = [
        'daily',
        '--repo',
        f'{place["repo"]}',
        '--cache',
        f'{place["cache"]}',
        '--work',
        f'{place["root"]}',
    ]
    if corpora:
        argv += ['--corpora', f'{place["corpora"]}']
    return argv


def _calls(place: Mapping[str, Any], command: str) -> list[dict[str, Any]]:
    """Return each call of the harness command ``command`` the stand-ins took."""
    calls = []
    path = place['bin'] / 'calls.jsonl'
    for line in path.read_text('utf-8').splitlines():
        name, args, cwd = json.loads(line)
        if (name == 'uv') and (args[:1] == ['run']):
            if args[args.index('parity') + 1] == command:
                calls.append({'args': args, 'cwd': cwd})
    return calls


def _option(args: Sequence[str], flag: str) -> str:
    """Return the value that follows ``flag`` in ``args``."""
    return args[args.index(flag) + 1]


def _listing(checkouts: Sequence[pathlib.Path]) -> list[tuple[str, int]]:
    """Return every path below the checkouts with its modification time."""
    return [
        (f'{path}', path.lstat().st_mtime_ns)
        for checkout in checkouts
        for path in sorted(checkout.rglob('*'))
    ]
