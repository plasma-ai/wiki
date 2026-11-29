"""Shared helpers for the ``wiki`` CLI subprocess tests.

The CLI suite drives the real ``wiki`` console script as a subprocess;
test modules pull the hermetic runner in with ``from .conftest import
_wiki`` and skip themselves with ``_needs_wiki`` when the script is not
installed.
"""

from __future__ import annotations

import os
import pathlib
import shutil
import subprocess
import sys
from collections.abc import Mapping
from typing import Optional

import pytest

from wiki.constants import OFFLINE_MODE

# prefer the console script beside the running interpreter (this checkout's
# venv) over PATH, which may resolve a different install or a broken shim
VENV_BIN = pathlib.Path(sys.executable).parent
WIKI = shutil.which('wiki', path=VENV_BIN) or shutil.which('wiki')
GIT = shutil.which('git')

# gates the tests that run the wiki console script
_needs_wiki = pytest.mark.skipif(
    WIKI is None,
    reason='wiki console script not installed',
)


def _env(overlay: Optional[Mapping[str, Optional[str]]] = None) -> dict[str, str]:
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
    worktree = pathlib.Path(__file__).resolve().parents[2]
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


def _wiki(
    cwd: pathlib.Path,
    *args: str,
    allow_download: bool = False,
    home: Optional[pathlib.Path] = None,
    env: Optional[Mapping[str, Optional[str]]] = None,
) -> subprocess.CompletedProcess:
    """Run the ``wiki`` CLI in ``cwd`` and capture text output.

    Plugin downloads are skipped by default so the suite stays offline;
    pass ``allow_download=True`` to exercise the real network fetch.
    ``HOME`` is always isolated -- to ``home`` when given, else ``cwd``
    -- so commands that write under the home directory (install
    targets) never touch or depend on the developer's real one. ``env``
    sets or removes variables for this run alone (see ``_env``), so a
    test never changes ``os.environ`` to reach the subprocess. ``env``
    cannot set ``HOME`` or ``OFFLINE_MODE``: ``home`` and
    ``allow_download`` control those.
    """
    overlay = {
        **(env or {}),
        OFFLINE_MODE: 'false' if allow_download else 'true',
        'HOME': str(home if home is not None else cwd),
    }
    return subprocess.run(
        [WIKI, *args],
        cwd=cwd,
        capture_output=True,
        text=True,
        env=_env(overlay),
    )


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
        env=_env(env),
    )


def _git_repo(path: pathlib.Path) -> None:
    """Initialize a git repository at ``path`` on ``main``.

    The repository carries a local commit identity: ``_git`` reads no
    global config, so a commit finds no other.
    """
    assert _git(path, 'init', '-q', '-b', 'main').returncode == 0
    _git(path, 'config', 'user.email', 't@t')
    _git(path, 'config', 'user.name', 't')
