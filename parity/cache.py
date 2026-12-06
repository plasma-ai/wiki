"""Functions for comparing the two caches under ``.wiki/cache``.

A side keeps its two caches in files of its own, whose names it declares.
:func:`view` reads a side's files, :func:`seed` hands a side the caches a
tree came with, and :func:`lent` hands them to a command of another side for
the time it runs.
"""

from __future__ import annotations

import contextlib
import dataclasses
import hashlib
import json
import os
import pathlib
import re
import sqlite3
import stat
import tempfile
import unicodedata
from collections.abc import Collection, Iterable, Iterator, Mapping
from typing import Any, Optional

from . import snapshot
from .manifest import Entry

__all__ = []

#: the cache folder, relative to a wiki root
CACHE = '.wiki/cache'

# the names v1 keeps the two caches under, by which a difference names each
# cache whichever side holds it
_COUNTS = 'word_counts.json'
_SEARCH = 'search.db'
# what SQLite adds to the name of a database for its write-ahead files
_SUFFIXES = ('', '-wal', '-shm')
# what the name of a file ends in while it stands aside for a lent one
_ASIDE = '.parity-aside'
# stands for a recorded mtime that equals the file's mtime on its own side
_CURRENT = 'current'
# the bytes a printed path stands between in a line: white space, quotes,
# brackets and the marks that end a clause, as a class of a bytes pattern
_EDGES = rb'\s\'"`()\[\]{}<>,;:'


@dataclasses.dataclass(frozen=True)
class Names:
    """The names of the two cache files of a side, below the cache folder.

    Attributes:
        counts: The file of the word counts.
        search: The database of the search index. SQLite keeps its
            write-ahead files beside it, under its name and a suffix.

    """

    counts: str = _COUNTS
    search: str = _SEARCH


@dataclasses.dataclass(frozen=True)
class View:
    """The caches of one wiki on one side, in the form two sides must share.

    They are read from the side's own files, and named as v1 names them.

    A recorded mtime that equals the page's current mtime on its own side
    reads as ``current``, so two sides that wrote a page at different
    moments still compare equal; any other recorded mtime reads as itself.

    Attributes:
        files: Kind and mode of the cache folder (under the empty name)
            and of each path below it.
        gitignore: Bytes of the folder's ``.gitignore``, if it has one.
        counts: Each key of ``word_counts.json`` mapped to its entry as
            JSON text; ``None`` when the file is absent.
        counts_form: Whether the file's bytes are the JSON form the Python
            engine writes for the value they hold.
        counts_raw: Digest of the file's bytes.
        search_signature: Identity of the ``search.db`` files the dump was
            read from, so an untouched database is not dumped twice.
        search_meta: Rows of ``meta``; ``None`` when the database is
            absent, and the error text for one that cannot be read.
        search_schema: Each name of ``sqlite_master`` mapped to its type,
            table and SQL text: the tables, their columns and the
            tokenizer of the index.
        search_files: Each path of ``files`` mapped to its mtime and size
            as SQLite holds them.
        search_stamps: The same paths mapped to the compared mtime and size.
        search_rows: Each path of ``notes_fts`` mapped to the digest of its
            rows, without rowids.

    """

    files: Mapping[str, tuple]
    gitignore: Optional[bytes]
    counts: Optional[Mapping[str, str]]
    counts_form: Optional[bool]
    counts_raw: Optional[str]
    search_signature: tuple
    search_meta: Any
    search_schema: Mapping[str, tuple]
    search_files: Mapping[str, tuple]
    search_stamps: Mapping[str, tuple]
    search_rows: Mapping[str, str]


def labels(names: Names) -> dict[str, str]:
    """Return the cache files of a side, each under the name v1 keeps it by.

    A comparison names a cache as v1 does, so the files of two sides that
    hold one cache answer to one name.
    """
    held = {names.counts: _COUNTS}
    for suffix in _SUFFIXES:
        held[f'{names.search}{suffix}'] = f'{_SEARCH}{suffix}'
    return held


def foreign(names: Names, declared: Iterable[Names]) -> frozenset[str]:
    """Return the cache files a command of a side with ``names`` may not change.

    They are the files of every other declaration of the run, and v1's
    own, which no other engine opens.
    """
    others = {name for other in (Names(), *declared) for name in labels(other)}
    return frozenset(others - set(labels(names)))


