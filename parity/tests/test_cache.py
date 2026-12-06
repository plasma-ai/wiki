"""Test the ``parity.cache`` module.

The self-check doctors a real engine's caches for a file mode, a counts
entry, an index row one side lacks and the index schema; this module
carries the parts of the cache rule no doctored check reaches, on caches
built by hand.
"""

from __future__ import annotations

import json
import os
import pathlib
import sqlite3
from collections.abc import Sequence
from typing import Optional

import pytest

from parity import cache, manifest

__all__ = [
    'test_cache_rule_reports_its_difference',
    'test_side_is_read_in_the_files_it_names',
    'test_side_starts_with_the_caches_its_tree_came_with',
    'test_lent_caches_stand_under_the_names_of_the_command',
    'test_printed_cache_file_reads_under_v1s_name',
]

# the names a second side keeps its two caches under
_OWN = cache.Names(counts='word_counts.own.json', search='search.own.db')
# the line v1 prints for a cache file it cannot open, around the file's path
_QUOTED = "Error: [Errno 13] Permission denied: '{}'\n"

# when each side wrote its page, in nanoseconds: two different moments
_STAMPS = (1_700_000_000_000_000_000, 1_700_000_001_000_000_000)
# the one statement each rule of the search index changes ``search.db`` with
_STATEMENTS = {
    'meta': "UPDATE meta SET value = '2'",
    'size': 'UPDATE files SET size = size + 1',
    'stale-index': 'UPDATE files SET mtime_ns = mtime_ns - 1',
    'row': "UPDATE notes_fts SET body = 'Four five six.'",
}


@pytest.mark.parametrize(
    argnames=('rule', 'raw', 'expected'),
    argvalues=[
        ('none', False, []),
        ('none', True, ['word_counts.json: bytes']),
        ('gitignore', False, ['.gitignore']),
        ('form', False, ['word_counts.json: form']),
        ('stale-counts', False, ['word_counts.json: page.md']),
        (
            'json',
            False,
            [
                'word_counts.json: ',
                'word_counts.json: page.md',
                'word_counts.json: form',
            ],
        ),
        ('meta', False, ['search.db: meta']),
        ('size', False, ['search.db: files: page.md']),
        ('stale-index', False, ['search.db: files: page.md']),
        ('row', False, ['search.db: notes_fts: page.md']),
        (
            'database',
            False,
            [
                'search.db: meta',
                'search.db: schema: files',
                'search.db: schema: meta',
                'search.db: schema: notes_fts',
                'search.db: files: page.md',
                'search.db: notes_fts: page.md',
            ],
        ),
    ],
    ids=[
        'current',
        'bytes',
        'gitignore',
        'form',
        'stale-counts',
        'json',
        'meta',
        'size',
        'stale-index',
        'row',
        'database',
    ],
)
def test_cache_rule_reports_its_difference(
    tmp_path: pathlib.Path,
    rule: str,
    raw: bool,
    expected: list[str],
) -> None:
    """Each part of the cache rule reports its own difference, and no other.

    Two sides wrote one page at different moments, and each cache records
    its own side's time, so the caches agree until their bytes are
    compared. One side then changes the bytes of ``.gitignore``, writes
    the same counts in another JSON form, records a time for the page
    that is not the page's own (in the counts, then in the index),
    writes counts that are no JSON, changes a ``meta`` row, the size the
    index records for the page or the text of the page's index row, or
    holds a ``search.db`` that is no database.
    """
    first = _side(tmp_path / 'first', stamp=_STAMPS[0])
    second = _side(tmp_path / 'second', stamp=_STAMPS[1])
    _change(second, rule)
    lines = cache.compare(_view(first), _view(second), raw=raw)
    assert lines == expected


