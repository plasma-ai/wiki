"""Test the ``parity.matrix`` module.

The stages are covered through the self-check, which runs every case;
this module carries what the sample may draw, and the cases the stages
build on a folder the sample names as refused.
"""

from __future__ import annotations

import pathlib

from parity import matrix

__all__ = [
    'test_sample_draws_plain_pages_and_the_words_their_commands_read',
    'test_scoped_cases_run_on_a_folder_the_wiki_takes',
    'test_folder_the_repository_ignores_is_refused_by_every_scoped_case',
]

#: a managed page with words in its body and in each field a match reads
PAGE = (
    '---\n'
    'name: topic/entry\n'
    'desc: Summary sentence.\n'
    'tags: [alpha, gamma]\n'
    '---\n\n'
    '# Heading\n\nSchrödinger wrote paragraphs.\n'
)


def test_sample_draws_plain_pages_and_the_words_their_commands_read(
    tmp_path: pathlib.Path,
) -> None:
    """The sample names regular pages, and words from the text each command reads.

    A symlinked page and a name that opens with a dash are not drawn. Body
    words feed the searches, and the field words come from the field their
    match reads. Part of a longer word is no word: the search index holds
    the whole word, with its accent folded. A page with no ``name`` field
    gives no word: the wiki does not manage it, so search may not hold it.
    """
    # a wiki holding a managed page, a dashed name, a bare page and a symlink
    root = tmp_path / 'wiki'
    (root / 'topic').mkdir(parents=True)
    for folder in (root, root / 'topic'):
        (folder / '_index.md').write_text('# Index\n', encoding='utf-8')
    (root / 'topic' / 'entry.md').write_text(PAGE, encoding='utf-8')
    (root / 'topic' / '-dashed.md').write_text(PAGE, encoding='utf-8')
    (root / 'topic' / 'bare.md').write_text('Unmanaged prose.\n', encoding='utf-8')
    (root / 'linked.md').symlink_to(root / 'topic' / 'entry.md')
    # the sample names the folder and the regular pages
    drawn = matrix.sample(root, seed=0)
    assert drawn.scopes == ('topic',)
    assert set(drawn.pages) == {'topic/bare.md', 'topic/entry.md'}
    # each word comes from the text its command reads
    body = {'Heading', 'wrote', 'paragraphs'}
    terms = set(drawn.terms)
    assert terms
    assert terms <= body
    assert drawn.scoped in body
    assert drawn.desc in {'Summary', 'sentence'}
    assert drawn.label in {'topic', 'entry', 'alpha', 'gamma'}
    word, tag = drawn.tagged
    assert word in body
    assert tag in {'alpha', 'gamma'}