def printed(stream: bytes, names: Names, roots: Iterable[pathlib.Path]) -> bytes:
    """Return ``stream`` with each cache file of a side named as v1 names it.

    A side that keeps a cache under another name prints that name where v1
    prints its own, as in an error that names the file. A name is replaced
    where the stream prints the whole path of the file: the cache folder of
    one of ``roots``, as given or with its links resolved, then the name,
    with the start or end of the stream, or a byte a printed path stands
    between, on either side of it. Any other text is left as it is, so a
    path outside those folders, or one that names another file, still
    differs from what v1 prints.

    Args:
        stream: The bytes the side printed.
        names: The names of the side's two cache files.
        roots: The roots of the wikis whose caches the command may name.

    """
    own = {
        os.fsencode(name): os.fsencode(label)
        for name, label in labels(names).items()
        if name != label
    }
    folders = {
        os.fsencode(folder / CACHE)
        for root in roots
        for folder in (root, pathlib.Path(os.path.realpath(root)))
    }
    if (not own) or (not folders):
        return stream
    places = b'|'.join(re.escape(folder) for folder in sorted(folders))
    files = b'|'.join(re.escape(name) for name in sorted(own))
    # a path that a byte other than an edge goes on from is another path
    inner = b'[^' + _EDGES + b']'
    text = b'(?<!' + inner + b')(' + places + b')/(' + files + b')(?!' + inner + b')'
    return re.sub(text, lambda match: match[1] + b'/' + own[match[2]], stream)


def seed(wiki: pathlib.Path, names: Names, declared: Iterable[Names]) -> bool:
    """Hand a side the caches the tree at ``wiki`` came with.

    A tree holds the caches of whoever wrote it, under that side's names,
    and a side opens no file but its own. So each cache is taken from the
    first declaration that holds it, and a side that keeps it under other
    names is given a copy there, in place of what they hold: the sides of
    a run start from the same caches. A cache folder its owner cannot
    write is opened for the copies, and its mode and times are put back.

    Args:
        wiki: Wiki root on disk.
        names: The names of the side that is about to run.
        declared: The names of every side of the run, the reference side's
            first.

    Returns:
        Whether a file was copied.

    Raises:
        ValueError: If there is a file to copy and the cache folder leads
            out of the tree at ``wiki`` (see
            :func:`parity.snapshot.confine`).

    """
    folder = wiki / CACHE
    mine = _by_label(names)
    # each file of the side, mapped to the file it is copied from, or to None
    # for a file the copied cache lacks
    copies: dict[str, Optional[str]] = {}
    # the counts are one file, and the index a database with its files
    for group in ((_COUNTS,), tuple(f'{_SEARCH}{suffix}' for suffix in _SUFFIXES)):
        lead, *_ = group
        holders = [_by_label(other) for other in declared]
        held = [theirs for theirs in holders if _is_plain(folder / theirs[lead])]
        if (not held) or (held[0][lead] == mine[lead]):
            continue
        theirs = held[0]
        for label in group:
            source = theirs[label] if _is_plain(folder / theirs[label]) else None
            copies[mine[label]] = source
    if not copies:
        return False
    snapshot.confine(folder, wiki)
    with _writable(folder):
        for target, source in copies.items():
            if os.path.lexists(folder / target):
                os.unlink(folder / target)
            if source is not None:
                snapshot.clone(folder / source, folder / target)
    return True


@contextlib.contextmanager
def lent(wiki: pathlib.Path, names: Names, to: Names) -> Iterator[None]:
    """Hand the caches kept under ``names`` to a command that knows them as ``to``.

    The reference side runs the cases a second engine does not hold on
    that engine's clone, and the clone keeps one set of caches, under the
    engine's names. For the command they stand under the names its side
    opens, and whatever the tree holds under those names stands aside;
    both are moved back when the command has ended, with what it wrote.

    Args:
        wiki: Wiki root on disk.
        names: The names the clone keeps its caches under.
        to: The names of the side that runs the command.

    Raises:
        ValueError: If there is a file to move and the cache folder leads
            out of the tree at ``wiki`` (see
            :func:`parity.snapshot.confine`).

    """
    folder = wiki / CACHE
    mine = _by_label(names)
    theirs = _by_label(to)
    renamed = [label for label in mine if mine[label] != theirs[label]]
    if renamed:
        snapshot.confine(folder, wiki)
    aside = [(theirs[label], f'{theirs[label]}{_ASIDE}') for label in renamed]
    handed = [(mine[label], theirs[label]) for label in renamed]
    _move(folder, [*aside, *handed])
    try:
        yield
    finally:
        back = [(target, source) for source, target in (*handed, *aside)]
        _move(folder, back)


