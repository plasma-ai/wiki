"""Test the ``parity.narration`` module.

The walk reads v1's sources as git holds them at the oracle commit. This
module holds the committed table to them, the walk to each form of a write
to stdout on sources of its own, and the check and the loader to their
rules.
"""

from __future__ import annotations

import pathlib
from typing import Optional

import pytest

from parity import __main__ as cli, formatmap, narration, oracle, ported
from parity.narration import Row, Site

from .conftest import _needs_git

__all__ = [
    'test_table_holds_v1_at_the_oracle',
    'test_walk_finds_every_form_of_a_write_to_stdout',
    'test_check_holds_the_table_to_the_call_sites',
    'test_loader_refuses_a_table_that_breaks_a_rule',
    'test_narration_command_holds_the_committed_table_to_v1',
]

# a module of a command line: a command whose writes go to stdout or to
# stderr in each form the walk tells apart, a callback of a root option, a
# helper of no command, and a class
_SOURCE = """
import sys
import typer

def version(app):
    def _shown(value):
        typer.echo(VERSION)
    option = typer.Option(None, '-v', '--version', callback=_shown)

def show(app):
    @command(app, 'show')
    def _show(flag):
        typer.echo('a')
        typer.echo('a', nl=False)
        typer.echo('b', err=True)
        typer.echo('c', err=flag)
        typer.secho(f'{flag}', fg='red')
        click.echo()
        print('d')
        print('e', file=sys.stderr)
        print('f', file=sys.stdout)
        sys.stdout.write('g')
        sys.stdout.buffer.write(b'h')
        sys.stdout.flush()
        sys.stdout.fileno()

def helper():
    def inner():
        echo('i')

class Writer:
    def write(self):
        print(self)
"""
# the module's name, and the qualified name of each function that writes
_MODULE = 'wiki.cli.fake'
_SHOW = f'{_MODULE}.show._show'
# the qualified names of the helper's and the class's functions, which write
# for no command
_INNER = f'{_MODULE}.helper.inner'
_WRITE = f'{_MODULE}.Writer.write'
# rows of the table: for the text `show` writes twice, for a text it never
# writes, for its first text under another command, and for the texts of the
# helper and the class, which a table holds together
_FIRST = Row(Site(_SHOW, "'a'", 1, 'show'), 'product')
_SECOND = Row(Site(_SHOW, "'a'", 2, 'show'), 'narration')
_ABSENT = Row(Site(_SHOW, "'z'", 1, 'show'), 'product')
_OTHER = Row(Site(_SHOW, "'a'", 2, 'other'), 'narration')
_HELPER = Row(Site(_INNER, "'i'", 1, ''), 'narration')
_WRITER = Row(Site(_WRITE, 'self', 1, ''), 'product')
_NOWHERE = [_HELPER, _WRITER]
# one row of a table file
_ROW = '[[site]]\nfunction = "f"\ntext = "t"\ncommand = "c"\nroute = "product"\n'


@_needs_git
def test_table_holds_v1_at_the_oracle() -> None:
    """The committed table names a call site of v1 for each of its rows.

    Every write to stdout of a ported command has a row, and the root's
    `--version` is one: its callback writes the version for it.
    """
    sites = narration.walk(formatmap.sources(oracle.load()))
    rows = narration.load()
    commands = [ported.command(entry) for entry in ported.load()]
    assert narration.check(sites, rows, commands=commands) == []
    versions = [site for site in sites if site.command == '--version']
    assert [site.text for site in versions] == ['wiki.__version__']
    assert {row.route for row in rows} <= set(narration.ROUTES)


def test_walk_finds_every_form_of_a_write_to_stdout() -> None:
    """Each call that writes to stdout is a site, of the command it writes for.

    An echo with no ``err``, or with one that is not plainly true, writes
    to stdout; so does a ``print`` given no file or ``sys.stdout``, and a
    write to ``sys.stdout`` or its buffer. A write to stderr is no site,
    nor is a call of the stream that writes nothing. A site belongs to the
    command its function's decorator registers, or to the root option
    that runs its function as a callback, and a function nested in it
    inherits that. The same text twice in one function is numbered.
    """
    expected = [
        Site(f'{_MODULE}.version._shown', 'VERSION', 1, '--version'),
        Site(_SHOW, "'a'", 1, 'show'),
        Site(_SHOW, "'a'", 2, 'show'),
        Site(_SHOW, "'c'", 1, 'show'),
        Site(_SHOW, "f'{flag}'", 1, 'show'),
        Site(_SHOW, '', 1, 'show'),
        Site(_SHOW, "'d'", 1, 'show'),
        Site(_SHOW, "'f'", 1, 'show'),
        Site(_SHOW, "'g'", 1, 'show'),
        Site(_SHOW, "b'h'", 1, 'show'),
        Site(f'{_MODULE}.helper.inner', "'i'", 1, ''),
        Site(f'{_MODULE}.Writer.write', 'self', 1, ''),
    ]
    assert narration.walk({_MODULE: _SOURCE}) == sorted(expected)


