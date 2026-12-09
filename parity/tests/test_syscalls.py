"""Test the ``parity.syscalls`` module.

strace runs on Linux alone, where CI's ``syscalls`` job runs the count on
the built binary. What the count reads of strace's table, what it holds to
the record and how the record is written are held here on tables and
records written in each test, and the command runs end to end with a
stand-in strace that writes a table and runs nothing.
"""

from __future__ import annotations

import dataclasses
import json
import os
import pathlib
import shutil
import sys

import pytest

from parity import __main__ as cli, binary, oracle, syscalls

from .conftest import _build, _needs_git, _workspace

__all__ = [
    'test_count_reads_the_table_without_the_unsteady_calls',
    'test_judge_fails_a_count_that_moves_a_call_a_file_or_a_child',
    'test_counts_written_read_back_under_the_opening_comment',
    'test_count_of_a_command_no_run_counts_is_refused',
    'test_command_with_no_recorded_count_fails',
    'test_syscalls_command_holds_the_counts_to_the_record',
    'test_syscalls_command_writes_the_record',
    'test_syscalls_command_that_cannot_count_exits_2',
]

# a table as `strace -c -f` writes it: rows with and without errors, calls
# whose number turns on timing, and the total
_TABLE = """\
% time     seconds  usecs/call     calls    errors syscall
------ ----------- ----------- --------- --------- ----------------
 40.12    0.004012           2      2003           openat
 20.00    0.002000           1      2003           close
 12.00    0.001200           0      2410        12 statx
  9.00    0.000900          11        80           futex
  5.00    0.000500           3       150           mmap
  4.00    0.000400          20        20           wait4
  3.00    0.000300          43         7         2 execve
  2.00    0.000200           1       120           read
------ ----------- ----------- --------- --------- ----------------
100.00    0.010000           1      6793        14 total
"""
# the record the judging tests hold counts to: 1,000 files, a twentieth of a
# call a file of allowance
_RECORDED = syscalls.Recorded(
    files=1000,
    seed=0,
    allowance=0.05,
    counts={'lint': syscalls.Count(calls=20_000, children=4)},
)
# a strace that runs nothing: it notes what it was given and whether the root
# it was given holds its index, writes the table beside it where the count
# reads strace's, and exits with the code beside it
_STRACE = f"""#!{sys.executable}
import json, os, pathlib, sys
here = pathlib.Path(__file__).parent
indexed = (pathlib.Path(sys.argv[-1]) / '_index.md').is_file()
call = {{'argv': sys.argv[1:], 'env': dict(os.environ), 'indexed': indexed}}
with open(here / 'calls.jsonl', 'a') as handle:
    handle.write(json.dumps({{**call, 'traced': True}}) + chr(10))
table = pathlib.Path(sys.argv[sys.argv.index('-o') + 1])
table.write_text((here / 'table.txt').read_text())
sys.exit(int((here / 'code.txt').read_text()))
"""
# an engine that changes nothing: run outside strace, it notes what it was
# given in the stand-in strace's notes, and exits 0
_ENGINE = """#!{python}
import json, os, pathlib, sys
indexed = (pathlib.Path(sys.argv[-1]) / '_index.md').is_file()
call = {{'argv': sys.argv, 'env': dict(os.environ), 'indexed': indexed}}
with open({notes!r}, 'a') as handle:
    handle.write(json.dumps({{**call, 'traced': False}}) + chr(10))
"""
# the managed files of the fixture the command tests count on
_FILES = 20


def test_count_reads_the_table_without_the_unsteady_calls() -> None:
    """Every call but a thread's waits, a child's polls and the allocator's maps counts, and each exec that succeeds but the run's own is a child."""
    count = syscalls.count(_TABLE)
    assert count == syscalls.Count(calls=2003 + 2003 + 2410 + 7 + 120, children=4)


@pytest.mark.parametrize(
    argnames=('count', 'fails'),
    argvalues=[
        pytest.param(syscalls.Count(calls=20_000, children=4), [], id='level'),
        pytest.param(syscalls.Count(calls=20_050, children=4), [], id='within-above'),
        pytest.param(syscalls.Count(calls=19_950, children=4), [], id='within-below'),
        pytest.param(
            syscalls.Count(calls=20_100, children=4),
            [('calls', 'above')],
            id='a-call-a-folder',
        ),
        pytest.param(
            syscalls.Count(calls=21_000, children=4),
            [('calls', 'above')],
            id='a-call-a-file',
        ),
        pytest.param(
            syscalls.Count(calls=19_900, children=4),
            [('calls', 'below')],
            id='fewer-calls',
        ),
        pytest.param(
            syscalls.Count(calls=20_000, children=5),
            [('children', 'above')],
            id='a-child',
        ),
        pytest.param(
            syscalls.Count(calls=20_000, children=3),
            [('children', 'below')],
            id='a-child-fewer',
        ),
        pytest.param(
            syscalls.Count(calls=40_000, children=1004),
            [('calls', 'above'), ('children', 'above')],
            id='a-child-a-file',
        ),
    ],
)
def test_judge_fails_a_count_that_moves_a_call_a_file_or_a_child(
    count: syscalls.Count,
    fails: list[tuple[str, str]],
) -> None:
    """A count fails once its calls move past the allowance a file, or its children by one, either way.

    A count that falls fails too, and says to record it again: a record
    left above the count would give the next rise that much room.
    """
    findings = syscalls.judge(_RECORDED, {'lint': count})
    assert len(findings) == len(fails)
    for finding, (kind, way) in zip(findings, fails):
        assert finding.startswith(f'lint: {getattr(count, kind)} {kind}, ')
        assert way in finding
        assert ('--write records' in finding) == (way == 'below')


