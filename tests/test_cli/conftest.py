"""Shared helpers for the ``wiki`` CLI subprocess tests.

The CLI suite drives the real ``wiki`` console script as a subprocess;
test modules pull the hermetic runner in with ``from .conftest import
_wiki`` and skip themselves with ``_needs_wiki`` when the script is not
installed.
"""

from __future__ import annotations

import pathlib
import subprocess
from collections.abc import Mapping
from typing import Optional

import pytest

from tests._helpers import WIKI, _env, _git
from wiki.constants import OFFLINE_MODE

# gates the tests that run the wiki console script
_needs_wiki = pytest.mark.skipif(
    WIKI is None,
    reason='wiki console script not installed',
)


def _wiki(
    cwd: pathlib.Path,
    *args: str,
    home: Optional[pathlib.Path] = None,
    env: Optional[Mapping[str, Optional[str]]] = None,
    allow_download: bool = False,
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
    # a command that hangs, such as on a read of a FIFO, fails its test
    # rather than stalling the suite
    return subprocess.run(
        [WIKI, *args],
        cwd=cwd,
        capture_output=True,
        text=True,
        env=_env(overlay=overlay),
        timeout=120,
    )


def _git_repo(path: pathlib.Path) -> None:
    """Initialize a git repository at ``path`` on ``main``.

    The repository carries a local commit identity: ``_git`` reads no
    global config, so a commit finds no other.
    """
    assert _git(path, 'init', '-q', '-b', 'main').returncode == 0
    _git(path, 'config', 'user.email', 't@t')
    _git(path, 'config', 'user.name', 't')
