"""Behavioral tests for ``Wiki.read``.

The resolution ladder (folder index, file, ``.md`` extension),
slice units, the path-escape refusal shared by every name-taking
operation, and the unique-leaf suggestion.
"""

from __future__ import annotations

import pathlib

import pytest

from wiki.core.wiki import Wiki

from ._helpers import _make_wiki, _set_exclude_patterns

__all__ = [
    'test_read_resolution',
    'test_read_line_slicing',
    'test_read_lines_break_on_newline_alone',
    'test_operations_refuse_paths_outside_root',
    'test_read_checks_the_target_of_a_folders_index',
    'test_read_falls_back_to_the_page_beside_a_broken_index',
    'test_read_root_without_index_never_escapes',
    'test_read_slice_units',
    'test_read_suggests_unique_leaf_match',
    'test_read_suggestion_skips_excluded_leaf',
    'test_read_serves_excluded_page',
    'test_read_resolves_a_page_beside_a_broken_symlink',
]


@pytest.mark.parametrize(
    argnames=('name', 'path_suffix'),
    argvalues=[
        ('core', 'core/_index.md'),
        ('core/design', 'core/design.md'),
        ('core/design/', 'core/design.md'),
    ],
    ids=['folder', 'page', 'page-trailing-slash'],
)
def test_read_resolution(
    tmp_path: pathlib.Path,
    name: str,
    path_suffix: str,
) -> None:
    """Read resolves names to folder indexes and pages."""
    _make_wiki(tmp_path, folders={'core': ['design']})
    wiki = Wiki(tmp_path)
    content = wiki.read(name)
    expected = (tmp_path / path_suffix).read_text(encoding='utf-8')
    assert content == expected


def test_read_line_slicing(tmp_path: pathlib.Path) -> None:
    """Read with start/stop slices by lines (the default), preserving frontmatter."""
    # init a wiki and author a multi-line page, then update
    wiki = Wiki(tmp_path)
    wiki.init()
    (tmp_path / 'long.md').write_text(
        '---\nname: long\ndesc: A long page.\n---\n\n# long\n\n'
        'line one\nline two\nline three\nline four\n',
        encoding='utf-8',
    )
    wiki.update()

    # read with stop slices by line index (the default), keeping frontmatter
    content = wiki.read('long', stop=3)
    assert 'line one' in content
    assert 'line four' not in content
    assert 'name: long' in content


@pytest.mark.parametrize(
    argnames='char',
    argvalues=['\x0c', '\x0b', '\x1c', '\x85', '\u2028'],
    ids=['form-feed', 'vertical-tab', 'file-separator', 'next-line', 'line-separator'],
)
def test_read_lines_break_on_newline_alone(tmp_path: pathlib.Path, char: str) -> None:
    """A line slice counts lines as match does and returns them unchanged.

    A form feed, or any other character ``str.splitlines`` breaks on,
    sits inside its line: the slice neither splits the line there nor
    replaces the character, so the line after it keeps the index that
    match's line numbers give it.
    """
    wiki = Wiki(tmp_path)
    wiki.init()
    marked = f'be{char}ta'
    (tmp_path / 'p.md').write_text(
        f'---\nname: p\ndesc: A page.\n---\n\n# p\n\nalpha\n{marked}\ngamma\n',
        encoding='utf-8',
    )
    frontmatter = '---\nname: p\ndesc: A page.\n---'
    # the slice's index 0 is the first body line, the H1
    first = next(lineno for path, lineno, _ in wiki.match('^# p$') if path == 'p.md')
    for pattern, line in (('^be', marked), ('^gamma$', 'gamma')):
        lineno = next(
            lineno for path, lineno, _ in wiki.match(pattern) if path == 'p.md'
        )
        index = lineno - first
        content = wiki.read('p', start=index, stop=index + 1)
        assert content == f'{frontmatter}\n\n{line}\n'