def test_side_is_read_in_the_files_it_names(tmp_path: pathlib.Path) -> None:
    """A side's caches are read from its own files and named as v1 names them.

    Two sides hold the same caches, one under v1's names and one under
    names of its own, each beside a file of the other's that it never
    opens. The two views are equal, so the cache rule has nothing to
    report: a view lists the side's files under v1's names and leaves the
    other side's files out. A side whose own counts differ is still
    reported, under v1's name for that cache.
    """
    first = _side(tmp_path / 'one', stamp=_STAMPS[0])
    second = _side(tmp_path / 'two', stamp=_STAMPS[1])
    folder = second / cache.CACHE
    for name, label in cache.labels(_OWN).items():
        if (folder / label).exists():
            (folder / label).rename(folder / name)
    (first / cache.CACHE / _OWN.counts).write_bytes(b'not opened\n')
    (folder / 'word_counts.json').write_bytes(b'not opened\n')
    declared = [cache.Names(), _OWN]
    others = {'word_counts.json', 'search.db', 'search.db-wal', 'search.db-shm'}
    assert cache.foreign(_OWN, declared) == others
    one = _view(first, declared=declared)
    two = _view(second, names=_OWN, declared=declared)
    assert sorted(two.files) == ['', '.gitignore', 'search.db', 'word_counts.json']
    assert cache.compare(one, two, raw=False) == []
    _change_counts(folder / _OWN.counts)
    two = _view(second, names=_OWN, declared=declared)
    assert cache.compare(one, two, raw=False) == ['word_counts.json: page.md']


def test_side_starts_with_the_caches_its_tree_came_with(tmp_path: pathlib.Path) -> None:
    """Every side starts from the caches of the first declaration that holds them.

    A snapshot holds the caches of the version in use on the wiki, and a
    side opens its own files alone: left as it is, one side would start
    warm and the other cold, or each from caches of another age. Each
    cache is copied, with its mode and time, to the names of every other
    side, in place of what the tree holds there, a write-ahead file the
    copied cache lacks among them; the files it was copied from stay. A
    cache folder its owner cannot write is opened for the copies and
    closed again, with its time. A tree with no cache is left as it is.
    """
    root = _side(tmp_path / 'wiki', stamp=_STAMPS[0])
    folder = root / cache.CACHE
    declared = [cache.Names(), _OWN]
    # the tree holds older caches under the second side's names too
    (folder / _OWN.counts).write_bytes(b'older\n')
    (folder / f'{_OWN.search}-wal').write_bytes(b'older\n')
    folder.chmod(0o555)
    before = folder.stat()
    try:
        assert not cache.seed(root, cache.Names(), declared)
        assert cache.seed(root, _OWN, declared)
        after = folder.stat()
    finally:
        folder.chmod(0o755)
    assert (after.st_mode, after.st_mtime_ns) == (before.st_mode, before.st_mtime_ns)
    for label, name in (('word_counts.json', _OWN.counts), ('search.db', _OWN.search)):
        assert (folder / name).read_bytes() == (folder / label).read_bytes()
        assert (folder / name).stat().st_mtime_ns == (folder / label).stat().st_mtime_ns
    held = ['.gitignore', 'search.db', 'search.own.db', 'word_counts.json']
    assert sorted(os.listdir(folder)) == [*held, 'word_counts.own.json']
    # a tree that holds the caches under the second side's names alone
    for label in ('word_counts.json', 'search.db'):
        (folder / label).unlink()
    assert not cache.seed(root, _OWN, declared)
    assert cache.seed(root, cache.Names(), declared)
    assert sorted(os.listdir(folder)) == [*held, 'word_counts.own.json']
    bare = tmp_path / 'bare'
    bare.mkdir()
    cache.seed(bare, _OWN, declared)
    assert list(bare.iterdir()) == []


def test_lent_caches_stand_under_the_names_of_the_command(
    tmp_path: pathlib.Path,
) -> None:
    """A command of another side finds a clone's caches under the names it opens.

    v1 runs the cases a second engine does not hold on that engine's
    clone, which keeps one set of caches, under the engine's names. For
    the command they stand under v1's names, and a file the tree holds
    under v1's names stands aside. When the command has ended, what it
    left under its names is the clone's again, a cache it built among it,
    and the file that stood aside is back, the same file as before.
    """
    root = _side(tmp_path / 'wiki', stamp=_STAMPS[0])
    folder = root / cache.CACHE
    (folder / 'search.db').rename(folder / _OWN.search)
    kept = folder / 'word_counts.json'
    kept.rename(folder / _OWN.counts)
    kept.write_bytes(b'of the snapshot\n')
    before = kept.stat()
    with cache.lent(root, _OWN, cache.Names()):
        assert json.loads(kept.read_bytes())['page.md']['words'] == 3
        assert (folder / 'search.db').is_file()
        assert not (folder / _OWN.search).exists()
        _change_counts(kept)
        (folder / 'search.db-wal').write_bytes(b'left by the command\n')
    after = kept.stat()
    assert kept.read_bytes() == b'of the snapshot\n'
    assert (after.st_ino, after.st_mtime_ns) == (before.st_ino, before.st_mtime_ns)
    assert json.loads((folder / _OWN.counts).read_bytes())['page.md']['mtime'] < 0
    assert (folder / f'{_OWN.search}-wal').read_bytes() == b'left by the command\n'
    held = ['.gitignore', 'search.own.db', 'search.own.db-wal', 'word_counts.json']
    assert sorted(os.listdir(folder)) == [*held, 'word_counts.own.json']
    # a command of the clone's own side is handed nothing
    with cache.lent(root, _OWN, _OWN):
        assert kept.read_bytes() == b'of the snapshot\n'


