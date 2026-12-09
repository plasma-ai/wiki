"""Functions for copy-on-write snapshots of a checkout."""

from __future__ import annotations

import json
import os
import pathlib
import posixpath
import re
import shutil
import subprocess
import sys
import typing
from collections.abc import Mapping
from typing import Literal, Optional

__all__ = []

# the file that declares a wiki root, relative to it
_SETTINGS = '.wiki/settings.json'
# a link of a page, as a wiki reads one: its target ends at a bracket or a pipe
_LINK = re.compile(r'\[\[([^\]|]+)(?:\|([^\]]*))?')


def snapshot(checkout: pathlib.Path, target: pathlib.Path) -> None:
    """Snapshot the checkout at ``checkout`` to the new path ``target``.

    Raises:
        ValueError: If :func:`validate` refuses the checkout or the target.

    """
    validate(checkout, target)
    clone(checkout, target)


def slim(checkout: pathlib.Path, target: pathlib.Path) -> tuple[str, ...]:
    """Snapshot the checkout at ``checkout`` to ``target`` without what it ignores.

    The snapshot leaves out the folders :func:`left_out` names: build
    output and environments that no wiki command reads, which every tree
    of a run would otherwise clone and scan.

    Returns:
        The folders left out, relative to the checkout.

    Raises:
        ValueError: If :func:`validate` refuses the checkout or the target,
            or if :func:`left_out` refuses the checkout.

    """
    validate(checkout, target)
    left = left_out(checkout)
    if not left:
        clone(checkout, target)
        return left
    _clone_except(checkout, target, left=frozenset(left))
    return left


def left_out(checkout: pathlib.Path) -> tuple[str, ...]:
    """Return the folders of ``checkout`` that a snapshot of it leaves out.

    A folder is left out when the repository's own ignore rules match it
    whole and it lies outside every wiki root of the checkout and holds
    none. The rules are the repository's alone, as a side's git reads
    them under its scratch home. A plain folder leaves nothing out. The
    command reads the repository and writes nothing there.

    Returns:
        The folders, relative to the checkout, in sorted order.

    Raises:
        ValueError: If a wiki of the checkout reaches into a folder that
            would be left out: a page links into it, a symlink below the
            wiki root leads into it, or ``links.external`` names it. A
            wiki would then see another tree than the checkout holds.
        RuntimeError: If git cannot list the repository.

    """
    if not os.path.isdir(checkout / '.git'):
        return ()
    # list the folders the rules match whole, and every settings file
    args = ['--others', '--ignored', '--exclude-standard', '--directory']
    ignored = [item[:-1] for item in _listed(checkout, args) if item.endswith('/')]
    pattern = f':(glob)**/{_SETTINGS}'
    settings = _listed(checkout, ['--cached', '--others', '--', pattern])
    roots = sorted({posixpath.dirname(posixpath.dirname(item)) for item in settings})
    # keep a folder that lies in a wiki root or holds one
    kept = [
        folder
        for folder in ignored
        if not any(_overlaps(folder, root) for root in roots)
    ]
    left = tuple(sorted(kept))
    for root in roots:
        _refuse_reach(checkout, root, left=left)
    return left


def validate(checkout: pathlib.Path, target: pathlib.Path) -> None:
    """Refuse a checkout that cannot be snapshotted to ``target``; copy nothing.

    Raises:
        ValueError: If the checkout is not a folder (a symlink to one is
            copied as a link to the live folder), if its ``.git`` is not a
            folder (a linked worktree shares the live repository's state,
            so a copy of one is no snapshot), or if the checkout is no
            repository and ``target`` lies inside one (git would answer
            from that repository).

    """
    if os.path.islink(checkout) or not os.path.isdir(checkout):
        raise ValueError(f'Refusing to snapshot {checkout}: it is not a folder.')
    marker = checkout / '.git'
    if os.path.lexists(marker):
        if os.path.islink(marker) or not os.path.isdir(marker):
            raise ValueError(f'Refusing to snapshot {checkout}: .git is not a folder.')
    else:
        for parent in target.resolve().parents:
            if os.path.lexists(parent / '.git'):
                raise ValueError(
                    f'Refusing to snapshot {checkout} into {target}:'
                    f' {parent} is a repository and the checkout is not.'
                )