@pytest.mark.parametrize(
    argnames=('rows', 'findings'),
    argvalues=[
        ([_FIRST, *_NOWHERE], [f"{_SHOW}: 'a' (the call numbered 2): no row"]),
        (
            [_FIRST, _SECOND, _ABSENT, *_NOWHERE],
            [f"{_SHOW}: 'z': no such write of v1 to stdout"],
        ),
        (
            [_FIRST, _OTHER, *_NOWHERE],
            [f"{_SHOW}: 'a' (the call numbered 2): writes for 'show', not 'other'"],
        ),
        ([_FIRST, _SECOND], [f'{_WRITE}: self: no row', f"{_INNER}: 'i': no row"]),
        ([_FIRST, _SECOND, *_NOWHERE], []),
    ],
    ids=[
        'site with no row',
        'row with no site',
        'row of another command',
        'site of no command with no row',
        'held',
    ],
)
def test_check_holds_the_table_to_the_call_sites(
    rows: list[Row],
    findings: list[str],
) -> None:
    """A write of a ported command needs a row, and a row needs its write.

    Only ``show`` is ported, so the root option's write needs no row. A
    write of no command needs one, since a ported command may reach it
    through a helper. A row that names another command than its site's is
    a finding too.
    """
    sites = [
        site
        for site in narration.walk({_MODULE: _SOURCE})
        if (site.text == "'a'") or (site.function != _SHOW)
    ]
    assert narration.check(sites, rows, commands=['show']) == findings


@pytest.mark.parametrize(
    argnames=('text', 'message'),
    argvalues=[
        ('[[row]]\n', "unknown key 'row'"),
        ('site = 1\n', 'must be a list of tables'),
        ('site = [1]\n', 'row 1 is no table'),
        (
            '[[site]]\nfunction = "f"\ntext = "t"\ncommand = "c"\nroute = "product"\n'
            'line = 3\n',
            "unknown field 'line'",
        ),
        ('[[site]]\nfunction = "f"\ntext = "t"\ncommand = "c"\n', 'has no route'),
        (
            '[[site]]\nfunction = "f"\ntext = 1\ncommand = "c"\nroute = "product"\n',
            'must be strings',
        ),
        (
            '[[site]]\nfunction = "f"\ntext = "t"\ncommand = "c"\nroute = "product"\n'
            'occurrence = 0\n',
            'whole number from 1',
        ),
        (
            '[[site]]\nfunction = "f"\ntext = "t"\ncommand = "c"\nroute = "both"\n',
            "the route 'both'",
        ),
        (_ROW + _ROW.replace('product', 'narration'), 'names f: t twice'),
    ],
    ids=[
        'unknown key',
        'rows that are no list',
        'row that is no table',
        'unknown field',
        'missing field',
        'field that is no string',
        'occurrence below 1',
        'unknown route',
        'call site twice',
    ],
)
def test_loader_refuses_a_table_that_breaks_a_rule(
    tmp_path: pathlib.Path,
    text: str,
    message: str,
) -> None:
    """A table that breaks a rule is refused before it is checked."""
    path = tmp_path / 'narration.toml'
    path.write_text(text, encoding='utf-8')
    with pytest.raises(ValueError, match=message):
        narration.load(path)


@_needs_git
@pytest.mark.parametrize(
    argnames=('broken', 'code', 'message'),
    argvalues=[
        (None, 0, 'narration.toml: holds'),
        (
            'row',
            1,
            'wiki.cli.cmd.wiki.version._version_callback: wiki.__version__: no row',
        ),
        ('rule', 2, "the route 'both'"),
    ],
    ids=['committed', 'row', 'rule'],
)
def test_narration_command_holds_the_committed_table_to_v1(
    tmp_path: pathlib.Path,
    capsys: pytest.CaptureFixture[str],
    monkeypatch: pytest.MonkeyPatch,
    broken: Optional[str],
    code: int,
    message: str,
) -> None:
    """The committed table holds v1 at the oracle commit, and the command says so.

    A table that lacks the row of a ported command's write is exit 1 with
    the finding printed, which is what a sync meets when v1 gains a write.
    A table that breaks a rule cannot be held to anything, so the command
    refuses it with exit 2.
    """
    text = narration.PATH.read_text(encoding='utf-8')
    row = (
        '[[site]]\n'
        'function = "wiki.cli.cmd.wiki.version._version_callback"\n'
        'text = "wiki.__version__"\n'
        'command = "--version"\n'
        'route = "product"\n'
    )
    assert row in text
    changes = {'row': '', 'rule': row.replace('"product"', '"both"')}
    if broken is not None:
        changed = tmp_path / narration.PATH.name
        changed.write_text(text.replace(row, changes[broken]), encoding='utf-8')
        monkeypatch.setattr(narration, 'PATH', changed)
    # the command as a sync runs it
    if code == 2:
        with pytest.raises(SystemExit) as refused:
            cli.main(['narration'])
        assert refused.value.code == 2
    else:
        assert cli.main(['narration']) == code
    printed = capsys.readouterr()
    assert message in (printed.err if code == 2 else printed.out)
