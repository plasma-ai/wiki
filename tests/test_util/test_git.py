"""Test the ``wiki.util.git`` module.

The helper's own contract is which caller environment reaches git: the
two variables callers set to restrict git pass, while those that
redirect it are dropped. The fence probes and merge-driver wiring it
backs are covered end-to-end by the gitignore-fence tests in
``test_core.test_exclude`` and ``test_core.test_lint`` against real
repositories. ``GitInputs`` is tested here for where git keeps the
files it reads; the commands' refusals are covered end-to-end in
``test_cli.test_wiki_commands``.
"""

from __future__ import annotations

import os
import pathlib
import re
import subprocess
import time
from typing import Optional

import pytest

from tests._helpers import _git, _needs_git
from wiki.util import git

__all__ = [
    'test_optional_lock_setting_reaches_git',
    'test_git_inputs_finds_the_files_where_git_keeps_them',
    'test_git_inputs_judges_nothing_from_a_git_folder',
    'test_git_inputs_finds_a_repository_made_after_it',
]

pytestmark = _needs_git


@pytest.mark.parametrize(
    argnames='optional_locks',
    argvalues=[None, '0'],
    ids=['default', 'off'],
)
def test_optional_lock_setting_reaches_git(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    optional_locks: Optional[str],
) -> None:
    """A caller's ``GIT_OPTIONAL_LOCKS=0`` keeps the helper's reads off the index.

    A plain status rewrites a stale index under ``index.lock``, failing a
    concurrent ``git add`` or commit in the same repository; a caller
    that turns optional locks off for its session must have the setting
    reach the wiki's git calls too.
    """
    # a staged page whose index stat data has gone stale
    page = tmp_path / 'page.md'
    page.write_text('# Page\n', encoding='utf-8')
    for args in (['init', '-q'], ['add', 'page.md']):
        subprocess.run(
            ['git', '-C', f'{tmp_path}', *args],
            capture_output=True,
            text=True,
            check=True,
        )
    stale = time.time() - 3600
    os.utime(page, (stale, stale))
    index = tmp_path / '.git' / 'index'
    before = index.read_bytes()

    # the read leaves the index as it was exactly when optional locks are off
    if optional_locks is None:
        monkeypatch.delenv('GIT_OPTIONAL_LOCKS', raising=False)
    else:
        monkeypatch.setenv('GIT_OPTIONAL_LOCKS', optional_locks)
    git._git(['status', '--porcelain'], cwd=tmp_path)
    assert (index.read_bytes() == before) is (optional_locks == '0')


@pytest.mark.parametrize(
    argnames=('setup', 'kind', 'fifo'),
    argvalues=[
        pytest.param('absolute', 'ignores', 'elsewhere/ignore', id='configured'),
        pytest.param('relative', 'attributes', 'repo/attributes', id='relative'),
        pytest.param('xdg', 'ignores', 'xdg/git/ignore', id='config-home'),
        pytest.param('worktree', 'ignores', 'repo/.git/info/exclude', id='worktree'),
    ],
)
def test_git_inputs_finds_the_files_where_git_keeps_them(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    setup: str,
    kind: str,
    fifo: str,
) -> None:
    """A FIFO where git keeps a file it reads is refused, named in full outside.

    A global file the config names, as a full path or one git reads from
    the top level, one under ``$XDG_CONFIG_HOME``, and the repository's
    own file seen from a linked worktree, whose git folder lies outside
    it, are each found, and the refusal names the file by its full path.
    """
    repo = tmp_path / 'repo'
    repo.mkdir()
    _git_repo(repo)
    root = repo / 'wiki'
    if setup == 'absolute':
        _git(repo, 'config', 'core.excludesFile', str(tmp_path / fifo))
    elif setup == 'relative':
        _git(repo, 'config', 'core.attributesFile', 'attributes')
    elif setup == 'xdg':
        monkeypatch.setenv('XDG_CONFIG_HOME', str(tmp_path / 'xdg'))
    else:
        _git(repo, 'commit', '-q', '--allow-empty', '-m', 'first')
        assert _git(repo, 'worktree', 'add', '-q', '../tree').returncode == 0
        root = tmp_path / 'tree' / 'wiki'
    root.mkdir()
    (tmp_path / fifo).parent.mkdir(parents=True, exist_ok=True)
    (tmp_path / fifo).unlink(missing_ok=True)
    os.mkfifo(tmp_path / fifo)
    with pytest.raises(ValueError) as caught:
        git.GitInputs(root).refuse(kind)
    shown = re.fullmatch(
        r'Cannot read (.+) \(not a regular file\)\.', str(caught.value)
    )
    assert shown is not None
    assert os.path.isabs(shown[1])
    assert os.path.samefile(shown[1], tmp_path / fifo)


def test_git_inputs_judges_nothing_from_a_git_folder(tmp_path: pathlib.Path) -> None:
    """A path inside a repository's git folder is in no worktree: nothing is judged."""
    _git_repo(tmp_path)
    os.mkfifo(tmp_path / '.gitattributes')
    inside = tmp_path / '.git' / 'wiki'
    inside.mkdir()
    git.GitInputs(inside).refuse('attributes')


def test_git_inputs_finds_a_repository_made_after_it(tmp_path: pathlib.Path) -> None:
    """A repository made after the files are first looked for is found at the next judgment."""
    root = tmp_path / 'wiki'
    root.mkdir()
    inputs = git.GitInputs(root)
    os.mkfifo(tmp_path / '.gitattributes')
    inputs.refuse('attributes')
    _git_repo(tmp_path)
    with pytest.raises(ValueError, match=r'^Cannot read \.\./\.gitattributes '):
        inputs.refuse('attributes')


# ------ helpers


def _git_repo(path: pathlib.Path) -> None:
    """Initialize a git repository at ``path`` on ``main``, with a local identity."""
    assert _git(path, 'init', '-q', '-b', 'main').returncode == 0
    _git(path, 'config', 'user.email', 't@t')
    _git(path, 'config', 'user.name', 't')