def test_caches_that_lead_out_of_the_tree_are_not_written(
    tmp_path: pathlib.Path,
) -> None:
    """A side's caches are neither copied nor lent through a link out of the tree.

    A clone keeps the target of a symlink as it is written, so a cache
    folder that is an absolute link leads to the checkout the snapshot
    was taken from. Copying or lending a cache there would write in it:
    both are refused, and the folder outside stays as it was. A side that
    has nothing to copy or move is refused nothing.
    """
    root = _side(tmp_path / 'wiki', stamp=_STAMPS[0])
    outside = tmp_path / 'outside'
    (root / cache.CACHE).rename(outside)
    (root / cache.CACHE).symlink_to(outside)
    held = sorted(os.listdir(outside))
    declared = [cache.Names(), _OWN]
    with pytest.raises(ValueError, match='leads out of'):
        cache.seed(root, _OWN, declared)
    with pytest.raises(ValueError, match='leads out of'):
        with cache.lent(root, cache.Names(), _OWN):
            pass
    assert not cache.seed(root, cache.Names(), declared)
    with cache.lent(root, cache.Names(), cache.Names()):
        pass
    assert sorted(os.listdir(outside)) == held


@pytest.mark.parametrize(
    argnames=('line', 'printed', 'read'),
    argvalues=[
        # a whole path of a side's own file below the cache folder of the wiki
        (_QUOTED, '{cache}/search.own.db', '{cache}/search.db'),
        (_QUOTED, '{cache}/search.own.db-wal', '{cache}/search.db-wal'),
        (_QUOTED, '{cache}/search.own.db-shm', '{cache}/search.db-shm'),
        (_QUOTED, '{cache}/word_counts.own.json', '{cache}/word_counts.json'),
        (_QUOTED, '{real}/search.own.db', '{real}/search.db'),
        # the same path between the other edges of a printed path
        ('{}: Permission denied\n', '{cache}/search.own.db', '{cache}/search.db'),
        ('cannot open {}', '{cache}/search.own.db', '{cache}/search.db'),
        ('cannot open "{}"\n', '{cache}/search.own.db', '{cache}/search.db'),
        ('cannot open ({})\n', '{cache}/search.own.db', '{cache}/search.db'),
        # another file, a path outside the folder, or a path that goes on into
        # other text: read as printed
        (_QUOTED, '{cache}/search.own.db.bak', '{cache}/search.own.db.bak'),
        (_QUOTED, '{cache}/search.own.dbx', '{cache}/search.own.dbx'),
        (_QUOTED, '{cache}/search.own.db/page', '{cache}/search.own.db/page'),
        (_QUOTED, '{root}/.wiki/search.own.db', '{root}/.wiki/search.own.db'),
        (_QUOTED, '{nested}/search.own.db', '{nested}/search.own.db'),
        (_QUOTED, '/elsewhere{cache}/search.own.db', '/elsewhere{cache}/search.own.db'),
        (_QUOTED, '.wiki/cache/search.own.db', '.wiki/cache/search.own.db'),
        ('cannot open {}.\n', '{cache}/search.own.db', '{cache}/search.own.db'),
        ('path={}\n', '{cache}/search.own.db', '{cache}/search.own.db'),
    ],
    ids=[
        'search',
        'wal',
        'shm',
        'counts',
        'resolved',
        'start',
        'end',
        'double quotes',
        'parentheses',
        'suffix',
        'longer',
        'below',
        'outside',
        'nested',
        'prefixed',
        'relative',
        'period',
        'equals',
    ],
)
def test_printed_cache_file_reads_under_v1s_name(
    tmp_path: pathlib.Path,
    line: str,
    printed: str,
    read: str,
) -> None:
    """A side's own cache file reads under v1's name only in a whole path below the cache folder.

    An error that names a cache file prints the side's own name where v1
    prints its own, and the two lines compare equal once the side's names
    read as v1's: in quotes, as v1 prints it, and at the start or end of
    the stream or between the other edges of a printed path. The wiki is
    reached through a link, and the path with the link resolved reads the
    same way. Every other path stays as printed, so it still differs from
    v1's line: one that names another file, lies below the file, lies
    outside the cache folder or below another wiki, ends in the folder's
    path, is relative, or runs on into a period or out of an equals sign.
    A side with v1's names reads every line as printed.
    """
    real = tmp_path / 'real' / 'wiki'
    real.mkdir(parents=True)
    (tmp_path / 'link').symlink_to(tmp_path / 'real')
    root = tmp_path / 'link' / 'wiki'
    nested = root / 'sub'
    places = {
        'root': f'{root}',
        'cache': f'{root / cache.CACHE}',
        'real': f'{real.resolve() / cache.CACHE}',
        'nested': f'{nested / cache.CACHE}',
    }
    stream = line.format(printed.format(**places)).encode('utf-8')
    expected = line.format(read.format(**places)).encode('utf-8')
    assert cache.printed(stream, _OWN, [root]) == expected
    assert cache.printed(stream, cache.Names(), [root]) == stream


