"""Top-level fixtures and pytest config for the ``wiki`` suite."""

from __future__ import annotations

import hashlib
import os
import pathlib
import sys
from collections.abc import Iterator

import pytest

import wiki
from wiki.constants import OFFLINE_MODE, WIKI_FREEZE_TIME

# the CLI suite drives the installed wiki console script as a subprocess,
# which coverage's in-process tracer cannot see; under --cov, point both the
# parent and (via coverage's startup hook) every subprocess at one config + data
# file, so the CLI lines are measured and combined instead of reading near-zero
if any(arg == '--cov' or arg.startswith('--cov=') for arg in sys.argv):
    _cov_root = pathlib.Path(__file__).resolve().parent.parent
    os.environ.setdefault('COVERAGE_PROCESS_START', str(_cov_root / 'pyproject.toml'))
    os.environ.setdefault('COVERAGE_FILE', str(_cov_root / '.coverage'))

# env vars a live wiki deployment may export -- tests must not inherit them:
# an ambient OFFLINE_MODE=true silently skips the download paths the config
# tests exercise, and core validates the var fail-loud, so any other ambient
# value breaks every in-process init/update_config test; an ambient
# WIKI_FREEZE_TIME fixes every stamp the suite reads off the
# clock (see _isolate_ambient_env)
_AMBIENT_ENV_VARS = [OFFLINE_MODE, WIKI_FREEZE_TIME]

# env vars that point git's user config away from HOME -- dropped with HOME
# pinned, so no git lookup reads the developer's files (see _isolate_git_home)
_GIT_HOME_ENV_VARS = ['XDG_CONFIG_HOME']


@pytest.fixture(autouse=True)
def _isolate_trust_store(
    tmp_path_factory: pytest.TempPathFactory,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Point the user-global trust store at a throwaway dir per test.

    The ``.wiki/wiki.py`` trust gate reads ``~/.wiki/settings.json``;
    without this a hook-loading test would read (and a ``wiki trust`` test
    would mutate) the real user's trusted-wiki list. ``WIKI_CONFIG_DIR``
    redirects it to a fresh dir, so every test starts trusting nothing and
    the CLI subprocesses inherit the same isolated store.
    """
    home = tmp_path_factory.mktemp('wiki_config')
    monkeypatch.setenv('WIKI_CONFIG_DIR', str(home))


@pytest.fixture(scope='session', autouse=True)
def _isolate_ambient_env() -> Iterator[None]:
    """Strip a live deployment's exported env for the whole session.

    An offline host exports ``OFFLINE_MODE`` for every tool that reads it (a
    CI job, or a shell set up for another tool that honors the same switch).
    Inherited by the suite, ``true`` skips the stubbed downloads the config
    tests assert on, and a value outside true/false makes every in-process
    ``init``/``update_config`` call raise ``ValueError``. A shell set up
    for a fixed-clock run exports ``WIKI_FREEZE_TIME``; inherited, it fixes
    every stamp and opens every command's stderr with its notice. An
    in-process test that needs a var sets it with the function-scoped
    ``monkeypatch``, which runs later and is undone per test; a CLI test
    hands it to the ``_wiki`` runner's ``env`` overlay, and the runner
    pins ``OFFLINE_MODE`` per subprocess and passes the rest of this
    environment on.
    """
    monkeypatch = pytest.MonkeyPatch()
    for var in _AMBIENT_ENV_VARS:
        monkeypatch.delenv(var, raising=False)
    yield
    monkeypatch.undo()


@pytest.fixture(scope='session', autouse=True)
def _isolate_git_home(tmp_path_factory: pytest.TempPathFactory) -> Iterator[None]:
    """Point ``HOME`` at an empty dir and drop ``XDG_CONFIG_HOME`` for the session.

    The engine's git calls drop ``GIT_CONFIG_GLOBAL`` with the rest of the
    ``GIT_*`` variables, so the helpers' null-device pin never reaches them:
    the developer's ``~/.gitconfig``, ``~/.config/git/attributes`` and
    ``~/.config/git/ignore`` (or the same files under ``$XDG_CONFIG_HOME``)
    would answer the merge-mapping and ignore lookups. In-process engine
    calls, the CLI subprocesses and the nested ``wiki _merge`` that ``git
    merge`` starts all copy this environment, so one guard covers them.
    """
    monkeypatch = pytest.MonkeyPatch()
    monkeypatch.setenv('HOME', str(tmp_path_factory.mktemp('home')))
    for var in _GIT_HOME_ENV_VARS:
        monkeypatch.delenv(var, raising=False)
    yield
    monkeypatch.undo()


@pytest.fixture(scope='session', autouse=True)
def _package_seeds_stay_pristine() -> Iterator[None]:
    """Fail the session when a test mutates the package's seed trees.

    Templates and skills are read straight from the installed package,
    so a test that writes through such a path corrupts the working tree
    for every later test and every live run. Digest the seed trees
    before and after the session and fail loudly on drift.
    """
    package = pathlib.Path(wiki.__file__).parent
    seeds = ('_assets', 'skills')

    def digest() -> str:
        sha = hashlib.sha256()
        for seed in seeds:
            for path in sorted((package / seed).rglob('*')):
                if path.is_file():
                    sha.update(str(path.relative_to(package)).encode())
                    sha.update(path.read_bytes())
        return sha.hexdigest()

    before = digest()
    yield
    assert digest() == before, (
        'package seed trees (_assets/skills) were modified by the test'
        ' suite -- a test wrote through a package path'
    )
