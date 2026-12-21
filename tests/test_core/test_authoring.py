"""End-to-end authoring workflow for the ``Wiki`` class.

A single flagship test walks the real authoring path an agent follows --
``init`` a wiki, author a titled page inside a subfolder, ``update`` to
generate links and frontmatter, ``lint`` the authored subtree, ``read``
a word slice, and ``match`` a frontmatter field -- exercising the core
operations together rather than in isolation. The ``new`` generator's
authored-inputs contract lives beside it.

The ``Wiki`` class is exercised directly (not via subprocess) since the
authoring path lives in core.
"""

from __future__ import annotations

import json
import os
import pathlib
import re
from typing import Any

import pytest

from tests._helpers import _require_folding
from wiki.core.wiki import Wiki

from ._helpers import _make_wiki, _set_exclude_patterns

__all__ = [
    'test_authoring_workflow_init_update_lint_read_match',
    'test_fresh_wiki_lints_clean',
    'test_update_path_joins_title',
    'test_new_generates_a_converged_index',
    'test_new_counts_the_index_it_writes',
    'test_new_writes_multi_line_desc_as_block_scalar',
    'test_new_refuses_unauthored_inputs',
    'test_new_refuses_unreachable_targets',
    'test_new_requires_a_folder_before_dot_dot',
    'test_new_preflights_sweep_refusals_before_writing',
    'test_new_refuses_an_index_that_is_not_a_file_of_its_own_before_writing',
    'test_new_never_replaces_an_index_written_during_its_preflight',
    'test_new_takes_a_folder_index_above_the_parent_as_the_walk_does',
    'test_new_judges_a_mis_cased_target_in_its_on_disk_casing',
    'test_new_judges_a_target_typed_composed_in_its_on_disk_spelling',
]


# ------ flagship authoring workflow


def test_authoring_workflow_init_update_lint_read_match(
    tmp_path: pathlib.Path,
) -> None:
    """Init, author, update, lint, read --words, and match round-trip.

    Drives the whole authoring path an agent uses and checks the
    observable result of each stage: update reports the authored files,
    the authored subtree lints clean, a word slice preserves frontmatter
    while slicing the body, and a field match finds the authored desc.
    """
    root = tmp_path / 'wiki'
    wiki = Wiki(root)

    # init scaffolds the root index
    wiki.init(name='KnowledgeBase')
    assert (root / '_index.md').is_file()

    # author a titled page in a subfolder, then update the tree
    page = _author_page(
        root=root,
        folder='guides',
        stem='Onboarding',
        desc='How a new teammate gets started.',
        body='Welcome aboard. First clone the repo, then run bootstrap.',
    )
    updated = wiki.update()
    assert str(page.relative_to(root)) in updated

    # the authored subtree lints clean (desc and content are present)
    assert wiki.lint(name='guides') == []

    # read --words keeps frontmatter and slices the body by word index
    sliced = wiki.read('guides/Onboarding', start=0, stop=3, on='words')
    assert 'name:' in sliced
    assert 'Welcome' in sliced
    assert 'bootstrap' not in sliced

    # match a frontmatter field finds the authored description
    matches = wiki.match('teammate', field='desc')
    assert [relpath for relpath, _lineno, _line in matches] == ['guides/Onboarding.md']


# ------ fresh-wiki lint and update name behavior


def test_fresh_wiki_lints_clean(tmp_path: pathlib.Path) -> None:
    """A freshly initialized wiki produces no lint issues.

    ``init`` seeds the root with a placeholder ``desc: ...`` and no content;
    these are soft "not yet authored" states, so ``lint`` notes them on
    stderr rather than reporting them as issues.
    """
    root = tmp_path / 'wiki'
    wiki = Wiki(root)
    wiki.init(name='KnowledgeBase')
    assert wiki.lint() == []


