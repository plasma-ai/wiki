"""Behavioral tests for ``Wiki.update``.

Convergence and idempotence, authored-content preservation, the
repair-vs-refuse damage taxonomy, category and desc propagation,
prune, and escape stability. The plan/apply engine mechanics
(concurrency, atomicity, timestamps) live in ``test_plan``.
"""

from __future__ import annotations

import datetime as dt
import json
import os
import pathlib
import pickle
import re
import shutil
import unicodedata
import zoneinfo
from typing import Optional

import pytest
import yaml

from tests._helpers import _needs_git, _needs_unprivileged
from wiki.core import format
from wiki.core.wiki import Wiki
from wiki.exceptions import PageDecodeError
from wiki.util import filesystem

from ._helpers import (
    _SEXAGESIMAL_OVERFLOW,
    SampleCategorizedWiki,
    _capture_notices,
    _git,
    _git_repo,
    _make_category_folder,
    _make_wiki,
    _set_exclude_patterns,
    page_index,
)
from ._oracle import field_lines, grammar

__all__ = [
    'test_update_full_workflow',
    'test_update_normalizes_delimiter_region_spacing',
    'test_update_preserves_content',
    'test_update_preserves_content_with_thematic_break',
    'test_update_preserves_frontmatter_with_dashes',
    'test_update_no_delimiter_keeps_content',
    'test_update_repairs_formatter_mangled_index',
    'test_update_reports_page_with_unclosed_frontmatter',
    'test_update_does_not_restamp_a_crlf_passthrough_page',
    'test_update_refuses_truncated_index',
    'test_update_refuses_nested_wiki',
    'test_update_ignores_wikis_above_the_root',
    'test_update_refuses_conflict_markers',
    'test_update_refuses_an_index_that_is_not_a_file_of_its_own',
    'test_update_refuses_an_index_linked_to_a_file_it_does_not_keep',
    'test_scoped_update_refuses_an_index_beside_its_scope_first',
    'test_scoped_update_meets_a_folder_it_cannot_list_at_the_refresh',
    'test_update_refuses_an_index_link_it_may_not_follow',
    'test_update_survives_backslash_digit_name',
    'test_repair_frontmatter_survives_backslash_timestamp',
    'test_update_accepts_block_scalar_desc',
    'test_update_restores_valueless_desc_but_keeps_a_real_block_scalar',
    'test_update_accepts_block_scalar_name',
    'test_update_joins_multiline_block_scalar_name',
    'test_update_drops_block_scalar_name_body',
    'test_update_refuses_a_repair_a_quote_would_swallow',
    'test_update_keeps_a_comment_behind_a_column_zero_bom',
    'test_update_reads_the_block_as_the_restamp_leaves_it',
    'test_update_keeps_a_comment_under_name',
    'test_update_drops_plain_name_continuations',
    'test_update_drops_stray_frontmatter_blanks',
    'test_update_keeps_bare_key_multiline_paragraph_break',
    'test_update_keeps_keep_chomping_trailing_blanks',
    'test_update_keeps_inline_multiline_scalar_paragraph_break',
    'test_update_keeps_over_indented_block_body_whitespace',
    'test_update_keeps_exotic_key_block_body_blanks',
    'test_update_strands_no_line_from_a_sandwiched_name_comment',
    'test_update_drops_blank_separated_name_continuations',
    'test_update_preserves_authored_yaml_values',
    'test_update_refreshes_any_name_shape_to_the_path',
    'test_update_folds_and_preserves_inline_desc',
    'test_update_propagates_every_multi_line_desc_shape',
    'test_update_preserves_prose_above_delimiter',
    'test_update_preserves_prose_below_delimiter_above_h1',
    'test_update_broken_links',
    'test_update_emits_every_notice',
    'test_update_announces_created_index',
    'test_update_announces_adoption',
    'test_update_announces_desc_overwrite',
    'test_desc_overwrite_names_the_file_of_a_page_beside_its_namesake',
    'test_placeholder_child_desc_never_propagates',
    'test_update_trailing_whitespace_desc_converges_quietly',
    'test_update_rewrapped_desc_converges_quietly',
    'test_update_blank_line_in_desc_row_converges_quietly',
    'test_update_converges_on_wrap_mangled_desc',
    'test_update_converges_on_every_grammar_shape',
    'test_update_refuses_an_unreachable_scope',
    'test_update_scoped',
    'test_reclaimed_index_keeps_link_shaped_continuation',
    'test_body_edits_never_dirty_the_tree',
    'test_update_fills_blank_frontmatter_values',
    'test_update_leaves_a_non_mapping_block_untouched',
    'test_update_leaves_an_unaddressable_block_untouched',
    'test_update_stamps_keep_their_anchors',
    'test_update_rows_read_the_repaired_child',
    'test_update_converges_when_the_restamp_drops_the_only_alias',
    'test_update_drops_a_bom_opening_the_body',
    'test_update_converges_on_a_key_missing_its_space',
    'test_update_restamps_with_the_stamp_comments',
    'test_update_keeps_a_bare_key_stamp_body',
    'test_update_inserts_timestamps_in_canonical_order',
    'test_update_inserts_desc_in_schema_order',
    'test_update_enforces_canonical_field_order',
    'test_read_frontmatter_category_returns_one_line_or_an_empty_string',
    'test_quoted_desc_propagates_and_lints_clean',
    'test_update_reads_category_and_title_per_yaml',
    'test_update_category_labels',
    'test_category_propagates_and_clears',
    'test_sort_unlisted_category',
    'test_page_category',
    'test_fresh_frontmatter_carries_no_category_line',
    'test_update_removes_unset_category',
    'test_update_skips_invalid_name',
    'test_update_matches_decomposed_names',
    'test_sidecar_page_links_by_full_name',
    'test_undecodable_page_error_names_the_file',
    'test_update_converges_on_structural_desc_lines',
    'test_update_restores_missing_index_name',
    'test_update_adds_missing_name',
    'test_update_detects_bom_prefixed_frontmatter',
    'test_names_with_colon_write_quoted_yaml',
    'test_titles_with_leading_block_indicator_write_quoted_yaml',
    'test_title_wins_heading_and_null_reverts',
    'test_update_repositions_title_under_name',
    'test_update_inserts_desc_under_title',
    'test_multi_line_title_moves_as_one_unit',
    'test_update_removes_valueless_title',
    'test_quoted_colon_title_renders_unquoted_heading',
    'test_update_adopts_bare_page_seeding_title',
    'test_required_titles_seed_lint_and_flip_off',
    'test_required_titles_converge_over_a_duplicated_name',
    'test_required_titles_adopts_no_h1_page',
    'test_update_materializes_missing_settings',
    'test_update_mints_a_missing_root',
    'test_update_skips_symlinked_page',
    'test_update_names_symlinked_link_target',
    'test_update_skips_out_of_root_desc_propagation',
    'test_update_escapes_damage_shaped_child_desc',
    'test_update_restamps_a_page_edited_since_its_stamp',
    'test_a_tool_write_landing_after_its_stamp_is_no_hand_edit',
    'test_update_settles_a_hand_edit_in_one_run',
    'test_update_reads_a_stamp_period_in_the_policy_zone',
    'test_the_hand_edit_check_never_rewrites_the_git_index',
]


# ------ generation and preservation


def test_update_full_workflow(tmp_path: pathlib.Path) -> None:
    """Update adds frontmatter, links, word counts, and parent links."""
    # build a populated wiki with one folder and two pages
    wiki = _make_wiki(tmp_path, folders={'core': ['design', 'api']})

    # read root index
    root_index = (tmp_path / '_index.md').read_text(encoding='utf-8')

    # links to child folder generated
    assert '[[core]]' in root_index or '[[core/' in root_index

    # child folder has links to pages
    core_index = (tmp_path / 'core' / '_index.md').read_text(encoding='utf-8')
    assert '[[design]]' in core_index or '[[core/design' in core_index
    assert '[[api]]' in core_index or '[[core/api' in core_index

    # pages have frontmatter (name includes path prefix)
    design = (tmp_path / 'core' / 'design.md').read_text(encoding='utf-8')
    assert 'name:' in design
    assert 'design' in design

    # word counts computed into the cache, never into frontmatter
    counts = json.loads(
        (tmp_path / '.wiki' / 'cache' / 'word_counts.json').read_text(encoding='utf-8')
    )
    assert counts['core/design.md']['words'] > 0

    # child folder index has parent link
    assert '|..]]' in core_index

    # update is idempotent (second pass changes nothing)
    second_pass = wiki.update()
    assert len(second_pass) == 0


def test_update_normalizes_delimiter_region_spacing(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """User content sits one blank below '***'; files end with one newline.

    The generated region already enforces a blank after the H1 and
    before the delimiter; the user region converges to the same shape
    however it was hand-authored -- content jammed against the
    delimiter, blank pile-ups, or a missing trailing newline. An empty
    user region keeps the bare delimiter tail.
    """
    wiki = _make_wiki(tmp_path, folders={'notes': ['readme']})
    # freeze the production clock so the three update passes cannot
    # straddle a second boundary and skew the updated: stamps
    frozen_now = wiki._utc_now()
    monkeypatch.setattr(Wiki, '_utc_now', lambda self: frozen_now)
    index_path = tmp_path / 'notes' / '_index.md'
    # the fixture index renders canonically: one blank below the
    # delimiter, one trailing newline
    original = index_path.read_text(encoding='utf-8')
    assert original.endswith('***\n\nOverview of notes.\n')
    # each hand-authored variant converges to the same canonical bytes
    head = original[: original.index('***')]
    canonical = None
    for tail in ('***\nMy notes.', '***\n\n\n\nMy notes.\n\n\n', '***\n\nMy notes.'):
        index_path.write_text(head + tail, encoding='utf-8')
        wiki.update()
        result = index_path.read_text(encoding='utf-8')
        assert result.endswith('***\n\nMy notes.\n')
        canonical = canonical or result
        assert result == canonical
    # the canonical shape is stable (second pass changes nothing)
    assert len(wiki.update()) == 0


def test_update_preserves_content(tmp_path: pathlib.Path) -> None:
    """Update preserves user content below delimiter and link descriptions."""
    # build a populated wiki with one folder and page
    wiki = _make_wiki(tmp_path, folders={'notes': ['readme']})

    # add user content below delimiter in folder index
    index_path = tmp_path / 'notes' / '_index.md'
    content = index_path.read_text(encoding='utf-8')
    content += '\nMy custom notes here.\n'
    index_path.write_text(content, encoding='utf-8')

    # update preserves user content
    wiki.update()
    updated = index_path.read_text(encoding='utf-8')
    assert 'My custom notes here.' in updated

    # remove desc from child page's frontmatter
    readme_path = tmp_path / 'notes' / 'readme.md'
    readme_content = readme_path.read_text(encoding='utf-8')
    readme_content = readme_content.replace('desc: The readme page.\n', '')
    readme_path.write_text(readme_content, encoding='utf-8')

    # manually set a link description in parent
    updated = index_path.read_text(encoding='utf-8')
    updated = updated.replace(
        'The readme page.',
        'Custom description.',
    )
    index_path.write_text(updated, encoding='utf-8')

    # update preserves custom description (child has no desc to override)
    wiki.update()
    final = index_path.read_text(encoding='utf-8')
    assert 'Custom description.' in final


def test_update_preserves_content_with_thematic_break(tmp_path: pathlib.Path) -> None:
    """A '***' thematic break in user content is not treated as the delimiter."""
    # build a populated wiki with one folder and page
    wiki = _make_wiki(tmp_path, folders={'notes': ['readme']})

    # add content with a '***' horizontal rule embedded in it
    index_path = tmp_path / 'notes' / '_index.md'
    content = index_path.read_text(encoding='utf-8')
    content += '\nAbove the rule.\n\n***\n\nBelow the rule.\n'
    index_path.write_text(content, encoding='utf-8')

    # both halves survive (the first '***' is the structural delimiter)
    wiki.update()
    updated = index_path.read_text(encoding='utf-8')
    assert 'Above the rule.' in updated
    assert 'Below the rule.' in updated


def test_update_preserves_frontmatter_with_dashes(tmp_path: pathlib.Path) -> None:
    """An indented '---' inside a block scalar does not close the frontmatter."""
    # build a bare populated wiki
    wiki = _make_wiki(tmp_path)

    # page whose desc block scalar contains a '---' line
    page = tmp_path / 'Topic.md'
    page.write_text(
        '---\n'
        'name: Topic\n'
        'desc: |\n'
        '  first line.\n'
        '  ---\n'
        '  third line.\n'
        'category: node\n'
        'tags: []\n'
        '---\n'
        '# Topic\n\n'
        'Body content here.\n',
        encoding='utf-8',
    )

    # frontmatter fields and body survive; exactly one frontmatter block remains
    wiki.update()
    result = page.read_text(encoding='utf-8')
    assert 'category: node' in result
    assert 'third line.' in result
    assert 'Body content here.' in result
    delimiters = sum(1 for line in result.split('\n') if line.rstrip() == '---')
    assert delimiters == 2


def test_update_no_delimiter_keeps_content(tmp_path: pathlib.Path) -> None:
    """An index with no '***' delimiter does not lose user content on update."""
    # build a populated wiki with one folder and page
    wiki = _make_wiki(tmp_path, folders={'notes': ['readme']})

    # strip the structural delimiter, leaving bare prose
    index_path = tmp_path / 'notes' / '_index.md'
    head, *_ = index_path.read_text(encoding='utf-8').split('***')
    index_path.write_text(head + 'Orphaned prose, no delimiter.\n', encoding='utf-8')

    # prose is preserved rather than silently dropped
    wiki.update()
    updated = index_path.read_text(encoding='utf-8')
    assert 'Orphaned prose, no delimiter.' in updated


# ------ damage repair and refusal


@pytest.mark.parametrize(
    argnames='mangle',
    argvalues=['rewritten_marker', 'escaped_links', 'escaped_links_only'],
    ids=['marker-to-dashes', 'escaped-wikilinks', 'escaped-links-intact-marker'],
)
def test_update_repairs_formatter_mangled_index(
    tmp_path: pathlib.Path,
    mangle: str,
) -> None:
    """A formatter-mangled index is repaired in one update, never duplicated.

    A markdown formatter may rewrite the ``***`` delimiter to ``---`` (and
    backslash-escape the wikilinks), demoting the generated link block to
    user content. Update must reclaim the demoted links rather than render
    a fresh block above the stale one -- including when only the links are
    escaped and the delimiter survives, where a fresh block would demote
    the escaped originals below ``***`` and wedge lint red forever.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['api', 'design']})

    # mangle the core index the way a formatter hook would
    index_path = tmp_path / 'core' / '_index.md'
    text = index_path.read_text(encoding='utf-8')
    if mangle != 'rewritten_marker':
        text = text.replace('[[', '\\[\\[').replace(']]', '\\]\\]')
        text = text.replace('_index', '\\_index')
    if mangle != 'escaped_links_only':
        text = text.replace('***', '---')
    index_path.write_text(text, encoding='utf-8')

    # one update repairs the index; a second changes nothing
    wiki.update()
    assert wiki.update() == []
    repaired = index_path.read_text(encoding='utf-8')

    # exactly one link line per target, descriptions intact, no escaped residue
    for target in ('_index|..', 'core/api|api', 'core/design|design'):
        assert repaired.count(f'[[{target}]]') == 1
    assert 'The api page.' in repaired
    assert '\\[' not in repaired

    # user content survives below a single restored delimiter
    assert 'Overview of core.' in repaired
    delimiters = sum(1 for line in repaired.split('\n') if line.rstrip() == '***')
    assert delimiters == 1

    # the repair clears lint rather than leaving the signature flagged
    assert wiki.lint() == []


def test_update_reports_page_with_unclosed_frontmatter(
    tmp_path: pathlib.Path,
) -> None:
    """A page whose frontmatter never closes is left unwritten and named.

    A naive parse would consume unclosed frontmatter to EOF, letting the
    frontmatter insertion (``rfind('---')`` at the opener) wipe the whole
    body; prepending a fresh block instead would demote the authored
    ``---`` and fields to body text. Update must leave the file
    byte-identical and warn so the user closes the frontmatter rather
    than inheriting a nested block.
    """
    wiki = _make_wiki(tmp_path, folders={'notes': ['readme']})
    # an opening '---' with fields but no closing '---'
    page = tmp_path / 'notes' / 'readme.md'
    authored = '---\nname: readme\ndesc: Important.\n\nBody that must survive.\n'
    page.write_text(authored, encoding='utf-8')

    # update names the malformed frontmatter and never rewrites the page
    notices = _capture_notices(wiki)
    wiki.update()
    err = '\n'.join(event.description for event in notices)
    assert 'Malformed frontmatter' in err
    assert 'notes/readme.md' in err
    assert page.read_text(encoding='utf-8') == authored


def test_update_does_not_restamp_a_crlf_passthrough_page(
    tmp_path: pathlib.Path,
) -> None:
    """A CRLF passthrough page normalizes to LF without re-stamping its body.

    An unclosed-frontmatter page plans verbatim; its CRLF endings force a
    normalizing write, but the ``updated:`` re-stamp must not fire -- the
    parse left the body's ``updated:`` line as authored text, so rewriting it
    would corrupt the authored value.
    """
    wiki = _make_wiki(tmp_path, folders={'notes': ['readme']})
    page = tmp_path / 'notes' / 'readme.md'
    # unclosed frontmatter (passthrough) + a body line the parse reads as body,
    # written with CRLF so the byte probe forces a normalizing write
    authored = '---\nname: readme\ndesc: Important.\n\nupdated: KEEP-ME\n'
    page.write_bytes(authored.replace('\n', '\r\n').encode('utf-8'))

    wiki.update()

    text = page.read_text(encoding='utf-8')
    # the write normalized CRLF->LF, but the authored body line survives intact
    assert 'updated: KEEP-ME' in text
    assert '\r\n' not in text


@pytest.mark.parametrize(
    argnames='damage',
    argvalues=['', '---\nname: core\ndesc: Authored.\n'],
    ids=['emptied', 'unclosed-frontmatter'],
)
def test_update_refuses_truncated_index(
    tmp_path: pathlib.Path,
    damage: str,
) -> None:
    """An emptied/truncated index is skipped loudly, never silently rebuilt.

    Rebuilding an index emptied by a crash or torn write fresh on the next
    update would permanently discard the authored desc/created/category and
    the user-content body with exit 0. Update must leave the file
    byte-identical and name it with the recovery paths.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    index = tmp_path / 'core' / '_index.md'
    index.write_text(damage, encoding='utf-8')

    # update names the damaged index with the recovery paths and skips it
    notices = _capture_notices(wiki)
    wiki.update()
    err = '\n'.join(event.description for event in notices)
    assert 'core/_index.md' in err
    assert 'restore' in err
    assert 'delete' in err
    assert index.read_text(encoding='utf-8') == damage

    # deleting the file opts back into the rebuild
    index.unlink()
    wiki.update()
    rebuilt = index.read_text(encoding='utf-8')
    assert 'name: core' in rebuilt
    assert '[[core/design|design]]' in rebuilt


def test_update_refuses_nested_wiki(tmp_path: pathlib.Path) -> None:
    """A nested declared wiki refuses the sweep before anything mutates.

    A stray copy of a wiki inside itself (a backup, a vendored
    snapshot) would otherwise be absorbed -- every nested ``name:``
    rewritten against the outer root. Update refuses, naming the
    nested root, and the dry run refuses alike rather than previewing
    the absorption.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    # drop a full copy of the wiki (marker included) inside itself
    snapshot = tmp_path.parent / f'{tmp_path.name}_snapshot'
    shutil.copytree(tmp_path, snapshot)
    shutil.move(str(snapshot), str(tmp_path / 'backup'))
    before = {path: path.read_text(encoding='utf-8') for path in tmp_path.rglob('*.md')}

    # the write and the dry run both refuse, naming the nested root
    with pytest.raises(ValueError, match=r'encloses the wiki at: .*backup'):
        wiki.update()
    with pytest.raises(ValueError, match=r'encloses the wiki at: .*backup'):
        wiki.update(check=True)

    # nothing was rewritten
    after = {path: path.read_text(encoding='utf-8') for path in tmp_path.rglob('*.md')}
    assert after == before


def test_update_ignores_wikis_above_the_root(tmp_path: pathlib.Path) -> None:
    """An unscoped update/lint never refuses over a marker above its own root.

    The enclosing-wiki guard covers ancestors strictly between a scope and
    the root; a declared wiki whose parent directory happens to carry its
    own ``.wiki/settings.json`` is a proper root, and the unscoped sweep
    must not probe above it.
    """
    # declare a wiki, then declare another directly above it
    outer = tmp_path / 'outer'
    (outer / '.wiki').mkdir(parents=True)
    (outer / '.wiki' / 'settings.json').write_text('{}\n', encoding='utf-8')
    wiki = _make_wiki(outer / 'mywiki', folders={'core': ['design']})

    # the unscoped sweep, the dry run, and lint all run clean
    assert wiki.update() == []
    assert wiki.update(check=True) == []
    assert wiki.lint() == []


@pytest.mark.parametrize('width', [7, 8], ids=['default-markers', 'marker-size-8'])
def test_update_refuses_conflict_markers(tmp_path: pathlib.Path, width: int) -> None:
    """Conflict-marked files refuse the sweep before anything mutates.

    A half-resolved merge would otherwise ride the rewrite -- the plan
    reads the markers as authored content and bakes them into the
    regenerated files. Update refuses, naming every marked file, and
    the dry run refuses alike rather than previewing the damage; a
    well-formed ``no-lint`` region sanctions marker-shaped lines (e.g.
    a git tutorial). Markers lengthened by git's ``conflict-marker-size``
    attribute count too.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design', 'api']})
    # plant a real conflict in a page and an index
    conflict = f'\n{"<" * width} HEAD\nours\n=======\ntheirs\n{">" * width} branch\n'
    marked = {}
    for rel in ('core/design.md', 'core/_index.md'):
        path = tmp_path / rel
        marked[path] = path.read_text(encoding='utf-8')
        path.write_text(marked[path] + conflict, encoding='utf-8')
    before = {path: path.read_text(encoding='utf-8') for path in tmp_path.rglob('*.md')}

    # the write and the dry run both refuse, naming every marked file
    message = r'Merge conflict markers in: core/_index\.md, core/design\.md'
    with pytest.raises(ValueError, match=message):
        wiki.update()
    with pytest.raises(ValueError, match=message):
        wiki.update(check=True)

    # nothing was rewritten
    after = {path: path.read_text(encoding='utf-8') for path in tmp_path.rglob('*.md')}
    assert after == before

    # resolving the conflicts unblocks the sweep; a no-lint region keeps
    # deliberate marker lines writable, and update never strips them
    for path, text in marked.items():
        path.write_text(text, encoding='utf-8')
    page = tmp_path / 'core' / 'api.md'
    page.write_text(
        page.read_text(encoding='utf-8')
        + '\n<!-- start: no-lint -->\n<<<<<<< HEAD\n<!-- end: no-lint -->\n',
        encoding='utf-8',
    )
    wiki.update()
    assert '<<<<<<< HEAD' in page.read_text(encoding='utf-8')


@pytest.mark.parametrize(
    argnames=('made', 'error'),
    argvalues=[
        ('fifo', r'Cannot read core/_index\.md \(not a regular file\)\.'),
        (
            'design.md',
            r'Cannot read core/_index\.md \(the same file as core/design\.md\)\.',
        ),
        ('gone.md', r'Cannot read core/_index\.md \(a broken link\)\.'),
        ('_index.md', r'Cannot read core/_index\.md \(a broken link\)\.'),
        ('design.md/x', r'Cannot read core/_index\.md \(a broken link\)\.'),
    ],
    ids=[
        'fifo',
        'symlink-to-a-page',
        'dangling-symlink',
        'looped-symlink',
        'symlink-through-a-file',
    ],
)
def test_update_refuses_an_index_that_is_not_a_file_of_its_own(
    tmp_path: pathlib.Path,
    made: str,
    error: str,
) -> None:
    """An index that is no regular file or is a page of the walk refuses the sweep.

    A FIFO would hold the run in its read until a writer came, a symlink
    that reaches no file would be swept into a placeholder index, and an
    index that is a page would be written as both on alternate runs, so
    the write and the dry run refuse alike, naming the index, before
    anything is written.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    index = tmp_path / 'core' / '_index.md'
    index.unlink()
    # stand the index in as a FIFO or as a symlink to the target
    if made == 'fifo':
        os.mkfifo(index)
    else:
        index.symlink_to(made)

    # the write and the dry run refuse alike, and nothing is written
    before = {path: path.read_bytes() for path in tmp_path.rglob('*') if path.is_file()}
    with pytest.raises(ValueError, match=error):
        wiki.update(check=True)
    with pytest.raises(ValueError, match=error):
        wiki.update()
    after = {path: path.read_bytes() for path in tmp_path.rglob('*') if path.is_file()}
    assert after == before


@pytest.mark.parametrize(
    argnames='target',
    argvalues=['../../outside.md', '../.git/config', '../.drafts/note.md'],
    ids=['outside-the-wiki', 'in-git', 'in-a-dot-folder'],
)
def test_update_refuses_an_index_linked_to_a_file_it_does_not_keep(
    tmp_path: pathlib.Path,
    target: str,
) -> None:
    """An index that is a symlink to a file the walk does not keep refuses the run.

    A write would copy the text of the file the link reaches, such as a
    private one outside the wiki or one in ``.git``, into the regular
    index it writes in the link's place, where the next commit takes it.
    The write and the dry run refuse alike, naming the index, and nothing
    is written, the link and the file it reaches included.
    """
    root = tmp_path / 'wiki'
    root.mkdir()
    wiki = _make_wiki(root, folders={'core': ['design']})
    for reached in (
        tmp_path / 'outside.md',
        root / '.git' / 'config',
        root / '.drafts' / 'note.md',
    ):
        reached.parent.mkdir(exist_ok=True)
        reached.write_text(
            '---\nname: secret\ndesc: Private.\n---\n\n# Secret\n', encoding='utf-8'
        )
    index = root / 'core' / '_index.md'
    index.unlink()
    index.symlink_to(target)
    before = {path: path.read_bytes() for path in tmp_path.rglob('*') if path.is_file()}

    error = re.escape('Cannot read core/_index.md (a symlink).')
    with pytest.raises(ValueError, match=error):
        wiki.update(check=True)
    with pytest.raises(ValueError, match=error):
        wiki.update()
    after = {path: path.read_bytes() for path in tmp_path.rglob('*') if path.is_file()}
    assert after == before
    assert os.readlink(index) == target


@pytest.mark.parametrize(
    argnames=('made', 'reason'),
    argvalues=[('fifo', 'not a regular file'), ('gone.md', 'a broken link')],
    ids=['fifo', 'broken-link'],
)
def test_scoped_update_refuses_an_index_beside_its_scope_first(
    tmp_path: pathlib.Path,
    made: str,
    reason: str,
) -> None:
    """A write of one folder refuses an index beside its scope before it writes.

    The refresh of the counts walks the whole wiki after the writes, so the
    run walks it first: an index there that is no file of its own stops the
    run, naming the index, with the scope and the counts cache untouched.
    """
    wiki = _make_wiki(tmp_path, folders={'notes': ['alpha'], 'other': ['gamma']})
    (tmp_path / 'notes' / 'new.md').write_text(
        '# new\n\nNew content.\n', encoding='utf-8'
    )
    index = tmp_path / 'other' / '_index.md'
    index.unlink()
    # stand the index in as a FIFO or as a symlink to the target
    if made == 'fifo':
        os.mkfifo(index)
    else:
        index.symlink_to(made)

    # the write refuses, naming the index, and nothing is written
    before = {path: path.read_bytes() for path in tmp_path.rglob('*') if path.is_file()}
    error = re.escape(f'Cannot read other/_index.md ({reason}).')
    with pytest.raises(ValueError, match=error):
        wiki.update(name='notes')
    after = {path: path.read_bytes() for path in tmp_path.rglob('*') if path.is_file()}
    assert after == before


@_needs_unprivileged
def test_scoped_update_meets_a_folder_it_cannot_list_at_the_refresh(
    tmp_path: pathlib.Path,
) -> None:
    """A scoped write past a folder it cannot list writes its scope, then fails.

    The walk of the whole wiki ahead of the writes refuses only an index
    that is no file of its own, so a folder outside the scope that cannot
    be listed is met where the refresh of the counts walks it.
    """
    wiki = _make_wiki(tmp_path, folders={'notes': ['alpha'], 'other': ['beta']})
    (tmp_path / 'notes' / 'bare.md').write_text('Text.\n', encoding='utf-8')
    other = tmp_path / 'other'
    os.chmod(other, 0o000)
    try:
        with pytest.raises(PermissionError, match=re.escape(str(other))):
            wiki.update(name='notes')
    finally:
        os.chmod(other, 0o700)
    assert (
        (tmp_path / 'notes' / 'bare.md').read_text(encoding='utf-8').startswith('---\n')
    )


@_needs_unprivileged
def test_update_refuses_an_index_link_it_may_not_follow(
    tmp_path: pathlib.Path,
) -> None:
    """An index linked through a folder the run may not enter is no broken link.

    The link may reach a file, so the walk names the symlink without
    calling it broken, before anything is written.
    """
    root = tmp_path / 'wiki'
    root.mkdir()
    wiki = _make_wiki(root, folders={'notes': ['alpha']})
    locked = tmp_path / 'locked'
    locked.mkdir()
    (locked / 'index.md').write_text('# Locked\n', encoding='utf-8')
    index = root / 'notes' / '_index.md'
    index.unlink()
    index.symlink_to('../../locked/index.md')
    before = {path: path.read_bytes() for path in root.rglob('*') if path.is_file()}
    os.chmod(locked, 0o000)
    try:
        error = re.escape('Cannot read notes/_index.md (a symlink).')
        with pytest.raises(ValueError, match=error):
            wiki.update(check=True)
        with pytest.raises(ValueError, match=error):
            wiki.update()
    finally:
        os.chmod(locked, 0o700)
    after = {path: path.read_bytes() for path in root.rglob('*') if path.is_file()}
    assert after == before


@pytest.mark.parametrize('kind', ['folder', 'page'])
def test_update_survives_backslash_digit_name(
    tmp_path: pathlib.Path,
    kind: str,
) -> None:
    r"""A backslash-digit in a folder/page name does not crash update or lint.

    The name flows from the path into the ``name:`` refresh; a literal
    ``\1`` must not be read as a regex group reference (which would otherwise
    abort the whole run on a single oddly-named file).
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})

    # author an entry whose name contains a backslash followed by a digit
    if kind == 'folder':
        name = 'a\\1b'
        folder = tmp_path / name
        folder.mkdir()
        (folder / '_index.md').write_text(
            '---\nname: a\\1b\ndesc: A section.\n---\n\n# a\\1b\n\n***\n\nText.\n',
            encoding='utf-8',
        )
        target = folder / '_index.md'
    else:
        name = 'pg\\1'
        target = tmp_path / 'core' / 'pg\\1.md'
        target.write_text(
            '---\nname: pg\\1\ndesc: A page.\n---\n\n# pg\\1\n\nBody.\n',
            encoding='utf-8',
        )

    # update and lint both complete (no group-reference crash) and the
    # backslash-digit name survives verbatim
    wiki.update()
    assert name in target.read_text(encoding='utf-8')
    wiki.lint()
    assert wiki.update() == []


