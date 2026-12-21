"""Behavioral tests for ``Wiki.search``, the ranked FTS5 search."""

from __future__ import annotations

import errno
import os
import pathlib
import shutil
import sqlite3
import threading
from concurrent.futures import ThreadPoolExecutor

import pytest

from tests._helpers import _require_folding
from wiki import exceptions
from wiki.core.wiki import Wiki
from wiki.util import filesystem

from ._helpers import (
    _capture_notices,
    _make_wiki,
    _set_exclude_patterns,
)

__all__ = [
    'test_search_ranks_metadata_and_refreshes_incrementally',
    'test_concurrent_first_searches_share_the_index',
    'test_search_serves_an_edited_page_by_its_current_text_alone',
    'test_search_ranks_desc_matches_above_body_prose',
    'test_search_orders_equal_scores_by_path',
    'test_search_never_returns_index_pages',
    'test_search_skips_excluded_paths',
    'test_search_supports_scope_tags_prefixes_and_raw_queries',
    'test_search_quotes_control_characters_in_query_errors',
    'test_search_dedupes_duplicate_query_terms',
    'test_search_propagates_non_query_operational_errors',
    'test_search_scopes_to_exact_subtree',
    'test_search_and_match_canonicalize_scope_casing',
    'test_search_rereads_an_unchanged_unreadable_page_only_where_a_read_can_pass',
    'test_search_notices_unreadable_pages_per_read_attempt',
    'test_search_notices_unreadable_pages_in_path_order',
    'test_search_retries_indexed_pages_after_a_transient_read_failure',
    'test_search_skips_a_page_swapped_for_a_fifo_after_the_walk',
    'test_search_rebuilds_a_corrupt_index',
    'test_search_keeps_an_unreadable_catalog',
    'test_search_keeps_an_index_rebuilt_by_another_writer',
    'test_search_initializes_an_empty_database_in_a_shared_cache',
    'test_search_preserves_an_unrelated_database',
    'test_search_leaves_an_unrelated_write_ahead_log_in_place',
    'test_search_preserves_other_data_in_an_index',
    'test_search_rechecks_the_index_under_the_write_lock',
    'test_search_preserves_unknown_bytes_in_a_shared_folder',
    'test_search_preserves_a_link_to_an_unrecognized_file',
    'test_search_preserves_an_unrecognized_journal',
    'test_search_keeps_an_index_it_cannot_open',
    'test_search_rebuilds_an_incomplete_index',
    'test_search_preserves_a_readonly_index_family',
    'test_search_raises_once_for_a_readonly_cache_dir',
    'test_search_rebuilds_an_outdated_schema_cache',
    'test_search_reindexes_stale_fields_and_unreadable_pages',
]


def test_search_ranks_metadata_and_refreshes_incrementally(
    tmp_path: pathlib.Path,
) -> None:
    """Search ranks metadata first and never serves stale derived rows.

    The first query creates the ignored cache. Later queries detect a new page
    and a removed page directly from filesystem signatures, without requiring
    ``wiki update`` or an explicit index command.
    """
    wiki = _make_wiki(tmp_path, folders={'core': []})
    title_hit = tmp_path / 'core' / 'title-hit.md'
    title_hit.write_text(
        '---\nname: core/title-hit\ntitle: Mnemosyne\ndesc: A page.\n'
        'tags: [memory]\n---\n\n# title-hit\n\nShort body.\n',
        encoding='utf-8',
    )
    body_hit = tmp_path / 'core' / 'body-hit.md'
    body_hit.write_text(
        '---\nname: core/body-hit\ndesc: A page.\ntags: []\n---\n\n'
        '# body-hit\n\nMnemosyne appears in ordinary prose.\n',
        encoding='utf-8',
    )
    # drop the cache update() seeded, so the first query's own cache write
    # is what the assertions below see
    shutil.rmtree(tmp_path / '.wiki' / 'cache')

    # the first query ranks the title match first and seeds the ignored cache
    matches = wiki.search('mnemosyne')
    assert matches[0][0] == 'core/title-hit.md'
    assert (tmp_path / '.wiki' / 'cache' / 'search.db').is_file()
    gitignore = (tmp_path / '.wiki' / 'cache' / '.gitignore').read_text(
        encoding='utf-8'
    )
    assert gitignore.strip() == '*'

    # a new page is detected from filesystem signatures
    fresh = tmp_path / 'core' / 'fresh.md'
    fresh.write_text('# fresh\n\nA newly authored quasarlex page.\n', encoding='utf-8')
    assert wiki.search('quasarlex')[0][0] == 'core/fresh.md'

    # a removed page leaves the results
    title_hit.unlink()
    assert all(path != 'core/title-hit.md' for path, _, _ in wiki.search('mnemosyne'))


def test_concurrent_first_searches_share_the_index(tmp_path: pathlib.Path) -> None:
    """Readers arriving together can all use the first index and its refresh."""
    wiki = _make_wiki(tmp_path, folders={'core': ['page']})
    start = threading.Barrier(4)

    def search() -> list[str]:
        """Search from a separate reader as soon as all readers are ready."""
        reader = Wiki(tmp_path)
        start.wait(timeout=10)
        return [path for path, *_ in reader.search('content')]

    with ThreadPoolExecutor(max_workers=start.parties) as pool:
        results = [pool.submit(search) for _ in range(start.parties)]
        for result in results:
            assert result.result() == ['core/page.md']
    (tmp_path / 'core' / 'page.md').write_text('Edited.\n', encoding='utf-8')
    assert not wiki.search('content')
    assert wiki.search('edited')[0][0] == 'core/page.md'