def test_counts_written_read_back_under_the_opening_comment(
    tmp_path: pathlib.Path,
) -> None:
    """The committed file reads, and a record written over a copy reads back with the copy's opening comment kept."""
    committed = syscalls.load()
    assert sorted(committed.counts) == sorted(syscalls.COMMANDS)
    path = tmp_path / syscalls.PATH.name
    path.write_text('# a comment\n# of two lines\n\nfiles = 1\n', encoding='utf-8')
    counts = {
        'lint': syscalls.Count(calls=11, children=1),
        'update --check': syscalls.Count(calls=22, children=2),
    }
    recorded = syscalls.Recorded(files=10, seed=3, allowance=0.25, counts=counts)
    syscalls.write(recorded, path)
    assert syscalls.load(path) == recorded
    written = path.read_text(encoding='utf-8')
    assert written.startswith('# a comment\n# of two lines\n\n')


def test_count_of_a_command_no_run_counts_is_refused(tmp_path: pathlib.Path) -> None:
    """A record that holds a count of a command no run counts is refused."""
    path = tmp_path / syscalls.PATH.name
    record = 'files = 1\nseed = 0\nallowance = 0.05\n'
    record += '[commands.map]\ncalls = 1\nchildren = 1\n'
    path.write_text(record, encoding='utf-8')
    with pytest.raises(ValueError, match="'map'"):
        syscalls.load(path)


def test_command_with_no_recorded_count_fails() -> None:
    """A command the record holds no count of fails, so a new command needs a recorded count."""
    measured = {'update --check': syscalls.Count(calls=1, children=0)}
    findings = syscalls.judge(_RECORDED, measured)
    assert findings == ['update --check: no recorded count; --write records one']


