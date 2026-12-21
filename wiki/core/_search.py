"""Functions for the SQLite FTS5 search index."""

from __future__ import annotations

import fcntl
import functools
import os
import pathlib
import re
import sqlite3
import stat
import time
import unicodedata
from collections.abc import Callable, Iterable
from typing import Optional

import wiki.util
from wiki.constants import DEFAULT_SEARCH_LIMIT, WIKI_CACHE
from wiki.exceptions import _NotRegularFileError
from wiki.util.str import diagnostic

from . import format

__all__ = []

# one derived database per wiki, beside the other caches under the
# self-ignored .wiki/cache folder
_CACHE_NAME = 'search.db'
# any change to the notes_fts columns, tokenizer, or field extraction
# must bump this so stale indexes drop and rebuild on the next query
_SCHEMA_VERSION = '4'
_UNRECOGNIZED = (
    f'Refusing to modify an unrecognized search database at {WIKI_CACHE}/{_CACHE_NAME}.'
    ' Stop searches and move the database and its journals aside to rebuild.'
)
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
        ValueError: If the query or limit is invalid or the index is unsafe to write.

    """
    # validate the environment, limit, and query
    _reference_schema()
    if limit is None:
        limit = DEFAULT_SEARCH_LIMIT
    if limit < 1:
        raise ValueError(f'Limit must be at least 1, got {limit!r} instead.')
    expression = _build_match_expression(query, prefix=prefix, tag=tag, raw=raw)

    # refresh the index, then rank matches within the scope, snapshotting
    # files once so a corruption retry walks the same pages
    files = list(files)
    cache = root / WIKI_CACHE
    try:
        original = (cache / _CACHE_NAME).lstat()
    except FileNotFoundError:
        original = None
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
        # one rebuild can cure a corrupt index, but never
        # contention or an I/O fault; the low byte is the primary code
        code = getattr(e, 'sqlite_errorcode', 0) & 0xFF
        if code not in (sqlite3.SQLITE_CORRUPT, sqlite3.SQLITE_NOTADB):
            raise
        if original is not None:
            _discard(cache, original)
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


@functools.cache
def _reference_schema() -> frozenset[tuple[str, str]]:
    """Get the exact schema, including this SQLite's own FTS5 backing tables."""
    connection = sqlite3.connect(':memory:')
    try:
        _create_schema(connection)
        return _schema(connection)
    except sqlite3.OperationalError as e:
        raise RuntimeError("This Python's sqlite3 module lacks FTS5 support.") from e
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
            # SQLITE_ERROR covers both invalid expressions and broken
            # indexes. Only blame the query if a fresh index rejects it.
            if e.sqlite_errorcode != sqlite3.SQLITE_ERROR:
                raise
            probe = sqlite3.connect(':memory:')
            try:
                _create_schema(probe)
                probe.execute(
                    'SELECT 1 FROM notes_fts WHERE notes_fts MATCH ?', (expression,)
                )
            except sqlite3.OperationalError as error:
                if error.sqlite_errorcode != sqlite3.SQLITE_ERROR:
                    raise
                message = diagnostic(str(error))
                raise ValueError(f'Invalid FTS5 query {expression!r}: {message}') from e
            finally:
                probe.close()
            raise
    finally:
        connection.close()


