"""Functions for running git commands."""

from __future__ import annotations

import os
import pathlib
import subprocess
import typing
from collections.abc import Iterable
from typing import Literal, Optional, Union

__all__ = []

# the GIT_* variables callers set to restrict git around the wiki -- a
# discovery ceiling, a lock-free read -- pass the environment scrub in _git
_GIT_RESTRICTING = frozenset({'GIT_CEILING_DIRECTORIES', 'GIT_OPTIONAL_LOCKS'})


class GitInputs:
    """The files git reads the attributes and ignore rules of a path from.

    git's read of a file that is not regular, such as a FIFO, waits for a
    writer, so a git command that reads one would hang: :meth:`refuse`
    judges a kind of these files first. git reads the ``.gitattributes``
    and ``.gitignore`` of the repository's top level and of each folder
    down to the folder of each path it looks at, the repository's own
    ``info/attributes`` and ``info/exclude``, and the user's global
    ``core.attributesFile`` and ``core.excludesFile`` (by default
    ``attributes`` and ``ignore`` under ``$XDG_CONFIG_HOME/git``, else
    ``~/.config/git``). Their names are resolved once a repository
    answers, from one ``git rev-parse``, so a run that makes the
    repository finds it, and the global files' from one ``git config``
    when a judgment first asks for them; each judgment looks at the disk
    afresh. ``path`` may not exist yet, as at ``wiki init``: the
    nearest folder that does answers for it. Outside a repository there
    is nothing to judge, and a file that cannot be looked at is left to
    git.
    """

    def __init__(self: GitInputs, path: pathlib.Path) -> None:
        """Resolve the files git reads for ``path``."""
        self._path = path
        self._resolve()

    def _resolve(self: GitInputs) -> None:
        """Resolve the files git reads for the path, where a repository answers."""
        path = self._path
        # the nearest folder that exists answers for a path not yet made
        start = path
        while not start.is_dir():
            start = start.parent
        self._start = start
        self._lead = '../' * len(path.relative_to(start).parts)
        self._depth = -1
        self._top = start
        self._private: dict[str, tuple[pathlib.Path, str]] = {}
        self._personal: Optional[dict[str, pathlib.Path]] = None
        cmd = [
            'rev-parse',
            '--is-inside-work-tree',
            '--show-cdup',
            '--git-path',
            'info/attributes',
            '--git-path',
            'info/exclude',
        ]
        result = _git(cmd, cwd=start, raw=True)
        if (result is None) or (result.returncode != 0):
            return
        lines = os.fsdecode(result.stdout).split('\n')
        # a git folder is no worktree, and git names no top level from one
        if lines[0] != 'true':
            return
        cdup, attributes, exclude = lines[1:4]
        self._depth = len(pathlib.PurePosixPath(cdup).parts)
        self._top = start / cdup
        # a path git names from the folder it ran in is shown from path
        for kind, name in (('attributes', attributes), ('ignores', exclude)):
            shown = name if os.path.isabs(name) else f'{self._lead}{name}'
            self._private[kind] = (start / name, shown)

    def _personal_files(self: GitInputs) -> dict[str, pathlib.Path]:
        """Return the global file of each kind git reads one of, by the kind.

        The last value of each key, read as git reads a path, else git's
        own default; git resolves a relative value from the top level,
        where it runs. Read once, when a judgment first asks.
        """
        if self._personal is not None:
            return self._personal
        self._personal = {}
        cmd = [
            'config',
            '-z',
            '--path',
            '--get-regexp',
            r'^core\.(attributesfile|excludesfile)$',
        ]
        listed = _git(cmd, cwd=self._start, raw=True)
        values: dict[str, str] = {}
        if (listed is not None) and (listed.returncode == 0):
            for entry in listed.stdout.split(b'\0'):
                key, _, value = os.fsdecode(entry).partition('\n')
                if key:
                    values[key] = value
        config_home = None
        if os.environ.get('XDG_CONFIG_HOME'):
            config_home = pathlib.Path(os.environ['XDG_CONFIG_HOME'])
        elif os.environ.get('HOME'):
            config_home = pathlib.Path(os.environ['HOME'], '.config')
        for kind, key, default in (
            ('attributes', 'core.attributesfile', 'attributes'),
            ('ignores', 'core.excludesfile', 'ignore'),
        ):
            if values.get(key):
                self._personal[kind] = self._top / values[key]
            elif config_home is not None:
                self._personal[kind] = config_home / 'git' / default
        return self._personal

    def refuse(
        self: GitInputs,
        kind: Literal['attributes', 'ignores'],
        folders: Iterable[pathlib.Path] = (),
        *,
        personal: bool = True,
    ) -> None:
        """Refuse a file of ``kind`` git reads for ``path`` that is not regular.

        Judged in turn: the ``.gitattributes`` (or ``.gitignore``) of the
        repository's top level and of each folder down to ``path``, that
        of each of ``folders``, below ``path``, the repository's
        ``info/attributes`` (or ``info/exclude``), and the user's global
        file, unless ``personal`` is false, for a command that pins it
        out.

        Raises:
            ValueError: If one of those files is not a regular file, such
                as a FIFO, naming it relative to ``path``, or by the path
                git names where git names it outside the worktree.

        """
        if self._depth < 0:
            self._resolve()
        if self._depth < 0:
            return
        filename = '.gitattributes' if kind == 'attributes' else '.gitignore'
        # each '..' is resolved by the kernel, as git walks the folders on disk,
        # so a link in the spelling of path never misplaces the top level
        for depth in range(self._depth, -1, -1):
            name = '../' * depth + filename
            if _irregular(self._start / name):
                raise _irregular_error(f'{self._lead}{name}')
        # the path's own file is judged above
        for folder in folders:
            if folder == self._path:
                continue
            file = folder / filename
            if _irregular(file):
                raise _irregular_error(str(file.relative_to(self._path)))
        private, shown = self._private[kind]
        if _irregular(private):
            raise _irregular_error(shown)
        if personal:
            file = self._personal_files().get(kind)
            if (file is not None) and _irregular(file):
                raise _irregular_error(str(file))


