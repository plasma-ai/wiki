"""Test the ``parity.scale`` module.

A scale fixture is too large to write in a test, so the generator is held at
a small size to what each size owes a timing run: as many managed files as
asked, a wiki v1 finds converged and clean, and the same tree from the same
seed.
"""

from __future__ import annotations

import pathlib
import subprocess

import pytest

from parity import manifest, scale, side

from .conftest import NOW, _needs_git

__all__ = [
    'test_scale_fixture_holds_the_files_asked_and_is_converged',
    'test_one_seed_writes_one_tree',
    'test_size_or_folder_the_generator_cannot_use_is_refused',
]

# how many managed files the tests' fixtures hold: enough for folders three
# levels deep and links between pages
_FILES = 400


@_needs_git
def test_scale_fixture_holds_the_files_asked_and_is_converged(
    tmp_path: pathlib.Path,
    engine: side.Side,
) -> None:
    """The wiki holds as many indexes and pages as asked, and v1 finds nothing to do or report.

    Every folder has its index, so a timing run reads what a converged
    wiki holds, and the tree is committed, so a run asks git about a clean
    checkout.
    """
    corpus = scale.generate(tmp_path / 'scale', files=_FILES, seed=0)
    root = corpus.checkout / corpus.root
    folders = [root, *(path for path in root.rglob('*') if path.is_dir())]
    folders = [path for path in folders if not path.name.startswith('.')]
    managed = list(root.rglob('*.md'))
    assert len(managed) == _FILES
    assert all((folder / '_index.md').is_file() for folder in folders)
    assert len(folders) == round(_FILES / scale.PER_FOLDER)
    assert max(len(path.relative_to(root).parts) for path in managed) >= 3
    status = subprocess.run(
        args=['git', '-C', f'{corpus.checkout}', 'status', '--porcelain'],
        capture_output=True,
        text=True,
        check=True,
    )
    assert status.stdout == ''
    # ask v1
    home = tmp_path / 'home'
    home.mkdir()
    env = side.environment(engine, home, now=NOW)
    expected = {'update': b'Nothing to update.\n', 'lint': b'No issues found.\n'}
    for args in (['update', '--check'], ['lint']):
        done = side.run(engine, [*args, '--path', f'{root}'], cwd=home, env=env)
        assert done.code == 0, done.stderr
        assert done.stdout == expected[args[0]]


@_needs_git
def test_one_seed_writes_one_tree(tmp_path: pathlib.Path) -> None:
    """The same seed and size give the same bytes, times and commit, and another seed another tree."""
    seeds = {'one': 0, 'two': 0, 'other': 1}
    written = []
    for name, seed in seeds.items():
        written.append(scale.generate(tmp_path / name, files=_FILES, seed=seed))
    held = [_held(corpus.checkout) for corpus in written]
    commits = [_head(corpus.checkout) for corpus in written]
    assert held[0] == held[1]
    assert commits[0] == commits[1]
    assert held[0] != held[2]
    assert commits[0] != commits[2]


def test_size_or_folder_the_generator_cannot_use_is_refused(
    tmp_path: pathlib.Path,
) -> None:
    """A size below one file, and a folder that exists, are refused before anything is written."""
    with pytest.raises(ValueError, match='at least one file'):
        scale.generate(tmp_path / 'none', files=0)
    assert not (tmp_path / 'none').exists()
    (tmp_path / 'taken').mkdir()
    with pytest.raises(ValueError, match='exists'):
        scale.generate(tmp_path / 'taken', files=_FILES)
    assert list((tmp_path / 'taken').iterdir()) == []


# ------ helper functions


def _held(checkout: pathlib.Path) -> dict[str, tuple[object, ...]]:
    """Return what each path of ``checkout`` outside its repository holds, and its modification time."""
    result = {}
    for relpath, entry in manifest.scan(checkout, skip=frozenset({'.git'})).items():
        result[relpath] = (*entry.content, entry.mtime_ns)
    return result


def _head(checkout: pathlib.Path) -> str:
    """Return the commit of the repository at ``checkout``."""
    result = subprocess.run(
        args=['git', '-C', f'{checkout}', 'rev-parse', 'HEAD'],
        capture_output=True,
        text=True,
        check=True,
    )
    return result.stdout.strip()