def _open(root: pathlib.Path) -> sqlite3.Connection:
    """Open the self-ignored derived index under ``.wiki/cache``."""
    cache = root / WIKI_CACHE
    cache.mkdir(parents=True, exist_ok=True)
    try:
        initialized = (cache / _CACHE_NAME).lstat().st_size > 0
    except FileNotFoundError:
        initialized = False
    if initialized:
        return _open_index(cache)
    # Two first searches switching SQLite to WAL can both hold read
    # locks. SQLite then fails the upgrade without waiting. Serialize
    # only creation, before a peer can see a journal beside an empty file.
    directory = os.open(cache, os.O_RDONLY | os.O_DIRECTORY)
    try:
        deadline = time.monotonic() + _BUSY_TIMEOUT_MS / 1000
        while True:
            try:
                fcntl.flock(directory, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except BlockingIOError:
                if time.monotonic() >= deadline:
                    raise TimeoutError(
                        'Timed out waiting for search index creation.'
                    ) from None
                time.sleep(0.01)
        return _open_index(cache)
    finally:
        os.close(directory)


def _open_index(cache: pathlib.Path) -> sqlite3.Connection:
    """Check the database and journals together before opening the index."""
    members = _check_files(cache)
    gitignore = cache / '.gitignore'
    if not gitignore.exists():
        wiki.util.fs.write_atomic(gitignore, '*\n')
    # A read-only WAL can still have a live writer. SQLite builds differ
    # in whether they report it as read-only or busy. Use a private
    # temporary database for this query rather than unlinking the index.
    # A peer closing its connection can remove both WAL files.
    readonly = False
    for suffix in members:
        member = cache / (_CACHE_NAME + suffix)
        if (
            (suffix != '-journal')
            and not os.access(member, os.W_OK)
            and member.exists()
        ):
            readonly = True
            break
    # A writable connection can replay a journal or checkpoint a WAL
    # into the database even if it only reads the catalog before closing.
    path = cache / _CACHE_NAME
    if '' in members and (readonly or '-wal' in members or '-journal' in members):
        _check_existing(path)
    if readonly:
        return sqlite3.connect('')
    return _connect(path)


def _check_files(cache: pathlib.Path) -> dict[str, os.stat_result]:
    """SQLite must open all members of one index together in the cache folder."""
    members = {}
    # sample the database last: a peer creating it can publish a journal
    # between probes of an absent database and its companions
    for suffix in ('-journal', '-shm', '-wal', ''):
        try:
            found = (cache / (_CACHE_NAME + suffix)).lstat()
        except FileNotFoundError:
            continue
        if stat.S_ISLNK(found.st_mode) or (
            stat.S_ISREG(found.st_mode) and (found.st_nlink > 1)
        ):
            raise ValueError(
                f'Refusing to modify a linked search database or journal at'
                f' {WIKI_CACHE}/{_CACHE_NAME}{suffix}. Link the cache folder instead.'
            )
        if not stat.S_ISREG(found.st_mode):
            raise ValueError(f'Cannot use {_CACHE_NAME}{suffix}: not a regular file.')
        members[suffix] = found
    # SQLite can delete a journal when the main file is empty, even
    # during a read. A journal alone cannot identify a wiki index.
    if (('' not in members) or not members[''].st_size) and any(
        member.st_size for member in members.values()
    ):
        raise ValueError(_UNRECOGNIZED)
    return members


def _check_existing(
    path: pathlib.Path,
    *,
    discard: bool = False,
) -> dict[str, os.stat_result]:
    """Identify an existing file without allowing SQLite to change it."""
    found = path.lstat()
    connection = sqlite3.connect(path.absolute().as_uri() + '?mode=ro', uri=True)
    try:
        connection.execute(f'PRAGMA busy_timeout={_BUSY_TIMEOUT_MS}')
        connection.execute('BEGIN')
        _check_schema(connection, discard=discard)
    except sqlite3.DatabaseError as e:
        # a destroyed header leaves no schema to check; recover only a
        # local cache file, never an unknown file through a folder link
        code = e.sqlite_errorcode & 0xFF
        if code == sqlite3.SQLITE_CORRUPT:
            raise ValueError(_UNRECOGNIZED) from e
        if not discard or code != sqlite3.SQLITE_NOTADB:
            raise
        if path.parent.is_symlink() or path.parent.parent.is_symlink():
            raise ValueError(_UNRECOGNIZED) from e
    finally:
        connection.close()
    members = _check_files(path.parent)
    if '' not in members or not os.path.samestat(found, members['']):
        raise ValueError(_UNRECOGNIZED)
    return members


def _discard(cache: pathlib.Path, original: os.stat_result) -> None:
    """Recheck ownership before removing a corrupt index."""
    # A peer may already have rebuilt the database we failed to read.
    current = _check_files(cache).get('')
    if (current is None) or not os.path.samestat(original, current):
        return
    members = _check_existing(cache / _CACHE_NAME, discard=True)
    if not os.path.samestat(original, members['']):
        return
    for suffix in ('-wal', '-shm', ''):
        if suffix in members:
            (cache / (_CACHE_NAME + suffix)).unlink(missing_ok=True)


def _connect(path: pathlib.Path) -> sqlite3.Connection:
    """Open the index database and apply its connection pragmas."""
    connection = sqlite3.connect(path)
    # close the handle when a pragma rejects the file (corruption), so
    # search's discard-and-rebuild path never unlinks under an open handle
    try:
        connection.execute(f'PRAGMA busy_timeout={_BUSY_TIMEOUT_MS}')
        # WAL persists in the database header, so even that change must
        # wait for the ownership check. The write transaction checks again.
        if connection.execute('PRAGMA journal_mode').fetchone()[0] != 'wal':
            _check_schema(connection)
            connection.execute('PRAGMA journal_mode=WAL')
    except (sqlite3.DatabaseError, ValueError):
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


def _schema(connection: sqlite3.Connection) -> frozenset[tuple[str, str]]:
    """Return every declared object, including triggers and indexes."""
    return frozenset(
        connection.execute('SELECT name, sql FROM sqlite_master WHERE sql IS NOT NULL')
    )


def _check_schema(
    connection: sqlite3.Connection,
    *,
    discard: bool = False,
) -> tuple[set[str], bool]:
    """Refuse foreign data and return the index's tables and whether it is current."""
    # an empty database can be initialized, unless another application
    # has marked the file as its own
    if (
        connection.execute('PRAGMA application_id').fetchone()[0]
        or connection.execute('PRAGMA user_version').fetchone()[0]
    ):
        raise ValueError(_UNRECOGNIZED)
    schema = _schema(connection)
    if not schema:
        return set(), False

    # FTS5 drops its own backing tables along with the virtual table.
    # Check every definition before allowing any of them to be replaced.
    if not schema <= _reference_schema():
        raise ValueError(_UNRECOGNIZED)
    tables = {name for name, _ in schema}
    version = None
    if 'meta' in tables:
        try:
            rows = connection.execute('SELECT key, value FROM meta LIMIT 2').fetchall()
        except sqlite3.DatabaseError as e:
            # a damaged data page can leave the catalog intact but the
            # version unreadable; the FTS definition still identifies it
            if not (discard and (e.sqlite_errorcode & 0xFF) == sqlite3.SQLITE_CORRUPT):
                raise
        else:
            if rows:
                if (len(rows) != 1) or (rows[0][0] != 'schema_version'):
                    raise ValueError(_UNRECOGNIZED)
                version = rows[0][1]
    # without the distinctive FTS table, require both our signature
    # table and a version this index has used
    if 'notes_fts' not in tables and (
        'files' not in tables or version not in ('2', '3', _SCHEMA_VERSION)
    ):
        raise ValueError(_UNRECOGNIZED)
    return tables, (schema == _reference_schema()) and (version == _SCHEMA_VERSION)


def _ensure_schema(connection: sqlite3.Connection) -> None:
    """Rebuild the signature and FTS tables together if either is missing or stale."""
    tables, current = _check_schema(connection)
    # DROP must open the virtual table first. Give it SQLite's own format
    # row only where absent. SQLite decides which versions it can read.
    if ('notes_fts' in tables) and (
        ('notes_fts_config' not in tables)
        or not connection.execute(
            "SELECT 1 FROM notes_fts_config WHERE k = 'version' COLLATE NOCASE"
        ).fetchone()
    ):
        connection.execute('CREATE VIRTUAL TABLE temp.blank USING fts5(body)')
        connection.execute('CREATE TABLE IF NOT EXISTS notes_fts_config (k, v)')
        connection.execute(
            'INSERT INTO notes_fts_config '
            "SELECT * FROM temp.blank_config WHERE k = 'version'"
        )
        connection.execute('DROP TABLE temp.blank')
    elif current:
        return
    connection.execute('DROP TABLE IF EXISTS notes_fts')
    connection.execute('DROP TABLE IF EXISTS files')
    _create_schema(connection)
    connection.execute(
        "INSERT INTO meta(key, value) VALUES('schema_version', ?) "
        'ON CONFLICT(key) DO UPDATE SET value=excluded.value',
        (_SCHEMA_VERSION,),
    )


def _create_schema(connection: sqlite3.Connection) -> None:
    """Create the wiki index's metadata, signatures and full-text tables."""
    connection.execute(
        'CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT)'
    )
    connection.execute(
        'CREATE TABLE IF NOT EXISTS files ('
        'path TEXT PRIMARY KEY, mtime_ns INTEGER NOT NULL, size INTEGER NOT NULL)'
    )
    connection.execute(
        'CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5('
        'title, desc, headings, tags, body, path UNINDEXED, folder UNINDEXED, '
        'tokenize="unicode61 remove_diacritics 2", prefix="2 3")'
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