def view(
    wiki: pathlib.Path,
    entries: Mapping[str, Entry],
    *,
    names: Optional[Names] = None,
    others: Collection[str] = (),
    previous: Optional[View] = None,
) -> View:
    """Read the caches of the wiki at ``wiki``, in the files of one side.

    Args:
        wiki: Wiki root on disk.
        entries: Manifest of the wiki root, keyed by path relative to it.
        names: The names of the side's two cache files; v1's when
            ``None``.
        others: The cache files of the other sides, from :func:`foreign`:
            the view lists none of them, since the side opens none.
        previous: The view read before the last command, whose dump of an
            untouched search index is kept.

    Returns:
        The view of both caches, each file under the name v1 keeps it by.

    """
    names = names or Names()
    cache = wiki / CACHE
    below = f'{CACHE}/'
    own = labels(names)
    # the folder itself is listed, so an empty one differs from none
    listed = {
        relpath[len(below) :]: (entry.kind, entry.mode)
        for relpath, entry in entries.items()
        if relpath.startswith(below) or (relpath == CACHE)
    }
    files = {
        own.get(name, name): held for name, held in listed.items() if name not in others
    }
    regular = {name for name, (kind, _) in files.items() if kind == 'file'}
    # cache keys are NFC, so pages are looked up by their NFC path
    pages = {
        unicodedata.normalize('NFC', relpath): entry
        for relpath, entry in entries.items()
        if entry.kind == 'file'
    }
    gitignore = None
    if '.gitignore' in regular:
        gitignore = (cache / '.gitignore').read_bytes()
    # read the word counts
    counts = None
    counts_form = None
    counts_raw = None
    if _COUNTS in regular:
        raw = (cache / names.counts).read_bytes()
        counts, counts_form = _read_counts(raw, pages)
        counts_raw = hashlib.sha256(raw).hexdigest()
    # read the search index, dumped again only when one of its files changed
    family = [f'{names.search}{suffix}' for suffix in _SUFFIXES]
    stats = [
        (name, entry.inode, entry.size, entry.mtime_ns, entry.ctime_ns)
        for name in family
        if (entry := entries.get(f'{below}{name}')) is not None
    ]
    signature = tuple(stats)
    if (previous is not None) and (previous.search_signature == signature):
        search_meta = previous.search_meta
        search_schema = previous.search_schema
        search_files = previous.search_files
        search_rows = previous.search_rows
    elif _SEARCH in regular:
        dump = _read_search(cache, family)
        search_meta, search_schema, search_files, search_rows = dump
    else:
        search_meta, search_schema, search_files, search_rows = None, {}, {}, {}
    search_stamps = {}
    for relpath, (mtime_ns, size) in search_files.items():
        page = pages.get(relpath)
        if (page is not None) and (page.mtime_ns == mtime_ns):
            mtime_ns = _CURRENT
        search_stamps[relpath] = (mtime_ns, size)
    return View(
        files=files,
        gitignore=gitignore,
        counts=counts,
        counts_form=counts_form,
        counts_raw=counts_raw,
        search_signature=signature,
        search_meta=search_meta,
        search_schema=search_schema,
        search_files=search_files,
        search_stamps=search_stamps,
        search_rows=search_rows,
    )


def compare(first: View, second: View, *, raw: bool) -> list[str]:
    """Return what differs between the caches of two sides.

    Args:
        first: One side's view.
        second: The other side's view.
        raw: Whether to compare the bytes of ``word_counts.json`` where
            its entries and form agree, which holds only while neither
            side has written a page.

    Returns:
        One line per difference, naming the cache and the key.

    """
    result = []
    for name in _unequal(first.files, second.files):
        label = name or '.'
        result.append(f'file list: {label}')
    if first.gitignore != second.gitignore:
        result.append('.gitignore')
    # compare the word counts: keys and entries, then the form; the bytes only
    # where those agree, since bytes that hold different entries always differ
    first_counts = first.counts or {}
    second_counts = second.counts or {}
    keys = _unequal(first_counts, second_counts)
    counts = [f'{_COUNTS}: {key}' for key in keys]
    if first.counts_form != second.counts_form:
        counts.append(f'{_COUNTS}: form')
    if raw and (not counts) and (first.counts_raw != second.counts_raw):
        counts.append(f'{_COUNTS}: bytes')
    result.extend(counts)
    # compare the search index: meta and the schema as they are, then both
    # tables by path
    if first.search_meta != second.search_meta:
        result.append(f'{_SEARCH}: meta')
    for name in _unequal(first.search_schema, second.search_schema):
        result.append(f'{_SEARCH}: schema: {name}')
    for relpath in _unequal(first.search_stamps, second.search_stamps):
        result.append(f'{_SEARCH}: files: {relpath}')
    for relpath in _unequal(first.search_rows, second.search_rows):
        result.append(f'{_SEARCH}: notes_fts: {relpath}')
    return result