def test_search_serves_an_edited_page_by_its_current_text_alone(
    tmp_path: pathlib.Path,
) -> None:
    """An edited page answers for its new text and no longer for its old.

    The refresh replaces a changed page's row rather than adding a
    second one, so a term the edit removed stops matching and the page
    comes back once for a term both versions hold.
    """
    # the page answers for its first text
    wiki = _make_wiki(tmp_path, folders={'core': []})
    page = tmp_path / 'core' / 'page.md'
    page.write_text('# page\n\nSharedtoken firsttoken draft.\n', encoding='utf-8')
    assert [path for path, _, _ in wiki.search('firsttoken')] == ['core/page.md']

    # an edit replaces the row: the old term is gone, the shared term hits once
    page.write_text('# page\n\nSharedtoken secondtoken revision.\n', encoding='utf-8')
    assert wiki.search('firsttoken') == []
    assert [path for path, _, _ in wiki.search('secondtoken')] == ['core/page.md']
    assert [path for path, _, _ in wiki.search('sharedtoken')] == ['core/page.md']


def test_search_ranks_desc_matches_above_body_prose(tmp_path: pathlib.Path) -> None:
    """A frontmatter-desc match outranks the same term in body prose."""
    wiki = _make_wiki(tmp_path, folders={'core': []})
    desc_hit = tmp_path / 'core' / 'desc-hit.md'
    desc_hit.write_text(
        '---\nname: core/desc-hit\ndesc: Chronotrope timing utilities.\n'
        'tags: []\n---\n\n# desc-hit\n\nShort body.\n',
        encoding='utf-8',
    )
    body_hit = tmp_path / 'core' / 'body-hit.md'
    body_hit.write_text(
        '---\nname: core/body-hit\ndesc: A page.\ntags: []\n---\n\n'
        '# body-hit\n\nChronotrope appears in ordinary prose.\n',
        encoding='utf-8',
    )

    matches = wiki.search('chronotrope')
    assert [path for path, _, _ in matches] == [
        'core/desc-hit.md',
        'core/body-hit.md',
    ]


def test_search_orders_equal_scores_by_path(tmp_path: pathlib.Path) -> None:
    """Pages whose scores tie come back in path order on every index.

    Tied rows otherwise follow the order the index stored them in,
    which records when each page was indexed, so a ``limit`` cut could
    pick different pages on two clones of one wiki.
    """
    wiki = _make_wiki(tmp_path, folders={'core': []})
    stems = ['foxtrot', 'delta', 'alpha', 'echo', 'charlie', 'bravo']
    for stem in stems:
        (tmp_path / 'core' / f'{stem}.md').write_text(
            f'# {stem}\n\nTiedtoken prose.\n',
            encoding='utf-8',
        )
        # index each page as it lands, so the rows are stored out of path order
        wiki.search('tiedtoken')

    # same-shaped pages tie exactly, so only the tiebreaker orders them
    matches = wiki.search('tiedtoken')
    scores = {score for _, _, score in matches}
    score_count = len(scores)
    assert score_count == 1
    paths = [path for path, _, _ in matches]
    assert paths == sorted(f'core/{stem}.md' for stem in stems)
    # a limit cut takes the leading pages of that same order
    cut = 2
    limited = wiki.search('tiedtoken', limit=cut)
    limited_paths = [path for path, _, _ in limited]
    assert limited_paths == paths[:cut]


def test_search_never_returns_index_pages(tmp_path: pathlib.Path) -> None:
    """Index pages stay out of results even when their link blocks match."""
    wiki = _make_wiki(tmp_path, folders={'core': ['glimmerfax']})
    # the generated link block carries the child's name and desc, so the
    # index would shadow the page itself in ranked results
    index_text = (tmp_path / 'core' / '_index.md').read_text(encoding='utf-8')
    assert 'glimmerfax' in index_text

    matches = wiki.search('glimmerfax')
    assert [path for path, _, _ in matches] == ['core/glimmerfax.md']


def test_search_skips_excluded_paths(tmp_path: pathlib.Path) -> None:
    """Excluded pages never surface in ranked results.

    Search indexes through the same walk update and match enumerate
    with, so an ``exclude.patterns`` subtree never reaches the FTS
    index.
    """
    _make_wiki(tmp_path, folders={'core': []})
    (tmp_path / 'vendor').mkdir()
    (tmp_path / 'vendor' / 'lib.md').write_text(
        '---\nname: lib\ndesc: A page.\n---\n\n# lib\n\nneedle prose\n',
        encoding='utf-8',
    )
    (tmp_path / 'core' / 'keep.md').write_text(
        '---\nname: keep\ndesc: A page.\n---\n\n# keep\n\nneedle kept\n',
        encoding='utf-8',
    )
    _set_exclude_patterns(tmp_path, ['vendor'])
    wiki = Wiki(tmp_path)

    # only the indexed sibling reaches the ranked index
    matches = wiki.search('needle')
    assert [path for path, _, _ in matches] == ['core/keep.md']


