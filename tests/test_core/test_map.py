"""Behavioral tests for ``Wiki.map``.

Tree rendering, category labels and filters (including matches
beyond the depth cutoff), word labels, presentation knobs, and the
counts cache -- damage survival included.
"""

from __future__ import annotations

import json
import os
import pathlib
import re
import shutil
import unicodedata

import pytest

from wiki.core.wiki import Wiki

from ._helpers import (
    SampleCategorizedWiki,
    _capture_notices,
    _make_category_folder,
    _make_wiki,
    _set_exclude_patterns,
)

__all__ = [
    'test_update_creates_self_ignoring_cache',
    'test_update_announces_recreated_cache',
    'test_map_survives_cache_damage',
    'test_map_survives_readonly_cache',
    'test_map_survives_page_deleted_mid_count',
    'test_map_survives_index_deleted_mid_render',
    'test_map_survives_folder_deleted_mid_probe',
    'test_map_recounts_same_mtime_rewrite',
    'test_quoted_category_labels_and_filters',
    'test_map_output',
    'test_map_folds_multiline_desc',
    'test_map_unindexed',
    'test_map_word_counts',
    'test_map_handles_dotted_markdown_stem',
    'test_map_presentation_configurable',
    'test_map_rejects_malformed_settings',
    'test_map_names_undecodable_index',
    'test_map_refuses_a_linked_index',
    'test_map_refuses_a_linked_index_outside_the_render',
    'test_map_descs_unbounded_by_default',
    'test_markerless_index_warns_in_map_and_flags_in_lint',
    'test_markerless_child_index_warns_when_mapping_from_root',
    'test_map_survives_binary_attachment',
    'test_non_word_category_labels_filters_and_resolves',
    'test_map_category_shows_matches_beyond_depth',
    'test_map_rejects_folder_labels_on_page_and_parent',
    'test_map_follows_listed_folder_spelling',
    'test_map_marks_copied_subtree_links_broken',
    'test_map_marks_case_renamed_target_broken',
    'test_map_drops_excluded_entries',
]


# ------ counts cache


def test_update_creates_self_ignoring_cache(tmp_path: pathlib.Path) -> None:
    """Update materializes ``.wiki/cache/`` with counts and a self-ignoring rule.

    Derived counts live in one git-ignored cache file rather than every
    page's frontmatter; the ``.wiki/cache/`` directory carries its own
    ``.gitignore`` (``*``) so no host repo configuration is needed.
    """
    _make_wiki(tmp_path, folders={'core': ['design']})
    gitignore = (tmp_path / '.wiki' / 'cache' / '.gitignore').read_text(
        encoding='utf-8'
    )
    assert gitignore.strip() == '*'
    # entries carry each page's body word count keyed by relative path
    counts = json.loads(
        (tmp_path / '.wiki' / 'cache' / 'word_counts.json').read_text(encoding='utf-8')
    )
    # the body is the H1 ('# core/design' = 2 words) plus three words of prose
    assert counts['core/design.md']['words'] == 5


def test_update_announces_recreated_cache(
    tmp_path: pathlib.Path,
) -> None:
    """A deleted ``.wiki/cache/`` is recreated with a notice, never silently.

    The cache is pure derived state, so recreating it is always safe --
    but a deletion undone without a word reads as if the delete never
    happened.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    shutil.rmtree(tmp_path / '.wiki' / 'cache')
    notices = _capture_notices(wiki)

    # the recreation is announced and the cache is materialized again
    wiki.update()
    descriptions = '\n'.join(event.description for event in notices)
    assert 'Recreated .wiki/cache/' in descriptions
    assert (tmp_path / '.wiki' / 'cache' / 'word_counts.json').is_file()

    # an ordinary refresh stays quiet
    notices.clear()
    wiki.update()
    descriptions = '\n'.join(event.description for event in notices)
    assert 'Recreated .wiki/cache/' not in descriptions


@pytest.mark.parametrize('damage', ['missing', 'corrupt', 'fifo'])
def test_map_survives_cache_damage(tmp_path: pathlib.Path, damage: str) -> None:
    """A missing, corrupt or FIFO counts cache is rebuilt, never an error.

    The cache is pure derived state: the worst case for any damage is a
    full recompute. A FIFO is never read, so no run waits for a writer.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    cache = tmp_path / '.wiki' / 'cache' / 'word_counts.json'
    if damage == 'missing':
        cache.unlink()
    elif damage == 'fifo':
        cache.unlink()
        os.mkfifo(cache)
    else:
        cache.write_text('{not json', encoding='utf-8')

    # map still renders real counts, and the cache is rebuilt behind it
    output = wiki.map()
    assert re.search(r'design \(\d+\)', output)
    counts = json.loads(cache.read_text(encoding='utf-8'))
    assert 'core/design.md' in counts
    # serialization is key-sorted, so the cache is stable and diffable
    assert list(counts) == sorted(counts)


