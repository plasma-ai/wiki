"""Tests that the suite is hermetic against a live deployment's env.

An offline host exports ``OFFLINE_MODE`` for every tool that reads it (a
CI job, or a shell set up for another tool that honors the same switch). If
the suite inherits it, ``true`` skips the stubbed downloads the config
tests assert on, and a value outside true/false makes every in-process
``init``/``update_config`` call raise ``ValueError``. A shell set up for
a fixed-clock run exports ``WIKI_FREEZE_TIME``, which fixes every stamp
and opens every command's stderr with its notice. The developer's home
directory holds git config, attributes and ignore files that would answer
the engine's git lookups. The autouse fixtures in ``tests/conftest.py``
strip or pin all of these; these tests guard that contract.
"""

from __future__ import annotations

import os
import pathlib

import pytest

from tests.conftest import _AMBIENT_ENV_VARS, _GIT_HOME_ENV_VARS

__all__ = [
    'test_ambient_env_neutralized',
    'test_git_home_isolated',
]


def test_ambient_env_neutralized() -> None:
    """The inherited deployment env must not leak into any test."""
    leaked = {var: os.environ[var] for var in _AMBIENT_ENV_VARS if var in os.environ}
    assert not leaked, f'ambient env leaked into the suite: {leaked}'


def test_git_home_isolated(tmp_path_factory: pytest.TempPathFactory) -> None:
    """The developer's home and config dir must not reach any git lookup."""
    home = pathlib.Path(os.environ['HOME'])
    assert home.is_relative_to(tmp_path_factory.getbasetemp()), home
    leaked = {var: os.environ[var] for var in _GIT_HOME_ENV_VARS if var in os.environ}
    assert not leaked, f'git config dir leaked into the suite: {leaked}'