def test_search_supports_scope_tags_prefixes_and_raw_queries(
    tmp_path: pathlib.Path,
) -> None:
    """Safe queries compose with tag and subtree filters; raw FTS stays opt-in."""
    wiki = _make_wiki(tmp_path, folders={'core': [], 'guides': []})
    (tmp_path / 'core' / 'agents.md').write_text(
        '---\nname: core/agents\ndesc: A page.\ntags: [agents]\n---\n\n'
        '# agents\n\nZettelkasten context for autonomous work.\n',
        encoding='utf-8',
    )
    (tmp_path / 'guides' / 'notes.md').write_text(
        '---\nname: guides/notes\ndesc: A page.\ntags: [writing]\n---\n\n'
        '# notes\n\nZettelkasten context for authors.\n',
        encoding='utf-8',
    )

    # a tag filter composes with prefix matching
    tagged = wiki.search('zettel', prefix=True, tag='agents')
    assert [path for path, _, _ in tagged] == ['core/agents.md']
    # a subtree scope narrows results to its pages
    scoped = wiki.search('zettelkasten', name='guides')
    assert [path for path, _, _ in scoped] == ['guides/notes.md']
    # raw FTS syntax is opt-in
    raw = wiki.search('zettel* OR autonomous', raw=True)
    assert {path for path, _, _ in raw} == {
        'core/agents.md',
        'guides/notes.md',
    }
    # a safe query is sanitized, never parsed as FTS syntax
    assert wiki.search('zettelkasten" OR title:escape AND (') == []
    # an invalid raw query raises instead of matching nothing
    with pytest.raises(ValueError, match='fts5'):
        wiki.search('[', raw=True)


def test_search_quotes_control_characters_in_query_errors(
    tmp_path: pathlib.Path,
) -> None:
    """Neither the expression nor SQLite's description can control a terminal."""
    wiki = _make_wiki(tmp_path, folders={'core': ['page']})
    with pytest.raises(ValueError, match='Invalid FTS5 query') as caught:
        wiki.search('"missing\x1b[2J":word', raw=True)
    assert str(caught.value).isprintable()


def test_search_dedupes_duplicate_query_terms(tmp_path: pathlib.Path) -> None:
    """Duplicate safe-query terms match exactly what their deduped form does.

    AND is order-insensitive, so exact duplicates never change the
    result set -- but with ``prefix`` the final term keeps its exact
    twin: ``glint gaze glint`` must not widen to pages that only match
    ``glint*``.
    """
    wiki = _make_wiki(tmp_path, folders={'core': []})
    (tmp_path / 'core' / 'exact.md').write_text(
        '# exact\n\nGlint gaze glintstone prose.\n',
        encoding='utf-8',
    )
    (tmp_path / 'core' / 'wider.md').write_text(
        '# wider\n\nGlintstone gaze prose.\n',
        encoding='utf-8',
    )

    # a duplicate-heavy query matches exactly what its deduped form does
    assert wiki.search('glint ' * 100) == wiki.search('glint')
    # the prefixed final term keeps its exact requirement: the page
    # matching only the wider prefix never surfaces
    matches = wiki.search('glint gaze glint', prefix=True)
    assert [path for path, _, _ in matches] == ['core/exact.md']