def test_map_survives_readonly_cache(tmp_path: pathlib.Path) -> None:
    """An unwritable cache directory degrades to a recompute, never an error.

    The cache is a pure optimization: when the flush fails (a read-only
    checkout, a cache directory owned by another user), the command still
    renders real counts and simply recomputes on the next run.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    # stale the cache, then take the flush away
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        page.read_text(encoding='utf-8') + '\nMore words for the count.\n',
        encoding='utf-8',
    )
    cache_dir = tmp_path / '.wiki' / 'cache'
    cache_dir.chmod(0o555)
    try:
        output = wiki.map()
    finally:
        cache_dir.chmod(0o755)
    assert re.search(r'design \(\d+\)', output)


def test_map_survives_page_deleted_mid_count(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A page deleted while its count recomputes never crashes map.

    The cache can never break a command: a page vanishing between the
    walk and its recount read (a concurrent delete) drops out of the
    counts like any deleted file, and the render still shows real counts
    for the survivors.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design', 'doomed']})
    doomed = tmp_path / 'core' / 'doomed.md'
    # stale the cached count, so the render must re-read the page
    doomed.write_text(
        doomed.read_text(encoding='utf-8') + '\nMore words for the count.\n',
        encoding='utf-8',
    )
    real = Wiki._read_text

    def racy(self: Wiki, path: pathlib.Path) -> str:
        """Delete the doomed page just before its recount reads it."""
        if (path == doomed) and doomed.exists():
            doomed.unlink()
        return real(self, path)

    # the mid-count deletion is handled, not crashed on
    monkeypatch.setattr(Wiki, '_read_text', racy)
    output = wiki.map()
    assert re.search(r'design \(\d+\)', output)


def test_map_survives_index_deleted_mid_render(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """An index deleted just before its render read never crashes map.

    The render probes each folder's index and then reads it, so an
    index vanishing inside that window (a concurrent delete) must
    render the folder as unindexed while the rest of the tree still
    shows.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design'], 'doomed': ['gone']})
    doomed_index = tmp_path / 'doomed' / '_index.md'
    real = Wiki._read_text

    def racy(self: Wiki, path: pathlib.Path) -> str:
        """Delete the doomed index just as its render read begins."""
        if (path == doomed_index) and doomed_index.exists():
            doomed_index.unlink()
        return real(self, path)

    # the mid-render deletion is handled, not crashed on, and the
    # vanished folder renders unindexed while the survivors still show
    monkeypatch.setattr(Wiki, '_read_text', racy)
    output = wiki.map()
    assert re.search(r'design \(\d+\)', output)
    assert 'gone' not in output


