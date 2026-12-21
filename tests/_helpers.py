"""Shared helpers for the ``wiki`` test suite."""

from __future__ import annotations

import os
import pathlib
import shutil
import struct
import subprocess
import sys
from collections.abc import Mapping, Sequence
from typing import Optional

import pytest

__all__ = [
    '_needs_unprivileged',
    'VENV_BIN',
    'WIKI',
    'GIT',
    '_needs_git',
    '_env',
    '_git',
    '_require_folding',
    '_tzif',
]

# gates the tests that rely on a permission denial
_needs_unprivileged = pytest.mark.skipif(
    os.geteuid() == 0,
    reason='needs a non-root user',
)

# prefer the console script beside the running interpreter (this checkout's
# venv) over PATH, which may resolve a different install or a broken shim
VENV_BIN = pathlib.Path(sys.executable).parent
WIKI = shutil.which('wiki', path=VENV_BIN) or shutil.which('wiki')
GIT = shutil.which('git')

# gates the tests that drive a real git repository
_needs_git = pytest.mark.skipif(GIT is None, reason='requires git')


def _env(*, overlay: Optional[Mapping[str, Optional[str]]] = None) -> dict[str, str]:
    """Build the hermetic base environment for suite subprocesses.

    ``overlay`` holds one call's own variables, set last so each wins
    over the value built here; a ``None`` value removes its variable.
    """
    env = dict(os.environ)
    # drop color-forcing vars: typer force-enables ANSI when any is set (e.g.
    # GITHUB_ACTIONS in CI), and the escapes it injects inside option names
    # break plain-substring assertions on captured output
    for var in ('GITHUB_ACTIONS', 'FORCE_COLOR', 'PY_COLORS'):
        env.pop(var, None)
    # point git's global and system config at the null device: the developer's
    # ~/.gitconfig (commit.gpgsign, core.hooksPath, merge.conflictstyle, ...)
    # must not perturb _git commits or the nested `git merge` runs
    env['GIT_CONFIG_GLOBAL'] = os.devnull
    env['GIT_CONFIG_SYSTEM'] = os.devnull
    # the site-packages install is a frozen copy, so PYTHONPATH puts this
    # worktree first and the console script imports the edited package
    worktree = pathlib.Path(__file__).resolve().parents[1]
    env['PYTHONPATH'] = os.pathsep.join(
        part for part in (str(worktree), env.get('PYTHONPATH', '')) if part
    )
    # the console script's directory leads PATH so nested invocations by bare
    # name (a `git merge` running the registered `wiki _merge` driver) resolve
    # this checkout's install
    path = env.get('PATH', '')
    env['PATH'] = f'{VENV_BIN}{os.pathsep}{path}'
    # overlay the call's own variables
    for name, value in (overlay or {}).items():
        if value is None:
            env.pop(name, None)
        else:
            env[name] = value
    return env


def _git(
    cwd: pathlib.Path,
    *args: str,
    env: Optional[Mapping[str, Optional[str]]] = None,
) -> subprocess.CompletedProcess:
    """Run a git command in ``cwd``, capturing text output.

    Runs under the suite's hermetic environment (see ``_env``), whose
    PATH prepend lets a ``git merge`` resolve the registered
    ``wiki _merge`` driver by bare name; ``env`` sets or removes
    variables for this run alone, as ``_wiki``'s does. No ``check``:
    the merge tests assert on conflict exit codes.
    """
    return subprocess.run(
        [GIT, '-C', f'{cwd}', *args],
        capture_output=True,
        text=True,
        env=_env(overlay=env),
    )


def _require_folding(folder: pathlib.Path, stored: str, typed: str) -> None:
    """Skip the test unless ``folder``'s filesystem finds ``stored`` as ``typed``.

    Case and normalization folding depend on the filesystem, not the
    platform, so a folder made as ``stored`` is looked up as ``typed``,
    then removed.
    """
    probe = folder / stored
    probe.mkdir()
    folds = (folder / typed).exists()
    probe.rmdir()
    if not folds:
        pytest.skip(f'requires a filesystem that finds {stored!r} as {typed!r}')


def _tzif(
    transitions: Sequence[tuple[int, int]] = (),
    types: Sequence[tuple[int, int, int]] = ((0, 0, 0),),
    chars: bytes = b'UTC\0',
    *,
    footer: bytes = b'\n\n',
    version: bytes = b'2',
    later: Optional[bytes] = None,
    indicators: tuple[bytes, bytes] = (b'', b''),
) -> bytes:
    """Return TZif data of ``transitions`` (instant, type) and ``types`` (offset, daylight, abbreviation start).

    Data of version NUL is one header and a block of 32-bit times. A later
    version adds a block of no transitions under the first header, then a
    second header of version ``later`` (``version`` by default), the block
    of 64-bit times, and ``footer``. ``indicators`` holds the standard and
    the UT indicators.
    """
    if later is None:
        later = version

    def header(version: bytes, count: int) -> bytes:
        counts = (len(ut), len(standard), 0, count, len(types), len(chars))
        return b'TZif' + version + bytes(15) + struct.pack('>6l', *counts)

    def block(listed: Sequence[tuple[int, int]], time_size: int) -> bytes:
        times = b''.join(
            instant.to_bytes(time_size, 'big', signed=True) for instant, _ in listed
        )
        indices = bytes(index for _, index in listed)
        records = b''.join(struct.pack('>lBB', *record) for record in types)
        return times + indices + records + chars + standard + ut

    standard, ut = indicators
    if version == b'\0':
        return header(version, len(transitions)) + block(transitions, 4)
    first = header(version, 0) + block((), 4)
    second = header(later, len(transitions)) + block(transitions, 8)
    return first + second + footer