def test_update_path_joins_title(tmp_path: pathlib.Path) -> None:
    """Update sets ``name``/H1 to the path-joined name by design.

    ``update`` rewrites the page ``name`` and H1 to the path-joined name
    (``guides/Onboarding``) so names stay consistent with the tree; a
    hand-edited heading on a title-less page is overwritten, and an
    authored ``title:`` frontmatter field is the sanctioned way to keep
    a display heading.
    """
    root = tmp_path / 'wiki'
    wiki = Wiki(root)
    wiki.init(name='KnowledgeBase')
    page = _author_page(
        root=root,
        folder='guides',
        stem='Onboarding',
        desc='How a new teammate gets started.',
        body='Welcome aboard. First clone the repo, then run bootstrap.',
    )
    wiki.update()
    text = page.read_text(encoding='utf-8')
    assert 'name: guides/Onboarding\n' in text
    assert '# guides/Onboarding\n' in text

    # an authored title: wins the H1 while name stays path-joined
    page.write_text(
        text.replace(
            'name: guides/Onboarding\n',
            'name: guides/Onboarding\ntitle: Onboarding Guide\n',
        ),
        encoding='utf-8',
    )
    wiki.update()
    titled = page.read_text(encoding='utf-8')
    assert 'name: guides/Onboarding\n' in titled
    assert '# Onboarding Guide\n' in titled


# ------ the new generator


def test_new_generates_a_converged_index(tmp_path: pathlib.Path) -> None:
    """``new`` writes a lint-complete index and wires the parent row.

    The adoption shape: a folder of raw script files gains its index
    with an authored desc and content, the folder's own rows and the
    parent's new row (desc propagated) land in the same pass, and the
    tree is converged -- no follow-up update, no placeholder for lint
    to nag about.
    """
    wiki = _make_wiki(tmp_path, folders={'tools': ['report']})
    # a folder of raw scripts, adopted with authored inputs
    backup = tmp_path / 'tools' / 'backup'
    backup.mkdir()
    (backup / 'main.py').write_text('print(0)\n', encoding='utf-8')
    created = wiki.new(
        'tools/backup',
        desc='The backup tool: nightly copies and the restore script.',
        content='Added in the first release; run `main.py` to start a copy.',
    )
    assert created == 'tools/backup/_index.md'

    # the index carries the authored desc (YAML-quoted for its ': ') and
    # content plus its own rows
    text = (backup / '_index.md').read_text(encoding='utf-8')
    assert "desc: 'The backup tool: nightly copies and the restore script.'" in text
    assert 'Added in the first release' in text
    assert '[[tools/backup/main.py|main.py]]' in text
    # the parent row landed with the desc propagated
    parent = (tmp_path / 'tools' / '_index.md').read_text(encoding='utf-8')
    assert '[[tools/backup/_index|backup/]]: The backup tool:' in parent
    # the tree is converged and clean: no issues, no notes for the new index
    assert wiki.update() == []
    fresh = Wiki(tmp_path)
    assert fresh.lint() == []

    # a second generation over the same index is refused, bytes untouched
    with pytest.raises(ValueError, match='Index already exists'):
        wiki.new('tools/backup', desc='Another.', content='More.')
    assert (backup / '_index.md').read_text(encoding='utf-8') == text


@pytest.mark.parametrize(
    argnames='made',
    argvalues=[True, False],
    ids=['folder-made', 'folder-that-stood'],
)
def test_new_counts_the_index_it_writes(tmp_path: pathlib.Path, made: bool) -> None:
    """``new`` leaves the word counts as a fresh count of the wiki gives them.

    The run's counts refresh covers the whole wiki, the index it wrote
    included, whether ``new`` made the index's folder or the folder
    stood, so a later count changes nothing.
    """
    wiki = _make_wiki(tmp_path, folders={'tools': ['report']})
    if not made:
        (tmp_path / 'tools' / 'backup').mkdir()
    wiki.new('tools/backup', desc='The backup tool.', content='Nightly copies.')

    # the cache counts the new index, and a fresh count agrees with it
    cache = tmp_path / '.wiki' / 'cache' / 'word_counts.json'
    counts = json.loads(cache.read_text(encoding='utf-8'))
    assert 'tools/backup/_index.md' in counts
    assert Wiki(tmp_path).update() == []
    assert json.loads(cache.read_text(encoding='utf-8')) == counts


