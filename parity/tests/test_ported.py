"""Test the ``parity.ported`` module.

The committed lists are read by every run of the CLI suite and of the
function differential, which ``test_main`` and ``test_probe`` cover; this
module carries the refusals that keep a list from routing calls, or holding
an engine to names, by a rule nobody wrote.
"""

from __future__ import annotations

import pathlib

import pytest

from parity import formatmap, ported

__all__ = [
    'test_list_that_breaks_a_rule_is_refused',
    'test_crates_are_crates_of_the_workspace',
]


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
    ],
    ids=['key', 'crates', 'missing', 'string', 'number', 'empty', 'twice'],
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
    refuses it alike. A well-formed list comes back in its own order.
    """
    path = tmp_path / 'ported.toml'
    path.write_text(text, encoding='utf-8')
    with pytest.raises(ValueError, match=message):
        ported.load(path)
    path.write_text('commands = ["read", "--version"]\n', encoding='utf-8')
    assert ported.load(path) == ('read', '--version')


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