def clone(source: pathlib.Path, target: pathlib.Path) -> None:
    """Clone the tree at ``source`` to the new path ``target``.

    Files are cloned copy-on-write where the filesystem allows. Files and
    folders keep their modes and modification times either way, so every
    clone of one snapshot shows a side the same tree.

    Raises:
        RuntimeError: If the copy fails.

    """
    # clonefile on macOS, a reflink where Linux has one, a plain copy otherwise
    if sys.platform == 'darwin':
        cmd = ['cp', '-Rpc', f'{source}', f'{target}']
    else:
        cmd = ['cp', '-a', '--reflink=auto', f'{source}', f'{target}']
    result = subprocess.run(cmd, capture_output=True, text=True)
    if result.returncode != 0:
        error = result.stderr.strip()
        raise RuntimeError(f'cp failed (exit {result.returncode}): {error!r}')


def confine(path: pathlib.Path, tree: pathlib.Path) -> None:
    """Refuse a path that leads out of the tree at ``tree``.

    A clone keeps the target of a symlink as it is written, so a write
    through a link that points out of the clone changes another tree: the
    checkout the clone was taken from, where the target is absolute.

    Raises:
        ValueError: If ``path`` lies outside ``tree`` once every symlink on
            it is resolved.

    """
    held = pathlib.Path(os.path.realpath(tree))
    resolved = pathlib.Path(os.path.realpath(path))
    if not resolved.is_relative_to(held):
        raise ValueError(
            f'Refusing to write {path}: it leads out of {tree}, to {resolved}.'
        )


def refresh(tree: pathlib.Path, *, env: Mapping[str, str]) -> None:
    """Refresh the git index of the clone at ``tree``, if it is a repository.

    A copy has new inodes, so every index entry is stale, and git would
    hash every tracked file again on each call a side makes.

    Raises:
        RuntimeError: If git cannot refresh the index.

    """
    if not os.path.isdir(tree / '.git'):
        return
    _git(['update-index', '-q', '--refresh'], cwd=tree, env=env)


# ------ helper functions


def _listed(checkout: pathlib.Path, args: list[str]) -> list[str]:
    """Return the paths ``git ls-files -z`` lists in ``checkout`` with ``args``.

    The listing reads the repository's own config and ignore rules alone,
    and takes no lock: it writes nothing in the checkout.

    Raises:
        RuntimeError: If git fails.

    """
    env = dict(os.environ)
    env['GIT_CONFIG_GLOBAL'] = os.devnull
    env['GIT_CONFIG_NOSYSTEM'] = '1'
    cmd = [
        'git',
        '-C',
        f'{checkout}',
        '--no-optional-locks',
        '-c',
        f'core.excludesFile={os.devnull}',
        'ls-files',
        '-z',
        *args,
    ]
    result = subprocess.run(cmd, env=env, capture_output=True, text=True)
    if result.returncode != 0:
        error = result.stderr.strip()
        raise RuntimeError(f'git ls-files failed (exit {result.returncode}): {error!r}')
    return [item for item in result.stdout.split('\0') if item]


def _overlaps(one: str, two: str) -> bool:
    """Return whether one of two folders of a checkout lies in the other or is it.

    The top of the checkout is the empty path, which every folder lies in.
    """
    if (not one) or (not two) or (one == two):
        return True
    return one.startswith(f'{two}/') or two.startswith(f'{one}/')