def test_map_survives_folder_deleted_mid_probe(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A folder deleted as map probes its delimiter never crashes map.

    Before descending into a child folder, map checks its index for the
    ``***`` delimiter, listing the folder for the children a gap would
    cost; a folder vanishing just as that listing begins (a concurrent
    delete) has no gap to report, and its row maps without children.
    """
    wiki = _make_wiki(tmp_path, folders={'doomed': ['gone'], 'notes': ['alpha']})
    doomed = tmp_path / 'doomed'
    real = Wiki._find_entries

    def racy(
        self: Wiki,
        folder: pathlib.Path,
    ) -> tuple[list[pathlib.Path], list[pathlib.Path]]:
        """Delete the doomed folder just as its listing begins."""
        if (folder == doomed) and doomed.exists():
            shutil.rmtree(doomed)
        return real(self, folder)

    # the mid-probe deletion is handled, not crashed on; words are off so
    # no counts walk lists the folder ahead of the probe
    monkeypatch.setattr(Wiki, '_find_entries', racy)
    notices = _capture_notices(wiki)
    output = wiki.map(words=False)
    err = '\n'.join(event.description for event in notices)
    assert not doomed.exists()
    assert 'doomed/: The doomed section.' in output
    assert 'gone' not in output
    assert 'delimiter' not in err


def test_map_recounts_same_mtime_rewrite(tmp_path: pathlib.Path) -> None:
    """A rewrite landing within the mtime granularity is still recounted.

    Freshness keys on size as well as mtime, so an edit that leaves the
    timestamp unchanged (a same-tick autosave, a coarse-granularity
    filesystem) cannot pin a stale count forever.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'design.md'
    before = page.stat()
    # rewrite the body, then put the original timestamp back
    page.write_text(
        page.read_text(encoding='utf-8') + '\nMany more words for the count.\n',
        encoding='utf-8',
    )
    os.utime(page, ns=(before.st_atime_ns, before.st_mtime_ns))

    # the render recounts the page rather than serving the cached total
    cache = tmp_path / '.wiki' / 'cache' / 'word_counts.json'
    counts = json.loads(cache.read_text(encoding='utf-8'))
    stale_words = counts['core/design.md']['words']
    match = re.search(r'design \((\d+)\)', wiki.map())
    assert match
    assert int(match.group(1)) > stale_words


# ------ rendering and labels


def test_quoted_category_labels_and_filters(tmp_path: pathlib.Path) -> None:
    """A quoted category still labels, filters, and resolves its folder.

    The category reader must strip YAML quotes: a quoted value would
    otherwise leak into the label, the filter, and the folder path.
    """
    wiki = Wiki(tmp_path)
    wiki.init(name='root')
    _make_category_folder(tmp_path, 'store', '"backend"', 'The store layer.')
    wiki.update()

    # the parent label carries the unquoted category prefix
    root_index = (tmp_path / '_index.md').read_text(encoding='utf-8')
    assert '[[store/_index|[backend] store/]]' in root_index

    # the category filter matches, and the folder resolves (never unindexed)
    filtered = wiki.map(category=['backend'])
    assert 'store/' in filtered
    assert '(unindexed)' not in wiki.map()


def test_map_output(tmp_path: pathlib.Path) -> None:
    """Map renders an indented tree with category prefixes, words, and filters."""
    # build a category-ordered wiki with a categorized folder, an
    # uncategorized folder, a page, and a non-markdown file
    wiki = SampleCategorizedWiki(tmp_path)
    wiki.init(name='root')
    _make_category_folder(tmp_path, 'cache', 'node', 'The cache layer.')
    _make_category_folder(tmp_path, 'notes', '', 'Free-form notes.')
    (tmp_path / 'cache' / 'design.md').write_text(
        '# design\n\nseveral words of body content here now.\n',
        encoding='utf-8',
    )
    (tmp_path / 'cache' / 'data.csv').write_text('a,b,c\n', encoding='utf-8')
    wiki.update()

    # category prefix and indented children
    output = wiki.map()
    assert '[node] cache/' in output
    assert 'notes/' in output
    assert '  design' in output
    assert '  data.csv' in output

    # depth=0 limits to top-level entries
    assert 'design' not in wiki.map(depth=0)

    # category filter applies at all depths: -c=node surfaces node
    # entries; -c='' surfaces uncategorized entries even nested under a
    # categorized folder (which appears as the path to them)
    node_only = wiki.map(category=['node'])
    assert '[node] cache/' in node_only
    assert 'notes/' not in node_only
    uncategorized_only = wiki.map(category=[])
    assert 'notes/' in uncategorized_only
    assert '  design' in uncategorized_only

    # markdown filter: True keeps .md pages, False keeps other files
    assert 'design' in wiki.map(markdown=True)
    assert 'data.csv' not in wiki.map(markdown=True)
    assert 'data.csv' in wiki.map(markdown=False)
    assert 'design' not in wiki.map(markdown=False)

    # words=False drops the (count) annotations
    assert '(' not in wiki.map(words=False)

    # desc_limit truncates long descriptions
    assert 'The cache layer.' not in wiki.map(desc_limit=4)


def test_map_folds_multiline_desc(tmp_path: pathlib.Path) -> None:
    """Map shows the full desc with newlines folded to spaces."""
    # author a block-scalar desc whose breaks land in the index row
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    (tmp_path / 'core' / 'layers.md').write_text(
        '---\nname: layers\ndesc: |\n  Layered architecture with strict\n'
        '  dependency direction.\n---\n\n# layers\n\nText.\n',
        encoding='utf-8',
    )
    wiki.update()

    # the whole desc renders on the map line, folded to one line
    output = wiki.map()
    assert 'Layered architecture with strict dependency direction.' in output


def test_map_unindexed(tmp_path: pathlib.Path) -> None:
    """Map marks un-indexed folders instead of crashing."""
    # build a populated wiki with one folder and page
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    # a folder created after update has no _index.md
    (tmp_path / 'bare').mkdir()
    # top-level target with no index -> single (unindexed) line, no crash
    assert wiki.map(name='bare') == 'bare/ (unindexed)'
    # a link to a folder is no index file either
    (tmp_path / 'bare' / '_index.md').symlink_to('../core', target_is_directory=True)
    assert wiki.map(name='bare') == 'bare/ (unindexed)'
    # a linked child whose index is deleted is marked in-tree; the rest still renders
    (tmp_path / 'core' / '_index.md').unlink()
    output = wiki.map()
    assert 'core/ (unindexed)' in output


def test_map_word_counts(tmp_path: pathlib.Path) -> None:
    """Folders render ``(page/tree)``; pages render a single ``(page)``.

    The tree total includes the folder's own index prose, so a leaf folder
    shows equal halves -- ``(N/N)`` -- rather than ``(N/0)``, and a
    parent's tree total exceeds its own page count once a child is added.
    """
    wiki = Wiki(tmp_path)
    wiki.init(name='root')
    # leaf folder: five words of index prose, no pages or subfolders
    leaf = tmp_path / 'leaf'
    leaf.mkdir()
    (leaf / '_index.md').write_text(
        '---\nname: leaf\ndesc: A leaf.\n---\n\n# leaf\n\n***\n\n'
        'one two three four five\n',
        encoding='utf-8',
    )
    # parent folder with a child page so its subtree exceeds its own prose
    parent = tmp_path / 'parent'
    parent.mkdir()
    (parent / '_index.md').write_text(
        '---\nname: parent\ndesc: A parent.\n---\n\n# parent\n\n***\n\nalpha beta\n',
        encoding='utf-8',
    )
    (parent / 'child.md').write_text(
        '---\nname: child\ndesc: A child.\n---\n\n# child\n\nsome words here\n',
        encoding='utf-8',
    )
    wiki.update()
    output = wiki.map()

    # leaf: tree includes its own index prose -- a childless folder shows equal
    # halves (page == tree), not (N/0)
    leaf_match = re.search(r'leaf/ \((\d+)/(\d+)\)', output)
    assert leaf_match is not None
    assert leaf_match.group(1) == leaf_match.group(2)
    assert int(leaf_match.group(1)) > 0
    # parent: a folder always shows the ratio, and the tree exceeds its own page
    match = re.search(r'parent/ \((\d+)/(\d+)\)', output)
    assert match is not None
    page_count, tree_count = int(match.group(1)), int(match.group(2))
    assert tree_count > page_count
    # page: a single count, no ratio slash
    assert re.search(r'child \(\d+\)', output)


def test_map_handles_dotted_markdown_stem(tmp_path: pathlib.Path) -> None:
    """A dotted markdown stem (``my.notes.md``) counts words and filters as md.

    Resolving such a page by a name test (``'.' in name``) would read its
    word count from a missing file (0) and invert the ``--markdown`` filter;
    the map must probe the actual ``<name>.md`` file.
    """
    wiki = Wiki(tmp_path)
    wiki.init(name='root')
    (tmp_path / 'my.notes.md').write_text(
        '---\nname: notes\ndesc: d\n---\n\n# Notes\n\nalpha beta gamma\n',
        encoding='utf-8',
    )
    wiki.update()
    # word count covers the body incl. the H1 (5), not 0 from a mis-resolved path
    assert re.search(r'my\.notes \(5\)', wiki.map())
    # classified as markdown: shown with --markdown, hidden without
    assert 'my.notes' in wiki.map(markdown=True)
    assert 'my.notes' not in wiki.map(markdown=False)


def test_map_presentation_configurable(tmp_path: pathlib.Path) -> None:
    """settings.json ``map.*`` knobs set the indent, ellipsis, and desc limit."""
    config = tmp_path / '.wiki'
    config.mkdir()
    (config / 'settings.json').write_text(
        json.dumps({'map': {'indent': '. ', 'ellipsis': '###', 'desc_limit': 15}}),
        encoding='utf-8',
    )
    # a page with a long desc so the desc limit truncates it
    _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        '---\nname: core/design\ndesc: A long design note about the subsystem.\n---'
        '\n\n# core/design\n\nBody.\n',
        encoding='utf-8',
    )
    Wiki(tmp_path).update()
    out = Wiki(tmp_path).map()
    # map.indent: the nested page entry uses the custom indent unit
    assert any(line.startswith('. ') for line in out.splitlines())
    # map.desc_limit: the settings value bounds each desc;
    # map.ellipsis: a truncated desc ends with the custom marker
    assert 'A long design note about the subsystem.' not in out
    assert '###' in out
    # an explicit limit beats the settings value, and -1 disables truncation
    wide = Wiki(tmp_path).map(desc_limit=100)
    assert 'A long design note about the subsystem.' in wide
    unlimited = Wiki(tmp_path).map(desc_limit=-1)
    assert 'A long design note about the subsystem.' in unlimited


