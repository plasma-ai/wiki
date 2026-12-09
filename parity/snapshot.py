"""Functions for copy-on-write snapshots of a checkout."""

from __future__ import annotations

import json
import os
import pathlib
import posixpath
import re
import shutil
import stat
import subprocess
import sys
import typing
from collections.abc import Mapping, Sequence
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


def slim(checkout: pathlib.Path, target: pathlib.Path, *, root: str) -> tuple[str, ...]:
    """Snapshot the checkout at ``checkout`` to ``target`` without what it ignores.

    The snapshot leaves out the folders :func:`left_out` names for the
    wiki at ``root``: build output and environments that no wiki command
    reads, which every tree of a run would otherwise clone and scan.

    Returns:
        The folders left out, relative to the checkout.

    Raises:
        ValueError: If :func:`validate` refuses the checkout or the target,
            or if :func:`left_out` refuses the checkout.

    """
    validate(checkout, target)
    left = left_out(checkout, root=root)
    if not left:
        clone(checkout, target)
        return left
    _clone_except(checkout, target, left=frozenset(left))
    return left


def left_out(checkout: pathlib.Path, *, root: str) -> tuple[str, ...]:
    """Return the folders of ``checkout`` that a snapshot for ``root`` leaves out.

    A folder is left out when the repository's own ignore rules match it
    whole and it lies outside every wiki root and holds none: the root
    ``root`` names, which counts whether or not it holds a settings file,
    as a bare index tree runs too, and each root whose settings file git
    lists. Git lists no file of a nested repository, so a wiki inside an
    ignored one counts only as ``root``; a run reads another wiki only
    through a reach of its own, which is refused. The rules are the
    repository's alone, as a side's git reads them under its scratch home.
    A plain folder leaves nothing out. The command reads the repository
    and writes nothing there.

    Args:
        checkout: The checkout to snapshot.
        root: The root of the wiki a run takes the snapshot for, relative
            to the checkout.

    Returns:
        The folders, relative to the checkout, in sorted order.

    Raises:
        ValueError: If the wiki at ``root`` reaches into a folder that would
            be left out, where the file system resolves the reach: a page
            links into it, a symlink below the root leads into it, or
            ``links.external`` names it. The wiki would then see another
            tree than the checkout holds.
        RuntimeError: If git cannot list the repository.

    """
    if not os.path.isdir(checkout / '.git'):
        return ()
    # list the folders the rules match whole, and every settings file
    args = ['--others', '--ignored', '--exclude-standard', '--directory']
    ignored = [item[:-1] for item in _listed(checkout, args) if item.endswith('/')]
    pattern = f':(glob)**/{_SETTINGS}'
    settings = _listed(checkout, ['--cached', '--others', '--', pattern])
    roots = {posixpath.dirname(posixpath.dirname(item)) for item in settings}
    roots.add(posixpath.normpath(root))
    # keep a folder that lies in a wiki root or holds one
    kept = [
        folder
        for folder in ignored
        if not any(_overlaps(folder, other) for other in roots)
    ]
    left = tuple(sorted(kept))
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


def ignored(checkout: pathlib.Path, paths: Sequence[str]) -> tuple[str, ...]:
    """Return those of ``paths`` that the repository at ``checkout`` ignores.

    Each path is relative to the checkout. The rules are the repository's
    alone, as a side's git reads them under its scratch home; a folder
    counts as the folder it is. A plain folder ignores nothing.

    Raises:
        RuntimeError: If git fails.

    """
    if (not paths) or not os.path.isdir(checkout / '.git'):
        return ()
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
        'check-ignore',
        '-z',
        '--stdin',
    ]
    given = b''.join(os.fsencode(path) + b'\0' for path in paths)
    result = subprocess.run(cmd, env=env, input=given, capture_output=True)
    # NOTE: git ends 1 where it ignores none of them
    if result.returncode not in (0, 1):
        error = result.stderr.decode('utf-8', 'replace').strip()
        raise RuntimeError(
            f'git check-ignore failed (exit {result.returncode}): {error!r}'
        )
    found = {os.fsdecode(item) for item in result.stdout.split(b'\0') if item}
    return tuple(path for path in paths if path in found)


# ------ helper functions