# ------ helper functions


def _read_counts(
    raw: bytes,
    pages: Mapping[str, Entry],
) -> tuple[dict[str, str], bool]:
    """Return the compared entries of ``word_counts.json`` and its form check."""
    try:
        data = json.loads(raw.decode('utf-8'))
    except (UnicodeDecodeError, json.JSONDecodeError):
        # no value to compare: the bytes stand in for it
        return {'': hashlib.sha256(raw).hexdigest()}, False
    form = raw == (json.dumps(data, indent=2, sort_keys=True) + '\n').encode('utf-8')
    if not isinstance(data, dict):
        return {'': json.dumps(data, sort_keys=True)}, form
    result = {}
    for key, entry in data.items():
        page = pages.get(key)
        if isinstance(entry, dict) and (page is not None):
            if entry.get('mtime') == page.mtime:
                entry = {**entry, 'mtime': _CURRENT}
        result[key] = json.dumps(entry, sort_keys=True)
    return result, form


def _by_label(names: Names) -> dict[str, str]:
    """Return the cache files of a side, by the name v1 keeps each under."""
    return {label: name for name, label in labels(names).items()}


def _is_plain(path: pathlib.Path) -> bool:
    """Return whether ``path`` is a regular file and no symlink to one."""
    return os.path.isfile(path) and not os.path.islink(path)


def _move(folder: pathlib.Path, pairs: Iterable[tuple[str, str]]) -> None:
    """Rename each file of ``folder`` that exists, from the first name to the second."""
    for source, target in pairs:
        if os.path.lexists(folder / source):
            os.replace(folder / source, folder / target)


def _read_search(
    cache: pathlib.Path,
    family: Iterable[str],
) -> tuple[Any, dict[str, tuple], dict[str, tuple], dict[str, str]]:
    """Return the ``meta`` rows, schema, ``files`` rows and row digests of an index.

    Args:
        cache: The cache folder.
        family: The database and its write-ahead files, the database first.

    """
    # read a copy: opening the database itself would write beside it
    with tempfile.TemporaryDirectory() as tmp:
        for name, suffix in zip(family, _SUFFIXES):
            if os.path.isfile(cache / name):
                snapshot.clone(cache / name, pathlib.Path(tmp) / f'{_SEARCH}{suffix}')
        connection = sqlite3.connect(os.path.join(tmp, _SEARCH))
        try:
            meta = connection.execute('SELECT key, value FROM meta').fetchall()
            schema = {
                name: (kind, table, sql)
                for name, kind, table, sql in connection.execute(
                    'SELECT name, type, tbl_name, sql FROM sqlite_master'
                )
            }
            files = {
                relpath: (mtime_ns, size)
                for relpath, mtime_ns, size in connection.execute(
                    'SELECT path, mtime_ns, size FROM files'
                )
            }
            # a path may hold several rows, so each digest covers a sorted run
            rows: dict[str, list] = {}
            cursor = connection.execute(
                'SELECT path, title, desc, headings, tags, body, folder FROM notes_fts'
            )
            for row in cursor:
                relpath, *_ = row
                rows.setdefault(relpath, []).append(row)
        except sqlite3.DatabaseError as e:
            return f'{type(e).__name__}: {e}', {}, {}, {}
        finally:
            connection.close()
    digests = {}
    for relpath, group in rows.items():
        text = repr(sorted(group, key=repr))
        digest = hashlib.sha256(text.encode('utf-8'))
        digests[relpath] = digest.hexdigest()
    return sorted(meta), schema, files, digests


def _unequal(first: Mapping[str, Any], second: Mapping[str, Any]) -> list[str]:
    """Return the sorted keys the two mappings hold differently."""
    keys = set(first) | set(second)
    missing = object()
    return sorted(
        key for key in keys if first.get(key, missing) != second.get(key, missing)
    )


@contextlib.contextmanager
def _writable(folder: pathlib.Path) -> Iterator[None]:
    """Let the owner write in ``folder`` for the block, and put its mode and times back.

    A test may leave a cache folder its owner cannot write, and the
    harness's own copies must not change what the command meets there.
    """
    info = os.lstat(folder)
    mode = stat.S_IMODE(info.st_mode)
    if (not stat.S_ISDIR(info.st_mode)) or (mode & stat.S_IWUSR):
        yield
        return
    os.chmod(folder, mode | stat.S_IWUSR)
    try:
        yield
    finally:
        os.utime(folder, ns=(info.st_atime_ns, info.st_mtime_ns))
        os.chmod(folder, mode)