def test_scoped_cases_run_on_a_folder_the_wiki_takes(tmp_path: pathlib.Path) -> None:
    """The scoped cases run on a folder the wiki takes, the refusals on another.

    A folder with no index under a name the wiki takes no folder below
    runs five of the seven scoped commands and refuses two. Were the
    scoped cases built on such a folder whenever the sample draws it
    first, a run would compare the refusals only then, and would lose its
    ``read`` of an indexed folder and its ``new`` below one. So ``read``
    and ``new`` are built to fail on the first refused scope, wherever the
    sample holds it, and every scoped case runs on the first scope that is
    none, with the scoped word drawn below that folder. Here the refused
    folder sorts first. A folder named as refused that the sample did not
    draw changes nothing, and a sample that holds only refused scopes has
    the two refusals and no other scoped case.
    """
    # a wiki holding an indexed folder and, before it, a folder with no index
    root = tmp_path / 'wiki'
    (root / 'topic').mkdir(parents=True)
    (root / 'alpha[').mkdir()
    for folder in (root, root / 'topic'):
        (folder / '_index.md').write_text('# Index\n', encoding='utf-8')
    (root / 'topic' / 'entry.md').write_text(PAGE, encoding='utf-8')
    (root / 'alpha[' / 'bare.md').write_text('Unmanaged prose.\n', encoding='utf-8')
    plain = matrix.sample(root, seed=0)
    assert plain.scopes == ('alpha[', 'topic')
    assert (plain.refused, plain.scoped) == ((), None)
    assert matrix.sample(root, seed=0, refused=['absent[']) == plain
    # the sample lists the refused folder, and draws its word below the other
    drawn = matrix.sample(root, seed=0, refused=['alpha[', 'absent['])
    assert drawn.refused == ('alpha[',)
    assert drawn.scoped in {'Heading', 'wrote', 'paragraphs'}
    stages = {stage.name: stage.cases for stage in matrix.stages(drawn)}
    query = {case.args: case for case in stages['query']}
    for args in (
        ('map', 'topic'),
        ('search', drawn.scoped, 'topic', '--json'),
        ('read', 'topic'),
    ):
        assert query[args].codes <= {0, 1}
    assert query[('read', 'alpha[')].codes == {2}
    assert ('map', 'alpha[') not in query
    made = {
        case.args[1]: (case.codes, case.writes)
        for case in stages['write']
        if case.args[0] == 'new'
    }
    assert made['topic/paritynew'] == ({0}, True)
    assert made['alpha[/paritynew'] == ({2}, False)
    assert {case.inside for case in stages['pristine']} == {None, '', 'topic'}
    # with no other scope the two refusals stand alone
    only = matrix.sample(root, seed=0, refused=['alpha[', 'topic'])
    assert only.refused == only.scopes
    scoped = [
        case.args
        for stage in matrix.stages(only)
        for case in stage.cases
        if case.args[:1] in (('read',), ('new',), ('map',)) and len(case.args) > 1
    ]
    assert ('read', 'alpha[') in scoped
    assert ('read', 'topic') not in scoped
    assert ('map', 'topic') not in scoped


def test_folder_the_repository_ignores_is_refused_by_every_scoped_case(
    tmp_path: pathlib.Path,
) -> None:
    """A scope git ignores is refused; the writes of one folder run on another.

    Every side refuses a folder the repository's ignore rules exclude as a
    scope, so its ``lint`` and ``update --check`` are built to fail, as its
    ``read`` and the ``new`` below it are, and the scoped cases, the writes
    of one folder and from inside the wiki among them, run on the first
    scope the wiki takes. A sample with no such scope has no stage of
    scoped writes.
    """
    # a wiki holding an indexed folder and, before it, one git ignores
    root = tmp_path / 'wiki'
    for folder in ('build', 'topic'):
        (root / folder).mkdir(parents=True)
        (root / folder / '_index.md').write_text('# Index\n', encoding='utf-8')
    (root / '_index.md').write_text('# Index\n', encoding='utf-8')
    (root / 'topic' / 'entry.md').write_text(PAGE, encoding='utf-8')
    assert matrix.folders(root) == ['build', 'topic']
    drawn = matrix.sample(root, seed=0, ignored=['build'])
    assert (drawn.refused, drawn.ignored) == (('build',), ('build',))
    stages = {stage.name: stage.cases for stage in matrix.stages(drawn)}
    pristine = {case.args: case.codes for case in stages['pristine']}
    assert (
        pristine[('lint', 'build')] == pristine[('update', '--check', 'build')] == {2}
    )
    assert pristine[('lint', 'topic')] == {0, 1}
    writes = [(case.args, case.inside) for case in stages['scoped'] if case.writes]
    expected = [
        (('update', 'topic'), None),
        (('update', '--full', 'topic'), None),
        (('update',), 'topic'),
        (('update', 'topic'), ''),
    ]
    assert writes == expected
    # with no scope the wiki takes there are no writes of one folder
    only = matrix.sample(root, seed=0, ignored=['build', 'topic'])
    assert 'scoped' not in {stage.name for stage in matrix.stages(only)}
