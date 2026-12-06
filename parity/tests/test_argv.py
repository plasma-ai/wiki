"""Test the ``parity.argv`` module.

The table runs real sides on a real wiki. This module carries the committed
table run with v1 against itself, the control that doctors one command
line, one doctored engine for each thing the table compares, and the rules
the table file's loader refuses on.
"""

from __future__ import annotations

import dataclasses
import pathlib
import sys

import pytest

from parity import argv, registry, selfcheck, side
from parity.argv import Case

from .conftest import _needs_git

__all__ = [
    'test_table_shows_no_difference_between_v1_and_itself',
    'test_control_reports_a_command_line_run_as_another',
    'test_engine_that_differs_on_a_command_line_is_reported',
    'test_loader_refuses_a_table_that_breaks_a_rule',
]

# a second engine that runs the command it is given and, on one command line,
# answers another way: it prints a version of its own, writes a file beside
# the wiki's index, answers typer's completion option with neither a refusal
# nor v1's answer, whichever shell typer finds, answers a help option after
# an argument too many with a refusal, as a parser that acts on each argument
# as it reaches it does, drops the clock's notice, or leaves no identity record
_DOCTOR = """
import os, pathlib, subprocess, sys
mode, count = sys.argv[1], int(sys.argv[2])
prefix, args = sys.argv[3 : 3 + count], sys.argv[3 + count :]
result = subprocess.run([*prefix, *args], capture_output=True)
stdout, stderr, code = result.stdout, result.stderr, result.returncode
if (mode in ('version', 'tree')) and (args == ['--version']):
    stdout = b'9.9.9' + bytes([10])
if (mode == 'tree') and (args == ['--version']):
    pathlib.Path('parity.md').write_bytes(b'')
if (mode == 'completion') and (args == ['--install-completion']):
    stdout, stderr, code = b'', b'x' + bytes([10]), 3
if (mode == 'order') and (args == ['install', 'extra', '--help']):
    stdout, stderr, code = b'', b"error: unexpected argument 'extra'" + bytes([10]), 2
if (mode == 'notice') and (args == ['lint']):
    stderr = stderr.partition(bytes([10]))[2]
if (mode == 'identity') and (args == ['--help']):
    pathlib.Path(os.environ['WIKI_TRACE']).write_bytes(b'')
sys.stdout.buffer.write(stdout)
sys.stderr.buffer.write(stderr)
sys.exit(code)
"""
# the command line each doctored engine answers another way: the version,
# typer's completion option, an argument too many before a help option, a
# command that reads the clock, and the help page
_CASES = {
    'version': Case(args=('--version',), exit=0),
    'tree': Case(args=('--version',), exit=0),
    'completion': Case(args=('--install-completion',), exit=None, entry='D2'),
    'order': Case(args=('install', 'extra', '--help'), exit=0),
    'notice': Case(args=('lint',), exit=0),
    'identity': Case(args=('--help',), exit=0),
}
# what a doctored engine's answer to the completion option differs in from v1's
_ANSWERED = {
    ('wiki --install-completion', 'stdout', ''),
    ('wiki --install-completion', 'stderr', ''),
    ('wiki --install-completion', 'exit', ''),
}
# what a doctored engine's refusal of an argument too many differs in from v1's
_REORDERED = {
    ('wiki install extra --help', 'stdout', ''),
    ('wiki install extra --help', 'stderr', ''),
    ('wiki install extra --help', 'exit', ''),
    ('wiki install extra --help', 'unexpected', 'exit 2'),
}
# the version the doctored engines state
_OWN = '9.9.9'


@_needs_git
def test_table_shows_no_difference_between_v1_and_itself(
    tmp_path: pathlib.Path,
    engine: side.Side,
) -> None:
    """The committed table holds every command line to the exit code v1 ends with.

    v1 runs every case under two hash seeds and differs from itself in
    nothing, and the registry excuses nothing: two builds of v1 have
    nothing registered between them.
    """
    cases = argv.load(entries=registry.load())
    sides = selfcheck._seeded(engine)
    env = side.environment(engine, tmp_path, now=argv.NOW)
    version = side.run(engine, ['--version'], cwd=tmp_path, env=env).stdout
    versions = dict.fromkeys([item.name for item in sides], version.decode().strip())
    result = argv.run(sides, cases=cases, work=tmp_path / 'work', versions=versions)
    assert result.differences == ()
    assert result.excused == ()
    assert result.streams == {}
    ran = [tuple(row['args']) for row in result.report]
    assert ran == [case.args for case in cases]
    for case, row in zip(cases, result.report):
        codes = {run['exit'] for run in row['runs'].values()}
        assert len(codes) == 1
        if case.exit is not None:
            assert codes == {case.exit}


@_needs_git
def test_control_reports_a_command_line_run_as_another(
    tmp_path: pathlib.Path,
    engine: side.Side,
) -> None:
    """An engine that runs one command line as another is reported on that case alone.

    The control runs the first case with an exit code as the first case
    that ends with another one, and the table reports it, its exit code
    among what differs, and no other case.
    """
    cases = (
        Case(args=('--version',), exit=0),
        Case(args=('--help',), exit=0),
        Case(args=('--bogus',), exit=2),
    )
    failure, report = argv.control(
        reference=engine,
        cases=cases,
        work=tmp_path / 'work',
        version='',
    )
    assert failure is None
    assert report['doctored'] == 'wiki --version'
    assert report['ran'] == 'wiki --bogus'
    assert {case for case, _, _ in report['found']} == {'wiki --version'}


