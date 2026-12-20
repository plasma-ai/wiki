"""Functions for the SQLite FTS5 search index."""

from __future__ import annotations

import os
import pathlib
import re
import sqlite3
import unicodedata
from collections.abc import Callable, Iterable
from typing import Optional

import wiki.util
from wiki.constants import DEFAULT_SEARCH_LIMIT, WIKI_CACHE
from wiki.exceptions import _NotRegularFileError

from . import format

__all__ = []

# one derived database per wiki, beside the other caches under the
# self-ignored .wiki/cache folder
_CACHE_NAME = 'search.db'
# any change to the notes_fts columns, tokenizer, or field extraction
# must bump this so stale indexes drop and rebuild on the next query
_SCHEMA_VERSION = '3'
# ATX headings at any depth, harvested into the weighted headings field
_HEADING = re.compile(r'^#{1,6}\s+(.*)$', re.MULTILINE)
# BM25 weights for (title, desc, headings, tags, body): curated metadata
# names a page, so title outranks desc, desc outranks tags and headings,
# and every field outranks body prose
_BM25_WEIGHTS = '10.0, 8.0, 4.0, 6.0, 1.0'
# snippet framing: matched terms render as >>term<< inside a 12-token
# body window, with '...' marking elided context
_SNIPPET_START = '>>'
_SNIPPET_END = '<<'
_SNIPPET_ELLIPSIS = '...'
_SNIPPET_TOKENS = 12
# parallel wiki commands share the derived index, and a full rebuild
# after a schema bump can hold the write lock well past sqlite3's 5s
# default, so a peer outwaits the rebuild instead of erroring
_BUSY_TIMEOUT_MS = 30_000
# raised at both the raw and safe query gates, so the text stays identical
_EMPTY_QUERY = 'Please provide a non-empty query.'


def search(
    root: pathlib.Path,
    files: Iterable[pathlib.Path],
    query: str,
    *,
    folder: pathlib.Path,
    limit: Optional[int] = None,
    tag: Optional[str] = None,
    prefix: bool = False,
    raw: bool = False,
    on_unreadable: Optional[Callable[[str], object]] = None,
) -> list[tuple[str, str, float]]:
    """Refresh the derived index and return ranked full-text matches.

    Args:
        root: Wiki root.
        files: Markdown files visible to the wiki walk.
        query: Search terms, or an FTS5 expression when ``raw`` is set.
        folder: Resolved subtree scope.
        limit: Maximum number of matches. ``None`` means
            :data:`~wiki.constants.DEFAULT_SEARCH_LIMIT`.
        tag: Require this frontmatter tag token. ``None`` means no tag
            filter.
        prefix: Treat the final safe-query term as a prefix.
        raw: Pass ``query`` through as FTS5 syntax.
        on_unreadable: Called with the relative path of each page whose
            refresh read fails. ``None`` means no narration.

    Returns:
        ``(relative_path, snippet, score)`` tuples ordered by relevance, then
        by path among equal scores.

    Raises:
        RuntimeError: If SQLite was built without FTS5.
        ValueError: If the query or limit is invalid.

    """
    # validate the environment, limit, and query
    if not _has_fts5():
        raise RuntimeError("This Python's sqlite3 module lacks FTS5 support.")
    if limit is None:
        limit = DEFAULT_SEARCH_LIMIT
    if limit < 1:
        raise ValueError(f'Limit must be at least 1, got {limit!r} instead.')
    expression = _build_match_expression(query, prefix=prefix, tag=tag, raw=raw)

    # refresh the index, then rank matches within the scope, snapshotting
    # files once so a corruption retry walks the same pages
    files = list(files)
    try:
        rows = _rank(
            root=root,
            files=files,
            expression=expression,
            folder=folder,
            limit=limit,
            on_unreadable=on_unreadable,
        )
    except sqlite3.DatabaseError as e:
        # corruption (SQLITE_CORRUPT, SQLITE_NOTADB) raises the bare
        # DatabaseError class, and a readonly fault (primary errorcode
        # SQLITE_READONLY, the low byte of the extended code) marks a
        # read-only index (_open discards stale companions); both are
        # derived state one discard-and-rebuild cures, and a second
        # failure propagates so a read-only cache directory stays a
        # single clean error, never a loop; every other subclass carries
        # query and environment faults a rebuild cannot cure -- locking
        # (SQLITE_BUSY, SQLITE_LOCKED) and I/O faults propagate
        # untouched -- so the gate widens no further
        corrupt = type(e) is sqlite3.DatabaseError
        readonly = False
        if type(e) is sqlite3.OperationalError:
            readonly = (e.sqlite_errorcode & 0xFF) == sqlite3.SQLITE_READONLY
        if not (corrupt or readonly):
            raise
        _discard(root / WIKI_CACHE)
        rows = _rank(
            root=root,
            files=files,
            expression=expression,
            folder=folder,
            limit=limit,
            on_unreadable=on_unreadable,
        )

    # collapse snippet whitespace and negate rank into a descending score
    return [(path, ' '.join(snippet.split()), -rank) for path, snippet, rank in rows]