@pytest.mark.parametrize(
    argnames=('content', 'match'),
    argvalues=[
        ('{"map": [1]}', r'map block must be a JSON object'),
        ('{"map": {"desc_limit": "10"}}', r'desc_limit must be an int'),
        ('{"map": {"indent": 2}}', r'indent must be a string'),
        ('{"map": {"ellipsis": 5}}', r'ellipsis must be a string'),
    ],
    ids=[
        'non-object-map',
        'non-int-desc-limit',
        'non-string-indent',
        'non-string-ellipsis',
    ],
)
def test_map_rejects_malformed_settings(
    tmp_path: pathlib.Path,
    content: str,
    match: str,
) -> None:
    """Malformed ``map.*`` settings fail loudly, naming the file and key.

    ``settings.json`` is user-editable input: a wrong-typed presentation
    knob raises ``ValueError`` naming the file rather than leaking a raw
    exception from deep inside the map render.
    """
    # build a valid wiki, then corrupt its settings.json
    _make_wiki(tmp_path, folders={'core': ['design']})
    settings = tmp_path / '.wiki' / 'settings.json'
    settings.write_text(content, encoding='utf-8')

    # a fresh instance fails loudly, naming the settings file
    with pytest.raises(ValueError, match=match) as excinfo:
        Wiki(tmp_path).map()
    assert 'settings.json' in str(excinfo.value)