def _refuse_reach(checkout: pathlib.Path, root: str, *, left: tuple[str, ...]) -> None:
    """Refuse a wiki at ``root`` that reaches into a folder of ``left``.

    Every path is read against the checkout lexically, as a wiki joins a
    link onto its root; an absolute target names the live checkout,
    which keeps the folder, and is passed over.

    Raises:
        ValueError: If a page links into a folder of ``left``, a symlink
            below the root leads into one, or ``links.external`` names one.

    """
    if not left:
        return

    def refuse(relpath: str, holder: str, reach: str) -> None:
        """Refuse ``relpath``, below the checkout, if it lies in a folder left out."""
        for folder in left:
            if (relpath == folder) or relpath.startswith(f'{folder}/'):
                raise ValueError(
                    f'Refusing to snapshot {checkout}: {holder} {reach}, in'
                    f' {folder}, which git ignores and a snapshot leaves out.'
                )

    # the folders the wiki's settings let a page link into
    try:
        settings = json.loads((checkout / root / _SETTINGS).read_bytes())
        external = settings['links']['external']
    except (OSError, ValueError, KeyError, TypeError):
        external = []
    for entry in external if isinstance(external, list) else []:
        if isinstance(entry, str):
            relpath = posixpath.normpath(posixpath.join(root, entry))
            refuse(relpath, f'{root}/{_SETTINGS}', f'names {entry!r} in links.external')
    # the links of every page, read from the root and from the page's folder,
    # and the symlinks below the root
    for folder, folders, names in os.walk(checkout / root):
        here = os.path.relpath(folder, checkout).replace(os.sep, '/')
        for name in (*folders, *names):
            path = os.path.join(folder, name)
            holder = posixpath.normpath(posixpath.join(here, name))
            if os.path.islink(path):
                target = os.readlink(path)
                if not os.path.isabs(target):
                    relpath = posixpath.normpath(posixpath.join(here, target))
                    refuse(relpath, holder, f'is a symlink to {target!r}')
                continue
            if (name in folders) or not name.endswith('.md'):
                continue
            with open(path, 'rb') as handle:
                text = handle.read().decode('utf-8', 'replace')
            for match in _LINK.finditer(text):
                target = match.group(1).rstrip('\\').strip(' \t').partition('#')[0]
                if (not target) or os.path.isabs(target):
                    continue
                for base in (root, here):
                    relpath = posixpath.normpath(posixpath.join(base, target))
                    refuse(relpath, holder, f'links to [[{target}]]')


def _clone_except(
    source: pathlib.Path,
    target: pathlib.Path,
    *,
    left: frozenset[str],
    relpath: str = '',
) -> None:
    """Clone the tree at ``source`` to the new path ``target`` without ``left``.

    A folder on the way to one of ``left`` is made anew, and every entry
    beside it is cloned whole. The folder takes its source's mode and
    times once it holds its entries, as a clone does.

    Args:
        source: The top of the tree.
        target: The new top of the clone.
        left: Folders to leave out, relative to ``source``.
        relpath: The folder to clone, relative to ``source``.

    """
    held = source / relpath
    made = target / relpath
    made.mkdir()
    for name in sorted(os.listdir(held)):
        child = posixpath.join(relpath, name)
        if child in left:
            continue
        if any(folder.startswith(f'{child}/') for folder in left):
            _clone_except(source, target, left=left, relpath=child)
        else:
            clone(held / name, made / name)
    shutil.copystat(held, made)


@typing.overload
def _git(
    cmd: list[str],
    *,
    cwd: Optional[pathlib.Path] = None,
    env: Optional[Mapping[str, str]] = None,
    check: Literal[True] = True,
) -> str: ...


@typing.overload
def _git(
    cmd: list[str],
    *,
    cwd: Optional[pathlib.Path] = None,
    env: Optional[Mapping[str, str]] = None,
    check: Literal[False],
) -> Optional[str]: ...


def _git(
    cmd: list[str],
    *,
    cwd: Optional[pathlib.Path] = None,
    env: Optional[Mapping[str, str]] = None,
    check: bool = True,
) -> Optional[str]:
    """Run a git command and return stripped stdout.

    Args:
        cmd: Git subcommand and arguments (without ``git`` prefix).
        cwd: Working directory for the command.
        env: Full environment for the command: the side's built one for a
            clone's index refresh, so git reads the config that side's own
            git calls read. ``None`` runs under the caller's environment,
            as a query about the host does.
        check: Raise ``RuntimeError`` on non-zero exit.

    Returns:
        Stripped stdout string, or ``None`` on non-zero exit or a missing
        git binary when ``check`` is ``False``.

    """
    full_cmd = ['git']
    if cwd:
        full_cmd.extend(['-C', f'{cwd}'])
    full_cmd.extend(cmd)
    # a missing git binary is treated like a failed command, so a query that
    # passes check=False degrades to a clean no-op
    try:
        result = subprocess.run(full_cmd, env=env, capture_output=True, text=True)
    except FileNotFoundError as e:
        if not check:
            return None
        cmd_string = ' '.join(cmd)
        raise RuntimeError(f'git {cmd_string} failed: {e}') from e
    if result.returncode != 0:
        if check:
            cmd_string = ' '.join(cmd)
            error = result.stderr.strip()
            raise RuntimeError(
                f'git {cmd_string} failed (exit {result.returncode}): {error!r}'
            )
        return None
    return result.stdout.strip()
