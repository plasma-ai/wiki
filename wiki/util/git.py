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


def refuse_irregular_attributes(
    path: pathlib.Path,
    folders: Iterable[pathlib.Path] = (),
) -> None:
    """Refuse an attributes file git reads for ``path`` that is not regular.

    git reads the ``.gitattributes`` of the repository's top level and of
    each folder down to ``path`` for a file there, and its read of a FIFO
    waits for a writer, so ``git check-attr`` would hang, as would the
    merge driver's wiring, which reads the files itself. The attributes
    file of each of ``folders``, below ``path``, is judged after them:
    ``git status`` reads those of the folders of each file it looks into.
    ``path`` may not exist yet, as at ``wiki init``: the folders that do
    are judged, from the nearest one up. Outside a repository nothing is
    judged, and a file that cannot be looked at is left to git.

    Raises:
        ValueError: If one of those files is not a regular file, such as
            a FIFO, naming it relative to ``path``.

    """
    # the nearest folder that exists answers for a path not yet made
    start = path
    while not start.is_dir():
        start = start.parent
    cdup = _git(['rev-parse', '--show-cdup'], cwd=start, check=False)
    if cdup is None:
        return
    # each '..' is resolved by the kernel, as git walks the folders on disk,
    # so a link in the spelling of path never misplaces the top level
    lead = '../' * len(path.relative_to(start).parts)
    for depth in range(len(pathlib.PurePosixPath(cdup).parts), -1, -1):
        name = '../' * depth + '.gitattributes'
        attributes = start / name
        if os.path.exists(attributes) and not os.path.isfile(attributes):
            raise ValueError(f'Cannot read {lead}{name} (not a regular file).')
    # the root's own file is judged above
    for folder in folders:
        if folder == path:
            continue
        attributes = folder / '.gitattributes'
        if os.path.exists(attributes) and not os.path.isfile(attributes):
            relpath = attributes.relative_to(path)
            raise ValueError(f'Cannot read {relpath} (not a regular file).')