@_needs_git
def test_syscalls_command_holds_the_counts_to_the_record(
    tmp_path: pathlib.Path,
    capsys: pytest.CaptureFixture[str],
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """The command counts each command on the fixture the record names, and exits 0 on a level record and 1 on a moved one.

    Each command runs once under strace, on the fixture written below the
    work folder, with the harness's git first on the PATH, no system git
    config and the clock its own, in their order: the settled ``update``
    runs once outside strace right before its count, and every index is
    deleted before the writing ``update`` runs (the stand-ins write none
    back).
    """
    strace = _counting(tmp_path, monkeypatch)
    level = syscalls.count(_TABLE)
    _record(tmp_path, level, monkeypatch)
    work = tmp_path / 'work'
    assert cli.main(['syscalls', '--work', f'{work}']) == 0
    printed = capsys.readouterr().out.splitlines()
    held = f'{len(syscalls.COMMANDS)} counts on {_FILES} files'
    assert printed[-1] == f'syscalls: syscalls.toml holds {held}'
    # each command ran on the fixture, as every side runs
    root = work.resolve() / 'syscalls' / f'scale-{_FILES}' / 'wiki'
    assert not list(root.rglob('_index.md'))
    notes = (strace / 'calls.jsonl').read_text(encoding='utf-8').splitlines()
    calls = [json.loads(note) for note in notes]
    names = list(syscalls.COMMANDS)
    settled = names.index(syscalls.SETTLED)
    traced = [True] * len(names)
    traced.insert(settled, False)
    assert [call['traced'] for call in calls] == traced
    indexed = names[: names.index(syscalls.WRITING)]
    ran = [*names[: settled + 1], *names[settled:]]
    for call, name in zip(calls, ran):
        args = syscalls.COMMANDS[name]
        assert call['argv'][-len(args) - 2 :] == [*args, '--path', f'{root}']
        assert call['indexed'] == (name in indexed)
        assert shutil.which('git', path=call['env']['PATH']) == shutil.which('git')
        assert call['env']['GIT_CONFIG_NOSYSTEM'] == '1'
        assert 'WIKI_FREEZE_TIME' not in call['env']
    # a record a call a file below what the run counts fails
    moved = syscalls.Count(calls=level.calls - _FILES, children=level.children)
    _record(tmp_path, moved, monkeypatch)
    assert cli.main(['syscalls', '--work', f'{tmp_path / "again"}']) == 1
    printed = capsys.readouterr().out.splitlines()
    above = f'syscalls: lint: {level.calls} calls, 1.00 a file above the recorded'
    assert any(line.startswith(above) for line in printed)
    assert printed[-1] == f'syscalls: {len(syscalls.COMMANDS)} findings on {held}'


@_needs_git
def test_syscalls_command_writes_the_record(
    tmp_path: pathlib.Path,
    capsys: pytest.CaptureFixture[str],
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """``--write`` records what the run counted, and the check then holds it."""
    _counting(tmp_path, monkeypatch)
    path = _record(tmp_path, syscalls.Count(calls=1, children=0), monkeypatch)
    work = tmp_path / 'work'
    assert cli.main(['syscalls', '--write', '--work', f'{work}']) == 0
    assert capsys.readouterr().out.splitlines()[-1] == 'syscalls: wrote syscalls.toml'
    counted = syscalls.count(_TABLE)
    assert syscalls.load(path).counts == dict.fromkeys(syscalls.COMMANDS, counted)
    assert cli.main(['syscalls', '--work', f'{tmp_path / "again"}']) == 0


@_needs_git
@pytest.mark.parametrize(
    argnames=('broken', 'message'),
    argvalues=[
        pytest.param('strace', 'strace cannot run', id='no-strace'),
        pytest.param('binary', f'Side {binary.NAME!r} is not built', id='no-binary'),
        pytest.param('code', 'lint exited 3 under strace', id='command-fails'),
    ],
)
def test_syscalls_command_that_cannot_count_exits_2(
    tmp_path: pathlib.Path,
    capsys: pytest.CaptureFixture[str],
    monkeypatch: pytest.MonkeyPatch,
    broken: str,
    message: str,
) -> None:
    """A run with no strace, no built binary, or a command that exits non-zero exits 2 and says why."""
    strace = _counting(tmp_path, monkeypatch)
    _record(tmp_path, syscalls.count(_TABLE), monkeypatch)
    if broken == 'strace':
        # a PATH of git alone, which the fixture needs
        alone = tmp_path / 'git-alone'
        alone.mkdir()
        (alone / 'git').symlink_to(shutil.which('git') or 'git')
        monkeypatch.setenv('PATH', f'{alone}')
    if broken == 'binary':
        (oracle.load().repo / 'target' / 'release' / 'wiki').unlink()
    if broken == 'code':
        (strace / 'code.txt').write_text('3\n', encoding='utf-8')
    with pytest.raises(SystemExit) as raised:
        cli.main(['syscalls', '--work', f'{tmp_path / "work"}'])
    assert raised.value.code == 2
    assert message in capsys.readouterr().err


# ------ helper functions


def _counting(folder: pathlib.Path, monkeypatch: pytest.MonkeyPatch) -> pathlib.Path:
    """Make the harness count a built checkout's binary with :data:`_STRACE`.

    The checkout below ``folder`` stands in for the oracle's, with
    :data:`_ENGINE` as its binary, and the stand-in strace, which writes
    :data:`_TABLE` and exits 0, comes first on the harness's PATH. Returns
    the folder of the stand-in strace, which holds the notes of both.
    """
    strace = folder / 'strace'
    strace.mkdir()
    repo = _workspace(folder)
    _build(repo)
    engine = _ENGINE.format(python=sys.executable, notes=f'{strace / "calls.jsonl"}')
    (repo / 'target' / 'release' / 'wiki').write_text(engine, encoding='utf-8')
    named = oracle.load()
    monkeypatch.setattr(oracle, 'load', lambda: dataclasses.replace(named, repo=repo))
    (strace / 'strace').write_text(_STRACE, encoding='utf-8')
    (strace / 'strace').chmod(0o755)
    (strace / 'table.txt').write_text(_TABLE, encoding='utf-8')
    (strace / 'code.txt').write_text('0\n', encoding='utf-8')
    monkeypatch.setenv('PATH', os.pathsep.join([f'{strace}', os.environ['PATH']]))
    return strace


def _record(
    folder: pathlib.Path,
    count: syscalls.Count,
    monkeypatch: pytest.MonkeyPatch,
) -> pathlib.Path:
    """Make the harness read a record of ``count`` for each command, on a small fixture.

    Returns the path of the record.
    """
    path = folder / syscalls.PATH.name
    path.write_text('# a record of the tests\n', encoding='utf-8')
    counts = dict.fromkeys(syscalls.COMMANDS, count)
    recorded = syscalls.Recorded(files=_FILES, seed=0, allowance=0.05, counts=counts)
    syscalls.write(recorded, path)
    monkeypatch.setattr(syscalls, 'PATH', path)
    return path