def test_repair_frontmatter_survives_backslash_timestamp() -> None:
    r"""A backslash in the rendered timestamp stamps verbatim, not a group ref.

    The created/updated stamps mirror the ``name:`` callable-repl safety: a
    user ``timestamp.format`` may render a literal ``\1`` that would otherwise
    abort update.
    """
    fm = '---\nname: pg\ndesc: A page.\ncreated:\nupdated:\n---\n'
    out = format.repair_frontmatter(fm, name='pg', now='2026\\1-ts')
    assert 'created: 2026\\1-ts' in out
    assert 'updated: 2026\\1-ts' in out


# ------ desc parsing and prose placement


@pytest.mark.parametrize(
    argnames='header',
    argvalues=['|', '|-', '|+', '>-', '>+', '|2'],
    ids=['pipe', 'pipe-strip', 'pipe-keep', 'fold-strip', 'fold-keep', 'pipe-indent'],
)
def test_update_accepts_block_scalar_desc(
    tmp_path: pathlib.Path,
    header: str,
) -> None:
    """Idiomatic YAML block-scalar desc headers parse without aborting update.

    ``desc: |-`` and friends are the documented multi-line form; they must
    not raise and abort the whole run on a single page.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})

    # author a child page whose desc uses a block-scalar header
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        f'---\nname: design\ndesc: {header}\n  A multi-line summary.\n'
        '---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # update completes and the parent index picks up the block desc
    wiki.update()
    core_index = (tmp_path / 'core' / '_index.md').read_text(encoding='utf-8')
    assert 'A multi-line summary.' in core_index


def test_update_restores_valueless_desc_but_keeps_a_real_block_scalar(
    tmp_path: pathlib.Path,
) -> None:
    """A present-but-valueless desc is restored; a real block-scalar body stays.

    A bare ``desc:``, a quoted-empty ``desc: ''``, and an empty ``desc: |``
    all read as no description; update restores the ``desc: ...`` placeholder
    so the page is legibly undescribed -- while a genuine block-scalar desc is
    preserved intact.
    """
    wiki = Wiki(tmp_path)
    wiki.init(name='Root')
    valueless = {'bare': 'desc:', 'quoted': "desc: ''", 'empty_block': 'desc: |'}
    for stem, desc_line in valueless.items():
        page = tmp_path / f'{stem}.md'
        page.write_text(
            f'---\nname: {stem}\n{desc_line}\n---\n\n# {stem}\n\nBody.\n',
            encoding='utf-8',
        )
    # a real block-scalar desc must survive the repair untouched
    real = tmp_path / 'real.md'
    real.write_text(
        '---\nname: real\ndesc: |\n  A real multi-line\n  description.\n'
        '---\n\n# real\n\nBody.\n',
        encoding='utf-8',
    )
    wiki.update()
    for stem in valueless:
        assert 'desc: ...' in (tmp_path / f'{stem}.md').read_text(encoding='utf-8')
    real_text = real.read_text(encoding='utf-8')
    assert 'A real multi-line' in real_text
    assert 'description.' in real_text


@pytest.mark.parametrize(
    argnames='header',
    argvalues=['|', '|-', '>', '>-'],
    ids=['pipe', 'pipe-strip', 'fold', 'fold-strip'],
)
def test_update_accepts_block_scalar_name(
    tmp_path: pathlib.Path,
    header: str,
) -> None:
    """A block-scalar ``name:`` resolves to its body, not the ``|``/``>`` token.

    The reader must yield the actual name; a bare ``|-``/``>`` indicator would
    otherwise corrupt the rendered H1 to ``# |-`` and trip the invalid-name
    check, so update keeps the wiki name intact.
    """
    wiki = Wiki(tmp_path)
    wiki.init(name='root')

    # author the root index with a block-scalar name
    root_index = tmp_path / '_index.md'
    body = root_index.read_text(encoding='utf-8')
    body = re.sub(r'^name:.*$', f'name: {header}\n  KeptName', body, flags=re.MULTILINE)
    root_index.write_text(body, encoding='utf-8')
    # a fresh instance reads the authored name (instances are one-shot:
    # init cached the pre-edit root name)
    wiki = Wiki(tmp_path)

    # the resolved name is the body text, not the indicator
    frontmatter, _, _ = format.parse_index(
        root_index.read_text(encoding='utf-8'),
        delimiter=wiki.index_delimiter,
    )
    assert format.read_frontmatter_name(frontmatter) == 'KeptName'

    # lint does not flag a bogus '|-' wiki name, and update keeps the real name
    assert not any('Invalid wiki name' in issue for issue in wiki.lint())
    wiki.update()
    assert wiki._root_name == 'KeptName'


def test_update_joins_multiline_block_scalar_name(tmp_path: pathlib.Path) -> None:
    """A multi-line block-scalar ``name:`` joins to a single-line name.

    Repair writes the resolved name back as a plain ``name:`` scalar and
    the H1 renders on one line, so a raw newline would land a stray
    unindented frontmatter line and a second H1 line that the next parse
    folds into user content; the joined name keeps both surfaces intact.
    """
    wiki = Wiki(tmp_path)
    wiki.init(name='root')

    # author the root index with a multi-line block-scalar name
    root_index = tmp_path / '_index.md'
    body = root_index.read_text(encoding='utf-8')
    scalar = 'name: |\n  Line One\n  Line Two'
    body = re.sub(r'^name:.*$', scalar, body, flags=re.MULTILINE)
    root_index.write_text(body, encoding='utf-8')
    # a fresh instance reads the authored name (instances are one-shot:
    # init cached the pre-edit root name)
    wiki = Wiki(tmp_path)

    # the name folds onto the header line and renders one H1 line
    wiki.update()
    updated = root_index.read_text(encoding='utf-8')
    assert 'name: Line One Line Two\n' in updated
    assert '# Line One Line Two\n' in updated
    assert Wiki(tmp_path).update() == []


def test_update_drops_block_scalar_name_body(tmp_path: pathlib.Path) -> None:
    """Refreshing a block-scalar ``name:`` takes its body lines with it.

    The refresh spans the field's full extent -- indicator plus indented
    body -- so the stale body cannot survive under the fresh one-line
    ``name:``, where real YAML would fold it into the value and corrupt
    the name Obsidian displays.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})

    # author a child page whose name uses a multi-line block scalar
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        '---\nname: |\n  old\n  # note\n  broken\ndesc: A page.\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # the path-derived name lands as a one-line scalar, body lines gone -- an
    # indented hash line inside the block is body, not a comment to keep
    wiki.update()
    updated = page.read_text(encoding='utf-8')
    assert 'name: core/design\n' in updated
    assert '  old' not in updated
    assert '# note' not in updated
    assert '  broken' not in updated
    assert Wiki(tmp_path).update() == []


@pytest.mark.parametrize(
    argnames='body',
    argvalues=[
        'tags: "open\nname: "x\ncustom: y"',
        "category: 'open\n'name': x\ndesc: d\n'",
        'updated: "quoted\ncontinued"\n\ntags: "open',
    ],
    ids=['quote-closes-around-name', 'quote-closes-around-insert', 'stamp-strands'],
)
def test_update_refuses_a_repair_a_quote_would_swallow(
    tmp_path: pathlib.Path,
    body: str,
) -> None:
    """A block whose repair lands inside a quote the line grammar cannot see is kept as written.

    The parser rejects the block, so the line grammar refreshes the
    ``name:`` line or stamps ``updated:`` it finds at column 0 -- inside a
    quoted scalar left open above, which the edit then closes around the
    written lines. The block composes with no ``name``, ``desc``, or stamp
    key, so writing it would lose the fields and never converge; update
    refuses it with the malformed notice, lint reports it, and every other
    page is still repaired.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design', 'other']})
    page = tmp_path / 'core' / 'design.md'
    authored = f'---\n{body}\n---\n\n# design\n\nBody.\n'
    page.write_text(authored, encoding='utf-8')
    other = tmp_path / 'core' / 'other.md'
    other.write_text('---\nname: stale\ndesc: Other.\n---\n\n# other\n\nBody.\n')

    # the page is named and kept byte-identical; its sibling is repaired
    notices = _capture_notices(wiki)
    wiki.update()
    err = '\n'.join(event.description for event in notices)
    assert (
        'Malformed frontmatter (its repair would break the YAML) in core/design.md'
        in err
    )
    assert page.read_text(encoding='utf-8') == authored
    assert 'name: core/other\n' in other.read_text(encoding='utf-8')
    kinds = [
        issue.kind
        for issue in Wiki(tmp_path).lint()
        if issue.fields['path'] == 'core/design.md'
    ]
    assert 'malformed_frontmatter' in kinds
    assert Wiki(tmp_path).update() == []


def test_update_keeps_a_comment_behind_a_column_zero_bom(
    tmp_path: pathlib.Path,
) -> None:
    """A BOM at column 0 goes, and the ``# comment`` it hid stays a comment.

    The C loader skips a BOM at column 0 on any line, so a strict reader
    saw a comment; the repair drops the BOM rather than take the line for
    a value's content and delete it with the field it rewrites.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        '---\nname: stale\ndesc: A page.\n\n\ufeff# keep me\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )
    wiki.update()
    text = page.read_text(encoding='utf-8')
    assert '\n# keep me\n' in text
    assert '\ufeff' not in text
    assert Wiki(tmp_path).update() == []


