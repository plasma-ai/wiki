"""Shared helpers for the ``wiki`` test suite."""

from __future__ import annotations

import os
import shutil

import pytest

__all__ = [
    '_needs_unprivileged',
    '_needs_git',
]

# gates the tests that rely on a permission denial
_needs_unprivileged = pytest.mark.skipif(
    os.geteuid() == 0,
    reason='needs a non-root user',
)

# gates the tests that drive a real git repository
_needs_git = pytest.mark.skipif(shutil.which('git') is None, reason='requires git')
