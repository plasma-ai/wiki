"""Functions for reading the list of ported commands and crates."""

from __future__ import annotations

import pathlib
import tomllib
from typing import Any, Optional

__all__ = []

#: the committed file that lists the ported commands and crates
PATH = pathlib.Path(__file__).parent / 'ported.toml'
#: the folder of the workspace's crates, one folder each
FOLDER = pathlib.Path(__file__).parent.parent / 'crates'

# the keys of the file: the ported commands, and the crates whose port is
# complete
_COMMANDS = 'commands'
_CRATES = 'crates'


def load(path: Optional[pathlib.Path] = None) -> tuple[str, ...]:
    """Return the ported commands the TOML file at ``path`` lists, in its order.

    Raises:
        ValueError: If the file holds another key than ``commands`` and
            ``crates``, if ``commands`` or a ``crates`` it holds is not a
            list of strings, or if either holds an empty string or one
            string twice.

    """
    path = path or PATH
    return _names(path, _read(path), _COMMANDS)


def load_crates(
    path: Optional[pathlib.Path] = None,
    *,
    folder: Optional[pathlib.Path] = None,
) -> tuple[str, ...]:
    """Return the crates the TOML file at ``path`` lists as ported, in its order.

    A crate is named as a Rust path names it, so ``wiki_format`` for the
    package ``wiki-format``.

    Args:
        path: The file; the committed one when ``None``.
        folder: The folder of the workspace's crates; the checkout's when
            ``None``.

    Raises:
        ValueError: If the file holds another key than ``commands`` and
            ``crates``, if ``crates`` or a ``commands`` it holds is not a
            list of strings, if either holds an empty string or one string
            twice, or if ``crates`` names a crate the workspace does not
            hold.

    """
    path = path or PATH
    crates = _names(path, _read(path), _CRATES)
    held = members(folder)
    unknown = [crate for crate in crates if crate not in held]
    if unknown:
        raise ValueError(
            f'{path.name}: {_CRATES} names {unknown[0]!r}, and the workspace'
            f' holds {list(held)!r}.'
        )
    return crates


def members(folder: Optional[pathlib.Path] = None) -> tuple[str, ...]:
    """Return the crates of the workspace under ``folder``, as Rust paths name them, sorted.

    Each crate is a folder of its own with its manifest; a crate below one,
    such as a fuzz crate, is no member.
    """
    folder = folder or FOLDER
    names = []
    for manifest in folder.glob('*/Cargo.toml'):
        package = tomllib.loads(manifest.read_text(encoding='utf-8'))['package']
        names.append(package['name'].replace('-', '_'))
    return tuple(sorted(names))


def _read(path: pathlib.Path) -> dict[str, Any]:
    """Return the data of the TOML file at ``path``, refused on a key it does not know.

    Each list the file holds is held to its shape, so a reader of one list
    refuses the file a reader of the other refuses.
    """
    data = tomllib.loads(path.read_text(encoding='utf-8'))
    unknown = sorted(set(data) - {_COMMANDS, _CRATES})
    if unknown:
        raise ValueError(f'{path.name} has the unknown key {unknown[0]!r}.')
    for key in data:
        _names(path, data, key)
    return data


def _names(path: pathlib.Path, data: dict[str, Any], key: str) -> tuple[str, ...]:
    """Return the list of distinct names at ``key`` of ``data``, in its order."""
    names = data.get(key)
    if (not isinstance(names, list)) or not all(
        isinstance(name, str) for name in names
    ):
        raise ValueError(
            f'{path.name}: {key} must be a list of strings, got {names!r}.'
        )
    if '' in names:
        raise ValueError(f'{path.name}: {key} holds an empty string.')
    twice = sorted({name for name in names if names.count(name) > 1})
    if twice:
        raise ValueError(f'{path.name}: {key} lists {twice[0]!r} twice.')
    return tuple(names)