def test_search_propagates_non_query_operational_errors(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Only query errors become ``ValueError``; a locking fault propagates."""
    wiki = _make_wiki(tmp_path, folders={'core': []})
    (tmp_path / 'core' / 'page.md').write_text(
        '# page\n\nLockedtoken prose.\n',
        encoding='utf-8',
    )

    class MockLockedConnection(sqlite3.Connection):
        """Fail the ranked MATCH query with a lock, not a query error."""

        def execute(self, sql: str, *args: object) -> sqlite3.Cursor:
            if 'MATCH' in sql:
                error = sqlite3.OperationalError('database is locked')
                error.sqlite_errorcode = sqlite3.SQLITE_BUSY
                raise error
            return super().execute(sql, *args)

    original_connect = sqlite3.connect

    def connect(*args: object, **kwargs: object) -> sqlite3.Connection:
        return original_connect(*args, factory=MockLockedConnection, **kwargs)

    monkeypatch.setattr(sqlite3, 'connect', connect)
    with pytest.raises(sqlite3.OperationalError, match='database is locked'):
        wiki.search('lockedtoken')


def test_search_scopes_to_exact_subtree(tmp_path: pathlib.Path) -> None:
    """Subtree names treat SQL wildcard characters as literal path text."""
    wiki = _make_wiki(
        tmp_path,
        folders={'my_notes': [], 'myxnotes': [], 'myxnotes/sub': []},
    )
    (tmp_path / 'my_notes' / 'inside.md').write_text(
        '# inside\n\nSharedtoken belongs here.\n',
        encoding='utf-8',
    )
    (tmp_path / 'myxnotes' / 'sub' / 'outside.md').write_text(
        '# outside\n\nSharedtoken belongs elsewhere.\n',
        encoding='utf-8',
    )

    matches = wiki.search('sharedtoken', name='my_notes')
    assert [path for path, _, _ in matches] == ['my_notes/inside.md']


def test_search_and_match_canonicalize_scope_casing(tmp_path: pathlib.Path) -> None:
    """A mis-cased subtree scope canonicalizes to the on-disk spelling.

    A case-insensitive filesystem resolves ``CORE`` to the on-disk
    ``core``, so the scope must reach the SQL prefix filter and match's
    reported paths in true casing: the spelled form would scope search
    to nothing while match reported paths under the caller's spelling.
    """
    # scope casing only diverges where the filesystem folds case
    _require_folding(tmp_path, 'CaseProbe', 'caseprobe')
    wiki = _make_wiki(tmp_path, folders={'core': []})
    (tmp_path / 'core' / 'page.md').write_text(
        '# page\n\nScopetoken prose.\n',
        encoding='utf-8',
    )

    # search scopes through the SQL prefix filter, keyed on true casing
    matches = wiki.search('scopetoken', name='CORE')
    assert [path for path, _, _ in matches] == ['core/page.md']
    # match reports paths in the on-disk casing
    reported = wiki.match('Scopetoken', name='CORE')
    assert [relpath for relpath, _, _ in reported] == ['core/page.md']


@pytest.mark.parametrize(
    argnames=('failure', 'attempts'),
    argvalues=[('not-utf8', 1), ('not-regular', 1), ('denied', 2)],
    ids=['not-utf8', 'not-regular', 'denied'],
)
def test_search_rereads_an_unchanged_unreadable_page_only_where_a_read_can_pass(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    failure: str,
    attempts: int,
) -> None:
    """A never-indexed page whose read fails is read again only where that can pass.

    A page that is not UTF-8 or not a regular file fails the same way
    until it changes, so the next query leaves it alone. A read that
    fails for another reason, such as a mode the page may not be read
    under, can pass with no change to the page's time or size, which
    ``chmod`` changes neither of, so each query reads it again and
    narrates the skip again.
    """
    wiki = _make_wiki(tmp_path, folders={'core': []})
    page = tmp_path / 'core' / 'unreadable.md'
    if failure == 'not-utf8':
        page.write_bytes(b'\xff\xfe hidden\n')
    else:
        page.write_text('# unreadable\n\nHidden token.\n', encoding='utf-8')
    original_open_regular = filesystem.open_regular
    tried = 0

    def open_regular(path: pathlib.Path, *, follow: bool = True) -> int:
        nonlocal tried
        if path != page:
            return original_open_regular(path, follow=follow)
        tried += 1
        if failure == 'not-regular':
            raise exceptions._NotRegularFileError(path=path)
        if failure == 'denied':
            raise PermissionError(errno.EACCES, os.strerror(errno.EACCES), str(path))
        return original_open_regular(path, follow=follow)

    monkeypatch.setattr(filesystem, 'open_regular', open_regular)
    notices = _capture_notices(wiki)
    assert wiki.search('hidden') == []
    assert wiki.search('hidden') == []
    assert tried == attempts
    skips = [event for event in notices if type(event).__name__ == 'ReadSkipEvent']
    assert [event.path for event in skips] == ['core/unreadable.md'] * attempts


def test_search_notices_unreadable_pages_per_read_attempt(
    tmp_path: pathlib.Path,
) -> None:
    """A failed refresh read fires the typed skip notice, once per attempt.

    The notice rides the read attempt itself: a query over a standing
    tombstone never re-reads the page, so it draws no repeat notice.
    """
    wiki = _make_wiki(tmp_path, folders={'core': []})
    # bytes no UTF-8 read decodes
    (tmp_path / 'core' / 'unreadable.md').write_bytes(b'\xff\xfe hidden\n')
    notices = _capture_notices(wiki)

    # the attempted-and-failed read narrates the skip with its path
    assert wiki.search('hidden') == []
    skips = [event for event in notices if type(event).__name__ == 'ReadSkipEvent']
    assert [event.path for event in skips] == ['core/unreadable.md']
    # one line serves a page that cannot be opened and one that is not UTF-8
    line = 'Skipping core/unreadable.md: unreadable, or not valid UTF-8'
    assert skips[0].description == line
    # the tombstone keeps the next query off the read path -- no repeat notice
    notices.clear()
    assert wiki.search('hidden') == []
    assert not any(type(event).__name__ == 'ReadSkipEvent' for event in notices)


def test_search_notices_unreadable_pages_in_path_order(tmp_path: pathlib.Path) -> None:
    """Several failed refresh reads are narrated in path order on every run.

    The notices are output a reader sees, so their order follows the
    page paths, never the process hash seed. The order is that of the
    relative paths compared as strings, the order equal scores tie by:
    ``core-b/`` sorts ahead of ``core/``, though a folder-by-folder
    walk reaches ``core/`` first.
    """
    wiki = _make_wiki(tmp_path, folders={'core': [], 'core-b': []})
    pages = [
        'core/foxtrot.md',
        'core-b/delta.md',
        'core/alpha.md',
        'core-b/echo.md',
        'core/charlie.md',
        'core-b/bravo.md',
    ]
    for relpath in pages:
        # bytes no UTF-8 read decodes
        (tmp_path / relpath).write_bytes(b'\xff\xfe')
    notices = _capture_notices(wiki)

    assert wiki.search('anytoken') == []
    skips = [event for event in notices if type(event).__name__ == 'ReadSkipEvent']
    assert [event.path for event in skips] == [
        'core-b/bravo.md',
        'core-b/delta.md',
        'core-b/echo.md',
        'core/alpha.md',
        'core/charlie.md',
        'core/foxtrot.md',
    ]


def test_search_retries_indexed_pages_after_a_transient_read_failure(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A failed re-read keeps serving the stale row and retries next query."""
    wiki = _make_wiki(tmp_path, folders={'core': []})
    page = tmp_path / 'core' / 'page.md'
    page.write_text('# page\n\nFirsttoken draft.\n', encoding='utf-8')
    assert wiki.search('firsttoken')[0][0] == 'core/page.md'

    page.write_text('# page\n\nSecondtoken revision.\n', encoding='utf-8')
    original_open_regular = filesystem.open_regular

    def open_regular(path: pathlib.Path, *, follow: bool = True) -> int:
        if path == page:
            raise OSError('transient')
        return original_open_regular(path, follow=follow)

    monkeypatch.setattr(filesystem, 'open_regular', open_regular)
    assert wiki.search('firsttoken')[0][0] == 'core/page.md'
    assert wiki.search('secondtoken') == []

    monkeypatch.undo()
    assert wiki.search('secondtoken')[0][0] == 'core/page.md'


def test_search_skips_a_page_swapped_for_a_fifo_after_the_walk(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A page swapped for a FIFO after the walk is skipped with the read notice.

    A read of a FIFO (a concurrent writer's swap) would hold the search
    until a writer came, so the refresh refuses a file that is not
    regular, as it does a page it cannot read.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['keep', 'swapped']})
    swapped = tmp_path / 'core' / 'swapped.md'
    real = Wiki._search_files

    def racy(
        self: Wiki,
        folder: pathlib.Path,
        **kwargs: bool,
    ) -> list[pathlib.Path]:
        """Swap the page for a FIFO right after the walk lists it."""
        result = real(self, folder, **kwargs)
        swapped.unlink()
        os.mkfifo(swapped)
        return result

    monkeypatch.setattr(Wiki, '_search_files', racy)
    notices = _capture_notices(wiki)
    assert [relpath for relpath, *_ in wiki.search('content')] == ['core/keep.md']
    skips = [event for event in notices if type(event).__name__ == 'ReadSkipEvent']
    assert [event.path for event in skips] == ['core/swapped.md']


@pytest.mark.parametrize('region', ['header', 'interior'])
def test_search_rebuilds_a_corrupt_index(
    tmp_path: pathlib.Path,
    region: str,
) -> None:
    """A corrupt index file is discarded and rebuilt, never fatal.

    Header corruption fails the connect-time pragmas; interior corruption
    passes them and surfaces only once the refresh or the ranked query
    reads deeper pages. Both regions honor the discard-and-rebuild
    contract.
    """
    wiki = _make_wiki(tmp_path, folders={'core': []})
    (tmp_path / 'core' / 'page.md').write_text(
        '# page\n\nCorrupttoken prose.\n',
        encoding='utf-8',
    )
    assert wiki.search('corrupttoken')[0][0] == 'core/page.md'

    cache = tmp_path / '.wiki' / 'cache' / 'search.db'
    if region == 'header':
        # junk in place of the SQLite header fails the connect-time pragmas
        cache.write_bytes(b'junk')
    else:
        # flip every byte past page 1, leaving the header page valid
        connection = sqlite3.connect(cache)
        page_size = connection.execute('PRAGMA page_size').fetchone()[0]
        connection.close()
        data = bytearray(cache.read_bytes())
        assert len(data) > page_size
        data[page_size:] = bytes(byte ^ 0xFF for byte in data[page_size:])
        cache.write_bytes(data)
        # drop the WAL companions so recovery cannot mask the flipped pages
        _drop_companions(cache)
    assert wiki.search('corrupttoken')[0][0] == 'core/page.md'


def test_search_keeps_an_unreadable_catalog(tmp_path: pathlib.Path) -> None:
    """A damaged catalog cannot establish that a database belongs to wiki."""
    wiki = _make_wiki(tmp_path, folders={'core': ['page']})
    assert wiki.search('content')
    database = tmp_path / '.wiki' / 'cache' / 'search.db'
    _drop_companions(database)
    damaged = bytearray(database.read_bytes())
    # Invalidate the catalog's page type just past the SQLite header.
    damaged[100] = 0
    database.write_bytes(damaged)
    with pytest.raises(ValueError, match=r'\.wiki/cache/search\.db.*move'):
        wiki.search('content')
    assert database.read_bytes() == damaged


def test_search_keeps_an_index_rebuilt_by_another_writer(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A peer can finish recovery before the first reader sees corruption."""
    wiki = _make_wiki(tmp_path, folders={'core': ['page']})
    assert wiki.search('content')
    database = tmp_path / '.wiki' / 'cache' / 'search.db'
    _drop_companions(database)
    rebuilt = database.with_suffix('.rebuilt')
    database.rename(rebuilt)
    original = rebuilt.stat()
    database.write_bytes(b'corrupt')
    original_connect = sqlite3.connect

    def connect(path: object, **kwargs: object) -> sqlite3.Connection:
        """Let another writer replace the file just as SQLite opens it."""
        connection = original_connect(path, **kwargs)
        if (path == database) and rebuilt.exists():
            rebuilt.replace(database)
        return connection

    monkeypatch.setattr(sqlite3, 'connect', connect)
    assert wiki.search('content')
    assert os.path.samestat(original, database.stat())


@pytest.mark.parametrize('empty', ['search.db', 'search.db-wal', 'search.db-shm'])
def test_search_initializes_an_empty_database_in_a_shared_cache(
    tmp_path: pathlib.Path,
    empty: str,
) -> None:
    """A linked cache folder can hold the whole index family together."""
    wiki = _make_wiki(tmp_path, folders={'core': ['page']})
    cache = tmp_path / '.wiki' / 'cache'
    shared = tmp_path / 'shared'
    cache.rename(shared)
    cache.symlink_to(shared, target_is_directory=True)
    (shared / empty).touch(mode=0o444)
    assert wiki.search('content')[0][0] == 'core/page.md'
    assert cache.is_symlink()


@pytest.mark.parametrize(
    argnames='route',
    argvalues=['direct', 'symlink', 'hardlink', 'read-only', 'journal'],
)
def test_search_preserves_an_unrelated_database(
    tmp_path: pathlib.Path,
    route: str,
) -> None:
    """Even changing the journal mode of an unrelated database is a write."""
    wiki = _make_wiki(tmp_path, folders={'core': ['page']})
    cache = tmp_path / '.wiki' / 'cache' / 'search.db'
    database = tmp_path / 'draft.db' if route in ('symlink', 'hardlink') else cache
    connection = sqlite3.connect(database)
    with connection:
        connection.execute('CREATE TABLE files (id INTEGER PRIMARY KEY, text TEXT)')
        connection.execute("INSERT INTO files(text) VALUES ('draft')")
    connection.close()
    if route == 'symlink':
        cache.symlink_to(database)
    elif route == 'hardlink':
        cache.hardlink_to(database)
    elif route == 'read-only':
        os.chmod(database, 0o444)
    elif route == 'journal':
        cache.with_name('search.db-shm').touch(mode=0o444)
    original = database.read_bytes()
    with pytest.raises(ValueError, match='Refusing to modify'):
        wiki.search('content')
    assert cache.samefile(database)
    assert database.read_bytes() == original


def test_search_leaves_an_unrelated_write_ahead_log_in_place(
    tmp_path: pathlib.Path,
) -> None:
    """Opening a foreign database must not checkpoint its pending writes."""
    wiki = _make_wiki(tmp_path, folders={'core': ['page']})
    cache = tmp_path / '.wiki' / 'cache'
    # copy a committed database before its last writer checkpoints on close
    connection = sqlite3.connect(tmp_path / 'draft.db')
    connection.execute('PRAGMA journal_mode=WAL')
    with connection:
        connection.execute('CREATE TABLE drafts (body TEXT)')
        connection.execute("INSERT INTO drafts VALUES ('keep')")
    database = cache / 'search.db'
    journal = cache / 'search.db-wal'
    shutil.copyfile(tmp_path / 'draft.db', database)
    shutil.copyfile(tmp_path / 'draft.db-wal', journal)
    connection.close()
    original = database.read_bytes(), journal.read_bytes()
    with pytest.raises(ValueError, match='unrecognized search database'):
        wiki.search('content')
    assert (database.read_bytes(), journal.read_bytes()) == original


@pytest.mark.parametrize(
    argnames='statement',
    argvalues=[
        'CREATE TABLE drafts (body TEXT)',
        "INSERT INTO meta VALUES ('author', 'Ada')",
        'PRAGMA application_id = 1',
        "DROP TABLE notes_fts; INSERT INTO meta VALUES ('schema_version', 'external')",
        'DROP TABLE notes_fts_data; CREATE TABLE notes_fts_data (draft TEXT)',
        'CREATE TRIGGER files AFTER DELETE ON files BEGIN SELECT 1; END',
    ],
    ids=['table', 'metadata', 'application', 'version', 'shadow', 'trigger'],
)
def test_search_preserves_other_data_in_an_index(
    tmp_path: pathlib.Path,
    statement: str,
) -> None:
    """An otherwise genuine wiki schema does not authorize replacing mixed data."""
    wiki = _make_wiki(tmp_path, folders={'core': ['page']})
    assert wiki.search('content')
    cache = tmp_path / '.wiki' / 'cache' / 'search.db'
    connection = sqlite3.connect(cache)
    with connection:
        connection.executescript('DELETE FROM meta; ' + statement)
    connection.close()
    original = cache.read_bytes()
    with pytest.raises(ValueError, match='unrecognized search database'):
        wiki.search('content')
    assert cache.read_bytes() == original


def test_search_rechecks_the_index_under_the_write_lock(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A table added while search waits to write prevents a schema rebuild."""
    wiki = _make_wiki(tmp_path, folders={'core': ['page']})
    assert wiki.search('content')
    cache = tmp_path / '.wiki' / 'cache' / 'search.db'
    original_connect = sqlite3.connect

    class RacingConnection(sqlite3.Connection):
        """Let a second writer finish just before the refresh takes the lock."""

        def execute(self, sql: str, *args: object) -> sqlite3.Cursor:
            if 'BEGIN IMMEDIATE' in sql:
                other = original_connect(cache)
                with other:
                    other.execute('DROP TABLE files')
                    other.execute('CREATE TABLE files (draft TEXT)')
                    other.execute("INSERT INTO files VALUES ('keep')")
                other.close()
            return super().execute(sql, *args)

    def connect(*args: object, **kwargs: object) -> sqlite3.Connection:
        return original_connect(*args, factory=RacingConnection, **kwargs)

    monkeypatch.setattr(sqlite3, 'connect', connect)
    with pytest.raises(ValueError, match='unrecognized search database'):
        wiki.search('content')
    connection = original_connect(cache)
    assert connection.execute('SELECT draft FROM files').fetchall() == [('keep',)]
    connection.close()


@pytest.mark.parametrize('folder', ['.wiki', '.wiki/cache'])
def test_search_preserves_unknown_bytes_in_a_shared_folder(
    tmp_path: pathlib.Path,
    folder: str,
) -> None:
    """A draft behind a directory link is not a corrupt local index."""
    wiki = _make_wiki(tmp_path, folders={'core': ['page']})
    draft = tmp_path / '.wiki' / 'cache' / 'search.db'
    draft.write_bytes(b'private draft')
    link = tmp_path / folder
    shared = tmp_path / 'shared'
    link.rename(shared)
    link.symlink_to(shared, target_is_directory=True)
    with pytest.raises(ValueError, match='unrecognized search database'):
        wiki.search('content')
    assert link.is_symlink()
    assert draft.read_bytes() == b'private draft'


@pytest.mark.parametrize('suffix', ['', '-wal', '-shm', '-journal'])
def test_search_preserves_a_link_to_an_unrecognized_file(
    tmp_path: pathlib.Path,
    suffix: str,
) -> None:
    """A linked file's contents and its link both survive a refused search."""
    wiki = _make_wiki(tmp_path, folders={'core': ['page']})
    target = tmp_path / 'draft'
    target.write_bytes(b'private draft')
    link = tmp_path / '.wiki' / 'cache' / f'search.db{suffix}'
    link.symlink_to(target)
    with pytest.raises(ValueError, match='linked search database'):
        wiki.search('content')
    assert link.is_symlink()
    assert target.read_bytes() == b'private draft'


@pytest.mark.parametrize('suffix', ['-wal', '-shm', '-journal'])
@pytest.mark.parametrize('database', ['absent', 'empty'])
def test_search_preserves_an_unrecognized_journal(
    tmp_path: pathlib.Path,
    suffix: str,
    database: str,
) -> None:
    """A journal beside a missing or empty index may belong to another database."""
    wiki = _make_wiki(tmp_path, folders={'core': ['page']})
    cache = tmp_path / '.wiki' / 'cache'
    if database == 'empty':
        (cache / 'search.db').touch()
    journal = cache / f'search.db{suffix}'
    journal.write_bytes(b'private draft')
    with pytest.raises(ValueError, match='unrecognized search database'):
        wiki.search('content')
    assert journal.read_bytes() == b'private draft'


def test_search_keeps_an_index_it_cannot_open(tmp_path: pathlib.Path) -> None:
    """A temporary failure to open a healthy index leaves its contents intact."""
    wiki = _make_wiki(tmp_path, folders={'core': ['page']})
    assert wiki.search('content')[0][0] == 'core/page.md'

    cache = tmp_path / '.wiki' / 'cache' / 'search.db'
    original = cache.read_bytes()
    os.chmod(cache, 0o000)
    try:
        with pytest.raises(sqlite3.OperationalError):
            wiki.search('content')
    finally:
        os.chmod(cache, 0o644)
    assert cache.read_bytes() == original
    assert wiki.search('content')[0][0] == 'core/page.md'


@pytest.mark.parametrize(
    argnames='missing',
    argvalues=[
        'full-text',
        'signatures',
        'version',
        'fts-version',
        'meta',
        'notes_fts_content',
        'notes_fts_config',
        'notes_fts_idx',
        'notes_fts_data',
        'notes_fts_docsize',
    ],
)
def test_search_rebuilds_an_incomplete_index(
    tmp_path: pathlib.Path,
    missing: str,
) -> None:
    """A partial index rebuilds with exactly one hit for each unchanged page."""
    wiki = _make_wiki(tmp_path, folders={'core': ['page']})
    assert wiki.search('content')[0][0] == 'core/page.md'

    connection = sqlite3.connect(tmp_path / '.wiki' / 'cache' / 'search.db')
    with connection:
        if missing == 'full-text':
            connection.execute('DROP TABLE notes_fts')
        elif missing == 'signatures':
            connection.execute('DROP TABLE files')
        elif missing == 'version':
            connection.execute('DELETE FROM meta')
            connection.execute('DELETE FROM notes_fts')
        elif missing == 'fts-version':
            connection.execute("DELETE FROM notes_fts_config WHERE k = 'version'")
        else:
            connection.execute(f'DROP TABLE {missing}')
    connection.close()
    assert [path for path, *_ in wiki.search('content')] == ['core/page.md']
    (tmp_path / 'core' / 'page.md').write_text('Editedtoken.\n', encoding='utf-8')
    assert not wiki.search('content')
    assert wiki.search('editedtoken')[0][0] == 'core/page.md'


@pytest.mark.parametrize('suffix', ['', '-wal', '-shm'], ids=['index', 'wal', 'shm'])
def test_search_preserves_a_readonly_index_family(
    tmp_path: pathlib.Path,
    suffix: str,
) -> None:
    """Search fresh pages without unlinking an index another writer still uses."""
    wiki = _make_wiki(tmp_path, folders={'core': ['page']})
    assert wiki.search('content')
    cache = tmp_path / '.wiki' / 'cache' / 'search.db'
    member = cache.with_name(cache.name + suffix)
    writer = sqlite3.connect(cache)
    try:
        # Commit into the WAL, then keep the next transaction open.
        writer.execute("UPDATE meta SET value = '3' WHERE key = 'schema_version'")
        writer.commit()
        writer.execute('BEGIN IMMEDIATE')
        original = cache.stat()
        member.chmod(0o444)
        (tmp_path / 'core' / 'page.md').write_text('Freshword.\n', encoding='utf-8')
        assert wiki.search('freshword')[0][0] == 'core/page.md'
        assert os.path.samestat(original, cache.stat())
        assert member.stat().st_mode & 0o200 == 0
        member.chmod(0o644)
        writer.execute("UPDATE meta SET value = '2' WHERE key = 'schema_version'")
        writer.commit()
    finally:
        writer.close()
    # Once writable, the persistent index picks up the edit.
    assert wiki.search('freshword')[0][0] == 'core/page.md'


def test_search_raises_once_for_a_readonly_cache_dir(tmp_path: pathlib.Path) -> None:
    """A read-only cache directory raises one clean error, never a rebuild loop.

    The rebuild itself cannot write into the directory, so the discard
    seam propagates the failure instead of retrying forever.
    """
    wiki = _make_wiki(tmp_path, folders={'core': []})
    (tmp_path / 'core' / 'page.md').write_text(
        '# page\n\nWalledtoken prose.\n',
        encoding='utf-8',
    )
    assert wiki.search('walledtoken')[0][0] == 'core/page.md'

    cache = tmp_path / '.wiki' / 'cache'
    # drop the companions a persistent-WAL SQLite build (Apple's system
    # library) keeps past the engine's close, so the next open has to
    # mint them inside the read-only directory
    _drop_companions(cache / 'search.db')
    os.chmod(cache, 0o555)  # noqa: S103
    try:
        with pytest.raises((OSError, sqlite3.OperationalError)):
            wiki.search('walledtoken')
    finally:
        os.chmod(cache, 0o755)  # noqa: S103


def test_search_rebuilds_an_outdated_schema_cache(tmp_path: pathlib.Path) -> None:
    """A cache stamped with an older schema version rebuilds on the next query."""
    wiki = _make_wiki(tmp_path, folders={'core': []})
    (tmp_path / 'core' / 'page.md').write_text(
        '# page\n\nVintagetoken prose.\n',
        encoding='utf-8',
    )
    assert wiki.search('vintagetoken')[0][0] == 'core/page.md'

    connection = sqlite3.connect(tmp_path / '.wiki' / 'cache' / 'search.db')
    with connection:
        connection.execute("UPDATE meta SET value = '1' WHERE key = 'schema_version'")
    connection.close()
    assert wiki.search('vintagetoken')[0][0] == 'core/page.md'


def test_search_reindexes_stale_fields_and_unreadable_pages(
    tmp_path: pathlib.Path,
) -> None:
    """Version 3 can misread repeated byte order marks or skip a readable page."""
    wiki = _make_wiki(tmp_path, folders={'core': ['page']})
    (tmp_path / 'core' / 'example.md').write_text(
        '---\n\ufeff\ufeff\nname: example\ndesc: Keep\ntags: [orbit]\n---\nMoonlight.\n',
        encoding='utf-8',
    )
    assert wiki.search('moonlight', tag='orbit')
    # keep the matching signatures for both pages
    connection = sqlite3.connect(tmp_path / '.wiki' / 'cache' / 'search.db')
    with connection:
        connection.execute("UPDATE meta SET value = '3' WHERE key = 'schema_version'")
        connection.execute(
            "UPDATE notes_fts SET tags = 'Keep' WHERE path = 'core/example.md'"
        )
        connection.execute("DELETE FROM notes_fts WHERE path = 'core/page.md'")
    connection.close()
    assert wiki.search('moonlight', tag='orbit')[0][0] == 'core/example.md'
    assert not wiki.search('moonlight', tag='Keep')
    assert wiki.search('content')[0][0] == 'core/page.md'


# ------ helpers


def _drop_companions(database: pathlib.Path) -> None:
    """Unlink the WAL companions beside the index database."""
    for suffix in ('-wal', '-shm'):
        database.with_name(database.name + suffix).unlink(missing_ok=True)
