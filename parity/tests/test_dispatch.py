"""Test the ``parity.dispatch`` module.

What the dispatcher notes and how a trace file is read back are covered
end-to-end by the runs of ``test_suite`` and ``test_terminal``; this module
holds the executable to the routing rule it states in shell.
"""

from __future__ import annotations

import json
import pathlib
import subprocess

import pytest

from parity import dispatch, ported
from parity.side import TRACE, Side

__all__ = [
    'test_executable_sends_a_call_where_the_rule_does',
]

#: a list with a command, a root option and a command ported in part
ENTRIES = ('read', '--version', 'update --check')


@pytest.mark.parametrize(
    argnames='args',
    argvalues=[
        ['read', 'page.md'],
        ['--version'],
        ['update', '--check'],
        ['update', '--full', '--check', '--path', 'a wiki'],
        ['update', '--check', '--', 'folder'],
        ['update'],
        ['update', '--full'],
        ['update', '--', '--check'],
        ['update', '--checked'],
        ['lint', '--check'],
        ['--check', 'update'],
        [],
    ],
    ids=[
        'command',
        'root option',
        'flag',
        'flag among options',
        'flag before the end',
        'no flag',
        'another flag',
        'flag behind the end',
        'longer flag',
        'another command',
        'flag first',
        'no argument',
    ],
)
def test_executable_sends_a_call_where_the_rule_does(
    tmp_path: pathlib.Path,
    args: list[str],
) -> None:
    """The dispatcher's shell and the routing function agree on every call.

    The matrix and the replay route a call with the function, and v1's
    tests reach an engine through the executable, so a call the two read
    differently would be compared on one side and tested on the other.
    Each side here is ``echo`` with the side's name: the call's output
    names the side that ran it and hands back its arguments unchanged, and
    the note in the trace file names the side and the entry that took it.
    """
    reference = Side(name='v1', argv=('/bin/echo', 'v1'))
    engine = Side(name='engine', argv=('/bin/echo', 'engine'))
    dispatcher = dispatch.build(
        tmp_path / 'bin',
        reference=reference,
        engine=engine,
        commands=ENTRIES,
    )
    trace = tmp_path / 'trace'
    result = subprocess.run(
        [f'{dispatcher.path}', *args],
        env={TRACE: f'{trace}'},
        capture_output=True,
        text=True,
        check=True,
    )
    entry = ported.takes(ENTRIES, args)
    expected = engine if entry is not None else reference
    assert dispatch.route(dispatcher, args) == expected
    assert result.stdout == ' '.join([expected.name, *args]) + '\n'
    note = {'route': expected.name}
    if entry is not None:
        note['command'] = entry
    assert json.loads(trace.read_text(encoding='utf-8')) == note