def test_map_names_undecodable_index(tmp_path: pathlib.Path) -> None:
    """An undecodable ``_index.md`` fails map with an error naming the file.

    A bare decode error carries only a byte offset -- unactionable on a
    tree of thousands of files -- so the render walk and the category
    prune must both name the offending index.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    index = tmp_path / 'core' / '_index.md'
    index.write_bytes(b'\xff\xfe not utf-8')

    # both the render walk and the category prune name the file
    with pytest.raises(UnicodeDecodeError, match=r'core/_index\.md'):
        wiki.map(words=False)
    with pytest.raises(UnicodeDecodeError, match=r'core/_index\.md'):
        wiki.map(category=['x'], words=False)


def test_map_refuses_a_linked_index(tmp_path: pathlib.Path) -> None:
    """Refuse a linked index before decoding it, even without the counts walk."""
    root = tmp_path / 'wiki'
    wiki = _make_wiki(root, folders={'core': ['design']})
    index = root / 'core' / '_index.md'
    index.unlink()
    (tmp_path / 'outside.md').write_bytes(b'\xff')
    index.symlink_to('../../outside.md')

    for name, words, category in (
        (None, True, None),
        (None, False, None),
        (None, False, ['x']),
        ('core', False, None),
    ):
        with pytest.raises(
            ValueError, match=r'Cannot read core/_index\.md \(a symlink\)'
        ):
            wiki.map(name, words=words, category=category)


@pytest.mark.parametrize('cached', [True, False], ids=['warm', 'cold'])
def test_map_refuses_a_linked_index_outside_the_render(
    tmp_path: pathlib.Path,
    cached: bool,
) -> None:
    """The counts walk refuses a linked index even when its count is fresh."""
    root = tmp_path / 'wiki'
    wiki = _make_wiki(root, folders={'core': ['design'], 'notes': ['draft']})
    index = root / 'core' / '_index.md'
    # keep the exact file whose size and mtime the cache holds
    index.rename(tmp_path / 'outside.md')
    index.symlink_to('../../outside.md')

    if not cached:
        (root / '.wiki/cache/word_counts.json').unlink()
    for name, depth in ((None, 0), ('notes', None)):
        with pytest.raises(
            ValueError, match=r'Cannot read core/_index\.md \(a symlink\)'
        ):
            wiki.map(name, depth=depth)


def test_map_descs_unbounded_by_default(tmp_path: pathlib.Path) -> None:
    """Descs reproduce whole unless a limit opts into truncation.

    Every map row naming a page reproduces its desc; with no
    ``map.desc_limit`` and no ``--desc-limit``, the dump stays faithful,
    and bounding the output is an explicit choice.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    long_desc = ('All about the widget design and its many moving parts. ' * 4).strip()
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        f'---\nname: design\ndesc: {long_desc}\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )
    wiki.update()

    # the default map reproduces the full desc, no cut marker
    unbounded = Wiki(tmp_path).map()
    assert long_desc in unbounded
    assert '...' not in unbounded
    # an explicit limit bounds each desc, marking the cut
    bounded = Wiki(tmp_path).map(desc_limit=200)
    assert long_desc not in bounded
    assert '...' in bounded