# ------ helper functions


@typing.overload
def _git(
    cmd: list[str],
    *,
    cwd: Optional[pathlib.Path] = None,
    check: Literal[True] = True,
    input: Optional[bytes] = None,
) -> str: ...


@typing.overload
def _git(
    cmd: list[str],
    *,
    cwd: Optional[pathlib.Path] = None,
    check: Literal[False],
    input: Optional[bytes] = None,
) -> Optional[str]: ...


@typing.overload
def _git(
    cmd: list[str],
    *,
    cwd: Optional[pathlib.Path] = None,
    check: bool = True,
    input: Optional[bytes] = None,
    raw: Literal[True],
) -> Optional[subprocess.CompletedProcess[bytes]]: ...


def _git(
    cmd: list[str],
    *,
    cwd: Optional[pathlib.Path] = None,
    check: bool = True,
    input: Optional[bytes] = None,
    raw: bool = False,
) -> Optional[Union[str, subprocess.CompletedProcess[bytes]]]:
    """Run a git command and return stripped stdout.

    Args:
        cmd: Git subcommand and arguments (without ``git`` prefix).
        cwd: Working directory for the command.
        check: Raise ``RuntimeError`` on non-zero exit.
        input: Bytes payload for git's stdin (a ``--stdin`` batch).
        raw: Return the ``CompletedProcess`` -- bytes stdout, returncode
            unjudged -- for callers that read exit codes themselves;
            ``check`` is not consulted.

    Returns:
        Stripped stdout string, or ``None`` on non-zero exit when
        ``check`` is ``False``. In ``raw`` mode, the completed process,
        or ``None`` when the git binary is missing.

    """
    # cwd rides `-C`, handed to git rather than the OS: an fsdecoded repo
    # path round-trips through argv, where a process working directory
    # would fail outright on a path the running locale cannot name
    full_cmd = ['git']
    if cwd:
        full_cmd.extend(['-C', f'{cwd}'])
    full_cmd.extend(cmd)
    # the repository a command answers from is the one enclosing cwd, never
    # one the caller's environment names: a git hook exports GIT_DIR
    # (relative, resolving against this cwd) and a caller may export one
    # pointing at another repo -- either would answer with, or mutate, a
    # foreign repository's state; a caller's ceiling or lock-free setting
    # only restricts git, so it passes and still holds
    env = {
        name: value
        for name, value in os.environ.items()
        if (not name.startswith('GIT_')) or (name in _GIT_RESTRICTING)
    }
    # a missing git binary is treated like a failed command, so callers that
    # pass check=False (or read the raw result) degrade to a clean no-op;
    # output is captured as bytes and fsdecoded -- text mode would decode with
    # the locale codec and raise on an undecodable repo path
    try:
        result = subprocess.run(
            full_cmd,
            input=input,
            capture_output=True,
            env=env,
        )
    except FileNotFoundError as e:
        if raw or not check:
            return None
        cmd_string = ' '.join(cmd)
        raise RuntimeError(f'git {cmd_string} failed: {e}') from e
    if raw:
        return result
    if result.returncode != 0:
        if check:
            cmd_string = ' '.join(cmd)
            error = os.fsdecode(result.stderr).strip()
            raise RuntimeError(
                f'git {cmd_string} failed (exit {result.returncode}): {error!r}'
            )
        return None
    output = os.fsdecode(result.stdout).strip()
    return output


def _irregular(path: pathlib.Path) -> bool:
    """Return ``True`` if ``path`` exists and is not a regular file."""
    return os.path.exists(path) and not os.path.isfile(path)


def _irregular_error(shown: str) -> ValueError:
    """Return the refusal of a file git reads that is not regular."""
    return ValueError(f'Cannot read {shown} (not a regular file).')