def _listed(checkout: pathlib.Path, args: list[str]) -> list[str]:
    """Return the paths ``git ls-files -z`` lists in ``checkout`` with ``args``.

    The listing reads the repository's own config and ignore rules alone,
    and takes no lock: it writes nothing in the checkout. A path is decoded
    as ``os.listdir`` decodes a name, so a name that is no valid UTF-8
    compares equal to the one a walk of the checkout gives.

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
    # NOTE: the listing is file names, which are bytes; `_git` decodes its
    # output as text and strips it, so it cannot carry one
    result = subprocess.run(cmd, env=env, capture_output=True)
    if result.returncode != 0:
        error = result.stderr.decode('utf-8', 'replace').strip()
        raise RuntimeError(f'git ls-files failed (exit {result.returncode}): {error!r}')
    return [os.fsdecode(item) for item in result.stdout.split(b'\0') if item]


def _overlaps(one: str, two: str) -> bool:
    """Return whether one of two folders of a checkout lies in the other or is it.

    The top of the checkout is the empty path, which every folder lies in.
    """
    if (not one) or (not two) or (one == two):
        return True
    return one.startswith(f'{two}/') or two.startswith(f'{one}/')


def _refuse_reach(checkout: pathlib.Path, root: str, *, left: tuple[str, ...]) -> None:
    """Refuse a wiki at ``root`` that reaches into a folder of ``left``.

    A reach is judged where the file system resolves it, as a wiki's own
    reads land: every symlink on it is followed, and a folder is known by
    its device and inode, so a reach spelled in another case on a volume
    that folds case still lands in it. A page link is joined onto the root
    and onto the page's folder, with and without ``.md``, as a wiki joins
    one. An absolute target names the live checkout, which keeps the
    folder, and is passed over.

    Raises:
        ValueError: If a page links into a folder of ``left``, a symlink
            below the root leads into one, or ``links.external`` names one.

    """
    if not left:
        return
    held = {}
    for folder in left:
        status = os.stat(checkout / folder)
        held[(status.st_dev, status.st_ino)] = folder
    top = os.path.realpath(checkout)
    # the folder of left each resolved path lies in, or None
    within: dict[str, Optional[str]] = {}
    seen: set[str] = set()

    def lies(place: str) -> Optional[str]:
        """Return the folder of ``left`` the resolved path ``place`` lies in."""
        if place not in within:
            try:
                status = os.stat(place)
                folder = held.get((status.st_dev, status.st_ino))
            except OSError:
                folder = None
            parent = os.path.dirname(place)
            if (folder is None) and (place != top) and (parent != place):
                folder = lies(parent)
            within[place] = folder
        return within[place]

    def refuse(path: str, holder: str, reach: str) -> None:
        """Refuse ``path`` if, once resolved, it lies in a folder of ``left``."""
        if path in seen:
            return
        seen.add(path)
        # NOTE: a target that holds a NUL names no file, so it reaches none
        try:
            place = os.path.realpath(path)
        except ValueError:
            return
        folder = lies(place)
        if folder is not None:
            raise ValueError(
                f'Refusing to snapshot {checkout}: {holder!r} {reach}, in'
                f' {folder!r}, which git ignores and a snapshot leaves out.'
            )

    base = os.path.join(checkout, root)
    # the folders the wiki's settings let a page link into
    try:
        settings = json.loads((checkout / root / _SETTINGS).read_bytes())
        external = settings['links']['external']
    except (OSError, ValueError, KeyError, TypeError):
        external = []
    for entry in external if isinstance(external, list) else []:
        if isinstance(entry, str) and not os.path.isabs(entry):
            path = os.path.normpath(os.path.join(base, entry))
            holder = posixpath.join(root, _SETTINGS)
            refuse(path, holder, f'names {entry!r} in links.external')
    # the links of every page, read from the root and from the page's folder,
    # and the symlinks below the root
    for folder, folders, names in os.walk(base):
        here = os.path.relpath(folder, checkout).replace(os.sep, '/')
        for name in (*folders, *names):
            path = os.path.join(folder, name)
            holder = posixpath.normpath(posixpath.join(here, name))
            if os.path.islink(path):
                target = os.readlink(path)
                if not os.path.isabs(target):
                    refuse(path, holder, f'is a symlink to {target!r}')
                continue
            if (name in folders) or not name.endswith('.md'):
                continue
            # only a regular file is read, so a FIFO holds no run; a file that
            # cannot be read reaches nothing
            try:
                if not stat.S_ISREG(os.lstat(path).st_mode):
                    continue
                with open(path, 'rb') as handle:
                    text = handle.read().decode('utf-8', 'replace')
            except OSError:
                continue
            for match in _LINK.finditer(text):
                target = match.group(1).rstrip('\\').strip(' \t').partition('#')[0]
                if (not target) or os.path.isabs(target):
                    continue
                for start in (base, folder):
                    joined = os.path.normpath(os.path.join(start, target))
                    for candidate in (joined, f'{joined}.md'):
                        refuse(candidate, holder, f'links to [[{target}]]')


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