@pytest.mark.parametrize(
    argnames=('operation', 'name'),
    argvalues=[
        ('read', '../outside/secret'),
        ('read', '{outside}/secret.md'),
        ('match', '..'),
        ('map', '../outside'),
        ('update', '..'),
        ('lint', '../outside'),
    ],
    ids=[
        'read-relative',
        'read-absolute',
        'match-parent',
        'map-sibling',
        'update-parent',
        'lint-sibling',
    ],
)
def test_operations_refuse_paths_outside_root(
    tmp_path: pathlib.Path,
    operation: str,
    name: str,
) -> None:
    """Name-taking operations refuse to resolve targets outside the wiki root.

    Wiki names are agent-supplied input: a relative or absolute name whose
    target escapes the root must be rejected -- never read, searched, mapped,
    or rewritten -- even when the target exists.
    """
    # build a wiki beside a sibling file it must never reach
    root = tmp_path / 'wiki'
    wiki = _make_wiki(root)
    outside = tmp_path / 'outside'
    outside.mkdir()
    secret = outside / 'secret.md'
    secret.write_text('Secret content.\n', encoding='utf-8')

    # bind the escaping name to the operation under test
    name = name.format(outside=outside)
    calls = {
        'read': lambda: wiki.read(name),
        'match': lambda: wiki.match('Secret', name=name),
        'map': lambda: wiki.map(name),
        'update': lambda: wiki.update(name),
        'lint': lambda: wiki.lint(name),
    }

    # the escaping name is refused ...
    with pytest.raises(ValueError, match='outside wiki root'):
        calls[operation]()
    # ... and the outside file is untouched
    assert secret.read_text(encoding='utf-8') == 'Secret content.\n'


def test_read_checks_the_target_of_a_folders_index(tmp_path: pathlib.Path) -> None:
    """A folder's index may link to a page inside the wiki but never outside it."""
    root = tmp_path / 'wiki'
    wiki = _make_wiki(root, folders={'core': ['design']})
    index = root / 'core' / '_index.md'
    index.unlink()
    (tmp_path / 'outside.md').write_text('Outside.\n', encoding='utf-8')
    index.symlink_to('../../outside.md')
    for name in ('core', 'core/_index.md'):
        with pytest.raises(ValueError, match='outside wiki root'):
            wiki.read(name)

    # the same read follows a link to a page inside the wiki
    index.unlink()
    index.symlink_to('design.md')
    assert wiki.read('core') == wiki.read('core/design')


def test_read_falls_back_to_the_page_beside_a_broken_index(
    tmp_path: pathlib.Path,
) -> None:
    """A link through a missing directory reaches no index, even before ``..``."""
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    (tmp_path / 'core.md').write_text('Requested page.\n', encoding='utf-8')
    index = tmp_path / 'core' / '_index.md'
    index.unlink()
    index.symlink_to('missing/../design.md')
    assert wiki.read('core') == 'Requested page.\n'
    # a miss walks the tree for suggestions and reports the broken index
    for name in ('core/_index', 'core/_index.md'):
        with pytest.raises(ValueError, match=r'core/_index\.md \(a broken link\)'):
            wiki.read(name)

    (index.parent / 'missing').mkdir()
    for name in ('core', 'core/_index', 'core/_index.md'):
        assert wiki.read(name) == wiki.read('core/design')


def test_read_root_without_index_never_escapes(tmp_path: pathlib.Path) -> None:
    """``read('.')`` on a root missing its index fails; it never reads a sibling.

    The ``.md``-append fallback on the root itself would name
    ``<root parent>/<root name>.md`` -- outside the wiki -- so the missing
    root index must read as not-found even when that sibling exists.
    """
    root = tmp_path / 'wiki'
    root.mkdir()
    (tmp_path / 'wiki.md').write_text('OUTSIDE SECRET\n', encoding='utf-8')
    with pytest.raises(FileNotFoundError, match='not found'):
        Wiki(root).read('.')