def test_markerless_index_warns_in_map_and_flags_in_lint(
    tmp_path: pathlib.Path,
) -> None:
    """A root index that lost its ``***`` is named by map (warn) and lint.

    Without the delimiter the demoted link rows await ``wiki update``'s
    reclaim; until it runs, map must warn rather than read the populated wiki
    as empty, and lint must name the missing marker so the cause is obvious.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    # drop the root *** delimiter while pages remain on disk
    root_index = tmp_path / '_index.md'
    text = root_index.read_text(encoding='utf-8')
    text = '\n'.join(line for line in text.split('\n') if line.rstrip() != '***')
    root_index.write_text(text, encoding='utf-8')

    # map warns about the missing delimiter instead of returning an empty tree
    notices = _capture_notices(wiki)
    wiki.map()
    err = '\n'.join(event.description for event in notices)
    assert 'missing its *** delimiter' in err

    # lint names the missing marker specifically
    assert any('Index missing *** delimiter' in issue for issue in wiki.lint())


def test_markerless_child_index_warns_when_mapping_from_root(
    tmp_path: pathlib.Path,
) -> None:
    """A damaged child index is named by a root-scoped map, not only a scoped one.

    map warns about a markerless index so a damaged tree is not read silently
    from the reclaim; the warning must cover child indexes the recursion
    parses, not just the scope root the user happened to name.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    # drop the CHILD index's *** delimiter (its pages remain on disk)
    child_index = tmp_path / 'core' / '_index.md'
    text = child_index.read_text(encoding='utf-8')
    text = '\n'.join(line for line in text.split('\n') if line.rstrip() != '***')
    child_index.write_text(text, encoding='utf-8')

    # a root-scoped map warns about the damaged child, naming it
    notices = _capture_notices(wiki)
    wiki.map()
    err = '\n'.join(event.description for event in notices)
    assert 'core/_index.md is missing its *** delimiter' in err