def test_new_writes_multi_line_desc_as_block_scalar(
    tmp_path: pathlib.Path,
) -> None:
    """A multi-line desc lands as a block scalar and rides the parent row.

    The authored desc's line breaks are content: the index frontmatter
    carries them as a literal block scalar, the parent row carries the
    continuation line, and the tree still converges with a clean lint
    -- no malformed YAML for a later sweep to trip on.
    """
    wiki = _make_wiki(tmp_path, folders={'tools': ['report']})
    wiki.new(
        'tools/backup',
        desc='The backup tool.\nNightly copies and the restore script.',
        content='Added in the first release.',
    )
    # the index carries the desc as an indented literal block scalar
    backup = tmp_path / 'tools' / 'backup'
    text = (backup / '_index.md').read_text(encoding='utf-8')
    assert (
        'desc: |\n  The backup tool.\n  Nightly copies and the restore script.'
    ) in text
    # the parent row carries the continuation line, unindented
    parent = (tmp_path / 'tools' / '_index.md').read_text(encoding='utf-8')
    assert (
        '[[tools/backup/_index|backup/]]: The backup tool.\n'
        'Nightly copies and the restore script.'
    ) in parent
    # the tree is converged and clean
    assert wiki.update() == []
    fresh = Wiki(tmp_path)
    assert fresh.lint() == []


@pytest.mark.parametrize(
    argnames=('desc', 'content', 'match'),
    argvalues=[
        ('', 'Real content.', 'desc is required'),
        ('   ', 'Real content.', 'desc is required'),
        ('...', 'Real content.', 'desc is required'),
        ('A real desc.', '', 'Content is required'),
        ('A real desc.', '  \n ', 'Content is required'),
        ('A real desc.', '...', 'Content is required'),
    ],
    ids=[
        'empty-desc',
        'blank-desc',
        'placeholder-desc',
        'empty-content',
        'blank-content',
        'placeholder-content',
    ],
)
def test_new_refuses_unauthored_inputs(
    tmp_path: pathlib.Path,
    desc: str,
    content: str,
    match: str,
) -> None:
    """The generator refuses to emit without authored desc and content.

    Descriptions and content are judgment, never auto-stubbed: a blank
    or placeholder input is a loud refusal before any write, so a
    mechanical adoption can never ship the hidden hand-fill state.
    """
    wiki = _make_wiki(tmp_path, folders={'tools': ['report']})
    with pytest.raises(ValueError, match=match):
        wiki.new('tools/backup', desc=desc, content=content)
    assert not (tmp_path / 'tools' / 'backup').exists()


def test_new_refuses_unreachable_targets(tmp_path: pathlib.Path) -> None:
    """The generator refuses targets indexing cannot reach or already owns.

    An index written outside the root, at the root, under a missing or
    unindexed parent, through a symlinked segment (which every walk
    excludes, and which may point outside the root), into an excluded
    subtree, or against the naming policy would be junk no later walk
    sees or repairs -- each is refused naming its cause, with nothing
    written.
    """
    wiki = _make_wiki(tmp_path, folders={'tools': ['report']})
    cases = [
        ('../outside', 'outside wiki root'),
        ('.', 'root index'),
        ('missing/backup', 'Parent folder does not exist'),
        ('tools/bad#name', 'Invalid folder name'),
        ('tools', 'Index already exists'),
    ]
    for name, match in cases:
        with pytest.raises(ValueError, match=match):
            wiki.new(name, desc='A real desc.', content='Real content.')
    # an existing-but-unindexed parent is refused too: the wiring sweep
    # would mint its index as a placeholder, and the root chain would
    # never gain its row
    (tmp_path / 'rawparent').mkdir()
    with pytest.raises(ValueError, match='Parent folder is not indexed'):
        wiki.new('rawparent/child', desc='A real desc.', content='Real content.')
    assert not (tmp_path / 'rawparent' / '_index.md').exists()
    assert not (tmp_path / 'rawparent' / 'child').exists()
    # a symlinked segment is refused -- writing through it would land the
    # index outside the root, invisibly to every walk
    outside = tmp_path.parent / 'outside'
    outside.mkdir()
    (tmp_path / 'evil').symlink_to(outside)
    for name in ('evil', 'evil/sub'):
        with pytest.raises(ValueError, match='crosses a symlink'):
            wiki.new(name, desc='A real desc.', content='Real content.')
    assert list(outside.iterdir()) == []
    # an excluded target is refused naming the pattern
    _set_exclude_patterns(tmp_path, ['vendor'])
    with pytest.raises(ValueError, match=r"exclude\.patterns 'vendor'"):
        Wiki(tmp_path).new('vendor', desc='A real desc.', content='Real content.')
    assert not (tmp_path / 'vendor').exists()