# ------ helpers


def _side(root: pathlib.Path, *, stamp: int) -> pathlib.Path:
    """Build a wiki with one page and both caches, written at ``stamp``."""
    folder = root / cache.CACHE
    folder.mkdir(parents=True)
    page = root / 'page.md'
    page.write_bytes(b'One two three.\n')
    os.utime(page, ns=(stamp, stamp))
    status = page.stat()
    (folder / '.gitignore').write_bytes(b'*\n')
    counts = {'page.md': {'mtime': status.st_mtime, 'words': 3}}
    text = json.dumps(counts, indent=2, sort_keys=True) + '\n'
    (folder / 'word_counts.json').write_text(text, encoding='utf-8')
    connection = sqlite3.connect(folder / 'search.db')
    try:
        with connection:
            connection.execute('CREATE TABLE meta(key, value)')
            connection.execute('CREATE TABLE files(path, mtime_ns, size)')
            connection.execute(
                'CREATE TABLE notes_fts(title, desc, headings, tags, body, path, folder)'
            )
            connection.execute('INSERT INTO meta VALUES (?, ?)', ('schema', '1'))
            connection.execute(
                'INSERT INTO files VALUES (?, ?, ?)',
                ('page.md', status.st_mtime_ns, status.st_size),
            )
            connection.execute(
                'INSERT INTO notes_fts(body, path, folder) VALUES (?, ?, ?)',
                ('One two three.', 'page.md', '.'),
            )
    finally:
        connection.close()
    return root


def _change(root: pathlib.Path, rule: str) -> None:
    """Change the one thing ``rule`` names in the caches of the wiki at ``root``."""
    folder = root / cache.CACHE
    counts = folder / 'word_counts.json'
    if rule == 'gitignore':
        (folder / '.gitignore').write_bytes(b'*\n# changed\n')
    elif rule == 'form':
        data = json.loads(counts.read_text(encoding='utf-8'))
        counts.write_text(json.dumps(data), encoding='utf-8')
    elif rule == 'stale-counts':
        data = json.loads(counts.read_text(encoding='utf-8'))
        data['page.md']['mtime'] -= 1
        text = json.dumps(data, indent=2, sort_keys=True) + '\n'
        counts.write_text(text, encoding='utf-8')
    elif rule == 'json':
        counts.write_bytes(b'{no json')
    elif rule in _STATEMENTS:
        connection = sqlite3.connect(folder / 'search.db')
        try:
            with connection:
                connection.execute(_STATEMENTS[rule])
        finally:
            connection.close()
    elif rule == 'database':
        (folder / 'search.db').write_bytes(b'no database\n')


def _change_counts(path: pathlib.Path) -> None:
    """Give the one entry of the counts file at ``path`` a time no page has."""
    data = json.loads(path.read_text(encoding='utf-8'))
    data['page.md']['mtime'] = -1.0
    text = json.dumps(data, indent=2, sort_keys=True) + '\n'
    path.write_text(text, encoding='utf-8')


def _view(
    root: pathlib.Path,
    *,
    names: Optional[cache.Names] = None,
    declared: Sequence[cache.Names] = (),
) -> cache.View:
    """Read the caches of the wiki at ``root`` from a fresh manifest.

    The side keeps them under ``names``, v1's when ``None``, among the
    names ``declared`` of every side.
    """
    names = names or cache.Names()
    entries = manifest.scan(root)
    others = cache.foreign(names, declared)
    return cache.view(root, entries, names=names, others=others)