# ------ helper functions


def _has_fts5() -> bool:
    """Return ``True`` if the running Python's SQLite exposes FTS5."""
    connection = sqlite3.connect(':memory:')
    try:
        connection.execute('CREATE VIRTUAL TABLE probe USING fts5(text)')
        return True
    except sqlite3.OperationalError:
        return False
    finally:
        connection.close()


def _rank(
    root: pathlib.Path,
    files: Iterable[pathlib.Path],
    expression: str,
    *,
    folder: pathlib.Path,
    limit: int,
    on_unreadable: Optional[Callable[[str], object]] = None,
) -> list[tuple[str, str, float]]:
    """Refresh the derived index, then rank matches within the scope."""
    connection = _open(root)
    try:
        _refresh(connection, root, files, on_unreadable=on_unreadable)
        # rank the matching rows by weighted BM25, selecting their rowids
        # alone: SQLite evaluates a statement's result columns for each row
        # that enters the best set as it scans, so a snippet selected here is
        # built for the rows stored first on every query, whatever their size
        ranked = 'SELECT rowid FROM notes_fts WHERE notes_fts MATCH ?'
        parameters: list[object] = [expression, expression]
        # scope to the subtree: the folder itself or any folder below it
        if folder != root:
            relpath = _relative(folder, root)
            prefix_path = relpath.rstrip('/') + '/'
            ranked += ' AND (folder = ? OR substr(folder, 1, ?) = ?)'
            parameters.extend((relpath, len(prefix_path), prefix_path))
        # order by rank, then path -- tied rows otherwise follow the order the
        # index stored them in, so a limit cut varies with its refresh history
        order = f' ORDER BY bm25(notes_fts, {_BM25_WEIGHTS}), path'
        ranked += f'{order} LIMIT ?'
        parameters.append(limit)
        # select the ranked rows with a snippet of the body, in the same
        # order; the unary + keeps the rowid test a filter over one match
        # scan, where a rowid lookup would run the match once per ranked row
        # (only trusted module constants and the statement text built from them
        # above interpolate; values bind via ?)
        sql = (
            'SELECT path, '
            f"snippet(notes_fts, 4, '{_SNIPPET_START}', '{_SNIPPET_END}', "
            f"'{_SNIPPET_ELLIPSIS}', {_SNIPPET_TOKENS}), "
            f'bm25(notes_fts, {_BM25_WEIGHTS}) '
            f'FROM notes_fts WHERE notes_fts MATCH ? AND +rowid IN ({ranked})'
            f'{order}'
        )
        # execute the ranked query
        try:
            return connection.execute(sql, parameters).fetchall()
        except sqlite3.OperationalError as e:
            # SQLITE_ERROR is the generic query-error code that FTS5 syntax
            # and no-such-column failures carry; other codes (locking, I/O)
            # are environment faults and propagate untouched
            if e.sqlite_errorcode != sqlite3.SQLITE_ERROR:
                raise
            raise ValueError(f'Invalid FTS5 query {expression!r}: {e}') from e
    finally:
        connection.close()


def _open(root: pathlib.Path) -> sqlite3.Connection:
    """Open the self-ignored derived index under ``.wiki/cache``."""
    cache = root / WIKI_CACHE
    cache.mkdir(parents=True, exist_ok=True)
    gitignore = cache / '.gitignore'
    if not gitignore.exists():
        wiki.util.fs.write_atomic(gitignore, '*\n')
    # a WAL companion this process cannot write is stale derived
    # state; discard the family up front, since the fault it raises
    # later varies by SQLite build -- SQLITE_READONLY from stock, an
    # immediate SQLITE_BUSY from Apple's system library that
    # search's gate rightly reads as contention
    for suffix in ('-wal', '-shm'):
        companion = cache / (_CACHE_NAME + suffix)
        if companion.is_file() and not os.access(companion, os.W_OK):
            _discard(cache)
            break
    # search applies the same corruption retry to the open and the query,
    # so locking and I/O errors leave the database in place
    return _connect(cache / _CACHE_NAME)