@pytest.mark.parametrize(
    argnames=('field', 'stamp', 'expected'),
    argvalues=[
        ('title: "Quoted\n  Title"', 'updated: "unclosed', '# Quoted Title\n'),
        (
            'desc: "Alpha\n  beta."',
            'updated: [a,',
            '[[core/design|design]]: Alpha beta.\n',
        ),
        (
            'desc: !!str |\n  Folded text.',
            'updated: "open',
            '[[core/design|design]]: Folded text.\n',
        ),
        (
            'desc: "Multi\ncategory: fake\nend."\ncategory: real',
            'updated: "unclosed',
            '[[core/design|[real] design]]: Multi category: fake end.\n',
        ),
        ('desc: Fixed desc.', 'updated: "open\n\n- item', 'Z\n- item\n---\n'),
    ],
    ids=[
        'title-quoted-multiline',
        'desc-quoted-multiline',
        'desc-tagged-block',
        'category-inside-quoted-desc',
        'stamp-quote-blank-item',
    ],
)
def test_update_reads_the_block_as_the_restamp_leaves_it(
    tmp_path: pathlib.Path,
    field: str,
    stamp: str,
    expected: str,
) -> None:
    """The H1 and the parent row read the block the write lands, so the update converges in one run.

    An ``updated:`` value the parser rejects sends the block through the
    line grammar; the re-stamp replaces that value and the block composes,
    so a read before the re-stamp -- through a grammar that may resolve a
    tagged block or a mid-value key line differently -- lags the write by
    a run.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        f'---\nname: core/design\n{field}\n{stamp}\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )
    wiki.update()
    page_text = page.read_text(encoding='utf-8')
    index_text = (tmp_path / 'core' / '_index.md').read_text(encoding='utf-8')
    assert expected in page_text + index_text
    assert Wiki(tmp_path).update() == []


@pytest.mark.parametrize(
    argnames='field',
    argvalues=[
        'name: core/design\n  # named for the design doc',
        'name:\n  core/design\n  # named for the design doc',
    ],
    ids=['plain-value', 'bare-key-body'],
)
def test_update_keeps_a_comment_under_name(tmp_path: pathlib.Path, field: str) -> None:
    """An indented ``# comment`` under ``name:`` survives the refresh.

    Under a plain value -- on the key line or as a bare key's indented
    body -- an indented hash line is a YAML comment, not a continuation:
    the refresh consumes value lines and blanks only, so an authored
    annotation is neither folded into the name nor deleted.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})

    # author a child page annotating its (already canonical) name
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        f'---\n{field}\ndesc: A page.\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # the comment stays put under the refreshed name
    wiki.update()
    updated = page.read_text(encoding='utf-8')
    assert 'name: core/design\n  # named for the design doc\n' in updated
    assert Wiki(tmp_path).update() == []


def test_update_drops_plain_name_continuations(tmp_path: pathlib.Path) -> None:
    """Plain continuation lines and blank lines under ``name:`` go with the value.

    A plain value's indented continuation is value text (real YAML folds
    it into the name), and a blank line is never frontmatter structure --
    both are consumed by the refresh, so the fresh one-line ``name:`` sits
    directly above the next field.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})

    # author a child page whose name continues onto a second line, with a
    # stray blank before the next field
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        '---\nname: old\n  broken\n\ndesc: A page.\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # the continuation and the blank go with the stale value
    wiki.update()
    updated = page.read_text(encoding='utf-8')
    assert 'name: core/design\ndesc: A page.\n' in updated
    assert 'broken' not in updated
    assert Wiki(tmp_path).update() == []


def test_update_drops_stray_frontmatter_blanks(tmp_path: pathlib.Path) -> None:
    """Blank lines between fields go; a block-scalar body keeps its blanks.

    A blank line is never frontmatter structure, so strays are repaired
    away wherever they sit -- but inside a ``|`` body a blank line is a
    paragraph break the author wrote, out of the repair's reach.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})

    # author a child page with stray blanks around a real block-scalar desc
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        '---\nname: core/design\n\ndesc: |\n  One.\n\n  Two.\n\ntags: []\n'
        '---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # the strays go, the body's paragraph break stays
    wiki.update()
    updated = page.read_text(encoding='utf-8')
    assert 'name: core/design\ndesc: |\n  One.\n\n  Two.\ntags: []\n' in updated
    assert Wiki(tmp_path).update() == []


def test_update_keeps_bare_key_multiline_paragraph_break(
    tmp_path: pathlib.Path,
) -> None:
    """A bare ``desc:`` over an indented body keeps its paragraph-break blank.

    A bare key over an indented body is a plain multi-line scalar that
    folds the way ``>`` does, so a blank line in it is authored content,
    not stray structure -- the refresh must leave it on disk.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})

    # author a child page whose desc is a bare-key plain multi-line scalar
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        '---\nname: core/design\ndesc:\n  One paragraph.\n\n  Two paragraph.\n'
        'tags: []\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # the paragraph break survives the repair
    wiki.update()
    updated = page.read_text(encoding='utf-8')
    assert 'desc:\n  One paragraph.\n\n  Two paragraph.\ntags: []\n' in updated
    assert Wiki(tmp_path).update() == []


def test_update_keeps_keep_chomping_trailing_blanks(tmp_path: pathlib.Path) -> None:
    """A ``|+`` block keeps its trailing blank lines; a plain ``|`` drops them.

    Under keep chomping the trailing newlines are part of the value, so
    they survive; a clip-chomped ``|`` body's trailing blanks are stray
    structure and go.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['keep', 'clip']})

    # a keep-chomping desc keeps its trailing blanks
    keep = tmp_path / 'core' / 'keep.md'
    keep.write_text(
        '---\nname: core/keep\ndesc: |+\n  Text.\n\n\ntags: []\n---\n\n# keep\n\nB.\n',
        encoding='utf-8',
    )
    # a clip-chomping desc drops the same trailing blanks
    clip = tmp_path / 'core' / 'clip.md'
    clip.write_text(
        '---\nname: core/clip\ndesc: |\n  Text.\n\n\ntags: []\n---\n\n# clip\n\nB.\n',
        encoding='utf-8',
    )

    wiki.update()
    assert 'desc: |+\n  Text.\n\n\ntags: []\n' in keep.read_text(encoding='utf-8')
    assert 'desc: |\n  Text.\ntags: []\n' in clip.read_text(encoding='utf-8')
    assert Wiki(tmp_path).update() == []


def test_update_keeps_inline_multiline_scalar_paragraph_break(
    tmp_path: pathlib.Path,
) -> None:
    """A blank inside an inline-value multi-line scalar is content, not stray.

    A plain scalar whose value starts on the key line and continues on
    indented lines folds a blank into a paragraph break, exactly as a
    ``>`` body does -- so the refresh must keep it. The value continues
    while the next line stays indented, which is the signal the repair
    keys on regardless of how the scalar opened.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})

    # author a page whose desc is an inline-value plain multi-line scalar
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        '---\nname: core/design\ndesc: First line\n  continuation\n\n  more text\n'
        'tags: []\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # the embedded paragraph break survives the repair
    wiki.update()
    updated = page.read_text(encoding='utf-8')
    assert 'desc: First line\n  continuation\n\n  more text\ntags: []\n' in updated
    assert Wiki(tmp_path).update() == []


def test_update_keeps_over_indented_block_body_whitespace(
    tmp_path: pathlib.Path,
) -> None:
    """A whitespace-only body line over the block indent keeps its spaces.

    In a ``|`` body a line indented past the block's own indent carries
    content spaces, so the repair re-emits blank lines verbatim rather
    than collapsing them to empty.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})

    # author a block body whose interior line is indented past the block indent
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        '---\nname: core/design\ndesc: |\n  a\n    \n  b\ntags: []\n---\n'
        '\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # the over-indented whitespace line keeps its spaces, not collapsed to empty
    wiki.update()
    updated = page.read_text(encoding='utf-8')
    assert 'desc: |\n  a\n    \n  b\ntags: []\n' in updated
    assert Wiki(tmp_path).update() == []


def test_update_keeps_exotic_key_block_body_blanks(tmp_path: pathlib.Path) -> None:
    """A block body under a key outside the schema keeps its blanks and its slot.

    Frontmatter is user-extensible, so the block-body detection is not
    gated on the schema's field names -- a dotted or otherwise exotic key
    opening a block scalar arms the same body handling -- and the key
    sorts as a custom field, below the known fields.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})

    # author a page carrying a block scalar under a dotted custom key
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        '---\nname: core/design\ndesc: A page.\ncom.example: |\n  One.\n\n  Two.\n'
        'tags: []\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # the custom block body keeps its paragraph break, below the known fields
    wiki.update()
    updated = page.read_text(encoding='utf-8')
    assert 'tags: []\ncom.example: |\n  One.\n\n  Two.\ncreated:' in updated
    assert Wiki(tmp_path).update() == []


def test_update_strands_no_line_from_a_sandwiched_name_comment(
    tmp_path: pathlib.Path,
) -> None:
    """A comment among plain-name continuations survives; no line strands.

    Every plain continuation line is stale value text and goes with the
    refreshed name; a ``# comment`` among them re-emits under the fresh
    one-line name, so nothing is left dangling as a bogus continuation of
    the new value.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})

    # author a page whose stale name spans continuations sandwiching a comment
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        '---\nname: old\n  stale one\n  # authored note\n  stale two\ndesc: A page.\n'
        '---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # the comment survives, both continuation lines go, nothing strands
    wiki.update()
    updated = page.read_text(encoding='utf-8')
    assert 'name: core/design\n  # authored note\ndesc: A page.\n' in updated
    assert 'stale one' not in updated
    assert 'stale two' not in updated
    assert Wiki(tmp_path).update() == []


def test_update_drops_blank_separated_name_continuations(
    tmp_path: pathlib.Path,
) -> None:
    """Continuations across a paragraph break go with the stale name.

    The blank repair keeps a blank whose next line stays indented (it
    reads as multi-line-value content), so the name refresh must consume
    the full extent across it -- post-blank continuations never strand
    under the fresh one-line name, and a comment among them still
    re-emits.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})

    # author a stale name whose continuations span blanks around a comment
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        '---\nname: old\n  stale one\n\n  # authored note\n\n  stale two\n'
        'desc: A page.\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # the full extent goes; the comment re-emits; nothing strands
    wiki.update()
    updated = page.read_text(encoding='utf-8')
    assert 'name: core/design\n  # authored note\ndesc: A page.\n' in updated
    assert 'stale one' not in updated
    assert 'stale two' not in updated
    assert Wiki(tmp_path).update() == []


@pytest.mark.parametrize(
    argnames='shape',
    argvalues=[
        pytest.param('extra: plain value', id='plain-one-line'),
        pytest.param('extra: First line\n  continuation', id='plain-continuation'),
        pytest.param(
            'extra: First\n  middle\n\n  after-break',
            id='plain-paragraph-break',
        ),
        pytest.param(
            'extra:\n  bare body\n\n  after-break',
            id='bare-key-paragraph-break',
        ),
        pytest.param('extra: |\n  One.\n\n  Two.', id='literal-paragraph-break'),
        pytest.param('extra: |-\n  strip-chomp', id='literal-strip-chomp'),
        pytest.param('extra: |+\n  keep\n', id='literal-keep-chomp-tail'),
        pytest.param('extra: |2\n   indented', id='literal-indent-indicator'),
        pytest.param('extra: >\n  folded\n\n  break', id='folded-paragraph-break'),
        pytest.param('extra: >-\n  folded-strip', id='folded-strip-chomp'),
        pytest.param('extra: "quoted\n\n  spanning"', id='double-quoted-spanning'),
        pytest.param("extra: 'single\n\n  spanning'", id='single-quoted-spanning'),
        pytest.param("extra: '|not a block'", id='quoted-pipe-value'),
        pytest.param('extra-key: hyphenated', id='hyphenated-key'),
        pytest.param('com.example: |\n  dotted\n\n  body', id='dotted-key-block'),
        pytest.param('extra: |\n  a\n    \n  b', id='over-indented-ws-line'),
        pytest.param('extra: unicode ✓ value', id='unicode-value'),
        pytest.param('extra: back\\1slash', id='backslash-digit-value'),
    ],
)
def test_update_preserves_authored_yaml_values(
    tmp_path: pathlib.Path,
    shape: str,
) -> None:
    """Authored values survive the repair under a strict YAML reader.

    The repair owns the generated fields (``name``, the
    ``created``/``updated`` stamps) and any cosmetic reshape -- but every
    authored VALUE must parse identically before and after, whatever
    scalar flavor carries it, and the second pass must be a no-op.
    ``yaml.safe_load`` is the oracle, so a repair edit that would change
    what Obsidian or any strict reader sees fails here.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})

    # author a page carrying the shape under test beside normal fields
    page = tmp_path / 'core' / 'design.md'
    text = (
        f'---\nname: core/design\ndesc: A page.\n{shape}\ntags: []\n---\n'
        '\n# design\n\nBody.\n'
    )
    page.write_text(text, encoding='utf-8')

    def parse(content: str) -> dict:
        """Parse the frontmatter mapping with the strict oracle."""
        frontmatter = content.split('---\n')[1]
        return yaml.safe_load(frontmatter)

    # every authored value parses identically after the repair
    before = parse(text)
    wiki.update()
    after = parse(page.read_text(encoding='utf-8'))
    for generated in ('name', 'created', 'updated'):
        before.pop(generated, None)
        after.pop(generated, None)
    assert after == before
    assert Wiki(tmp_path).update() == []


@pytest.mark.parametrize(
    argnames='stale',
    argvalues=[
        pytest.param('name: old', id='plain-one-line'),
        pytest.param('name: old\n  continuation', id='plain-continuation'),
        pytest.param('name: old\n  cont\n\n  more', id='plain-paragraph-break'),
        pytest.param('name: old\n  # note\n\n  more', id='comment-in-run'),
        pytest.param('name: |\n  old\n  broken', id='literal-body'),
        pytest.param('name: >-\n  old\n\n  folded', id='folded-paragraph-break'),
        pytest.param('name:\n  bare body', id='bare-key-body'),
        pytest.param('name: "old\n\n  quoted"', id='double-quoted-spanning'),
        pytest.param('name: old\n  # only a note', id='comment-only-run'),
    ],
)
def test_update_refreshes_any_name_shape_to_the_path(
    tmp_path: pathlib.Path,
    stale: str,
) -> None:
    """Whatever shape a stale ``name:`` takes, the refresh yields the path.

    The name is the one field the repair always regenerates, so the
    oracle here is the OUTPUT: a strict YAML reader must see exactly the
    path-derived name -- never a stranded continuation folded into it or
    unparseable frontmatter -- the sibling fields must survive untouched,
    and the second pass must be a no-op.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})

    # author a page whose name field carries the stale shape under test
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        f'---\n{stale}\ndesc: A page.\ntags: []\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # the refreshed name parses as exactly the path-derived value
    wiki.update()
    frontmatter = page.read_text(encoding='utf-8').split('---\n')[1]
    parsed = yaml.safe_load(frontmatter)
    assert parsed['name'] == 'core/design'
    assert parsed['desc'] == 'A page.'
    assert parsed['tags'] == []
    assert Wiki(tmp_path).update() == []


def test_update_folds_and_preserves_inline_desc(tmp_path: pathlib.Path) -> None:
    """A folded ``desc: >`` joins lines with a space; inline text is not dropped.

    ``>`` is the YAML folded scalar (newlines collapse to spaces), and inline
    text on a ``|``/``>`` header line is the value when no indented body
    follows -- both must propagate to the parent index intact.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['folded', 'inline']})

    # a folded desc spread across two lines
    (tmp_path / 'core' / 'folded.md').write_text(
        '---\nname: folded\ndesc: >\n  alpha beta\n  gamma delta.\n'
        '---\n\n# folded\n\nBody.\n',
        encoding='utf-8',
    )
    # inline text on the indicator line, no indented body
    (tmp_path / 'core' / 'inline.md').write_text(
        '---\nname: inline\ndesc: | inline summary here.\n---\n\n# inline\n\nBody.\n',
        encoding='utf-8',
    )

    # both descriptions propagate to the parent index, folded onto one line
    wiki.update()
    core_index = (tmp_path / 'core' / '_index.md').read_text(encoding='utf-8')
    assert 'alpha beta gamma delta.' in core_index
    assert 'inline summary here.' in core_index