@_needs_git
@pytest.mark.parametrize(
    argnames=('mode', 'version', 'second', 'found', 'excused'),
    argvalues=[
        ('version', _OWN, True, set(), set()),
        ('version', '', True, {('wiki --version', 'stdout', '')}, set()),
        (
            'tree',
            _OWN,
            True,
            {('wiki --version', 'tree', 'tree/wiki/parity.md')},
            set(),
        ),
        (
            'completion',
            _OWN,
            True,
            {('wiki --install-completion', 'refusal', 'D2')},
            set(),
        ),
        ('completion', _OWN, False, _ANSWERED, set()),
        ('order', _OWN, True, set(), {('wiki install extra --help', 'D2')}),
        ('order', _OWN, False, _REORDERED, set()),
        ('notice', _OWN, True, {('wiki lint', 'notice', '')}, set()),
        ('identity', _OWN, True, {('wiki --help', 'identity', '')}, set()),
    ],
    ids=[
        "the engine's own version",
        'another version',
        'a file written',
        'an option the engine must refuse',
        'that option between two builds of v1',
        'the order the registry excuses',
        'that order between two builds of v1',
        'a notice dropped',
        'no identity record',
    ],
)
def test_engine_that_differs_on_a_command_line_is_reported(
    tmp_path: pathlib.Path,
    engine: side.Side,
    mode: str,
    version: str,
    second: bool,
    found: set[tuple[str, str, str]],
    excused: set[tuple[str, str]],
) -> None:
    """Each thing the table compares is reported when a second engine changes it.

    The second engine is v1 behind a wrapper that answers one command
    line another way. Its own version on stdout reads as v1's, and any
    other text does not. A file it writes beside the wiki's index is a
    difference of the tree. Where a case pins a clause of a registry
    entry, a second engine is held to the entry's refusal, and between two
    builds of v1 to v1's answer. A help option after an argument too many,
    refused as the second engine's parser refuses it, is excused under D2
    against a second engine, and between two builds of v1 is reported. A
    side that drops the clock's notice where v1 printed it, or leaves no
    identity record, is reported for that alone.
    """
    doctor = tmp_path / 'doctor.py'
    doctor.write_text(_DOCTOR, encoding='utf-8')
    wrapped = (sys.executable, f'{doctor}', mode, f'{len(engine.argv)}', *engine.argv)
    doctored = dataclasses.replace(engine, name='second', argv=wrapped)
    env = side.environment(engine, tmp_path, now=argv.NOW)
    reference = side.run(engine, ['--version'], cwd=tmp_path, env=env)
    versions = {engine.name: reference.stdout.decode().strip(), doctored.name: version}
    result = argv.run(
        sides=[engine, doctored],
        cases=(_CASES[mode],),
        work=tmp_path / 'work',
        versions=versions,
        second=second,
        refuses=second,
    )
    shown = {(item.case, item.aspect, item.detail) for item in result.differences}
    assert shown == found
    assert {item.run for item in result.differences} <= {doctored.name}
    assert {(item.case, item.entry) for item in result.excused} == excused
    # both streams of every side stay for the one case, where it differs
    saved = set()
    if found or excused:
        saved = {'001'}
    assert {name.split(' ')[0] for name in result.streams} == saved


@pytest.mark.parametrize(
    argnames=('text', 'message'),
    argvalues=[
        ('[[row]]\nargs = []\nexit = 0\n', "unknown key 'row'"),
        ('case = 1\n', 'must be a list of tables'),
        ('case = [1]\n', 'row 1 is no table'),
        ('[[case]]\nargs = []\nexit = 0\ncodes = [0]\n', "unknown field 'codes'"),
        ('[[case]]\nargs = "--version"\nexit = 0\n', 'args must be a list of strings'),
        ('[[case]]\nargs = ["a\\u0000"]\nexit = 0\n', 'null character'),
        ('[[case]]\nargs = []\n', 'exactly one of exit and entry'),
        (
            '[[case]]\nargs = []\nexit = 0\nentry = "D2"\n',
            'exactly one of exit and entry',
        ),
        ('[[case]]\nargs = []\nexit = 256\n', 'from 0 to 255'),
        ('[[case]]\nargs = []\nexit = true\n', 'from 0 to 255'),
        ('[[case]]\nargs = []\nentry = "D99"\n', "'D99', which the registry"),
        (
            '[[case]]\nargs = ["-h"]\nexit = 0\n[[case]]\nargs = ["-h"]\nexit = 0\n',
            "'wiki -h' twice",
        ),
    ],
    ids=[
        'unknown key',
        'rows that are no list',
        'row that is no table',
        'unknown field',
        'arguments that are no list',
        'null character',
        'neither exit nor entry',
        'both exit and entry',
        'exit code past 255',
        'exit code that is a boolean',
        'entry the registry lacks',
        'command line twice',
    ],
)
def test_loader_refuses_a_table_that_breaks_a_rule(
    tmp_path: pathlib.Path,
    text: str,
    message: str,
) -> None:
    """A table that breaks a rule is refused before any case runs."""
    path = tmp_path / 'argv.toml'
    path.write_text(text, encoding='utf-8')
    with pytest.raises(ValueError, match=message):
        argv.load(path, entries=registry.load())
