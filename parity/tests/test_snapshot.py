"""Test the ``parity.snapshot`` module.

A clone's fidelity is covered by every matrix run, whose manifests start
equal; this module carries the refusal that keeps a snapshot from
sharing a live repository's state, and the folders a snapshot leaves
out: what git ignores outside every wiki, unless the wiki reaches into it.
"""

from __future__ import annotations

import os
import pathlib
import tempfile

import pytest

from parity import snapshot

from .conftest import _git, _needs_bytes, _needs_git

__all__ = [
    'test_linked_worktree_is_not_snapshotted',
    'test_ignored_folders_outside_every_wiki_are_left_out',
    'test_ignored_name_that_is_no_utf8_is_listed',
    'test_wiki_that_reaches_into_a_left_out_folder_is_refused',
    'test_symlink_into_a_left_out_folder_is_refused',
    'test_page_the_scan_cannot_read_reaches_nothing',
    'test_folders_the_repository_ignores_are_found',
]

# what the repository ignores: build output beside the wiki, one inside it, a
# cache in a tracked folder, a folder that holds a wiki of its own, and one
# inside a wiki that holds no settings file
_IGNORE = 'build/\nwiki/out/\ntools/cache/\nheld/\nbare/out/\n'
# gates the reach spelled in another case: only a volume that folds case
# finds the folder under that spelling
_needs_folding = pytest.mark.skipif(
    not os.path.exists(tempfile.gettempdir().swapcase()),
    reason='needs a volume that folds case',
)


def test_linked_worktree_is_not_snapshotted(tmp_path: pathlib.Path) -> None:
    """A checkout whose ``.git`` is a file is refused, and nothing is copied.

    A linked worktree keeps its index and refs in the main repository, so
    a git command in a copy of one would read and write live state.
    """
    checkout = tmp_path / 'worktree'
    checkout.mkdir()
    (checkout / '.git').write_text('gitdir: /elsewhere/.git/worktrees/x\n')
    with pytest.raises(ValueError, match=r'\.git is not a folder'):
        snapshot.snapshot(checkout, tmp_path / 'copy')
    assert not (tmp_path / 'copy').exists()


@_needs_git
def test_ignored_folders_outside_every_wiki_are_left_out(
    tmp_path: pathlib.Path,
) -> None:
    """A slim snapshot leaves out what git ignores outside every wiki root.

    A folder the rules ignore inside a wiki, or one that holds a wiki, is
    kept: a command on that wiki reads it. The wiki a snapshot is for is
    a root whether or not it holds a settings file, as a bare index tree
    runs too. A folder on the way to one left out is made anew with its
    source's mode and times, so the trees of a run see it as the checkout
    holds it.
    """
    checkout = _checkout(tmp_path)
    tools = checkout / 'tools'
    os.chmod(tools, 0o700)
    os.utime(tools, ns=(1_000_000_000, 2_000_000_000))
    assert snapshot.left_out(checkout, root='bare') == ('build', 'tools/cache')
    target = tmp_path / 'copy'
    left = snapshot.slim(checkout, target, root='wiki')
    assert left == ('bare/out', 'build', 'tools/cache')
    kept = ('wiki/out/run.log', 'held/.wiki/settings.json', 'tools/run.py', '.git/HEAD')
    for relpath in kept:
        assert (target / relpath).read_bytes() == (checkout / relpath).read_bytes()
    for relpath in left:
        assert not (target / relpath).exists()
    made = os.stat(target / 'tools')
    assert (made.st_mode & 0o7777, made.st_mtime_ns) == (0o700, 2_000_000_000)


@_needs_bytes
@_needs_git
def test_ignored_name_that_is_no_utf8_is_listed(tmp_path: pathlib.Path) -> None:
    """A name that is no valid UTF-8 is read from git as a walk reads it.

    Git lists file names as bytes: an ignored folder under such a name is
    left out, and an ignored file under one is kept beside it.
    """
    checkout = _checkout(tmp_path)
    (checkout / '.gitignore').write_text(f'{_IGNORE}*.log\nout*/\n', encoding='utf-8')
    top = os.fsencode(checkout)
    os.mkdir(os.path.join(top, b'out\xe9'))
    with open(os.path.join(top, b'out\xe9', b'data'), 'wb') as handle:
        handle.write(b'left out\n')
    with open(os.path.join(top, b'run\xe9.log'), 'wb') as handle:
        handle.write(b'kept\n')
    target = tmp_path / 'copy'
    left = snapshot.slim(checkout, target, root='wiki')
    assert left == ('bare/out', 'build', os.fsdecode(b'out\xe9'), 'tools/cache')
    assert os.path.exists(os.path.join(os.fsencode(target), b'run\xe9.log'))
    assert not os.path.exists(os.path.join(os.fsencode(target), b'out\xe9'))