@pytest.mark.parametrize(
    argnames='shape',
    argvalues=[
        'desc: Explains the first half.\n  And the second half.',
        "desc: 'Explains the first half.\n  And the second half.'",
        'desc: "Explains the first half.\n  And the second half."',
        'desc:\n  Explains the first half.\n  And the second half.\n  # authored note',
        'desc:  \n  Explains the first half.\n  And the second half.',
        'desc: |\n  Explains the first half.\n  And the second half.',
    ],
    ids=[
        'inline-continuation',
        'single-quoted-spanning',
        'double-quoted-spanning',
        'bare-key-with-comment',
        'bare-key-trailing-spaces',
        'literal-block',
    ],
)
def test_update_propagates_every_multi_line_desc_shape(
    tmp_path: pathlib.Path,
    shape: str,
) -> None:
    """Every multi-line desc shape propagates its whole text to the parent row.

    A plain scalar continuing below the key line, a quoted scalar spanning
    lines, a bare key over a body (with a trailing comment or trailing
    spaces on the key line) and a literal block all carry the same two
    sentences; the parent row reads both, no comment text leaks into it,
    lint is clean, and the second update is a no-op.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        f'---\nname: core/design\n{shape}\ntags: []\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # the parent row carries both sentences (one line or two) and no comment
    wiki.update()
    index = (tmp_path / 'core' / '_index.md').read_text(encoding='utf-8')
    rows = ' '.join(index.split('\n\n***')[0].split())
    assert (
        '[[core/design|design]]: Explains the first half. And the second half.' in rows
    )
    assert 'authored note' not in index
    assert Wiki(tmp_path).lint() == []
    assert Wiki(tmp_path).update() == []


def test_update_preserves_prose_above_delimiter(tmp_path: pathlib.Path) -> None:
    """Prose placed above the '***' delimiter is preserved, not silently dropped.

    Everything between the H1 and the first link/delimiter must survive
    re-render even though it matches neither a link nor a continuation line.
    """
    wiki = _make_wiki(tmp_path, folders={'notes': ['readme']})

    # insert prose between the H1 and the first generated link
    index_path = tmp_path / 'notes' / '_index.md'
    head, sep, tail = index_path.read_text(encoding='utf-8').partition('# notes\n')
    rewritten = f'{head}{sep}\nPreamble prose above the delimiter.\n{tail}'
    index_path.write_text(rewritten, encoding='utf-8')

    # the prose survives the update round-trip
    wiki.update()
    assert 'Preamble prose above the delimiter.' in index_path.read_text(
        encoding='utf-8'
    )


def test_update_preserves_prose_below_delimiter_above_h1(
    tmp_path: pathlib.Path,
) -> None:
    """Prose placed *before* the H1 is folded in once, not duplicated as an H1.

    A lead paragraph above the title leaves the regenerated H1 mid-preamble;
    update must drop that single H1 (wherever it sits) and keep exactly one,
    preserving the prose below ``***`` and staying idempotent.
    """
    wiki = _make_wiki(tmp_path, folders={'notes': ['readme']})

    # place prose between the closing frontmatter '---' and the H1
    index_path = tmp_path / 'notes' / '_index.md'
    head, sep, tail = index_path.read_text(encoding='utf-8').partition('# notes\n')
    rewritten = f'{head}Lead paragraph before the title.\n\n{sep}{tail}'
    index_path.write_text(rewritten, encoding='utf-8')

    # update keeps exactly one H1, preserves the prose, and is idempotent
    wiki.update()
    first = index_path.read_text(encoding='utf-8')
    assert first.count('# notes') == 1
    assert 'Lead paragraph before the title.' in first
    wiki.update()
    assert index_path.read_text(encoding='utf-8') == first


# ------ broken links and notices


def test_update_broken_links(tmp_path: pathlib.Path) -> None:
    """Update prunes a broken link, announcing the removal.

    The filesystem is the source of truth: a deleted target takes its
    row with it (git carries the history), so a custodian deletion never
    leaves a dangle for the next merge to trip on.
    """
    # build a populated wiki with one folder and page
    wiki = _make_wiki(tmp_path, folders={'data': ['report']})

    # delete the page to create a broken link
    (tmp_path / 'data' / 'report.md').unlink()

    # update prunes the row, naming the removal
    notices = _capture_notices(wiki)
    wiki.update()
    index = (tmp_path / 'data' / '_index.md').read_text(encoding='utf-8')
    assert 'report' not in index
    err = '\n'.join(event.description for event in notices)
    assert 'Pruned link: [[data/report|report]]' in err

    # the converged tree has nothing left to prune
    notices.clear()
    assert wiki.update() == []
    assert not any('Pruned link:' in event.description for event in notices)


def test_update_emits_every_notice(tmp_path: pathlib.Path) -> None:
    """Core update emits every notice line; output modes are the CLI's job.

    The library layer stays pure detail -- no caps, no thresholds, no
    memory across runs -- so the CLI's condensed default (one count line
    per category) always aggregates from complete information.
    """
    pages = [f'page{i}' for i in range(8)]
    wiki = _make_wiki(tmp_path, folders={'core': pages})
    for page in pages:
        (tmp_path / 'core' / f'{page}.md').unlink()
    notices = _capture_notices(wiki)

    # every pruned link is announced individually, no caps or thresholds
    wiki.update()
    detailed = [
        event.description
        for event in notices
        if event.description.startswith('Pruned link:')
    ]
    assert len(detailed) == len(pages)


def test_update_announces_created_index(tmp_path: pathlib.Path) -> None:
    """An auto-created index is announced with a fill-in-desc hint.

    Every new directory otherwise costs a silent placeholder that the next
    lint nags about; naming the created index at creation time (alongside
    the ``New link:`` notices) puts the fill step where the work happened.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    orphan = tmp_path / 'orphan'
    orphan.mkdir()
    (orphan / 'note.md').write_text(
        '---\nname: note\ndesc: A note.\n---\n\n# note\n\nSome text here.\n',
        encoding='utf-8',
    )
    notices = _capture_notices(wiki)

    # the created index is named with the fill hint; a re-run stays quiet
    wiki.update()
    err = '\n'.join(event.description for event in notices)
    assert 'New index: orphan/_index.md (fill in its desc)' in err
    notices.clear()
    wiki.update()
    assert 'New index:' not in '\n'.join(event.description for event in notices)


def test_update_announces_adoption(tmp_path: pathlib.Path) -> None:
    """Adopting a bare page is announced, naming the page and seeded title.

    Adoption rewrites the file wholesale -- frontmatter added, H1
    rewritten -- so the act is named when it happens, saying whether an
    authored H1 was preserved through a seeded ``title:``; a converged
    re-run stays quiet.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    (tmp_path / 'core' / 'titled.md').write_text(
        '# The Q3 Budget\n\nBody prose.\n',
        encoding='utf-8',
    )
    (tmp_path / 'core' / 'plain.md').write_text('Body prose only.\n', encoding='utf-8')
    notices = _capture_notices(wiki)

    # each adoption is announced once, saying whether a title was seeded
    wiki.update()
    err = '\n'.join(event.description for event in notices)
    assert (
        'Adopted bare page: core/titled.md'
        ' (frontmatter added; title: seeded from its H1)'
    ) in err
    assert 'Adopted bare page: core/plain.md (frontmatter added)' in err

    # a converged re-run stays quiet
    notices.clear()
    wiki.update()
    assert 'Adopted' not in '\n'.join(event.description for event in notices)


def test_update_announces_desc_overwrite(tmp_path: pathlib.Path) -> None:
    """A diverged index-side desc is reverted with a notice, never silently.

    The child's frontmatter ``desc`` is the source of truth: update
    regenerates the link line from it, so an index-side hand-edit is
    overwritten on the next run -- announced, naming the entry and the
    place to edit.
    """
    wiki = _make_wiki(tmp_path, folders={'notes': ['readme']})
    index_path = tmp_path / 'notes' / '_index.md'

    # first-time propagation (a new link, seeded '...') stays quiet
    (tmp_path / 'notes' / 'fresh.md').write_text(
        '---\nname: fresh\ndesc: A fresh page.\n---\n\n# fresh\n\nText.\n',
        encoding='utf-8',
    )
    notices = _capture_notices(wiki)
    wiki.update()
    assert 'Overwrote desc:' not in '\n'.join(event.description for event in notices)

    # hand-edit the index-side desc away from the page frontmatter desc
    content = index_path.read_text(encoding='utf-8')
    index_path.write_text(
        content.replace('The readme page.', 'Hand-edited description.'),
        encoding='utf-8',
    )

    # the revert is announced, naming the entry and the place to edit
    notices.clear()
    wiki.update()
    err = '\n'.join(event.description for event in notices)
    assert (
        'Overwrote desc: [[notes/readme|readme]] in notes/_index.md'
        ' (the page frontmatter desc wins; edit it in notes/readme.md)'
    ) in err
    final = index_path.read_text(encoding='utf-8')
    assert 'The readme page.' in final
    assert 'Hand-edited description.' not in final

    # a converged re-run stays quiet
    notices.clear()
    wiki.update()
    assert 'Overwrote desc:' not in '\n'.join(event.description for event in notices)


def test_desc_overwrite_names_the_file_of_a_page_beside_its_namesake(
    tmp_path: pathlib.Path,
) -> None:
    """The overwrite notice names the real file of a page that links by full name.

    ``Makefile.md`` beside ``Makefile`` links as ``Makefile.md``, suffix
    included, so the place to edit is the target as written: the target
    plus ``.md`` names no file.
    """
    wiki = _make_wiki(tmp_path, folders={'tools': []})
    (tmp_path / 'tools' / 'Makefile').write_text('all:\n', encoding='utf-8')
    (tmp_path / 'tools' / 'Makefile.md').write_text(
        '---\nname: tools/Makefile.md\ndesc: Documentation for the build.\n---\n\n'
        '# tools/Makefile.md\n\nBuild docs.\n',
        encoding='utf-8',
    )
    wiki.update()

    # hand-edit the page's row away from its frontmatter desc
    index_path = tmp_path / 'tools' / '_index.md'
    content = index_path.read_text(encoding='utf-8')
    index_path.write_text(
        content.replace('Documentation for the build.', 'Hand-edited description.'),
        encoding='utf-8',
    )

    # the revert names the file that exists
    notices = _capture_notices(wiki)
    wiki.update()
    err = '\n'.join(event.description for event in notices)
    assert (
        'Overwrote desc: [[tools/Makefile.md|Makefile.md]] in tools/_index.md'
        ' (the page frontmatter desc wins; edit it in tools/Makefile.md)'
    ) in err


def test_placeholder_child_desc_never_propagates(tmp_path: pathlib.Path) -> None:
    """A child carrying the ``...`` placeholder propagates nothing.

    Propagation is what makes the child's ``desc`` the source of truth,
    but the placeholder is the absence of one: porting it would erase
    the parent's row description on every reminted index. The row keeps
    what it has instead, with nothing pending, until the child's own
    ``desc`` is authored -- the child's ``Needs desc`` note is the
    signal in the meantime.
    """
    wiki = _make_wiki(tmp_path, folders={'notes': ['readme']})
    root_index = tmp_path / '_index.md'
    notes_index = tmp_path / 'notes' / '_index.md'

    # delete the folder index: the reminted one carries the placeholder
    notes_index.unlink()
    wiki.update()
    assert 'desc: ...' in notes_index.read_text(encoding='utf-8')

    # the parent row keeps the description it had, and the tree is converged
    assert '[[notes/_index|notes/]]: The notes section.' in root_index.read_text(
        encoding='utf-8'
    )
    assert Wiki(tmp_path).update(check=True) == []

    # an authored child desc resumes propagation
    reminted = notes_index.read_text(encoding='utf-8')
    notes_index.write_text(
        reminted.replace('desc: ...', 'desc: The reminted section.'),
        encoding='utf-8',
    )
    Wiki(tmp_path).update()
    assert '[[notes/_index|notes/]]: The reminted section.' in root_index.read_text(
        encoding='utf-8'
    )


# ------ convergence and scoping


def test_update_trailing_whitespace_desc_converges_quietly(
    tmp_path: pathlib.Path,
) -> None:
    """A block-scalar desc with trailing spaces converges without notices.

    ``format.parse_index`` never preserves trailing spaces, so the
    propagated desc is normalized on the write side -- otherwise every
    converged run would re-announce a phantom overwrite.
    """
    wiki = _make_wiki(tmp_path, folders={'notes': ['readme']})
    # author a desc whose first continuation line carries trailing spaces
    (tmp_path / 'notes' / 'padded.md').write_text(
        '---\nname: padded\ndesc: |\n  First line   \n  second line.\n'
        '---\n\n# padded\n\nText.\n',
        encoding='utf-8',
    )
    wiki.update()
    notices = _capture_notices(wiki)

    # the desc propagates rstripped -- no trailing spaces reach the index
    text = (tmp_path / 'notes' / '_index.md').read_text(encoding='utf-8')
    assert '[[notes/padded|padded]]: First line\nsecond line.' in text

    # a converged re-run stays quiet and writes nothing
    assert wiki.update() == []
    assert 'Overwrote desc:' not in '\n'.join(event.description for event in notices)


def test_update_rewrapped_desc_converges_quietly(
    tmp_path: pathlib.Path,
) -> None:
    """A link desc rewrapped in the index converges without changes.

    Line breaks inside a link desc are formatter-owned: a row whose
    desc matches the page frontmatter up to newlines is already
    converged, so update keeps the index's own wrapping and reverts
    only content changes.
    """
    wiki = _make_wiki(tmp_path, folders={'notes': ['readme']})
    index_path = tmp_path / 'notes' / '_index.md'
    (tmp_path / 'notes' / 'wrapped.md').write_text(
        '---\nname: wrapped\ndesc: A deliberately long description that a'
        ' formatter would wrap onto two lines.\n---\n\n# wrapped\n\nText.\n',
        encoding='utf-8',
    )
    wiki.update()

    # rewrap the row in the index the way a 72-column formatter would
    content = index_path.read_text(encoding='utf-8')
    single = (
        '[[notes/wrapped|wrapped]]: A deliberately long description that a'
        ' formatter would wrap onto two lines.'
    )
    wrapped = (
        '[[notes/wrapped|wrapped]]: A deliberately long description that a\n'
        'formatter would wrap onto two lines.'
    )
    assert single in content
    index_path.write_text(content.replace(single, wrapped), encoding='utf-8')
    notices = _capture_notices(wiki)

    # the rewrapped row is converged: no notice, no write, breaks kept
    assert wiki.update() == []
    assert 'Overwrote desc:' not in '\n'.join(event.description for event in notices)
    assert wrapped in index_path.read_text(encoding='utf-8')


def test_update_blank_line_in_desc_row_converges_quietly(
    tmp_path: pathlib.Path,
) -> None:
    """A formatter-inserted blank line inside a link desc converges quietly.

    Blank lines are formatter-owned the same as line breaks: mdformat inserts
    a blank line before a block in a propagated desc, so the fold-compare must
    collapse whitespace runs -- otherwise the double break reads as a content
    change and update churns a spurious overwrite every run.
    """
    wiki = _make_wiki(tmp_path, folders={'notes': ['readme']})
    index_path = tmp_path / 'notes' / '_index.md'
    (tmp_path / 'notes' / 'multi.md').write_text(
        '---\nname: multi\ndesc: A first clause and a second clause.\n---\n'
        '\n# multi\n\nText.\n',
        encoding='utf-8',
    )
    wiki.update()

    # a formatter inserts a blank line inside the row's desc continuation
    content = index_path.read_text(encoding='utf-8')
    single = '[[notes/multi|multi]]: A first clause and a second clause.'
    with_blank = '[[notes/multi|multi]]: A first clause and\n\na second clause.'
    assert single in content
    index_path.write_text(content.replace(single, with_blank), encoding='utf-8')
    notices = _capture_notices(wiki)

    # the blank-line row is converged: no overwrite notice, no churn
    assert wiki.update() == []
    assert 'Overwrote' not in '\n'.join(event.description for event in notices)


def test_update_converges_on_wrap_mangled_desc(tmp_path: pathlib.Path) -> None:
    """A wrap-mangled desc propagates verbatim, converges, and stays flagged.

    Update owns propagation, not mending: the dangling line break flows
    into the index link row as-is, a second update is a byte no-op, and
    the artifact stays lint's to flag in page and index alike.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'design.md'
    index = tmp_path / 'core' / '_index.md'
    page.write_text(
        page.read_text(encoding='utf-8').replace(
            'desc: The design page.',
            'desc: |\n  supports twenty-\n  class workloads.',
        ),
        encoding='utf-8',
    )
    wiki.update()

    # the mangled break lands in the link row and the run converges
    text = index.read_text(encoding='utf-8')
    assert '[[core/design|design]]: supports twenty-\nclass workloads.' in text
    assert wiki.update() == []
    assert index.read_text(encoding='utf-8') == text

    # lint flags the artifact in both files
    issues = wiki.lint()
    assert any(issue.startswith('core/design.md: Hyphen dangle') for issue in issues)
    assert any(issue.startswith('core/_index.md: Hyphen dangle') for issue in issues)


def test_update_converges_on_every_grammar_shape(tmp_path: pathlib.Path) -> None:
    """Every grammar shape of every authored field converges in one update.

    Churn as an engine property: a page whose ``name``, ``title``,
    ``desc``, and ``category`` all take one scalar shape is repaired
    once, the second run is a byte no-op, and lint reports no repair
    still pending -- so no shape makes the reader and the repair disagree
    about what the page says.
    """
    wiki = _make_wiki(tmp_path, folders={'core': []})
    for shape in grammar():
        stem = '-'.join(shape).replace('|', 'literal').replace('>', 'folded')
        stem = stem.replace('+', 'plus')
        lines = ['---']
        for key in ('name', 'title', 'desc', 'category', 'created', 'updated'):
            lines.extend(field_lines(key, *shape))
        lines.extend(['---', '', f'# {stem}', '', 'Body.', ''])
        (tmp_path / 'core' / f'{stem}.md').write_text(
            '\n'.join(lines), encoding='utf-8'
        )

    # one update repairs every page; the second is a no-op with nothing pending
    # and no block the tool left in a shape a strict reader rejects
    wiki.update()
    assert Wiki(tmp_path).update() == []
    pending = {
        'requires_update',
        'malformed_frontmatter',
        'truncated_index',
        'invalid_yaml',
    }
    assert [issue for issue in Wiki(tmp_path).lint() if issue.kind in pending] == []


@pytest.mark.parametrize('scope', ['missing/..', 'alias'])
def test_update_refuses_an_unreachable_scope(
    tmp_path: pathlib.Path,
    scope: str,
) -> None:
    """A missing folder before ``..`` must never turn a scope into a root update."""
    wiki = _make_wiki(tmp_path)
    draft = tmp_path / 'draft.md'
    draft.write_bytes(b'Draft.\n')
    (tmp_path / 'alias').symlink_to('missing/..', target_is_directory=True)
    with pytest.raises(FileNotFoundError, match='Wiki folder not found'):
        wiki.update(scope)
    assert draft.read_bytes() == b'Draft.\n'

    (tmp_path / 'missing').mkdir()
    assert 'draft.md' in wiki.update(scope)


def test_update_scoped(tmp_path: pathlib.Path) -> None:
    """Scoped update only modifies the specified subtree.

    The counts refresh after a scoped write still covers the whole
    wiki, so the untouched sibling stays counted beside the new page.
    """
    # build a populated wiki with two sibling folders
    folders = {
        'core': ['design'],
        'api': ['endpoints'],
    }
    wiki = _make_wiki(tmp_path, folders=folders)

    # capture the out-of-scope sibling's bytes to prove scoping skips it
    api_files = [tmp_path / 'api' / '_index.md', tmp_path / 'api' / 'endpoints.md']
    before = [path.read_bytes() for path in api_files]

    # add a new page to core only
    (tmp_path / 'core' / 'new_page.md').write_text(
        '---\nname: new_page\ndesc: New.\n---\n\n# new_page\n\nNew content.\n',
        encoding='utf-8',
    )

    # scoped update to core reports the new page, and only core files
    updated = wiki.update(name='core')
    assert 'core/new_page.md' in updated
    for path in updated:
        assert 'core' in path

    # the out-of-scope sibling files are byte-identical
    assert [path.read_bytes() for path in api_files] == before

    # the counts refresh covers the whole wiki, not only the scope
    counts = json.loads(
        (tmp_path / '.wiki' / 'cache' / 'word_counts.json').read_text(encoding='utf-8')
    )
    assert sorted(counts) == [
        '_index.md',
        'api/_index.md',
        'api/endpoints.md',
        'core/_index.md',
        'core/design.md',
        'core/new_page.md',
    ]


def test_reclaimed_index_keeps_link_shaped_continuation(
    tmp_path: pathlib.Path,
) -> None:
    r"""A mangled-delimiter reclaim never promotes an escaped continuation.

    The reclaim undoes formatter escapes only for the leading-escape
    damage shapes (``\[\[`` / ``\[[``); a healthy continuation escapes
    inside its brackets (``[\[``), so unescaping it too would invent a
    link the folder never expected -- a phantom broken-link entry that
    survives every later update until pruned by hand.
    """
    wiki = _make_wiki(tmp_path, folders={'sub': ['child']})
    # a root page the continuation names, and a child desc continuing
    # onto a link-shaped second line
    (tmp_path / 'other.md').write_text(
        '---\nname: other\ndesc: Another page.\n---\n\n# other\n\nText.\n',
        encoding='utf-8',
    )
    (tmp_path / 'sub' / 'child.md').write_text(
        '---\nname: child\ndesc: |\n  A child page.\n'
        '  [[other|link]]: looks like a link.\n'
        '---\n\n# child\n\nBody.\n',
        encoding='utf-8',
    )
    wiki.update()
    index_path = tmp_path / 'sub' / '_index.md'
    text = index_path.read_text(encoding='utf-8')
    assert '[\\[other|link]]: looks like a link.' in text

    # rewrite the delimiter the way a formatter hook would
    index_path.write_text(text.replace('***', '---'), encoding='utf-8')

    # the reclaim keeps the escape as desc text: no phantom [[other|link]]
    wiki.update()
    repaired = index_path.read_text(encoding='utf-8')
    assert '[\\[other|link]]: looks like a link.' in repaired
    assert '[[other|link]]' not in repaired
    assert wiki.update() == []
    assert wiki.lint() == []


