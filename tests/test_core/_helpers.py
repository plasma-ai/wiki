"""Shared helpers for the ``wiki`` core tests."""

from __future__ import annotations

import json
import os
import pathlib
import subprocess
from typing import Any, Optional

import pytest

from wiki.core.event import Event
from wiki.core.wiki import Wiki

__all__ = [
    'page_index',
    'bare_anchored',
    '_git',
    '_git_repo',
    '_capture_notices',
    'SampleCategorizedWiki',
    '_make_wiki',
    '_make_category_folder',
    '_set_exclude_patterns',
    '_require_folding',
    '_SEXAGESIMAL_OVERFLOW',
]

page_index = pytest.mark.parametrize('kind', ['page', 'index'])
bare_anchored = pytest.mark.parametrize(
    argnames='anchor',
    argvalues=['', '#context'],
    ids=['bare', 'anchored'],
)

#: a sexagesimal float whose leading digit weighs 60**174, past the largest double
_SEXAGESIMAL_OVERFLOW = '1' + ':0' * 174 + '.'


def _git(cwd: pathlib.Path, *args: str) -> subprocess.CompletedProcess[str]:
    """Run a git command in ``cwd``, capturing text output and checking exit.

    Hermetic as the CLI suite's git: the developer's global and system
    config (``commit.gpgsign``, ``core.hooksPath``, ...) and any inherited
    variable that redirects git (``GIT_DIR``, ``GIT_WORK_TREE``, ...) never
    reach the fixture repository.
    """
    env = {
        name: value for name, value in os.environ.items() if not name.startswith('GIT_')
    }
    env['GIT_CONFIG_GLOBAL'] = os.devnull
    env['GIT_CONFIG_SYSTEM'] = os.devnull
    return subprocess.run(
        ['git', '-C', f'{cwd}', *args],
        capture_output=True,
        text=True,
        check=True,
        env=env,
    )


def _git_repo(path: pathlib.Path, *ignores: str) -> None:
    """Initialize a git repository at ``path`` with ``ignores`` fence lines.

    The repository starts on ``main`` and carries a local commit identity:
    ``_git`` reads no global config, so a commit finds no other.
    """
    _git(path, 'init', '-q', '-b', 'main')
    _git(path, 'config', 'user.email', 't@t')
    _git(path, 'config', 'user.name', 't')
    if ignores:
        (path / '.gitignore').write_text('\n'.join(ignores) + '\n', encoding='utf-8')


def _capture_notices(wiki: Wiki) -> list[Event]:
    """Swap ``wiki.on_notice`` for a capture sink; return its event list.

    Every per-kind hook delegates to the instance's ``on_notice``, so
    the one-attribute swap sees every notice the wiki emits. The
    returned list grows as notices fire; clear it between phases the
    way ``capsys.readouterr()`` drains a stream.
    """
    notices: list[Event] = []

    def _capture(event: Event, **kwargs: Any) -> Event:
        """Append a notice to the capture list."""
        notices.append(event)
        return event

    wiki.on_notice = _capture
    return notices


class SampleCategorizedWiki(Wiki):
    """Wiki subclass with category ordering for tests."""

    category_order = ['node', 'store']


def _make_wiki(
    path: pathlib.Path,
    folders: Optional[dict[str, list[str]]] = None,
) -> Wiki:
    """Create a wiki with optional folders and pages."""
    # init the root wiki
    wiki = Wiki(path)
    wiki.init(name='root')
    # set root desc
    root_index = path / '_index.md'
    content = root_index.read_text(encoding='utf-8')
    content = content.replace('desc: ...', 'desc: The root wiki.')
    content = content.replace('***\n', '***\n\nRoot overview.\n')
    root_index.write_text(content, encoding='utf-8')
    # create folders and pages
    if folders:
        for folder_name, pages in folders.items():
            folder = path / folder_name
            folder.mkdir(parents=True, exist_ok=True)
            (folder / '_index.md').write_text(
                f'---\nname: {folder_name}\n'
                f'desc: The {folder_name} section.\n'
                f'---\n\n# {folder_name}\n\n***\n\n'
                f'Overview of {folder_name}.\n',
                encoding='utf-8',
            )
            for page in pages:
                (folder / f'{page}.md').write_text(
                    f'---\nname: {page}\n'
                    f'desc: The {page} page.\n'
                    f'---\n\n# {page}\n\nContent for {page}.\n',
                    encoding='utf-8',
                )
    wiki.update()
    return wiki


def _make_category_folder(
    path: pathlib.Path,
    name: str,
    category: str = '',
    desc: str = 'A section.',
) -> pathlib.Path:
    """Create a child folder whose ``_index.md`` carries a category and desc."""
    folder = path / name
    folder.mkdir(parents=True, exist_ok=True)
    frontmatter = f'---\nname: {name}\ndesc: {desc}\n'
    if category:
        frontmatter += f'category: {category}\n'
    frontmatter += 'tags: []\n---\n\n# x\n\n***\n\nOverview.\n'
    (folder / '_index.md').write_text(frontmatter, encoding='utf-8')
    return folder


def _set_exclude_patterns(path: pathlib.Path, patterns: list[str]) -> None:
    """Write ``exclude.patterns`` into an existing wiki's ``settings.json``.

    Policies are cached per instance, so construct a fresh ``Wiki``
    after calling this.
    """
    settings = path / '.wiki' / 'settings.json'
    data = json.loads(settings.read_text(encoding='utf-8'))
    data['exclude'] = {'patterns': patterns}
    settings.write_text(json.dumps(data, indent=2) + '\n', encoding='utf-8')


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