@_needs_git
@pytest.mark.parametrize(
    argnames=('files', 'links'),
    argvalues=[
        ({'wiki/page.md': 'See [[../build/report|the report]].\n'}, {}),
        ({'wiki/deep/page.md': 'See [[../../build/report#top]].\n'}, {}),
        ({'wiki/.wiki/settings.json': '{"links": {"external": ["../build"]}}\n'}, {}),
        pytest.param(
            {'wiki/.wiki/settings.json': '{"links": {"external": ["../Build"]}}\n'},
            {},
            marks=_needs_folding,
        ),
        (
            {'wiki/page.md': 'See [[docs/gen/report]].\n'},
            {'wiki/docs': '../tools', 'tools/gen': '../build'},
        ),
        (
            {
                'wiki/.wiki/settings.json': '{"links": {"external": ["../tools"]}}\n',
                'wiki/page.md': 'See [[../tools/gen/report]].\n',
            },
            {'tools/gen': '../build'},
        ),
        (
            {'wiki/page.md': 'See [[../docs/gen/report]].\n'},
            {'docs/gen': '../build/sub'},
        ),
    ],
    ids=[
        'link from the root',
        'link from the page',
        'link folder',
        'link folder in another case',
        'link through a symlink in the wiki',
        'link through a symlink in a link folder',
        'link through a symlink outside the wiki',
    ],
)
def test_wiki_that_reaches_into_a_left_out_folder_is_refused(
    tmp_path: pathlib.Path,
    files: dict[str, str],
    links: dict[str, str],
) -> None:
    """A wiki that reaches into a folder a snapshot would leave out is refused.

    A link is joined onto the wiki root and onto its page's folder, as a
    wiki words its fix from either, and a folder its settings let pages
    link into reaches as far. The reach is judged where the file system
    lands it: through every symlink on the way, and under any spelling
    the volume takes for the folder. A snapshot without the folder would
    show the wiki another tree, so nothing is copied.
    """
    checkout = _checkout(tmp_path)
    (checkout / 'build' / 'sub').mkdir()
    for relpath, text in files.items():
        path = checkout / relpath
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding='utf-8')
    for relpath, target in links.items():
        (checkout / relpath).parent.mkdir(parents=True, exist_ok=True)
        (checkout / relpath).symlink_to(target)
    with pytest.raises(ValueError, match='which git ignores'):
        snapshot.slim(checkout, tmp_path / 'copy', root='wiki')
    assert not (tmp_path / 'copy').exists()


@_needs_git
def test_symlink_into_a_left_out_folder_is_refused(tmp_path: pathlib.Path) -> None:
    """A symlink below a wiki root that leads into a left-out folder is refused."""
    checkout = _checkout(tmp_path)
    (checkout / 'wiki' / 'report').symlink_to('../build')
    with pytest.raises(ValueError, match=r"is a symlink to '\.\./build'"):
        snapshot.slim(checkout, tmp_path / 'copy', root='wiki')
    assert not (tmp_path / 'copy').exists()


@_needs_git
@pytest.mark.parametrize(
    'page',
    ['fifo', 'unreadable', 'nul'],
    ids=['a FIFO', 'a page no one may read', 'a link that holds a NUL'],
)
def test_page_the_scan_cannot_read_reaches_nothing(
    tmp_path: pathlib.Path,
    page: str,
) -> None:
    """A page the reach scan cannot read, or a NUL in a target, reaches nothing.

    The scan reads a regular file alone, so a FIFO holds no run in its
    open; a page no one may read, and a link whose target holds a NUL,
    reach no folder. The folders are listed as they would be without it.
    """
    checkout = _checkout(tmp_path)
    path = checkout / 'wiki' / 'odd.md'
    if page == 'fifo':
        os.mkfifo(path)
    elif page == 'unreadable':
        path.write_text('[[../build/report]]\n', encoding='utf-8')
        path.chmod(0)
    else:
        path.write_text('[[a\x00b]]\n', encoding='utf-8')
    try:
        assert snapshot.left_out(checkout, root='wiki') == (
            'bare/out',
            'build',
            'tools/cache',
        )
    finally:
        path.chmod(0o644)


@_needs_git
def test_folders_the_repository_ignores_are_found(tmp_path: pathlib.Path) -> None:
    """The folders the repository's own ignore rules exclude are found, in order.

    A plain folder, which no repository holds, ignores nothing.
    """
    checkout = _checkout(tmp_path)
    paths = ['wiki', 'wiki/out', 'build', 'tools']
    assert snapshot.ignored(checkout, paths) == ('wiki/out', 'build')
    assert snapshot.ignored(checkout, ['tools']) == ()
    assert snapshot.ignored(tmp_path, ['checkout/build']) == ()


# ------ helper functions


def _checkout(folder: pathlib.Path) -> pathlib.Path:
    """Make a committed checkout that holds three wikis and what it ignores."""
    checkout = folder / 'checkout'
    files = {
        '.gitignore': _IGNORE,
        'wiki/.wiki/settings.json': '{}\n',
        'wiki/page.md': 'A page.\n',
        'wiki/out/run.log': 'kept\n',
        'build/report.md': 'left out\n',
        'tools/run.py': 'kept\n',
        'tools/cache/data': 'left out\n',
        'held/.wiki/settings.json': '{}\n',
        'bare/_index.md': '# Bare\n',
        'bare/out/run.log': 'kept for its own wiki\n',
    }
    for relpath, text in files.items():
        path = checkout / relpath
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding='utf-8')
    _git(checkout, 'init', '-q', '-b', 'main')
    _git(checkout, 'add', '-A')
    _git(checkout, 'commit', '-q', '-m', 'checkout')
    return checkout
