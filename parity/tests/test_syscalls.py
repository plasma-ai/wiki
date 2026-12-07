"""Test the ``parity.syscalls`` module.

strace runs on Linux alone, where CI's ``syscalls`` job runs the count on
the built binary. What the count reads of strace's table, what it holds to
the record and how the record is written are held here on tables and
records written in each test.
"""

from __future__ import annotations

import pathlib

import pytest

from parity import syscalls

__all__ = [
    'test_count_reads_the_table_without_the_unsteady_calls',
    'test_judge_fails_a_rise_of_a_call_a_file_or_of_a_child',
    'test_counts_written_read_back_under_the_opening_comment',
    'test_count_of_a_command_no_run_counts_is_refused',
    'test_command_with_no_recorded_count_fails',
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
  3.00    0.000300          60         5           execve
  2.00    0.000200           1       120           read
------ ----------- ----------- --------- --------- ----------------
100.00    0.010000           1      6791        12 total
"""
# the record the judging tests hold counts to: 1,000 files, half a call a
# file of allowance
_RECORDED = syscalls.Recorded(
    files=1000,
    seed=0,
    allowance=0.5,
    counts={'lint': syscalls.Count(calls=20_000, children=4)},
)


def test_count_reads_the_table_without_the_unsteady_calls() -> None:
    """Every call but a thread's waits, a child's polls and the allocator's maps counts, and each exec but the run's own is a child."""
    count = syscalls.count(_TABLE)
    assert count == syscalls.Count(calls=2003 + 2003 + 2410 + 5 + 120, children=4)


@pytest.mark.parametrize(
    argnames=('count', 'fails'),
    argvalues=[
        pytest.param(syscalls.Count(calls=20_000, children=4), [], id='level'),
        pytest.param(syscalls.Count(calls=20_500, children=4), [], id='within'),
        pytest.param(syscalls.Count(calls=12_000, children=2), [], id='fewer'),
        pytest.param(
            syscalls.Count(calls=21_000, children=4),
            ['calls'],
            id='a-call-a-file',
        ),
        pytest.param(
            syscalls.Count(calls=20_000, children=5),
            ['children'],
            id='a-child',
        ),
        pytest.param(
            syscalls.Count(calls=40_000, children=1004),
            ['calls', 'children'],
            id='a-child-a-file',
        ),
    ],
)
def test_judge_fails_a_rise_of_a_call_a_file_or_of_a_child(
    count: syscalls.Count,
    fails: list[str],
) -> None:
    """A count fails once its calls rise past the allowance a file, or its children by one."""
    findings = syscalls.judge(_RECORDED, {'lint': count})
    assert len(findings) == len(fails)
    for finding, kind in zip(findings, fails):
        assert finding.startswith('lint: ')
        assert kind in finding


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
    record = 'files = 1\nseed = 0\nallowance = 0.5\n'
    record += '[commands.map]\ncalls = 1\nchildren = 1\n'
    path.write_text(record, encoding='utf-8')
    with pytest.raises(ValueError, match="'map'"):
        syscalls.load(path)


def test_command_with_no_recorded_count_fails() -> None:
    """A command the record holds no count of fails, so a new command needs a recorded count."""
    measured = {'update --check': syscalls.Count(calls=1, children=0)}
    findings = syscalls.judge(_RECORDED, measured)
    assert findings == ['update --check: no recorded count; --write records one']