def test_body_edits_never_dirty_the_tree(tmp_path: pathlib.Path) -> None:
    """A body edit rewrites nothing: no count churn, no ancestor cascade.

    Derived counts live in the cache, not frontmatter, so growing a deep
    page leaves the page and every ancestor index byte-identical
    (``updated:`` included) while map reads the new count through the
    cache's lazy mtime-based recompute.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design'], 'core/store': ['db']})
    assert wiki.lint() == []
    indexes = [
        tmp_path / '_index.md',
        tmp_path / 'core' / '_index.md',
        tmp_path / 'core' / 'store' / '_index.md',
    ]
    before = [path.read_bytes() for path in indexes]
    # grow a deep page's body (an ordinary hand edit)
    db = tmp_path / 'core' / 'store' / 'db.md'
    db.write_text(
        db.read_text(encoding='utf-8').replace('Content for db.', 'word ' * 40),
        encoding='utf-8',
    )

    # the tree stays converged -- nothing flagged, nothing rewritten
    assert wiki.lint() == []
    assert wiki.update() == []
    assert [path.read_bytes() for path in indexes] == before
    # map reflects the new count anyway (H1 = 2 words, plus the 40)
    assert 'db (42)' in wiki.map()


# ------ frontmatter repair


@page_index
def test_update_fills_blank_frontmatter_values(
    tmp_path: pathlib.Path,
    kind: str,
) -> None:
    """Blank ``desc:``/``created:``/``updated:`` values are filled, not skipped.

    A present-but-empty key satisfies a naive add-if-missing guard, so a
    blank ``created:`` would never be stamped (and would pass lint) while a
    blank ``desc:`` would silently skip both lint branches. Update must fill
    each in place -- exactly once, never appending a duplicate key.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})

    # author frontmatter whose keys are present but blank
    if kind == 'page':
        target = tmp_path / 'core' / 'design.md'
        target.write_text(
            '---\nname: design\ndesc:\ncreated:\nupdated:\n---\n\n# design\n\nBody.\n',
            encoding='utf-8',
        )
    else:
        target = tmp_path / 'core' / '_index.md'
        target.write_text(
            '---\nname: core\ndesc:\ncreated:\nupdated:\n---\n\n'
            '# core\n\n***\n\nOverview of core.\n',
            encoding='utf-8',
        )
    wiki.update()
    text = target.read_text(encoding='utf-8')

    # timestamps are stamped with the run's clock, the desc placeholder restored
    assert re.search(r'^created: \S', text, re.M)
    assert re.search(r'^updated: \S', text, re.M)
    assert 'desc: ...' in text

    # each key appears exactly once (filled in place, never appended again)
    for key in ('desc', 'created', 'updated'):
        assert len(re.findall(rf'^{key}:', text, re.M)) == 1

    # the fill is idempotent
    assert wiki.update() == []


@pytest.mark.parametrize(
    argnames='body',
    argvalues=[
        'Just a sentence.',
        '- a\n- b',
        'name:core/design',
        '[a,\ndesc: no period]',
        '"quoted\nupdated: 2020-01-01T00:00:00Z\n"',
    ],
    ids=[
        'prose',
        'list',
        'missing-space',
        'flow-list-with-key-text',
        'quoted-key-lines',
    ],
)
def test_update_leaves_a_non_mapping_block_untouched(
    tmp_path: pathlib.Path,
    body: str,
) -> None:
    """A block that is valid YAML but not ``key: value`` pairs is kept as written and named.

    A bare sentence, a list, a ``name:core/design`` typo, or a quoted
    sentence wrapped over a line shaped like an ``updated:`` stamp composes
    to a scalar or sequence root with no fields to read or repair; appending
    ``name:``, ``desc:``, and stamps under the text would leave a block no
    reader accepts, and writing them inside the quotes would leave a scalar
    still, with no fields to read. Update keeps the page and the index
    byte-identical and names each with its reason, lint reports the block on
    its first line as the strict reader's finding alone, and the next update
    finds nothing to do.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'design.md'
    index = tmp_path / 'core' / '_index.md'
    authored_page = f'---\n{body}\n---\n\n# design\n\nBody.\n'
    authored_index = f'---\n{body}\n---\n\n# core\n\n***\n\nProse.\n'
    page.write_text(authored_page, encoding='utf-8')
    index.write_text(authored_index, encoding='utf-8')

    # update names both files and rewrites neither
    notices = _capture_notices(wiki)
    wiki.update()
    err = '\n'.join(event.description for event in notices)
    assert 'Malformed frontmatter (not a key: value mapping) in core/design.md' in err
    assert 'Malformed frontmatter (not a key: value mapping) in core/_index.md' in err
    assert page.read_text(encoding='utf-8') == authored_page
    assert index.read_text(encoding='utf-8') == authored_index
    # lint names each block on its first line, and the next update is a no-op
    issues = [issue for issue in Wiki(tmp_path).lint() if issue.kind == 'invalid_yaml']
    assert sorted(issue.fields['path'] for issue in issues) == [
        'core/_index.md',
        'core/design.md',
    ]
    for issue in issues:
        assert issue.fields['line'] == 1
        assert issue.fields['reason'] == 'frontmatter is not a mapping'
        assert 'no strict reader finds key: value pairs in it' in issue
    # a body with no fields reads none: no other finding, no field match
    kinds = {
        issue.kind
        for issue in Wiki(tmp_path).lint()
        if issue.fields['path'] in ('core/design.md', 'core/_index.md')
    }
    assert kinds == {'invalid_yaml'}
    assert Wiki(tmp_path).match('period', field='desc') == []
    assert Wiki(tmp_path).update() == []
    assert page.read_text(encoding='utf-8') == authored_page
    assert index.read_text(encoding='utf-8') == authored_index


@pytest.mark.parametrize(
    argnames=('body', 'desc'),
    argvalues=[
        ('{name: x, desc: Flow.}', 'Flow.'),
        ('  name: x\n  desc: Indented.', 'Indented.'),
        ('? name\n: x\ndesc: Explicit.', 'Explicit.'),
        ('&k desc: Aliased.\n*k : Second.', 'Aliased.'),
        ('desc: Merged.\n<<: {tags: []}', 'Merged.'),
        ('desc: Broken' + chr(0x85) + 'title: T', 'Broken'),
    ],
    ids=[
        'flow-mapping',
        'indented-mapping',
        'explicit-key',
        'alias-key',
        'merge-key',
        'two-keys-one-line',
    ],
)
def test_update_leaves_an_unaddressable_block_untouched(
    tmp_path: pathlib.Path,
    body: str,
    desc: str,
) -> None:
    """A mapping whose key lines the writers cannot place is kept as written, named, and linted.

    The byte-level repair refreshes, fills, and reorders column-0 key
    lines; a flow mapping, an indented mapping, an explicit key, an alias
    used as a key, a merge key, or two keys on one line (a NEL the parser
    breaks on) leaves it none to edit safely, so appending fields would
    leave a block no reader accepts. Update keeps the page byte-identical
    and names it, lint reports it as malformed, and the parser still reads
    its fields into the parent row.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'design.md'
    authored = f'---\n{body}\n---\n\n# design\n\nBody.\n'
    page.write_text(authored, encoding='utf-8')

    # update names the page and rewrites nothing; lint reports it
    notices = _capture_notices(wiki)
    wiki.update()
    err = '\n'.join(event.description for event in notices)
    assert (
        'Malformed frontmatter (keys are not column-0 key: value lines) in core/design.md'
        in err
    )
    assert page.read_text(encoding='utf-8') == authored
    kinds = [
        issue.kind
        for issue in Wiki(tmp_path).lint()
        if issue.fields['path'] == 'core/design.md'
    ]
    assert 'malformed_frontmatter' in kinds
    index = (tmp_path / 'core' / '_index.md').read_text(encoding='utf-8')
    assert f'[[core/design|design]]: {desc}' in index
    assert Wiki(tmp_path).update() == []


@pytest.mark.parametrize(
    argnames=('stamp', 'expected'),
    argvalues=[
        ('updated: &u 2026-01-01T00:00:00Z\nzz: *u', r'^updated: &u \S+\nzz: \*u$'),
        ('created: \'\'\nupdated: "" # c', r'^created: \S+Z\nupdated: \S+Z # c$'),
        (
            'created: &c\nupdated: 2026-01-01T00:00:00Z',
            r'^created: &c \S+\nupdated: \S+$',
        ),
    ],
    ids=['anchored-restamp', 'quoted-empty', 'anchored-null'],
)
def test_update_stamps_keep_their_anchors(
    tmp_path: pathlib.Path, stamp: str, expected: str
) -> None:
    """A stamp's anchor stays on the fresh value, and a quoted-empty or anchored-null stamp is filled.

    Dropping the anchor from a re-stamped ``updated:`` would strand every
    alias of it; the properties ride onto the new stamp instead, and the
    block a strict reader accepted stays accepted.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        f'---\nname: wrong\ndesc: A page.\n{stamp}\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # one update converges on a block the installed strict reader still accepts
    wiki.update()
    frontmatter = page.read_text(encoding='utf-8').split('---\n')[1]
    assert re.search(expected, frontmatter, re.M), frontmatter
    assert format.frontmatter_issues(f'---\n{frontmatter}---') == []
    assert Wiki(tmp_path).update() == []


def test_update_rows_read_the_repaired_child(tmp_path: pathlib.Path) -> None:
    """A parent row reads the child's repaired frontmatter, so it converges in the same run.

    A child whose repair changes what the reader returns -- a block the
    name refresh makes parseable, a stray blank the repair drops under an
    inline value -- would otherwise feed the parent its pre-repair text
    and the row would catch up a run late.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['flip', 'blank']})
    (tmp_path / 'core' / 'flip.md').write_text(
        "---\nname: 'it's gamma.'\ndesc: D.\ncategory: # head note\n  Cat.\n---\n\n"
        '# flip\n\nBody.\n',
        encoding='utf-8',
    )
    (tmp_path / 'core' / 'blank.md').write_text(
        "---\nname: blank\ndesc: >gt it's.\n   \n---\n\n# blank\n\nBody.\n",
        encoding='utf-8',
    )

    # the first update writes the rows the repaired children read as
    wiki.update()
    index = (tmp_path / 'core' / '_index.md').read_text(encoding='utf-8')
    assert '[[core/flip|[Cat.] flip]]: D.' in index
    assert Wiki(tmp_path).update() == []