def _discard(cache: pathlib.Path) -> None:
    """Unlink the derived index database and its WAL companion files."""
    for suffix in ('', '-wal', '-shm'):
        (cache / (_CACHE_NAME + suffix)).unlink(missing_ok=True)


def _connect(path: pathlib.Path) -> sqlite3.Connection:
    """Open the index database and apply its connection pragmas."""
    connection = sqlite3.connect(path)
    # close the handle when a pragma rejects the file (corruption), so
    # search's discard-and-rebuild path never unlinks under an open handle
    try:
        connection.execute(f'PRAGMA busy_timeout={_BUSY_TIMEOUT_MS}')
        connection.execute('PRAGMA journal_mode=WAL')
    except sqlite3.DatabaseError:
        connection.close()
        raise
    return connection


def _refresh(
    connection: sqlite3.Connection,
    root: pathlib.Path,
    files: Iterable[pathlib.Path],
    *,
    on_unreadable: Optional[Callable[[str], object]] = None,
) -> None:
    """Incrementally refresh rows whose mtime or size changed."""
    # take the write lock up front: the schema gate, the signature diff,
    # and the row writes are one read-decide-write transition, so two
    # concurrent refreshes serialize instead of interleaving
    connection.execute('BEGIN IMMEDIATE')
    with connection:
        _ensure_schema(connection)
        # stat every visible page
        present = {}
        for path in sorted(set(files)):
            try:
                stat = path.stat()
            except OSError:
                continue
            relpath = _relative(path, root)
            present[relpath] = (path, stat.st_mtime_ns, stat.st_size)
        # diff the indexed signatures against disk
        indexed = {
            path: (mtime_ns, size)
            for path, mtime_ns, size in connection.execute(
                'SELECT path, mtime_ns, size FROM files'
            )
        }
        removed = set(indexed) - set(present)
        changed = {
            path
            for path, (_, mtime_ns, size) in present.items()
            if indexed.get(path) != (mtime_ns, size)
        }
        # find the rows to drop -- path is UNINDEXED, so a lookup scans every
        # row: one scan serves every removed or changed page, and only a page
        # with a signature can hold a row
        stale = removed | (changed & set(indexed))
        rowids = {}
        if stale:
            for rowid, path in connection.execute('SELECT rowid, path FROM notes_fts'):
                if path in stale:
                    rowids[path] = rowid
        # drop rows for removed pages
        for relpath in sorted(removed):
            if relpath in rowids:
                connection.execute(
                    'DELETE FROM notes_fts WHERE rowid = ?',
                    (rowids[relpath],),
                )
            connection.execute('DELETE FROM files WHERE path = ?', (relpath,))
        # reindex changed pages in path order, so the rows and the read
        # notices come out the same on every run
        for relpath in sorted(changed):
            path, mtime_ns, size = present[relpath]
            # read before mutating: a failed read leaves an indexed page
            # serving its stale row, to be retried on the next refresh
            try:
                text = wiki.util.fs.read_regular(path, encoding='utf-8')
            except (OSError, UnicodeDecodeError) as e:
                # narrate the attempted-and-failed read through the caller's
                # seam; a standing tombstone never reaches this branch, so
                # the narration fires per attempt, not per query
                if on_unreadable is not None:
                    on_unreadable(relpath)
                # only a never-indexed page earns a tombstone signature, so
                # the unreadable file is not re-read on every query; a read
                # that fails for any other reason, such as a mode it may not
                # be read under, can pass with no change to the page's time
                # or size, so the next query reads it again
                fails_until_changed = (UnicodeDecodeError, _NotRegularFileError)
                if isinstance(e, fails_until_changed) and (relpath not in indexed):
                    connection.execute(
                        'INSERT INTO files(path, mtime_ns, size) VALUES (?, ?, ?)',
                        (relpath, mtime_ns, size),
                    )
                continue
            title, desc, headings, tags, body = _read_fields(path, text)
            folder = str(pathlib.PurePath(relpath).parent)
            if relpath in rowids:
                connection.execute(
                    'DELETE FROM notes_fts WHERE rowid = ?',
                    (rowids[relpath],),
                )
            connection.execute(
                'INSERT INTO files(path, mtime_ns, size) VALUES (?, ?, ?) '
                'ON CONFLICT(path) DO UPDATE SET '
                'mtime_ns=excluded.mtime_ns, size=excluded.size',
                (relpath, mtime_ns, size),
            )
            connection.execute(
                'INSERT INTO notes_fts'
                '(title, desc, headings, tags, body, path, folder) '
                'VALUES (?, ?, ?, ?, ?, ?, ?)',
                (title, desc, headings, tags, body, relpath, folder),
            )