def test_read_slice_units(tmp_path: pathlib.Path) -> None:
    """``read`` slices by words/lines/chars; words keep original spacing.

    Only the frontmatter is special: the H1 leads the body, so it occupies the
    first word/line/char positions and is sliced alongside the prose. An
    unknown unit is rejected loudly rather than returning unsliced content.
    """
    wiki = Wiki(tmp_path)
    body = 'Alpha   beta gamma\ndelta epsilon.'
    (tmp_path / 'p.md').write_text(
        f'---\nname: P\ndesc: A page.\n---\n\n# P\n\n{body}\n',
        encoding='utf-8',
    )
    # the H1 leads the body: words 2:4 reach the prose, keeping original spacing
    assert 'Alpha   beta' in wiki.read('p', start=2, stop=4, on='words')
    # the first body line is the H1 heading, not the prose
    out = wiki.read('p', start=0, stop=1, on='lines')
    assert '# P' in out
    assert 'Alpha' not in out
    # chars slice by character, reaching the prose past the leading H1
    sliced = wiki.read('p', start=5, stop=10, on='chars')
    assert sliced.strip().endswith('Alpha')
    # an unknown unit is rejected loudly
    with pytest.raises(ValueError, match="must be 'lines', 'words', or 'chars'"):
        wiki.read('p', start=0, stop=1, on='paragraphs')


def test_read_suggests_unique_leaf_match(tmp_path: pathlib.Path) -> None:
    """A failed read of a bare leaf suggests the unique nested page's read key."""
    _make_wiki(tmp_path, folders={'team/eng': ['oncall']})
    wiki = Wiki(tmp_path)
    # the bare leaf misses, but the error names the path-joined key that resolves
    with pytest.raises(FileNotFoundError, match=r'did you mean team/eng/oncall'):
        wiki.read('oncall')


def test_read_suggestion_skips_excluded_leaf(tmp_path: pathlib.Path) -> None:
    """The unique-leaf suggestion never names an excluded page.

    The suggestion walks the same tree update indexes, so an excluded
    page with a colliding leaf neither hijacks the hint nor makes the
    indexed match ambiguous.
    """
    _make_wiki(tmp_path, folders={'team/eng': ['oncall']})
    # an excluded page with the same leaf would make the match ambiguous
    vendor = tmp_path / 'vendor'
    vendor.mkdir()
    (vendor / 'oncall.md').write_text(
        '---\nname: oncall\ndesc: A page.\n---\n\n# oncall\n\nBody.\n',
        encoding='utf-8',
    )
    _set_exclude_patterns(tmp_path, ['vendor'])

    # the indexed page stays the unique match, so the hint still names it
    with pytest.raises(FileNotFoundError, match=r'did you mean team/eng/oncall'):
        Wiki(tmp_path).read('oncall')


def test_read_serves_excluded_page(tmp_path: pathlib.Path) -> None:
    """``read`` serves excluded content -- exclusion is not access control.

    Excluded paths are indexing policy, and ``read`` is how one inspects
    deliberately unindexed content, the same way dot-paths read today.
    """
    _make_wiki(tmp_path, folders={'core': ['design']})
    vendor = tmp_path / 'vendor'
    vendor.mkdir()
    lib = vendor / 'lib.md'
    lib.write_text(
        '---\nname: lib\ndesc: A vendored page.\n---\n\n# lib\n\nBody.\n',
        encoding='utf-8',
    )
    _set_exclude_patterns(tmp_path, ['vendor'])

    assert Wiki(tmp_path).read('vendor/lib') == lib.read_text(encoding='utf-8')


@pytest.mark.parametrize(
    argnames='target',
    argvalues=['missing-target', 'missing/../design.md', 'missing/..'],
)
def test_read_resolves_a_page_beside_a_broken_symlink(
    tmp_path: pathlib.Path,
    target: str,
) -> None:
    """A same-stem broken symlink never hijacks a page's read key.

    Path resolution follows the symlink to its missing target, so the
    ``.md`` fallback must probe the requested name as typed -- the page
    reads back even though its bare stem names a dangling link on disk.
    """
    _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'ghost.md'
    page.write_text(
        '---\nname: core/ghost\ndesc: A page.\n---\n\n# ghost\n\nBody.\n',
        encoding='utf-8',
    )
    (tmp_path / 'core' / 'ghost').symlink_to(tmp_path / 'core' / target)
    wiki = Wiki(tmp_path)
    assert wiki.read('core/ghost') == page.read_text(encoding='utf-8')