def test_new_requires_a_folder_before_dot_dot(tmp_path: pathlib.Path) -> None:
    """A missing folder before ``..`` stops both creation and the parent sweep."""
    wiki = _make_wiki(tmp_path, folders={'notes': []})
    notes = tmp_path / 'notes'
    (notes / 'raw').mkdir()
    name = 'notes/missing/../new'
    with pytest.raises(ValueError, match='Parent folder does not exist'):
        wiki.new(name, desc='A real desc.', content='Real content.')
    assert not (notes / 'new').exists()
    assert not (notes / 'raw' / '_index.md').exists()

    # with the folder in place the same name reaches the new index
    (notes / 'missing').mkdir()
    created = wiki.new(name, desc='A real desc.', content='Real content.')
    assert created == 'notes/new/_index.md'
    assert (notes / 'raw' / '_index.md').is_file()


def test_new_preflights_sweep_refusals_before_writing(
    tmp_path: pathlib.Path,
) -> None:
    """The wiring sweep's refusals fire before the index is written.

    A refusal after the write would strand a half-adoption -- the index
    on disk, the parent row never wired -- whose retry dead-ends on the
    never-overwrites guard. The sweep's refusals are pre-flighted and
    marker-shaped authored input is refused at the boundary, so a
    refused adoption leaves nothing on disk.
    """
    wiki = _make_wiki(tmp_path, folders={'tools': ['report']})
    conflict = '\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> branch\n'
    # a conflicted sibling in the parent scope refuses with nothing created
    sibling = tmp_path / 'tools' / 'report.md'
    clean = sibling.read_text(encoding='utf-8')
    sibling.write_text(clean + conflict, encoding='utf-8')
    with pytest.raises(ValueError, match='Merge conflict markers'):
        wiki.new('tools/backup', desc='A real desc.', content='Real content.')
    assert not (tmp_path / 'tools' / 'backup').exists()
    # marker-shaped authored content is refused at the boundary too
    sibling.write_text(clean, encoding='utf-8')
    with pytest.raises(ValueError, match='Merge conflict markers'):
        wiki.new('tools/backup', desc='A real desc.', content=conflict.strip())
    assert not (tmp_path / 'tools' / 'backup').exists()
    # a nested declared wiki in the parent scope refuses pre-write alike
    guest = tmp_path / 'tools' / 'guest'
    (guest / '.wiki').mkdir(parents=True)
    (guest / '.wiki' / 'settings.json').write_text('{}\n', encoding='utf-8')
    with pytest.raises(ValueError, match='encloses the wiki at'):
        wiki.new('tools/backup', desc='A real desc.', content='Real content.')
    assert not (tmp_path / 'tools' / 'backup').exists()