def _ensure_schema(connection: sqlite3.Connection) -> None:
    """Rebuild the signature and FTS tables together if either is missing or stale."""
    # read the recorded schema version (creating meta on first contact)
    connection.execute(
        'CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT)'
    )
    cursor = connection.execute("SELECT value FROM meta WHERE key = 'schema_version'")
    rows = cursor.fetchall()
    version = rows[0][0] if rows else None
    # the signatures and full-text rows must describe the same pages
    tables = connection.execute(
        "SELECT count(*) FROM sqlite_master WHERE type = 'table' "
        "AND name IN ('files', 'notes_fts')"
    ).fetchone()[0]
    if (version != _SCHEMA_VERSION) or (tables != 2):
        connection.execute('DROP TABLE IF EXISTS notes_fts')
        connection.execute('DROP TABLE IF EXISTS files')
    # create the signature and FTS tables, then stamp the running version
    connection.execute(
        'CREATE TABLE IF NOT EXISTS files ('
        'path TEXT PRIMARY KEY, mtime_ns INTEGER NOT NULL, size INTEGER NOT NULL)'
    )
    connection.execute(
        'CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5('
        'title, desc, headings, tags, body, path UNINDEXED, folder UNINDEXED, '
        'tokenize="unicode61 remove_diacritics 2", prefix="2 3")'
    )
    connection.execute(
        "INSERT INTO meta(key, value) VALUES('schema_version', ?) "
        'ON CONFLICT(key) DO UPDATE SET value=excluded.value',
        (_SCHEMA_VERSION,),
    )


def _read_fields(path: pathlib.Path, text: str) -> tuple[str, str, str, str, str]:
    """Extract weighted fields from one Markdown page."""
    frontmatter, body = format.parse_page(text)
    values = [path.stem]
    if frontmatter:
        name = format.read_frontmatter_name(frontmatter)
        title = format.read_frontmatter_title(frontmatter)
        for value in (name, title):
            if value and (value not in values):
                values.append(value)
        desc = format.read_frontmatter_desc(frontmatter) or ''
        tags = format.read_frontmatter_field(frontmatter, 'tags') or ''
    else:
        desc = ''
        tags = ''
    headings = ' '.join(_HEADING.findall(body))
    return ' '.join(values), desc, headings, tags, body


def _build_match_expression(
    query: str,
    *,
    prefix: bool,
    tag: Optional[str],
    raw: bool,
) -> str:
    """Build an FTS5 expression, quoting ordinary user terms."""
    if raw:
        if prefix:
            raise ValueError('--prefix and --raw are mutually exclusive.')
        expression = query.strip()
        if not expression:
            raise ValueError(_EMPTY_QUERY)
    else:
        terms = query.split()
        if not terms:
            raise ValueError(_EMPTY_QUERY)
        # AND is order-insensitive, so exact duplicate terms collapse to
        # their first occurrence -- except the final term when it stars
        # below: "foo"* is wider than "foo", so the prefix entry never
        # absorbs or replaces an exact twin
        deduped = list(dict.fromkeys(terms[:-1] if prefix else terms))
        quoted = ['"' + term.replace('"', '""') + '"' for term in deduped]
        if prefix:
            quoted.append('"' + terms[-1].replace('"', '""') + '"*')
        expression = ' '.join(quoted)
    if tag is not None:
        value = tag.replace('"', '""')
        expression = f'({expression}) AND tags:"{value}"'
    return expression


def _relative(path: pathlib.Path, root: pathlib.Path) -> str:
    """Return an NFC-normalized POSIX path relative to the wiki root."""
    relpath = path.relative_to(root).as_posix()
    return unicodedata.normalize('NFC', relpath)
