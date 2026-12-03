"""Test the ``parity.ported`` module.

The committed lists are read by every run of the CLI suite and of the
function differential, which ``test_main`` and ``test_probe`` cover; this
module carries the refusals that keep a list from routing calls, or holding
an engine to names, by a rule nobody wrote.
"""

from __future__ import annotations

import pathlib
from typing import Optional

import pytest

from parity import formatmap, ported

__all__ = [
    'test_list_that_breaks_a_rule_is_refused',
    'test_entry_takes_the_calls_that_hold_its_flag',
    'test_crates_are_crates_of_the_workspace',
]

#: a list with a command, a root option and a command ported in part
ENTRIES = ('read', '--version', 'update --check')


@pytest.mark.parametrize(
    argnames=('text', 'message'),
    argvalues=[
        ('commands = ["read"]\nengine = "other"\n', 'unknown key'),
        ('commands = ["read"]\ncrates = "wiki_core"\n', 'must be a list of strings'),
        ('', 'must be a list of strings'),
        ('commands = "read"\n', 'must be a list of strings'),
        ('commands = ["read", 1]\n', 'must be a list of strings'),
        ('commands = ["read", ""]\n', 'holds an empty string'),
        ('commands = ["read", "lint", "read"]\n', "lists 'read' twice"),
        ('commands = ["update --check --full"]\n', 'neither a command nor'),
        ('commands = ["update  --check"]\n', 'neither a command nor'),
        ('commands = [" --check"]\n', 'neither a command nor'),
        ('commands = ["update check"]\n', 'neither a command nor'),
        ('commands = ["update -c"]\n', 'neither a command nor'),
        ('commands = ["update --"]\n', 'neither a command nor'),
        ('commands = ["--version --check"]\n', 'neither a command nor'),
        ('commands = ["update", "update --check"]\n', "names 'update' twice"),
        ('commands = ["update --check", "update --full"]\n', "names 'update' twice"),
    ],
    ids=[
        'key',
        'crates',
        'missing',
        'string',
        'number',
        'empty',
        'twice',
        'two flags',
        'two spaces',
        'no command',
        'no option',
        'short option',
        'bare end',
        'flag of a root option',
        'whole and in part',
        'two parts',
    ],
)
def test_list_that_breaks_a_rule_is_refused(
    tmp_path: pathlib.Path,
    text: str,
    message: str,
) -> None:
    """A list is read only when it is a list of commands, each named once.

    A string read as a list would port one command per letter, an empty
    name would take the calls that have no argument, and a key the harness
    does not know would be a rule it does not apply; the list of crates is
    the one other key, held to the same shape, so every reader of the file
    refuses it alike. An entry is a command or a command and the one flag
    it requires: any other text would be matched against a first argument
    it can never equal, and two entries for one command would both own its
    calls. A well-formed list comes back in its own order, and the reader
    of the crates refuses what the reader of the commands refuses.
    """
    path = tmp_path / 'ported.toml'
    path.write_text(text, encoding='utf-8')
    with pytest.raises(ValueError, match=message):
        ported.load(path)
    with pytest.raises(ValueError, match=message):
        ported.load_crates(path, folder=tmp_path)
    listed = ', '.join(f'"{entry}"' for entry in ENTRIES)
    path.write_text(f'commands = [{listed}]\n', encoding='utf-8')
    assert ported.load(path) == ENTRIES
    assert [ported.command(entry) for entry in ENTRIES] == [
        'read',
        '--version',
        'update',
    ]


@pytest.mark.parametrize(
    argnames=('args', 'entry'),
    argvalues=[
        (['read', 'page.md'], 'read'),
        (['read'], 'read'),
        (['--version'], '--version'),
        (['update', '--check'], 'update --check'),
        (['update', '--full', '--check', '--path', 'wiki'], 'update --check'),
        (['update', '--check', '--', 'folder'], 'update --check'),
        (['update'], None),
        (['update', '--full'], None),
        (['update', '--', '--check'], None),
        (['update', '--checked'], None),
        (['lint', '--check'], None),
        (['--check', 'update'], None),
        ([], None),
    ],
    ids=[
        'command',
        'bare command',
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
def test_entry_takes_the_calls_that_hold_its_flag(
    args: list[str],
    entry: Optional[str],
) -> None:
    """A call goes to the entry of its first argument, if it holds the entry's flag.

    A command ported in part takes the calls that spell its flag as an
    argument of their own, before the argument that ends the options; a
    call of that command without the flag, or with the flag's text behind
    ``--`` where it is a value, belongs to v1.
    """
    assert ported.takes(ENTRIES, args) == entry


@pytest.mark.parametrize(
    argnames=('crates', 'message'),
    argvalues=[
        ('"wiki_core"', 'must be a list of strings'),
        ('["wiki_core", ""]', 'holds an empty string'),
        ('["wiki_core", "wiki_core"]', "lists 'wiki_core' twice"),
        ('["wiki_core", "wiki-cli"]', "names 'wiki-cli'"),
        ('["wiki_core", "wiki_fuzz"]', "names 'wiki_fuzz'"),
    ],
    ids=['string', 'empty', 'twice', 'package name', 'no member'],
)
def test_crates_are_crates_of_the_workspace(
    tmp_path: pathlib.Path,
    crates: str,
    message: str,
) -> None:
    """A crate is listed as ported by the name Rust paths give it, once.

    The name is the one the paths of the format map open with, so a list
    that spells it as its package does, or names a crate the workspace does
    not hold, such as a fuzz crate below a member, would hold an engine to
    no name at all and is refused. The workspace's crates are its members,
    sorted, and they are the crates the format map's paths may open with,
    so no row waits on a crate that cannot be listed.
    """
    folder = tmp_path / 'crates'
    for package in ('wiki-core', 'wiki-cli', 'wiki-core/fuzz'):
        (folder / package).mkdir(parents=True)
        name = package.replace('/', '-')
        (folder / package / 'Cargo.toml').write_text(
            f'[package]\nname = "{name}"\n', encoding='utf-8'
        )
    assert ported.members(folder) == ('wiki_cli', 'wiki_core')
    path = tmp_path / 'ported.toml'
    path.write_text(f'commands = []\ncrates = {crates}\n', encoding='utf-8')
    with pytest.raises(ValueError, match=message):
        ported.load_crates(path, folder=folder)
    path.write_text('crates = ["wiki_core", "wiki_cli"]\n', encoding='utf-8')
    assert ported.load_crates(path, folder=folder) == ('wiki_core', 'wiki_cli')
    assert set(ported.load_crates()) <= set(ported.members())
    assert set(formatmap.CRATES) == set(ported.members())