@pytest.mark.parametrize(
    argnames=('index', 'made', 'reason'),
    argvalues=[
        ('_index.md', 'fifo', 'not a regular file'),
        ('tools/_index.md', 'fifo', 'not a regular file'),
        ('other/_index.md', 'fifo', 'not a regular file'),
        ('_index.md', 'gone.md', 'a broken link'),
        ('tools/_index.md', 'gone.md', 'a broken link'),
        ('other/_index.md', 'gone.md', 'a broken link'),
        ('tools/sub/backup/_index.md', 'gone.md', 'a broken link'),
        ('tools/sub/backup/_index.md', '_index.md', 'a broken link'),
    ],
    ids=[
        'fifo-at-the-root',
        'fifo-above-the-parent',
        'fifo-beside-the-scope',
        'broken-link-at-the-root',
        'broken-link-above-the-parent',
        'broken-link-beside-the-scope',
        'broken-link-at-the-target',
        'looped-link-at-the-target',
    ],
)
def test_new_refuses_an_index_that_is_not_a_file_of_its_own_before_writing(
    tmp_path: pathlib.Path,
    index: str,
    made: str,
    reason: str,
) -> None:
    """An index the run would read that is no file of its own refuses ``new`` first.

    A FIFO would hold the run in its read until a writer came, and a
    symlink that reaches no file would be swept into a placeholder index;
    one from the root down to the target, or anywhere the refresh of the
    counts walks, is refused naming it before the index is written.
    """
    _make_wiki(
        tmp_path,
        folders={'tools': [], 'tools/sub': ['report'], 'other': ['note']},
    )
    (tmp_path / 'tools' / 'sub' / 'backup').mkdir()
    path = tmp_path / index
    path.unlink(missing_ok=True)
    # stand the index in as a FIFO or as a symlink to the target
    if made == 'fifo':
        os.mkfifo(path)
    else:
        path.symlink_to(made)
    before = {path: path.read_bytes() for path in tmp_path.rglob('*') if path.is_file()}

    # the refusal names the index, and nothing is written
    error = re.escape(f'Cannot read {index} ({reason}).')
    with pytest.raises(ValueError, match=error):
        Wiki(tmp_path).new('tools/sub/backup', desc='A real desc.', content='Body.')
    after = {path: path.read_bytes() for path in tmp_path.rglob('*') if path.is_file()}
    assert after == before