def test_update_converges_when_the_restamp_drops_the_only_alias(
    tmp_path: pathlib.Path,
) -> None:
    """An alias sitting alone on ``updated:`` pins the order only until the re-stamp replaces it.

    The written block carries no alias, so the write orders it as the
    next run would have, and the next run is a no-op.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        '---\ncreated: &c 2026-01-01T00:00:00Z\nupdated: *c\ndesc: A.\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # one update lands the canonical order with a plain stamp
    wiki.update()
    frontmatter = page.read_text(encoding='utf-8').split('---\n')[1]
    assert re.match(
        r'name: core/design\ndesc: A.\ncreated: &c \S+\nupdated: \S+\n$', frontmatter
    )
    assert Wiki(tmp_path).update() == []


def test_update_drops_a_bom_opening_the_body(tmp_path: pathlib.Path) -> None:
    """A UTF-8 BOM after the opening fence goes, so the key it rode on stays a top-level key.

    Left on its line, the order pass could move the BOM mid-block, where
    the C loader nests the key under its neighbor.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'design.md'
    bom = chr(0xFEFF)
    page.write_text(
        f'---\n{bom}created: 2026-01-01T00:00:00Z\na.b: x\ndesc: A.\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # one update converges with created a top-level stamp and no BOM
    wiki.update()
    text = page.read_text(encoding='utf-8')
    assert bom not in text
    assert format.frontmatter_issues(text.split('\n---\n')[0] + '\n---') == []
    assert format.read_frontmatter_field(text.split('\n---\n')[0] + '\n---', 'created')
    assert Wiki(tmp_path).update() == []


@pytest.mark.parametrize(
    argnames='line',
    argvalues=['updated:X', 'desc:needle text', 'name:core/design'],
    ids=['stamp', 'desc', 'name'],
)
def test_update_converges_on_a_key_missing_its_space(
    tmp_path: pathlib.Path, line: str
) -> None:
    """A ``key:value`` line with no space after the colon is not a key to any grammar.

    YAML reads it as text, and so does the wiki's line grammar for the
    repair, the field order, and ``match --field`` alike, so the repair
    inserts the field it does not see and the block converges in one
    update -- lint names the invalid line, and the author's fix is one
    space.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        f'---\nname: core/design\n{line}\ncreated: 2026-01-01T00:00:00Z\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # one update converges; lint keeps naming the line as invalid YAML
    wiki.update()
    assert Wiki(tmp_path).update() == []
    kinds = {
        issue.kind
        for issue in Wiki(tmp_path).lint()
        if issue.fields['path'] == 'core/design.md'
    }
    assert 'invalid_yaml' in kinds
    assert 'requires_update' not in kinds


def test_update_restamps_with_the_stamp_comments(tmp_path: pathlib.Path) -> None:
    """The ``updated:`` re-stamp keeps the key line's tail comment and the comment lines under it.

    A comment carrying a Unicode line separator is one comment line to
    the wiki (a strict reader breaks the line there, which lint names),
    so the re-stamp never splits it and swallows the closing fence.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'design.md'
    separator = chr(0x2028)
    page.write_text(
        '---\nname: wrong\ndesc: A page.\nupdated: 2026-01-01T00:00:00Z # by hand\n'
        f'  # note{separator}more\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # the rewrite re-stamps and both comments ride along; the block stays closed
    wiki.update()
    frontmatter, body = page.read_text(encoding='utf-8').split('\n---\n')
    assert re.search(
        rf'^updated: \S+ # by hand\n  # note{separator}more$', frontmatter, re.M
    )
    assert body.startswith('\n# core/design\n')
    kinds = {issue.kind for issue in Wiki(tmp_path).lint()}
    assert kinds <= {'invalid_yaml'}
    assert Wiki(tmp_path).update() == []


@pytest.mark.parametrize('field', ['created', 'updated'])
def test_update_keeps_a_bare_key_stamp_body(tmp_path: pathlib.Path, field: str) -> None:
    """A stamp continued on an indented line is a value, never a blank to stamp over.

    ``created:`` over an indented stamp is a plain multi-line scalar; a
    repair that read the bare key line as blank would stamp the run's
    clock onto it and strand the authored stamp below, where a strict
    reader folds both into one unparseable value. ``created:`` keeps its
    body, and ``updated:`` -- re-stamped on every real write -- is
    replaced as one line, body included, while the comment line under it
    rides along.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'design.md'
    stamp = '2026-07-24T20:35:56Z'
    page.write_text(
        f'---\nname: core/design\ndesc: A page.\n{field}:\n  {stamp}\n  # hand note\n'
        '---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # the authored stamp is kept whole or replaced whole, never split
    wiki.update()
    frontmatter = page.read_text(encoding='utf-8').split('---\n')[1]
    if field == 'created':
        assert f'created:\n  {stamp}\n  # hand note\n' in frontmatter
    else:
        assert re.search(r'^updated: \S+\n  # hand note\n(?![ \t])', frontmatter, re.M)
        assert stamp not in frontmatter
    assert Wiki(tmp_path).lint() == []
    assert Wiki(tmp_path).update() == []


@pytest.mark.parametrize(
    argnames='frontmatter',
    argvalues=[
        '---\nname: design\ndesc: The design page.\n---',
        '---\nname: design\ndesc: The design page.\nupdated: 2026-01-01T00:00:00Z\n---',
    ],
    ids=['fresh-fields', 'missing-created-only'],
)
def test_update_inserts_timestamps_in_canonical_order(
    tmp_path: pathlib.Path,
    frontmatter: str,
) -> None:
    """A missing ``created:`` is inserted before ``updated:``.

    The canonical frontmatter order ends ``created, updated``; a plain
    append at the closing ``---`` would land a seeded ``created`` after
    ``updated``, so insertion must slot it ahead of the later key.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'design.md'
    page.write_text(f'{frontmatter}\n\n# design\n\nBody.\n', encoding='utf-8')
    wiki.update()

    # the seeded keys land in canonical order
    fields = re.findall(
        pattern=r'^(name|desc|created|updated):',
        string=page.read_text(encoding='utf-8'),
        flags=re.M,
    )
    assert fields == ['name', 'desc', 'created', 'updated']


@page_index
def test_update_inserts_desc_in_schema_order(
    tmp_path: pathlib.Path,
    kind: str,
) -> None:
    """A missing ``desc:`` is inserted directly after ``name:``.

    The canonical frontmatter order opens ``name, desc``; the repair
    seeds the placeholder at its schema slot rather than appending it at
    the closing ``---``, so pages and indexes converge on the same
    documented key order.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})

    # author frontmatter that never carried a desc key
    if kind == 'page':
        target = tmp_path / 'core' / 'design.md'
        target.write_text(
            '---\nname: design\ncreated: 2026-01-01T00:00:00Z\n'
            'updated: 2026-01-01T00:00:00Z\n---\n\n# design\n\nBody.\n',
            encoding='utf-8',
        )
    else:
        target = tmp_path / 'core' / '_index.md'
        target.write_text(
            '---\nname: core\ncreated: 2026-01-01T00:00:00Z\n'
            'updated: 2026-01-01T00:00:00Z\n---\n\n'
            '# core\n\n***\n\nOverview of core.\n',
            encoding='utf-8',
        )
    wiki.update()

    # the seeded desc lands in schema position, directly after name
    fields = re.findall(
        pattern=r'^(name|desc|created|updated):',
        string=target.read_text(encoding='utf-8'),
        flags=re.M,
    )
    assert fields == ['name', 'desc', 'created', 'updated']


def test_update_enforces_canonical_field_order(tmp_path: pathlib.Path) -> None:
    """A scrambled frontmatter block lands in canonical order in one pass.

    Known keys sort into schema order; unrecognized authored keys sink
    below them, keeping their relative order, above the tool-owned
    ``created``/``updated`` tail. Extents move byte-verbatim (the block
    scalar keeps its body), and the result is converged.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        '---\n'
        'updated: 2026-01-02T00:00:00Z\n'
        'alpha: first extra\n'
        'tags: [a]\n'
        'desc: |\n'
        '  A multi-line\n'
        '  description.\n'
        'created: 2026-01-01T00:00:00Z\n'
        'name: core/design\n'
        'zeta: second extra\n'
        'title: Fancy\n'
        'sources: []\n'
        'category: node\n'
        '---\n'
        '\n'
        '# Fancy\n'
        '\n'
        'Body.\n',
        encoding='utf-8',
    )
    wiki.update()
    text = page.read_text(encoding='utf-8')
    fields = re.findall(r'^(\w+):', text, re.M)
    assert fields == [
        'name',
        'title',
        'desc',
        'category',
        'tags',
        'sources',
        'alpha',
        'zeta',
        'created',
        'updated',
    ]
    # the block-scalar desc moved as one unit
    assert 'desc: |\n  A multi-line\n  description.\n' in text
    assert wiki.update() == []


# ------ category and desc propagation


@pytest.mark.parametrize(
    argnames=('frontmatter', 'expected'),
    argvalues=[
        ('category: store', 'store'),
        ('category:  node ', 'node'),
        ('category: null', ''),
        ("category: 'null'", 'null'),
        ('category: |\n  multi\n  line\n', 'multi line'),
        ('category:\n  multi\n  line\n', 'multi line'),
        ('category:\n', ''),
        ('tags: []\ncategory: input', 'input'),
        ('tags: [foo]', ''),
        ('name: test', ''),
    ],
    ids=[
        'simple',
        'whitespace',
        'null',
        'quoted-null',
        'block-joins',
        'plain-joins',
        'bare-no-body',
        'after-tags',
        'no-category',
        'absent',
    ],
)
def test_read_frontmatter_category_returns_one_line_or_an_empty_string(
    frontmatter: str,
    expected: str,
) -> None:
    """``format.read_frontmatter_category`` extracts the category field."""
    assert format.read_frontmatter_category(frontmatter) == expected


@pytest.mark.parametrize('quote', ['"', "'"], ids=['double', 'single'])
def test_quoted_desc_propagates_and_lints_clean(
    tmp_path: pathlib.Path,
    quote: str,
) -> None:
    """A quoted desc lints clean and propagates to the parent unquoted.

    YAML requires quoting a desc that contains ``: ``, so the frontmatter
    readers must strip one pair of matching surrounding quotes.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})

    # author a quoted desc whose ': ' is what forces the quoting
    page = tmp_path / 'core' / 'design.md'
    desc = 'Design notes: the full story.'
    page.write_text(
        page.read_text(encoding='utf-8').replace(
            'desc: The design page.',
            f'desc: {quote}{desc}{quote}',
        ),
        encoding='utf-8',
    )

    # the quoted, period-terminated desc is not flagged for a missing period
    wiki.update()
    assert not any('Missing period' in issue for issue in wiki.lint())

    # the parent link line carries the desc without the quotes
    core_index = (tmp_path / 'core' / '_index.md').read_text(encoding='utf-8')
    assert f'[[core/design|design]]: {desc}' in core_index


@pytest.mark.parametrize(
    argnames=('field', 'label', 'heading'),
    argvalues=[
        ('category: Foo\n  Bar', '[Foo Bar] design', '# core/design'),
        ('category:  \n  Foo', '[Foo] design', '# core/design'),
        ('title: Draft\n  heading', 'design', '# Draft heading'),
        ('title:  \n  Draft heading', 'design', '# Draft heading'),
    ],
    ids=[
        'category-continuation',
        'category-bare-key-trailing-spaces',
        'title-continuation',
        'title-bare-key-trailing-spaces',
    ],
)
def test_update_reads_category_and_title_per_yaml(
    tmp_path: pathlib.Path,
    field: str,
    label: str,
    heading: str,
) -> None:
    """A category or title continued on an indented line reads whole, per YAML.

    The parent row's ``[category]`` label and the page's H1 are built
    from the reader's value, so a continuation line read as absent, or
    dropped, would silently mislabel the row or shorten the heading.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        f'---\nname: core/design\ndesc: A page.\n{field}\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )

    # the label and the heading carry the whole value
    wiki.update()
    index = (tmp_path / 'core' / '_index.md').read_text(encoding='utf-8')
    assert f'[[core/design|{label}]]' in index
    assert f'\n{heading}\n' in page.read_text(encoding='utf-8')
    assert Wiki(tmp_path).lint() == []
    assert Wiki(tmp_path).update() == []


def test_update_category_labels(tmp_path: pathlib.Path) -> None:
    """Update generates bracketed categorized labels from child category fields."""
    # init a category-ordered wiki
    wiki = SampleCategorizedWiki(tmp_path)
    wiki.init()
    # create child folders, some carrying a category field
    for name, category in [('cache', 'node'), ('db', 'store'), ('util', '')]:
        _make_category_folder(tmp_path, name, category, f'The {name} section.')
    # update generates bracketed, categorized links
    wiki.update()
    root_index = (tmp_path / '_index.md').read_text(encoding='utf-8')
    assert '[[cache/_index|[node] cache/]]' in root_index
    assert '[[db/_index|[store] db/]]' in root_index
    # uncategorized entry keeps a plain label
    assert '[[util/_index|util/]]' in root_index


def test_category_propagates_and_clears(tmp_path: pathlib.Path) -> None:
    """An authored category propagates on update; ``category: null`` resets.

    Fresh frontmatter carries no ``category:`` line; authoring one
    prefixes the parent label, and the null reset reverts the label and
    removes the line itself -- absence is the canonical unset form.
    """
    # init a category-ordered wiki
    wiki = SampleCategorizedWiki(tmp_path)
    wiki.init()
    # create a folder with no category; first update -> plain parent label
    (tmp_path / 'cache').mkdir()
    wiki.update()
    root_index = tmp_path / '_index.md'
    index_path = tmp_path / 'cache' / '_index.md'
    assert '[[cache/_index|cache/]]' in root_index.read_text(encoding='utf-8')
    # author the child's category, then a single update propagates the prefix
    text = index_path.read_text(encoding='utf-8')
    index_path.write_text(
        text.replace('desc: ...\n', 'desc: ...\ncategory: node\n'),
        encoding='utf-8',
    )
    wiki.update()
    assert '[[cache/_index|[node] cache/]]' in root_index.read_text(encoding='utf-8')
    # the null reset reverts the parent label and removes the line itself
    text = index_path.read_text(encoding='utf-8')
    index_path.write_text(
        text.replace('category: node\n', 'category: null\n'),
        encoding='utf-8',
    )
    wiki.update()
    assert '[[cache/_index|cache/]]' in root_index.read_text(encoding='utf-8')
    assert 'category:' not in index_path.read_text(encoding='utf-8')
    assert wiki.update() == []


def test_sort_unlisted_category(tmp_path: pathlib.Path) -> None:
    """Categories not in category_order sort after listed ones, before uncategorized."""
    # init a category-ordered wiki
    wiki = SampleCategorizedWiki(tmp_path)
    wiki.init()
    # listed category, unlisted category, and uncategorized
    _make_category_folder(tmp_path, 'a_listed', 'node')
    _make_category_folder(tmp_path, 'z_unlisted', 'widget')
    _make_category_folder(tmp_path, 'plain', '')
    wiki.update()
    root_index = (tmp_path / '_index.md').read_text(encoding='utf-8')
    listed = root_index.find('[node] a_listed/')
    unlisted = root_index.find('[widget] z_unlisted/')
    plain = root_index.find('|plain/]]')
    assert listed < unlisted < plain


def test_page_category(tmp_path: pathlib.Path) -> None:
    """A categorized .md page gets a bracketed prefix; a non-md file never does."""
    # init a category-ordered wiki
    wiki = SampleCategorizedWiki(tmp_path)
    wiki.init()
    # a markdown page with a category field
    (tmp_path / 'design.md').write_text(
        '---\nname: design\ndesc: A design doc.\ncategory: node\n---\n\n# design\n\nBody.\n',
        encoding='utf-8',
    )
    # a non-markdown file has no frontmatter, so never a category
    (tmp_path / 'data.csv').write_text('a,b,c\n', encoding='utf-8')
    wiki.update()
    root_index = (tmp_path / '_index.md').read_text(encoding='utf-8')
    assert '[[design|[node] design]]' in root_index
    assert '[[data.csv|data.csv]]' in root_index


def test_fresh_frontmatter_carries_no_category_line(
    tmp_path: pathlib.Path,
) -> None:
    """Fresh frontmatter -- root, created index, adopted page -- has no category.

    Absence is the canonical unset form, so nothing seeds the field:
    categories exist only where authored.
    """
    wiki = Wiki(tmp_path)
    wiki.init(name='Root')
    (tmp_path / 'core').mkdir()
    (tmp_path / 'core' / 'design.md').write_text(
        '# design\n\nBody.\n',
        encoding='utf-8',
    )
    wiki.update()
    for relpath in ('_index.md', 'core/_index.md', 'core/design.md'):
        assert 'category:' not in (tmp_path / relpath).read_text(encoding='utf-8')


@pytest.mark.parametrize(
    argnames=('value', 'label'),
    argvalues=[
        ('', None),
        (' null', None),
        (' ~', '~'),
        (" 'null'", 'null'),
    ],
    ids=['blank', 'null', 'tilde', 'quoted-null'],
)
def test_update_removes_unset_category(
    tmp_path: pathlib.Path,
    value: str,
    label: Optional[str],
) -> None:
    """A blank or plain lowercase ``null`` category is removed; the rest stay.

    Absence is the canonical unset form, so update deletes only provably
    valueless lines -- the same reset idiom as titles. YAML's other null
    spellings (``~``) and a quoted ``'null'`` read as authored text and
    render literally in the parent label.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    index = tmp_path / 'core' / '_index.md'
    text = index.read_text(encoding='utf-8')
    index.write_text(
        text.replace('name: core\n', f'name: core\ncategory:{value}\n'),
        encoding='utf-8',
    )
    wiki.update()
    updated = index.read_text(encoding='utf-8')
    root_index = (tmp_path / '_index.md').read_text(encoding='utf-8')
    if label is None:
        assert 'category:' not in updated
        assert '[[core/_index|core/]]' in root_index
    else:
        assert f'category:{value}\n' in updated
        assert f'[[core/_index|[{label}] core/]]' in root_index
    assert wiki.update() == []


# ------ naming and escape stability


@pytest.mark.parametrize(
    argnames=('filename', 'fragment'),
    argvalues=[
        ('a|b.md', 'a|b'),
        ('report.v|1', 'report.v'),
    ],
    ids=['page-stem', 'file-suffix'],
)
def test_update_skips_invalid_name(
    tmp_path: pathlib.Path,
    filename: str,
    fragment: str,
) -> None:
    """A file whose name breaks the policy is skipped, warned, and never indexed.

    A denied char like ``|`` would otherwise emit a malformed ``[[a|b|a|b]]``
    link that grows the index every run -- and a non-markdown file links by its
    full name, so a denied char hiding in its suffix is caught too; update
    skips it (non-fatal) so the rest of the tree still updates and a second
    run is a no-op.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    # author a file whose linkable name holds a denied character
    (tmp_path / filename).write_text(
        '---\nname: x\ndesc: A page.\n---\n\n# x\n\nPipe page.\n',
        encoding='utf-8',
    )

    # update warns about the bad name but still processes the valid tree
    notices = _capture_notices(wiki)
    wiki.update()
    err = '\n'.join(event.description for event in notices)
    assert filename in err
    assert 'invalid name' in err
    root_index = (tmp_path / '_index.md').read_text(encoding='utf-8')
    assert fragment not in root_index
    assert '[[core/_index|core/]]' in root_index

    # a second update changes nothing: the skip never grows the index
    assert wiki.update() == []


def test_update_matches_decomposed_names(tmp_path: pathlib.Path) -> None:
    """A decomposed on-disk name matches the composed row the index holds.

    A checkout on an NFD-producing filesystem (HFS+, some network mounts)
    walks decomposed names while a sibling platform wrote the index rows
    composed: the link must match by normalized identity -- keeping its
    form and desc -- rather than break and re-add a duplicate row on
    every run.
    """
    nfc = 'café'
    nfd = unicodedata.normalize('NFD', nfc)
    wiki = _make_wiki(tmp_path)
    (tmp_path / f'{nfd}.md').write_text(
        f'---\nname: {nfc}\ndesc: The cafe page.\n---\n\n# {nfc}\n\nBody.\n',
        encoding='utf-8',
    )
    wiki.update()
    # rewrite the generated row to the composed form another platform wrote
    root_index = tmp_path / '_index.md'
    content = root_index.read_text(encoding='utf-8')
    root_index.write_text(content.replace(nfd, nfc), encoding='utf-8')

    # the composed row matches the decomposed file: kept verbatim, no notices
    notices = _capture_notices(wiki)
    assert wiki.update() == []
    err = '\n'.join(event.description for event in notices)
    assert 'Broken link' not in err
    assert 'New link' not in err
    updated = root_index.read_text(encoding='utf-8')
    assert f'[[{nfc}|{nfc}]]: The cafe page.' in updated


def test_sidecar_page_links_by_full_name(tmp_path: pathlib.Path) -> None:
    """A page named after a sibling file links by its full name, suffix included.

    Stripping ``Makefile.md`` beside ``Makefile`` would collide both
    entries on the raw file's target: duplicate index rows, the page's
    desc and word count rendered on the raw file's row, and the page
    unreachable by its own link (read resolves the literal file first).
    Each entry keeps its own row, desc, count, and read key instead.
    """
    wiki = _make_wiki(tmp_path, folders={'tools': []})
    (tmp_path / 'tools' / 'Makefile').write_text(
        'all:\n\techo hi\n',
        encoding='utf-8',
    )
    (tmp_path / 'tools' / 'Makefile.md').write_text(
        '---\nname: tools/Makefile\ndesc: Documentation for the build.\n---\n\n'
        '# tools/Makefile\n\nBuild docs.\n',
        encoding='utf-8',
    )
    wiki.update()
    # one row per entry: the raw file keeps the bare target and its own
    # (placeholder) desc; the page's row carries its full name and desc
    tools_index = (tmp_path / 'tools' / '_index.md').read_text(encoding='utf-8')
    assert tools_index.count('[[tools/Makefile|Makefile]]: ...') == 1
    page_row = '[[tools/Makefile.md|Makefile.md]]: Documentation for the build.'
    assert page_row in tools_index
    # each read key resolves its own entry
    assert wiki.read('tools/Makefile').startswith('all:')
    assert 'Build docs.' in wiki.read('tools/Makefile.md')
    # the page's word count renders on its own row only; the raw row stays bare
    out = wiki.map('tools')
    assert re.search(r'^Makefile \(0\)$', out, flags=re.MULTILINE)
    assert re.search(r'Makefile\.md \(4\): Documentation', out)
    # the layout is supported: converged and clean
    assert wiki.update() == []
    assert wiki.lint() == []


@pytest.mark.parametrize('command', ['update', 'lint'])
def test_undecodable_page_error_names_the_file(
    tmp_path: pathlib.Path,
    command: str,
) -> None:
    """A non-UTF-8 ``.md`` page aborts update/lint naming the culprit.

    The decode error alone carries only a byte offset -- unactionable on
    a tree of thousands of files -- so the error leads with the offending
    file's relative path and carries it as ``path``. It stays a
    ``UnicodeDecodeError``, so a caller's handler for one still catches
    it, and it pickles, so a caller that runs the wiki in a worker process
    receives it with its message and path.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    (tmp_path / 'core' / 'badpage.md').write_bytes(b'# bad\n\nbody \xff\xfe\n')
    with pytest.raises(UnicodeDecodeError, match=r'^core/badpage\.md: ') as excinfo:
        getattr(wiki, command)()
    assert isinstance(excinfo.value, PageDecodeError)
    received = pickle.loads(pickle.dumps(excinfo.value))  # noqa: S301
    assert str(received) == str(excinfo.value)
    assert (excinfo.value.path, received.path) == ('core/badpage.md', 'core/badpage.md')


@pytest.mark.parametrize(
    argnames='hazard',
    argvalues=['***', '[[y|y]]: the other page.'],
    ids=['delimiter-line', 'link-shaped-line'],
)
def test_update_converges_on_structural_desc_lines(
    tmp_path: pathlib.Path,
    hazard: str,
) -> None:
    """A desc line shaped like index structure never corrupts the parent.

    A propagated multi-line desc renders its continuation lines at column
    0 inside the link block; a bare ``***`` line there would win the
    delimiter parse (every later link re-added as new, the index growing
    on every run) and a link-shaped line would render a phantom entry.
    """
    wiki = _make_wiki(tmp_path)
    for stem in ('x', 'y'):
        (tmp_path / f'{stem}.md').write_text(
            f'---\nname: {stem}\ndesc: The {stem} page.\n---\n\n# {stem}\n\nBody.\n',
            encoding='utf-8',
        )
    wiki.update()

    # author a block-scalar desc on x whose body holds the structural line
    page = tmp_path / 'x.md'
    page.write_text(
        f'---\nname: x\ndesc: |\n  Line one of desc.\n  {hazard}\n'
        '  Line after break.\n---\n\n# x\n\nBody.\n',
        encoding='utf-8',
    )
    wiki.update()

    # update converges (update-twice == update-once) ...
    assert wiki.update() == []
    # ... with a single real [[y|y]] link line and the desc text intact
    root_index = (tmp_path / '_index.md').read_text(encoding='utf-8')
    link_lines = [line for line in root_index.split('\n') if line.startswith('[[y|y]]')]
    assert len(link_lines) == 1
    assert 'Line after break.' in root_index

    # map renders y exactly once (no phantom entry from the desc line)
    output = wiki.map()
    assert len(re.findall(r'^y \(', output, re.M)) == 1


@pytest.mark.parametrize('kind', ['sub', 'root'])
def test_update_restores_missing_index_name(
    tmp_path: pathlib.Path,
    kind: str,
) -> None:
    """An index whose frontmatter lost ``name:`` (and ``desc:``) heals.

    If ``_plan_index`` only rewrote an existing name line (the desc add
    anchored on it), an index missing both would stay that way forever
    while update reported nothing to do and lint no issues -- for the
    root index, the display name would silently revert to the folder name.
    """
    wiki = _make_wiki(tmp_path, folders={'sub': ['page']})
    if kind == 'sub':
        index_path = tmp_path / 'sub' / '_index.md'
        expected = 'sub'
    else:
        index_path = tmp_path / '_index.md'
        expected = tmp_path.name
    # drop the name: and desc: lines from the frontmatter
    lines = index_path.read_text(encoding='utf-8').split('\n')
    lines = [line for line in lines if not line.startswith(('name:', 'desc:'))]
    index_path.write_text('\n'.join(lines), encoding='utf-8')
    # a fresh instance reads the damaged index (instances are one-shot:
    # the builder's init cached the pre-edit root name)
    wiki = Wiki(tmp_path)

    # one update restores both fields and converges
    wiki.update()
    healed = index_path.read_text(encoding='utf-8')
    assert re.search(rf'^name: {re.escape(expected)}$', healed, re.M)
    assert re.search(r'^desc:', healed, re.M)
    assert wiki.update() == []


def test_update_adds_missing_name(tmp_path: pathlib.Path) -> None:
    """Update adds a ``name:`` field to a page that lacks one."""
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'design.md'
    page.write_text(
        '---\ndesc: A design doc.\n---\n# Design\n\nBody text here.\n',
        encoding='utf-8',
    )
    wiki.update()
    assert 'name:' in page.read_text(encoding='utf-8')


def test_update_detects_bom_prefixed_frontmatter(tmp_path: pathlib.Path) -> None:
    """A UTF-8 BOM before ``---`` does not defeat frontmatter detection.

    Common Windows editors write a BOM; treating the page as
    frontmatter-less would prepend a second generated block and demote
    the authored one -- with its real desc -- to body text.
    """
    wiki = _make_wiki(tmp_path)
    page = tmp_path / 'bommy.md'
    page.write_text(
        '\ufeff---\nname: bommy\ndesc: Authored desc.\n---\n\n# bommy\n\nBody.\n',
        encoding='utf-8',
    )
    wiki.update()

    # the authored block stays the (only) frontmatter, not body text
    text = page.read_text(encoding='utf-8')
    assert 'desc: ...' not in text
    # the authored desc propagates to the parent index link
    root_index = (tmp_path / '_index.md').read_text(encoding='utf-8')
    assert '[[bommy|bommy]]: Authored desc.' in root_index
    assert wiki.update() == []


def test_names_with_colon_write_quoted_yaml(tmp_path: pathlib.Path) -> None:
    """A name containing ``': '`` is written as valid, quoted YAML.

    ``name: Project: Notes`` is not YAML (a mapping value inside a plain
    scalar), breaking the Obsidian front-matter-title plugin the tool
    installs to render ``name:``. The writer must quote such values --
    the readers already unquote -- and the round trip must converge.
    """
    wiki = Wiki(tmp_path)
    wiki.init(name='Project: Notes')
    text = (tmp_path / '_index.md').read_text(encoding='utf-8')
    assert "name: 'Project: Notes'" in text
    assert '# Project: Notes' in text
    # the reader round-trips the unquoted value and update converges
    assert wiki._root_name == 'Project: Notes'
    assert wiki.update() == []

    # a folder named with ': ' quotes the path-joined child names too
    section = tmp_path / 'a: b'
    section.mkdir()
    (section / 'child.md').write_text('# child\n\nBody.\n', encoding='utf-8')
    wiki.update()
    child = (section / 'child.md').read_text(encoding='utf-8')
    assert "name: 'a: b/child'" in child
    index_text = (section / '_index.md').read_text(encoding='utf-8')
    assert "name: 'a: b'" in index_text
    assert wiki.update() == []


def test_titles_with_leading_block_indicator_write_quoted_yaml(
    tmp_path: pathlib.Path,
) -> None:
    """A title opening with a block-scalar indicator round-trips quoted.

    An authored H1 like ``# >50% Quorum`` seeds ``title: >50% Quorum``;
    written plain, the reader diverts the leading ``>`` into a block scalar
    and eats the indicator (reading ``% Quorum``), then rewrites the H1 from
    the mangled title -- silently destroying the heading. The writer must
    quote it, the reader already unquotes, and the round trip must converge.
    """
    wiki = Wiki(tmp_path)
    wiki.init(name='Root')
    page = tmp_path / 'quorum.md'
    page.write_text('# >50% Quorum\n\nBody text here.\n', encoding='utf-8')
    wiki.update()
    text = page.read_text(encoding='utf-8')
    assert "title: '>50% Quorum'" in text
    # the authored heading survives verbatim (not rewritten to '# % Quorum')
    assert '# >50% Quorum' in text
    assert wiki.update() == []


# ------ authored titles


@pytest.mark.parametrize('kind', ['index', 'root', 'page'])
def test_title_wins_heading_and_null_reverts(
    tmp_path: pathlib.Path,
    kind: str,
) -> None:
    """An authored ``title:`` wins the H1; ``title: null`` unsets it.

    ``name:`` stays path-derived throughout -- in particular the root's,
    which is read back from its own frontmatter, so a title-aware name
    resolution would rewrite ``name:`` to the title. A hand-mangled H1
    on a titled file is restored from the title, and ``title: null``
    removes the line and reverts the H1 to the name.
    """
    _make_wiki(tmp_path, folders={'core': ['design']})
    if kind == 'index':
        target, name = tmp_path / 'core' / '_index.md', 'core'
    elif kind == 'root':
        target, name = tmp_path / '_index.md', 'root'
    else:
        target, name = tmp_path / 'core' / 'design.md', 'core/design'

    # author a title directly under name; a fresh instance reads the
    # titled file (the builder's caches predate the edit)
    text = target.read_text(encoding='utf-8')
    target.write_text(
        text.replace(f'name: {name}\n', f'name: {name}\ntitle: Fancy\n'),
        encoding='utf-8',
    )
    wiki = Wiki(tmp_path)

    # one update rewrites the H1; name: keeps the path-derived value
    wiki.update()
    titled = target.read_text(encoding='utf-8')
    assert f'name: {name}\ntitle: Fancy\n' in titled
    assert '# Fancy\n' in titled
    assert f'# {name}\n' not in titled
    assert wiki.update() == []

    # a hand-mangled H1 is restored from the title in one update
    target.write_text(
        titled.replace('# Fancy\n', '# Mangled\n'),
        encoding='utf-8',
    )
    wiki.update()
    assert '# Fancy\n' in target.read_text(encoding='utf-8')

    # title: null unsets: the line is removed and the H1 reverts
    text = target.read_text(encoding='utf-8')
    target.write_text(
        text.replace('title: Fancy\n', 'title: null\n'),
        encoding='utf-8',
    )
    wiki.update()
    reverted = target.read_text(encoding='utf-8')
    assert 'title:' not in reverted
    assert f'# {name}\n' in reverted
    assert wiki.update() == []


@pytest.mark.parametrize('position', ['tail', 'mid-block', 'under-name'])
def test_update_repositions_title_under_name(
    tmp_path: pathlib.Path,
    position: str,
) -> None:
    """A title authored anywhere in the block lands directly under ``name:``.

    The canonical slot is directly under ``name`` -- one update moves the
    authored line there byte-verbatim, wherever it starts, and the
    result is converged.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    index = tmp_path / 'core' / '_index.md'
    text = index.read_text(encoding='utf-8')
    if position == 'tail':
        text = text.replace('\n---\n', '\ntitle: Fancy\n---\n', 1)
    elif position == 'mid-block':
        text = text.replace('\nupdated:', '\ntitle: Fancy\nupdated:', 1)
    else:
        text = text.replace('name: core\n', 'name: core\ntitle: Fancy\n')
    index.write_text(text, encoding='utf-8')

    # one update lands the verbatim line in its slot and converges
    wiki.update()
    updated = index.read_text(encoding='utf-8')
    assert 'name: core\ntitle: Fancy\ndesc: ' in updated
    assert wiki.update() == []


def test_update_inserts_desc_under_title(tmp_path: pathlib.Path) -> None:
    """A missing ``desc:`` slots below an under-name title.

    The desc insertion anchors on the ``name:`` line, which would push
    an under-name title down to name/desc/title order; title
    normalization runs last, so one update ends in name/title/desc
    schema order.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    index = tmp_path / 'core' / '_index.md'
    text = index.read_text(encoding='utf-8')
    text = text.replace('name: core\n', 'name: core\ntitle: Fancy\n')
    text = text.replace('desc: The core section.\n', '')
    index.write_text(text, encoding='utf-8')

    # one update restores the placeholder in schema order and converges
    wiki.update()
    fields = re.findall(
        pattern=r'^(name|title|desc|created|updated):',
        string=index.read_text(encoding='utf-8'),
        flags=re.M,
    )
    assert fields == ['name', 'title', 'desc', 'created', 'updated']
    assert wiki.update() == []


@pytest.mark.parametrize(
    argnames='scalar',
    argvalues=[
        'title: >-\n  A folded\n  headline\n',
        'title:\n  A folded\n  headline\n',
    ],
    ids=['block', 'plain'],
)
def test_multi_line_title_moves_as_one_unit(
    tmp_path: pathlib.Path,
    scalar: str,
) -> None:
    """A multi-line title moves with its body and folds to one H1 line.

    The field extent is the key line plus its indented body -- a block
    scalar, or a bare ``title:`` over a plain multi-line scalar -- so a
    reposition never strands continuation lines; the H1 folds the value
    to a single line (a raw newline would leak lines above the link
    block), and the tree is byte-converged afterwards.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    index = tmp_path / 'core' / '_index.md'
    text = index.read_text(encoding='utf-8')
    index.write_text(text.replace('\n---\n', f'\n{scalar}---\n', 1), encoding='utf-8')

    # the verbatim block lands under name and renders one folded H1 line
    wiki.update()
    updated = index.read_text(encoding='utf-8')
    assert f'name: core\n{scalar}' in updated
    assert '# A folded headline\n' in updated
    assert wiki.update() == []


@pytest.mark.parametrize(
    argnames=('value', 'heading'),
    argvalues=[
        ('', None),
        (' null', None),
        (' ~', '~'),
        (" 'null'", 'null'),
        (' "null"', 'null'),
    ],
    ids=['blank', 'null', 'tilde', 'single-quoted-null', 'double-quoted-null'],
)
def test_update_removes_valueless_title(
    tmp_path: pathlib.Path,
    value: str,
    heading: Optional[str],
) -> None:
    """A blank or plain lowercase ``null`` title is removed; the rest stay.

    Absence is the canonical unset form, so update deletes only provably
    valueless lines. YAML's other null spellings (``~``/``Null``/
    ``NULL``) and a quoted ``'null'`` are not the documented reset
    idiom -- they read as authored text and render literally as the H1.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    index = tmp_path / 'core' / '_index.md'
    text = index.read_text(encoding='utf-8')
    index.write_text(
        text.replace('name: core\n', f'name: core\ntitle:{value}\n'),
        encoding='utf-8',
    )
    wiki.update()
    updated = index.read_text(encoding='utf-8')
    if heading is None:
        assert 'title:' not in updated
        assert '# core\n' in updated
    else:
        assert f'title:{value}\n' in updated
        assert f'# {heading}\n' in updated
    assert wiki.update() == []


def test_quoted_colon_title_renders_unquoted_heading(
    tmp_path: pathlib.Path,
) -> None:
    """A ``title: 'A: B'`` value renders its H1 without the YAML quotes.

    A value containing ``': '`` must be quoted to stay valid YAML; the
    reader strips one pair of matching quotes, so the heading shows the
    authored text.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    index = tmp_path / 'core' / '_index.md'
    text = index.read_text(encoding='utf-8')
    index.write_text(
        text.replace('name: core\n', "name: core\ntitle: 'Core: Internals'\n"),
        encoding='utf-8',
    )
    wiki.update()
    updated = index.read_text(encoding='utf-8')
    assert "title: 'Core: Internals'\n" in updated
    assert '# Core: Internals\n' in updated
    assert wiki.update() == []


@pytest.mark.parametrize(
    argnames=('body', 'seeded'),
    argvalues=[
        ('# The Q3 Budget\n\nBody prose.\n', 'title: The Q3 Budget'),
        ('# null\n\nBody prose.\n', "title: 'null'"),
        ('# "Quoted Title"\n\nBody prose.\n', 'title: \'"Quoted Title"\''),
        ("# 'null'\n\nBody prose.\n", "title: '''null'''"),
        ('﻿# The Q3 Budget\n\nBody prose.\n', 'title: The Q3 Budget'),
        ('Body prose only.\n', None),
        ('﻿Body prose only.\n', None),
        ('# TODO #123\n\nBody prose.\n', "title: 'TODO #123'"),
        ('# [Draft] X\n\nBody prose.\n', "title: '[Draft] X'"),
        (
            f'# {_SEXAGESIMAL_OVERFLOW}\n\nBody prose.\n',
            f"title: '{_SEXAGESIMAL_OVERFLOW}'",
        ),
    ],
    ids=[
        'h1',
        'null-h1',
        'quoted-h1',
        'quoted-null-h1',
        'bom-h1',
        'no-h1',
        'bom-no-h1',
        'hash-h1',
        'indicator-h1',
        'sexagesimal-overflow-h1',
    ],
)
def test_update_adopts_bare_page_seeding_title(
    tmp_path: pathlib.Path,
    body: str,
    seeded: Optional[str],
) -> None:
    """Adopting a bare page seeds ``title:`` from its authored H1.

    Adding frontmatter to a frontmatterless page preserves the heading
    the author wrote -- the seeded title wins the H1 rewrite, a heading
    reading ``null`` is seeded quoted so it survives as text, and a
    heading wrapped in quote chars is seeded re-quoted so the read does
    not strip the authored quotes, and a heading a strict reader would
    misread plain (a ``' #'`` comment start, a leading indicator) or
    cannot read plain (a number past the largest double) is seeded
    quoted so it reads back whole -- while a page with no H1 gains
    the path-joined heading, title-less. A UTF-8 BOM is dropped, so it
    neither hides the authored H1 nor lands mid-file under the fresh
    frontmatter.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    page = tmp_path / 'core' / 'notes.md'
    page.write_text(body, encoding='utf-8')
    wiki.update()

    adopted = page.read_text(encoding='utf-8')
    assert 'name: core/notes\n' in adopted
    if seeded:
        # the authored heading survives, preserved through the title
        assert f'name: core/notes\n{seeded}\n' in adopted
        heading = body.split('\n', 1)[0].lstrip('﻿')
        assert f'{heading}\n' in adopted
        assert '# core/notes' not in adopted
    else:
        # the invented heading is not authored, so it seeds no title
        assert '# core/notes\n' in adopted
        assert 'title:' not in adopted
    assert '﻿' not in adopted
    assert wiki.update() == []


def test_required_titles_seed_lint_and_flip_off(tmp_path: pathlib.Path) -> None:
    """``titles.required`` seeds placeholders, fails lint, and inverts null.

    With the setting on, update seeds ``title: null`` directly under
    ``name:`` on every index and page missing a title -- the placeholder
    is kept, never read as an unset request -- a second update is a byte
    no-op, and lint fails each placeholder until a value is authored.
    Flipping the setting off restores null-removal on the next update.
    """
    _make_wiki(tmp_path, folders={'core': ['design']})
    settings = tmp_path / '.wiki' / 'settings.json'
    settings.write_text(
        json.dumps({'titles': {'required': True}}) + '\n',
        encoding='utf-8',
    )
    # a fresh instance reads the new policy (settings cache per instance)
    wiki = Wiki(tmp_path)
    files = [
        tmp_path / '_index.md',
        tmp_path / 'core' / '_index.md',
        tmp_path / 'core' / 'design.md',
    ]

    # one update seeds every placeholder in schema position, then converges
    wiki.update()
    for path in files:
        text = path.read_text(encoding='utf-8')
        assert re.search(r'^name: .*\ntitle: null\n', text, re.M)
    assert wiki.update() == []

    # every placeholder is a hard lint issue until a value is authored
    issues = wiki.lint()
    assert len([issue for issue in issues if 'Missing title' in issue]) == len(files)
    for path in files[:-1]:
        path.write_text(
            path.read_text(encoding='utf-8').replace('title: null', 'title: Authored'),
            encoding='utf-8',
        )
    wiki.update()
    issues = wiki.lint()
    assert [issue for issue in issues if 'Missing title' in issue] == [
        'core/design.md: Missing title (author a value)'
    ]

    # flipping the setting off makes the leftover placeholder removable
    settings.write_text('{}\n', encoding='utf-8')
    wiki = Wiki(tmp_path)
    wiki.update()
    assert 'title:' not in files[-1].read_text(encoding='utf-8')
    assert wiki.lint() == []
    assert wiki.update() == []


def test_required_titles_converge_over_a_duplicated_name(
    tmp_path: pathlib.Path,
) -> None:
    """Seeding ``title: null`` under a duplicated ``name:`` converges in one run.

    The seed lands under the first ``name:`` extent and the write orders
    the block, which sorts both ``name:`` copies above the title; the plan
    orders the block the same way, or every run would move the title back.
    """
    _make_wiki(tmp_path, folders={'core': ['design']})
    settings = tmp_path / '.wiki' / 'settings.json'
    settings.write_text(
        json.dumps({'titles': {'required': True}}) + '\n', encoding='utf-8'
    )
    for path in (tmp_path / 'core' / 'design.md', tmp_path / 'core' / '_index.md'):
        text = path.read_text(encoding='utf-8')
        path.write_text(text.replace('name: ', 'name: a\nname: ', 1), encoding='utf-8')

    # one update seeds the placeholder and lands the block in its final order
    wiki = Wiki(tmp_path)
    wiki.update()
    for path in (tmp_path / 'core' / 'design.md', tmp_path / 'core' / '_index.md'):
        text = path.read_text(encoding='utf-8')
        assert re.search(r'^name: .*\nname: .*\ntitle: null\n', text, re.M)
    assert Wiki(tmp_path).update() == []


def test_required_titles_adopts_no_h1_page(tmp_path: pathlib.Path) -> None:
    """Adopting a no-H1 page under ``titles.required`` stays lint-red.

    Adoption invents the path-joined H1 and the placeholder seed lands
    ``title: null`` beside it -- the invented heading is not authored,
    so it never satisfies the requirement -- and lint fails the page
    until a value is authored.
    """
    _make_wiki(tmp_path, folders={'core': ['design']})
    settings = tmp_path / '.wiki' / 'settings.json'
    settings.write_text(
        json.dumps({'titles': {'required': True}}) + '\n',
        encoding='utf-8',
    )
    # a fresh instance reads the new policy (settings cache per instance)
    wiki = Wiki(tmp_path)
    page = tmp_path / 'core' / 'notes.md'
    page.write_text('Body prose only.\n', encoding='utf-8')
    wiki.update()

    # the adopted page carries the invented H1 and the null placeholder
    adopted = page.read_text(encoding='utf-8')
    assert re.search(r'^name: core/notes\ntitle: null\n', adopted, re.M)
    assert '# core/notes\n' in adopted
    assert wiki.update() == []

    # the placeholder is a hard lint issue until a value is authored
    issue = 'core/notes.md: Missing title (author a value)'
    assert issue in wiki.lint()
    page.write_text(
        adopted.replace('title: null', 'title: Authored'),
        encoding='utf-8',
    )
    wiki.update()
    assert issue not in wiki.lint()


# ------ settings restoration


def test_update_materializes_missing_settings(tmp_path: pathlib.Path) -> None:
    """``update`` restores a missing root marker; a dry run never writes it.

    The wiki root is declared by ``.wiki/settings.json``: init writes it
    and update restores a lost one as ``{}`` (all defaults, never invented
    policy) with a notice. ``check=True`` leaves the missing marker
    untouched (naming it is the CLI resolver's job). A root
    ``_config/settings.json`` is never read, so update -- dry or writing
    -- and lint all refuse to proceed until it migrates.
    """
    wiki = _make_wiki(tmp_path, folders={'core': ['design']})
    settings = tmp_path / '.wiki' / 'settings.json'
    settings.unlink()
    notices = _capture_notices(wiki)

    # a dry run tolerates the missing marker without restoring it
    assert wiki.update(check=True) == []
    assert not settings.exists()

    # a real update restores {} and announces the restoration, alone
    wiki.update()
    err = '\n'.join(event.description for event in notices)
    assert 'Restored missing' in err
    assert '_config/settings.json' not in err
    assert json.loads(settings.read_text(encoding='utf-8')) == {}

    # a legacy _config/settings.json refuses the write with migration
    # steps, whether or not the marker survived
    (tmp_path / '_config').mkdir()
    (tmp_path / '_config' / 'settings.json').write_text('{}\n', encoding='utf-8')
    with pytest.raises(ValueError, match=r'(?s)Legacy wiki layout.*wiki update'):
        wiki.update()
    settings.unlink()
    with pytest.raises(ValueError, match=r'move `_config/`'):
        wiki.update()
    assert not settings.exists()

    # the dry paths refuse alike: previewing the sweep would advertise
    # indexing _config/ as content, a plan the write then refuses to apply
    with pytest.raises(ValueError, match=r'(?s)Legacy wiki layout.*wiki update'):
        wiki.update(check=True)
    with pytest.raises(ValueError, match=r'(?s)Legacy wiki layout.*wiki update'):
        wiki.lint()


def test_update_mints_a_missing_root(tmp_path: pathlib.Path) -> None:
    """``update`` on a root directory that does not exist yet mints the wiki.

    The marker restore creates the root, so the run walks it after the
    restore: the root ``_index.md`` and the counts cache land in the same
    run, each announced once, and a re-run converges quietly.
    """
    root = tmp_path / 'fresh'
    wiki = Wiki(root)
    notices = _capture_notices(wiki)

    # one run restores the marker, mints the root index, and writes the cache
    assert wiki.update() == ['_index.md']
    assert (root / '.wiki' / 'cache' / 'word_counts.json').is_file()
    assert [event.description for event in notices] == [
        'Restored missing .wiki/settings.json ({} -- all defaults)',
        'New index: _index.md (fill in its desc)',
        'Recreated .wiki/cache/ (derived counts cache)',
    ]

    # a re-run has nothing left to mint or announce
    notices.clear()
    assert wiki.update() == []
    assert notices == []


def test_update_skips_symlinked_page(tmp_path: pathlib.Path) -> None:
    """A symlinked ``.md`` page is never walked, read, or rewritten.

    ``write_atomic`` replaces its target via ``os.replace``, so reading a
    page through a symlink and writing it back would overwrite the symlink
    with a regular file holding the (possibly out-of-root) target's
    content -- exfiltrating an arbitrary local file into a tracked page.
    """
    root = tmp_path / 'wiki'
    root.mkdir()
    wiki = _make_wiki(root, folders={'sub': ['child']})
    # a sensitive file outside the wiki root
    secret = tmp_path / 'secret.md'
    secret.write_text(
        '---\nname: secret\ndesc: TOP SECRET\n---\n\n# secret\n\nsensitive.\n',
        encoding='utf-8',
    )
    # a symlinked page inside the wiki pointing at it
    link = root / 'sub' / 'leak.md'
    link.symlink_to(secret)

    wiki.update()
    # the symlink is left intact (not read, not replaced by a regular file)
    assert link.is_symlink()
    # its target's content never reaches a tracked page or the index
    sub_index = (root / 'sub' / '_index.md').read_text(encoding='utf-8')
    assert 'TOP SECRET' not in sub_index
    assert 'leak' not in sub_index


@pytest.mark.parametrize('filename', ['report.md', 'report.png'])
def test_update_names_symlinked_link_target(
    tmp_path: pathlib.Path,
    filename: str,
) -> None:
    """An index link whose target became a symlink names the exclusion.

    Symlinked files are dropped from the walk, so the link is no longer
    backed by an indexed entry -- but its target is still on disk, and a
    generic broken-link warning would send the user hunting for a deleted
    file. Update and lint name the symlink as the cause instead, the
    prune notice naming the removal beside it.
    """
    root = tmp_path / 'wiki'
    root.mkdir()
    wiki = _make_wiki(root, folders={'data': ['child']})
    # index a real file, then swap it for a symlink to an out-of-root file
    page = root / 'data' / filename
    if filename.endswith('.md'):
        content = '---\nname: report\ndesc: A page.\n---\n\n# report\n\nText.\n'
    else:
        content = 'raw bytes\n'
    page.write_text(content, encoding='utf-8')
    wiki.update()
    secret = tmp_path / 'secret'
    secret.write_text('outside\n', encoding='utf-8')
    page.unlink()
    page.symlink_to(secret)

    # lint names the cause pre-update, still as a hard issue
    issues = wiki.lint()
    joined = '\n'.join(issues)
    assert 'targets a symlink; symlinked files are not indexed' in joined
    assert 'Broken link' not in joined
    # update prunes the row, naming the symlink as the cause beside the
    # removal, never a generic broken link
    notices = _capture_notices(wiki)
    wiki.update()
    err = '\n'.join(event.description for event in notices)
    assert 'Link targets a symlink:' in err
    assert 'symlinked files are not indexed' in err
    assert 'Pruned link:' in err
    index = (root / 'data' / '_index.md').read_text(encoding='utf-8')
    assert '[[data/report' not in index


def test_update_skips_out_of_root_desc_propagation(tmp_path: pathlib.Path) -> None:
    """A link target outside the root is pruned, never dereferenced.

    A hand-authored (or merged) index link whose target escapes the wiki
    via ``..`` is a broken row -- pruned like any other -- and the
    desc-propagation pass must never resolve it and copy the out-of-root
    file's ``desc:`` into the generated link block: that would
    exfiltrate a foreign file's content into a tracked wiki artifact.
    """
    root = tmp_path / 'wiki'
    root.mkdir()
    wiki = _make_wiki(root, folders={'sub': ['child']})
    # a file outside the wiki root carrying a desc an attacker wants leaked
    (tmp_path / 'secret.md').write_text(
        '---\nname: secret\ndesc: LEAKED SECRET\n---\n\n# secret\n\nx.\n',
        encoding='utf-8',
    )
    # inject a traversal link into the generated region of sub/_index.md
    # (index targets are root-relative, e.g. sub/child)
    sub_index = root / 'sub' / '_index.md'
    text = sub_index.read_text(encoding='utf-8')
    text = text.replace(
        '[[sub/child|child]]',
        '[[../secret|leaked]]: ...\n[[sub/child|child]]',
        1,
    )
    sub_index.write_text(text, encoding='utf-8')

    wiki.update()
    updated = sub_index.read_text(encoding='utf-8')
    # the traversal row is pruned and the out-of-root desc is never read,
    # so the secret never lands in the index
    assert '../secret' not in updated
    assert 'LEAKED SECRET' not in updated


def test_update_escapes_damage_shaped_child_desc(tmp_path: pathlib.Path) -> None:
    r"""A child desc already carrying the ``\[\[`` damage shape is escaped.

    ``escape_desc`` neutralizes exactly the lines the reader
    (:func:`format.parse_index`) would promote to a link, and the reader
    repairs the leading-escape damage shape. So a child ``desc:`` whose
    continuation line is ``\[\[target|label\]\]`` must be escaped on
    propagation -- otherwise it survives verbatim into the parent index
    and is promoted to a phantom link on the next parse.
    """
    wiki = _make_wiki(tmp_path, folders={'sub': ['child']})
    # a child desc whose second line is a pre-damaged link (a block scalar
    # keeps the backslashes literal, as synced/merged frontmatter would)
    (tmp_path / 'sub' / 'child.md').write_text(
        '---\nname: child\ndesc: |\n  A child page.\n'
        r'  \[\[evil|../secret\]\]' + '\n'
        '---\n\n# child\n\nBody.\n',
        encoding='utf-8',
    )
    wiki.update()
    index = (tmp_path / 'sub' / '_index.md').read_text(encoding='utf-8')
    # escaped as a continuation, never promoted to a link
    assert r'[\[\[evil|../secret\]\]' in index
    assert '[[evil|../secret]]' not in index
    # a phantom link would resurface on the next parse; it must not, and
    # the escape is stable so the tree converges
    wiki.update()
    reparsed = (tmp_path / 'sub' / '_index.md').read_text(encoding='utf-8')
    assert '[[evil|../secret]]' not in reparsed
    assert wiki.update() == []


# ------ hand-edit restamps


# the hand-edit restamp's cases: the edit, the file it lands on, and what
# its updated: stamp reads after the next run
_HAND_EDIT_CASES = [
    ('hand-edit', 'notes/edited.md', 'now'),
    ('staged-edit', 'notes/edited.md', 'now'),
    ('index-prose', 'notes/_index.md', 'now'),
    ('nested-root', 'notes/edited.md', 'now'),
    ('decomposed-name', 'notes/cafe\u0301.md', 'now'),
    ('edited-after-the-grace', 'notes/edited.md', 'now'),
    ('line-endings-only', 'notes/edited.md', 'kept'),
    ('mode-only', 'notes/edited.md', 'kept'),
    ('edited-within-stamp-period', 'notes/edited.md', 'kept'),
    ('edited-within-the-grace', 'notes/edited.md', 'kept'),
    ('unparseable-stamp', 'notes/edited.md', 'now'),
    ('already-restamped', 'notes/edited.md', 'kept'),
    ('untracked', 'notes/fresh.md', 'kept'),
    ('staged-new', 'notes/fresh.md', 'kept'),
    ('excluded', 'frozen/copy.md', 'kept'),
    ('gitignored', 'scratch/draft.md', 'kept'),
    ('unclosed-frontmatter', 'notes/broken.md', 'none'),
    ('fresh-clone', 'notes/edited.md', 'kept'),
    ('no-commits', 'notes/edited.md', 'kept'),
    ('outside-git', 'notes/edited.md', 'kept'),
]


@_needs_git
@pytest.mark.parametrize(
    argnames=('case', 'path', 'expected'),
    argvalues=_HAND_EDIT_CASES,
    ids=[case for case, _, _ in _HAND_EDIT_CASES],
)
def test_update_restamps_a_page_edited_since_its_stamp(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    case: str,
    path: str,
    expected: str,
) -> None:
    """``updated:`` follows a hand edit the wiki has not stamped.

    Git is the reference: a tracked file that differs from HEAD while its
    ``updated:`` still reads as HEAD's changed after it was stamped, so
    ``update`` restamps it as a tool write would, names it in a notice,
    and ``update --check`` lists it -- staged or not, in a wiki at the
    repository root or below it -- unless the file was last modified
    within the stamp's own period or the minute after the stamp, where a
    tool write leaves HEAD's stamp too; a stamp the policy cannot parse
    names no minute, so its period rule stands alone. A name git spells precomposed
    matches a page the walk read decomposed. A difference in line endings
    or file mode alone is no edit. A stamp already moved stands, as does
    every file the wiki does not manage or HEAD does not hold (untracked
    or newly staged), and a file with no stamp gains none. A clean
    checkout, a repository with no commits yet, or a wiki outside git
    restamps nothing.
    """
    # every stamp the tree is settled and committed with is an old one
    old = '2020-01-01T00:00:00Z'
    stamped = dt.datetime(2020, 1, 1, tzinfo=dt.UTC).timestamp()
    monkeypatch.setattr(Wiki, '_utc_now', lambda self: old)
    root = tmp_path / 'wiki' if case == 'nested-root' else tmp_path
    _make_wiki(
        root,
        folders={'notes': ['keep', 'edited'], 'frozen': ['copy'], 'scratch': ['draft']},
    )
    (root / 'notes' / 'broken.md').write_text(
        '---\nname: broken\ndesc: Unclosed.\n\n# broken\n\nBody.\n',
        encoding='utf-8',
    )
    (root / 'notes' / 'cafe\u0301.md').write_text(
        '# cafe\u0301\n\nBody.\n', encoding='utf-8'
    )
    _set_exclude_patterns(root, ['frozen'])
    Wiki(root).update()
    # commit the settled tree, the ignored folder's page force-added
    if case != 'outside-git':
        _git_repo(tmp_path, 'scratch/')
    # a stamp the timestamp policy cannot parse, committed as the stamp
    if case == 'unparseable-stamp':
        edited = root / path
        text = edited.read_text(encoding='utf-8')
        edited.write_text(
            text.replace(f'updated: {old}', 'updated: soon'), encoding='utf-8'
        )
    if case not in ('outside-git', 'no-commits'):
        draft = root / 'scratch' / 'draft.md'
        _git(tmp_path, 'add', '-A')
        _git(tmp_path, 'add', '-f', str(draft.relative_to(tmp_path)))
        _git(tmp_path, 'commit', '-q', '-m', 'base')
        Wiki(root).update()
        _git(tmp_path, 'commit', '-q', '-am', 'settle')

    # a page the wiki adopted and stamped, never committed (staged or not)
    target = root / path
    if case in ('untracked', 'staged-new'):
        target.write_text('# fresh\n\nBody.\n', encoding='utf-8')
        Wiki(root).update()
    # edit the target the way the case names, outside any wiki run: a CRLF
    # copy committed, then normalized by a run; a mode change; or its text
    if case == 'line-endings-only':
        target.write_bytes(target.read_bytes().replace(b'\n', b'\r\n'))
        _git(tmp_path, 'commit', '-q', '-am', 'crlf')
        Wiki(root).update()
    elif case == 'mode-only':
        target.chmod(0o755)
    elif case != 'fresh-clone':
        text = target.read_text(encoding='utf-8')
        if case == 'already-restamped':
            text = re.sub(
                r'^updated: .*$', 'updated: 2020-06-01T00:00:00Z', text, flags=re.M
            )
        target.write_text(text + '\nEdited by hand.\n', encoding='utf-8')
    if case in ('staged-new', 'staged-edit'):
        _git(tmp_path, 'add', str(target.relative_to(tmp_path)))
    # a modification within the stamp's own second, within the minute after
    # it, or past that minute
    offsets = {
        'edited-within-stamp-period': 0.5,
        'edited-within-the-grace': 30,
        'unparseable-stamp': 30,
        'edited-after-the-grace': 120,
    }
    if case in offsets:
        moment = stamped + offsets[case]
        os.utime(target, (moment, moment))
    before = _stamp(target.read_text(encoding='utf-8'))

    now = '2031-01-01T00:00:00Z'
    monkeypatch.setattr(Wiki, '_utc_now', lambda self: now)
    pending = Wiki(root).update(check=True)
    wiki = Wiki(root)
    notices = _capture_notices(wiki)
    wiki.update()
    after = _stamp(target.read_text(encoding='utf-8'))
    restamped = [
        event.path for event in notices if type(event).__name__ == 'RestampEvent'
    ]
    assert (path in restamped) == (expected == 'now')
    if expected == 'now':
        assert path in pending
        assert after == now
    elif expected == 'kept':
        assert path not in pending
        assert after == before
    else:
        assert (before, after) == (None, None)


@_needs_git
def test_a_tool_write_landing_after_its_stamp_is_no_hand_edit(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A run whose write lands past the second its stamp names leaves no edit.

    A run takes one stamp as it starts. When HEAD carries that same
    stamp -- a commit and a new run within one second -- and the run's
    write lands in the next second, the write still counts as the one
    that stamped the file, so the next check finds nothing to do.
    """
    # freeze the clock, so the second run takes the stamp the first commits
    stamp = '2020-01-01T00:00:00Z'
    stamped = dt.datetime(2020, 1, 1, tzinfo=dt.UTC).timestamp()
    monkeypatch.setattr(Wiki, '_utc_now', lambda self: stamp)
    _make_wiki(tmp_path, folders={'notes': ['keep']})
    _git_repo(tmp_path)

    # the first run stamps the index a new page joins, and HEAD carries it
    (tmp_path / 'notes' / 'one.md').write_text('# one\n\nBody.\n', encoding='utf-8')
    Wiki(tmp_path).update()
    _git(tmp_path, 'add', '-A')
    _git(tmp_path, 'commit', '-q', '-m', 'base')
    index = tmp_path / 'notes' / '_index.md'
    head_stamp = _stamp(index.read_text(encoding='utf-8'))

    # the next run's write lands past the second its stamp names, as a slow
    # disk or a loaded machine can make it
    real = filesystem.write_atomic
    moment = stamped + 1.5

    def _late(path: pathlib.Path, text: str) -> None:
        """Write, then date the file past the second its stamp names."""
        real(path, text)
        os.utime(path, (moment, moment))

    (tmp_path / 'notes' / 'two.md').write_text('# two\n\nBody.\n', encoding='utf-8')
    monkeypatch.setattr(filesystem, 'write_atomic', _late)
    Wiki(tmp_path).update()
    monkeypatch.setattr(filesystem, 'write_atomic', real)
    # the run stamped the index within HEAD's second
    assert _stamp(index.read_text(encoding='utf-8')) == head_stamp

    # nothing was edited by hand, so a later run's check finds nothing to do
    now = '2031-01-01T00:00:00Z'
    monkeypatch.setattr(Wiki, '_utc_now', lambda self: now)
    assert Wiki(tmp_path).update(check=True) == []


# a root index block the plan reports as malformed (keys that are not
# column-0 key: value lines) and that a stamp, an order and a strip would turn
# into one the next run repairs
_MALFORMED_INDEX = (
    '\ufeff---\nupdated: ~\nname: a/page\n? complex\n: v\ntags: []\n'
    'updated: {a: 1,\n  b: 2}\nname: a/page\ncreated:\n...\n\n---\n'
    'updated: 1\n---\n\n- [x](x.md) - gone\n\n***\n\nauthored\n'
)

# the hand edits one run settles: the edit, and the file it lands on
_ONE_RUN_CASES = [
    ('crlf-edit-within-the-grace', 'notes/edited.md'),
    ('malformed-block', '_index.md'),
]


@_needs_git
@pytest.mark.parametrize(
    argnames=('case', 'path'),
    argvalues=_ONE_RUN_CASES,
    ids=[case for case, _ in _ONE_RUN_CASES],
)
def test_update_settles_a_hand_edit_in_one_run(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    case: str,
    path: str,
) -> None:
    """One run settles a hand edit, so the next run writes nothing.

    A file saved with CRLF line ends within the grace after its stamp is
    no tool write, since none leaves a carriage return: the run stamps it
    as it rewrites its line ends. A block the plan reports as malformed
    is left as written: the run neither stamps, orders nor strips it, so
    the next run reads the same block and leaves it again.
    """
    # a settled tree committed under an old stamp
    old = '2020-01-01T00:00:00Z'
    stamped = dt.datetime(2020, 1, 1, tzinfo=dt.UTC).timestamp()
    monkeypatch.setattr(Wiki, '_utc_now', lambda self: old)
    _make_wiki(tmp_path, folders={'notes': ['edited']})
    if case == 'malformed-block':
        (tmp_path / '_index.md').write_text(_MALFORMED_INDEX, encoding='utf-8')
    Wiki(tmp_path).update()
    _git_repo(tmp_path)
    _git(tmp_path, 'add', '-A')
    _git(tmp_path, 'commit', '-q', '-m', 'base')

    # a hand edit, saved with CRLF line ends within the grace
    target = tmp_path / path
    edited = target.read_bytes() + b'\nEdited by hand.\n'
    if case == 'crlf-edit-within-the-grace':
        edited = edited.replace(b'\n', b'\r\n')
    target.write_bytes(edited)
    os.utime(target, (stamped + 5, stamped + 5))

    now = '2031-01-01T00:00:00Z'
    monkeypatch.setattr(Wiki, '_utc_now', lambda self: now)
    written = Wiki(tmp_path).update()
    if case == 'malformed-block':
        assert path not in written
        assert target.read_bytes() == edited
    else:
        assert path in written
        assert _stamp(target.read_text(encoding='utf-8')) == now
        assert b'\r' not in target.read_bytes()
    assert Wiki(tmp_path).update() == []


@_needs_git
@pytest.mark.parametrize(
    argnames=('hours', 'restamped'),
    argvalues=[(23, False), (36, True)],
    ids=['same-local-day', 'next-local-day'],
)
def test_update_reads_a_stamp_period_in_the_policy_zone(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    hours: int,
    restamped: bool,
) -> None:
    """A date stamp names a day in the wiki's own zone, not the machine's or UTC.

    Under a date-only format the stamp's period is a whole day, read in
    ``timestamp.timezone``: a hand edit late on that local day -- already
    the next day in UTC -- is within the stamp's period, and one on the
    next local day is an edit.
    """
    monkeypatch.setattr(Wiki, '_utc_now', lambda self: '2020-01-01')
    _make_wiki(tmp_path, folders={'notes': ['edited']})
    settings = tmp_path / '.wiki' / 'settings.json'
    data = json.loads(settings.read_text(encoding='utf-8'))
    data['timestamp'] = {'timezone': 'America/Denver', 'format': '%Y-%m-%d'}
    settings.write_text(json.dumps(data, indent=2) + '\n', encoding='utf-8')
    Wiki(tmp_path).update()
    _git_repo(tmp_path)
    _git(tmp_path, 'add', '-A')
    _git(tmp_path, 'commit', '-q', '-m', 'base')

    # a hand edit, its modification time some hours past local midnight
    page = tmp_path / 'notes' / 'edited.md'
    page.write_text(page.read_text(encoding='utf-8') + '\nEdited.\n', encoding='utf-8')
    midnight = dt.datetime(2020, 1, 1, tzinfo=zoneinfo.ZoneInfo('America/Denver'))
    moment = (midnight + dt.timedelta(hours=hours)).timestamp()
    os.utime(page, (moment, moment))

    monkeypatch.setattr(Wiki, '_utc_now', lambda self: '2031-01-01')
    Wiki(tmp_path).update()
    stamp = _stamp(page.read_text(encoding='utf-8'))
    assert stamp == ('2031-01-01' if restamped else '2020-01-01')


@_needs_git
def test_the_hand_edit_check_never_rewrites_the_git_index(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """The hand-edit check reads the tree without rewriting the git index.

    A read that refreshes stale stat data saves it under ``index.lock``,
    so a ``git add`` or commit run in the same worktree at that moment
    fails on the lock -- and a working-tree diff refreshes even with
    optional locks off. Over stale stat data, a dry run and a writing run
    both leave the index's bytes alone, and the page edited by hand is
    still restamped.
    """
    # a committed wiki under an old stamp, read with the optional locks git
    # takes by default
    monkeypatch.setattr(Wiki, '_utc_now', lambda self: '2020-01-01T00:00:00Z')
    monkeypatch.delenv('GIT_OPTIONAL_LOCKS', raising=False)
    _make_wiki(tmp_path, folders={'notes': ['kept', 'edited']})
    Wiki(tmp_path).update()
    _git_repo(tmp_path)
    _git(tmp_path, 'add', '-A')
    _git(tmp_path, 'commit', '-q', '-m', 'base')

    # every tracked file's stat data goes stale, and one page is edited
    stale = dt.datetime(2020, 1, 1, tzinfo=dt.UTC).timestamp()
    for name in _git(tmp_path, 'ls-files', '-z').stdout.split('\0'):
        if name:
            os.utime(tmp_path / name, (stale, stale))
    page = tmp_path / 'notes' / 'edited.md'
    page.write_text(page.read_text(encoding='utf-8') + '\nEdited.\n', encoding='utf-8')
    index = tmp_path / '.git' / 'index'
    before = index.read_bytes()

    # the dry run names the edit, the writing run restamps it, and neither
    # touches the index
    now = '2031-01-01T00:00:00Z'
    monkeypatch.setattr(Wiki, '_utc_now', lambda self: now)
    assert Wiki(tmp_path).update(check=True) == ['notes/edited.md']
    assert index.read_bytes() == before
    Wiki(tmp_path).update()
    assert index.read_bytes() == before
    assert _stamp(page.read_text(encoding='utf-8')) == now


# ------ helpers


def _stamp(text: str) -> Optional[str]:
    """Return the ``updated:`` value of a closed frontmatter block, if any."""
    block, _ = format.extract_frontmatter(text.split('\n'))
    if not block:
        return None
    return format.read_frontmatter_field(block, 'updated')