def test_map_survives_binary_attachment(tmp_path: pathlib.Path) -> None:
    """One binary attachment neither crashes map nor reads anonymously.

    Non-markdown files are first-class wiki entries; a word-count pass that
    read every entry as UTF-8 would let a single indexed image fail ``map``
    wiki-wide with an error naming no path.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    binary = tmp_path / 'core' / 'diagram.png'
    binary.write_bytes(b'\x89PNG\r\n\x1a\n\xff\xfe\x00\x01')
    wiki.update()

    # the whole tree still maps, with the attachment listed
    output = wiki.map()
    assert 'diagram.png' in output
    assert 'design' in output

    # reading the binary itself names the file, not a bare decode error
    with pytest.raises(UnicodeDecodeError, match=r'diagram\.png'):
        wiki.read('core/diagram.png')


# ------ category filters


@pytest.mark.parametrize(
    argnames='category',
    argvalues=['to-do', 'v1.2', 'my cat'],
    ids=['dashed', 'dotted', 'spaced'],
)
def test_non_word_category_labels_filters_and_resolves(
    tmp_path: pathlib.Path,
    category: str,
) -> None:
    """A category with punctuation still labels, filters, and resolves.

    Were ``_parse_category`` to match word characters only, a dashed/dotted/
    spaced category would make the whole bracketed label read as the entry
    name, silently corrupting the map, its counts, and both filters.
    """
    wiki = Wiki(tmp_path)
    wiki.init(name='root')
    _make_category_folder(tmp_path, 'db', category, 'The db section.')
    (tmp_path / 'db' / 'notes.md').write_text(
        '---\nname: notes\ndesc: Db pages.\n---\n\n# notes\n\nBody words here.\n',
        encoding='utf-8',
    )
    (tmp_path / 'alpha.md').write_text(
        f'---\nname: alpha\ndesc: A page.\ncategory: {category}\n---\n\n'
        '# alpha\n\nBody.\n',
        encoding='utf-8',
    )
    wiki.update()

    # the folder resolves (never unindexed) and its subtree stays visible
    output = wiki.map()
    assert f'[{category}] db/' in output
    assert '(unindexed)' not in output
    assert 'notes' in output
    # the page reads its real word count, not 0 from a mis-resolved path
    count = re.search(rf'\[{re.escape(category)}\] alpha \((\d+)\)', output)
    assert count is not None
    assert count.group(1) != '0'
    # the category filter matches, and the markdown filter is not inverted
    filtered = wiki.map(category=[category])
    assert 'alpha' in filtered
    assert 'db/' in filtered
    assert 'alpha' in wiki.map(markdown=True)


def test_map_category_shows_matches_beyond_depth(tmp_path: pathlib.Path) -> None:
    """A folder whose only category matches lie below ``--depth`` shows.

    The category prune drops a folder whose rendered children are empty,
    but a depth cutoff empties them for depth reasons, not content -- the
    subtree must be probed so ``--category X --depth 0`` never reports a
    populated wiki as empty.
    """
    wiki = _make_wiki(tmp_path)
    for folder_name, category in [('outer', 'keep'), ('plain', '')]:
        folder = tmp_path / folder_name
        folder.mkdir()
        frontmatter = '---\nname: inner\ndesc: Inner.\n'
        if category:
            frontmatter += f'category: {category}\n'
        (folder / 'inner.md').write_text(
            frontmatter + '---\n\n# inner\n\nBody.\n',
            encoding='utf-8',
        )
    wiki.update()

    # unlimited depth shows the folder and its matching page
    full = wiki.map(category=['keep'])
    assert 'outer/' in full
    assert 'inner' in full
    # a depth cutoff still shows the folder (its match lies beyond it) ...
    shallow = wiki.map(category=['keep'], depth=0)
    assert 'outer/' in shallow
    assert 'inner' not in shallow
    # ... while a folder with no matching descendants stays pruned
    assert 'plain/' not in shallow


# ------ broken links


def test_map_rejects_folder_labels_on_page_and_parent(tmp_path: pathlib.Path) -> None:
    """A trailing slash cannot send either map pass back up the tree."""
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    index = tmp_path / 'core' / '_index.md'
    text = index.read_text(encoding='utf-8')
    text = text.replace(
        '[[core/design|design]]',
        '[[core/design|page/]]: Same folder.\n\n'
        '[[_index|up/]]: Parent folder.\n\n'
        '[[core/design|design]]',
    )
    index.write_text(text, encoding='utf-8')

    # the ordinary parent link stays hidden and the page still renders
    output = wiki.map(category=[], words=False, desc=False)
    assert output.splitlines() == [
        'core/',
        '  page/ (broken)',
        '  up/ (broken)',
        '  design',
    ]


def test_map_follows_listed_folder_spelling(tmp_path: pathlib.Path) -> None:
    """An NFC-equivalent symlink cannot redirect either map pass."""
    nfc = 'café'
    nfd = unicodedata.normalize('NFD', nfc)
    root = tmp_path / 'wiki'
    wiki = _make_wiki(root, folders={nfd: ['inside']})
    alias = root / nfc
    if alias.exists():
        pytest.skip('filesystem treats NFC and NFD spellings as the same entry')
    # the index names the composed spelling, but only the decomposed
    # spelling is a listed child
    (root / '_index.md').write_text(
        f'# root\n\n[[{nfc}/_index|[section] cafe/]]: A section.\n\n***\n',
        encoding='utf-8',
    )
    outside = tmp_path / 'outside'
    outside.mkdir()
    (outside / '_index.md').write_text(
        f'# Other\n\n[[{nfc}/other|[other] redirected]]: Other.\n\n***\n',
        encoding='utf-8',
    )
    (outside / 'other.md').write_text('# Other\n', encoding='utf-8')
    alias.symlink_to(outside, target_is_directory=True)

    output = wiki.map(words=False)
    assert 'inside' in output
    assert 'redirected' not in output
    # only the real child has an uncategorized page beyond the cutoff
    assert 'cafe/' in wiki.map(category=[], depth=0, words=False)

    # when both spellings are listed directories, the exact target wins
    alias.unlink()
    outside.rename(alias)
    output = wiki.map(words=False)
    assert 'redirected' in output
    assert 'inside' not in output


def test_map_marks_copied_subtree_links_broken(tmp_path: pathlib.Path) -> None:
    """Map resolves entries by target, annotating broken rows.

    A dangling row -- hand-carried, or resurrected by a merge before the
    next update prunes it -- renders as broken beside its healthy
    same-labeled sibling. Resolving entries by display label would
    render the broken row as that sibling, with no brokenness hint.
    """
    wiki = _make_wiki(tmp_path, folders={'src': ['doc']})
    # plant a same-labeled row whose target does not exist (the shape a
    # subtree copy or a union merge leaves until the next update)
    index = tmp_path / 'src' / '_index.md'
    text = index.read_text(encoding='utf-8')
    text = text.replace(
        '[[src/doc|doc]]',
        '[[dup/doc|doc]]: Gone.\n\n[[src/doc|doc]]',
        1,
    )
    index.write_text(text, encoding='utf-8')

    # the healthy entry renders with a real count; the broken row is
    # annotated instead of impersonating its sibling
    output = wiki.map()
    assert len(re.findall(r'^\s*doc \(\d', output, re.M)) == 1
    assert len(re.findall(r'^\s*doc \(broken\)', output, re.M)) == 1


def test_map_marks_case_renamed_target_broken(tmp_path: pathlib.Path) -> None:
    """A case-only rename breaks the old row everywhere, map included.

    Update and lint match links by exact string identity, so after
    ``store.md`` becomes ``Store.md`` the stale ``[[store|store]]``
    row is broken; map must agree rather than pass the stale target
    through a case-insensitive filesystem probe and render it live.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['store']})
    core = tmp_path / 'core'
    (core / 'store.md').rename(core / 'Store.md')

    # the stale row renders broken until update prunes it and links the
    # renamed page
    output = wiki.map()
    assert re.search(r'^\s*store \(broken\)', output, re.M)
    wiki.update()
    output = wiki.map()
    assert re.search(r'^\s*Store \(\d', output, re.M)
    assert not re.search(r'^\s*store \(', output, re.M)


def test_map_drops_excluded_entries(tmp_path: pathlib.Path) -> None:
    """Excluded entries leave the map render and its word counts.

    Map renders from index links, so a stale row into a freshly
    excluded folder shows the existing broken marker (never recursed);
    update prunes the row, and the walk-driven counts cache sheds
    the excluded entries on its own.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design'], 'vendor': ['lib']})
    assert 'vendor/' in wiki.map()
    _set_exclude_patterns(tmp_path, ['vendor'])
    wiki = Wiki(tmp_path)

    # the stale row shows the existing broken marker, never recursed
    rendered = wiki.map()
    assert 'vendor/ (broken)' in rendered
    assert 'lib' not in rendered
    # update prunes the row; the sibling and its counts stay
    wiki.update()
    rendered = wiki.map()
    assert 'vendor' not in rendered
    assert re.search(r'^\s*design \(\d', rendered, re.M)
    # the counts cache drops the excluded entries with the walk
    counts = json.loads(
        (tmp_path / '.wiki' / 'cache' / 'word_counts.json').read_text(encoding='utf-8')
    )
    assert not any(key.startswith('vendor/') for key in counts)