def test_new_never_replaces_an_index_written_during_its_preflight(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """An index another writer puts in place after the check is kept.

    A second run or an editor can write the index while the pre-flight
    walks the parent scope; the write refuses that taken name as the
    check does, rather than replace the index, and the sweep never runs.
    """
    wiki = _make_wiki(tmp_path, folders={'tools': ['report']})
    parent = (tmp_path / 'tools' / '_index.md').read_text(encoding='utf-8')
    index = tmp_path / 'tools' / 'backup' / '_index.md'
    refuse_conflicted = wiki._refuse_conflicted

    def written_meanwhile(baseline: Any) -> None:
        """Write the index as the pre-flight's last check runs."""
        if not index.parent.exists():
            index.parent.mkdir()
            index.write_text('another writer\n', encoding='utf-8')
        refuse_conflicted(baseline)

    monkeypatch.setattr(wiki, '_refuse_conflicted', written_meanwhile)
    with pytest.raises(
        ValueError, match=r'Index already exists: tools/backup/_index\.md'
    ):
        wiki.new('tools/backup', desc='A real desc.', content='Real content.')
    assert index.read_text(encoding='utf-8') == 'another writer\n'
    assert sorted(path.name for path in index.parent.iterdir()) == ['_index.md']
    assert (tmp_path / 'tools' / '_index.md').read_text(encoding='utf-8') == parent


def test_new_takes_a_folder_index_above_the_parent_as_the_walk_does(
    tmp_path: pathlib.Path,
) -> None:
    """An index above the parent that is a folder does not stop ``new``.

    Only an index that is neither a file nor a folder stops the walk, so
    ``new`` takes a folder there as every other command takes it.
    """
    _make_wiki(tmp_path, folders={'tools': [], 'tools/sub': ['report']})
    index = tmp_path / 'tools' / '_index.md'
    index.unlink()
    index.mkdir()
    Wiki(tmp_path).new('tools/sub/backup', desc='A real desc.', content='Body.')
    assert (tmp_path / 'tools' / 'sub' / 'backup' / '_index.md').is_file()


@pytest.mark.parametrize('name', ['notes/x', 'Notes/x'])
def test_new_judges_a_mis_cased_target_in_its_on_disk_casing(
    tmp_path: pathlib.Path,
    name: str,
) -> None:
    """A case-insensitive filesystem's mis-cased target is judged as on disk.

    ``notes`` reaches the on-disk ``Notes``, which an exclude pattern
    takes out; the spelling typed must not slip past that pattern into a
    pre-flight of the excluded folder, where a conflict marker would
    refuse in its place. Both spellings are refused as excluded, before
    any write, and a mis-cased indexed parent takes its on-disk casing.
    """
    # casing only diverges where the filesystem folds case
    _require_folding(tmp_path, 'CaseProbe', 'caseprobe')
    _make_wiki(tmp_path, folders={'Notes': ['alpha'], 'tools': []})
    alpha = tmp_path / 'Notes' / 'alpha.md'
    conflict = '\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> branch\n'
    alpha.write_text(alpha.read_text(encoding='utf-8') + conflict, encoding='utf-8')
    _set_exclude_patterns(tmp_path, ['Notes'])
    wiki = Wiki(tmp_path)
    with pytest.raises(ValueError, match=r"exclude\.patterns 'Notes'"):
        wiki.new(name, desc='A real desc.', content='Real content.')
    assert sorted(path.name for path in (tmp_path / 'Notes').iterdir()) == [
        '_index.md',
        'alpha.md',
    ]
    # a mis-cased indexed parent writes and names the index in its casing
    created = wiki.new('TOOLS/x', desc='A real desc.', content='Real content.')
    assert created == 'tools/x/_index.md'
    text = (tmp_path / 'tools' / 'x' / '_index.md').read_text(encoding='utf-8')
    assert 'name: tools/x\n' in text


def test_new_judges_a_target_typed_composed_in_its_on_disk_spelling(
    tmp_path: pathlib.Path,
) -> None:
    """A folder stored decomposed is reached as on disk from a composed, mis-cased name.

    APFS takes ``café`` typed composed and in lower case as the folder
    ``Café`` stored with a combining accent; the sweep must keep the
    folder's spelling, never rewrite its pages under the one typed.
    """
    stored = 'Cafe\u0301'
    # the match only diverges where the filesystem folds both case and
    # normalization
    _require_folding(tmp_path, stored, 'caf\u00e9')
    _make_wiki(tmp_path, folders={stored: ['alpha']})
    alpha = tmp_path / stored / 'alpha.md'
    before = alpha.read_text(encoding='utf-8')
    wiki = Wiki(tmp_path)
    wiki.new('caf\u00e9/x', desc='A real desc.', content='Real content.')
    assert alpha.read_text(encoding='utf-8') == before
    text = (tmp_path / stored / 'x' / '_index.md').read_text(encoding='utf-8')
    assert 'name: Caf\u00e9/x\n' in text


# ------ helpers


def _author_page(
    root: pathlib.Path,
    folder: str,
    stem: str,
    desc: str,
    body: str,
) -> pathlib.Path:
    """Author a lint-clean subfolder index plus a titled page, returning its path."""
    # create the subfolder index
    subfolder = root / folder
    subfolder.mkdir(parents=True, exist_ok=True)
    (subfolder / '_index.md').write_text(
        f'---\nname: {folder}\ndesc: The {folder} section.\n---\n\n'
        f'# {folder}\n\n***\n\nOverview of {folder}.\n',
        encoding='utf-8',
    )
    # author the titled page
    page = subfolder / f'{stem}.md'
    page.write_text(
        f'---\nname: {stem}\ndesc: {desc}\n---\n\n# {stem}\n\n{body}\n',
        encoding='utf-8',
    )
    return page
