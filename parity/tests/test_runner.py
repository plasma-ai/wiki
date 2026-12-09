"""Test the ``parity.runner`` module.

The matrix runs themselves are covered through the self-check and the
command line; this module carries the planning refusals, the rules that
hold for one side by itself, and what the runner gives each stage: a
cold start, a run per pair of sides, a scan after each command of the
folders it can write in and a check of the whole slot at the end, settings
that stay inside its tree, and a snapshot without what git ignores.
"""

from __future__ import annotations

import dataclasses
import os
import pathlib
import shutil
import sys

import pytest

from parity import cache, compare, matrix, runner, side

from .conftest import NOW, _needs_git

__all__ = [
    'test_work_folder_below_a_wiki_is_refused',
    'test_unknown_stage_is_refused',
    'test_sides_that_fail_alike_are_reported',
    'test_cold_stage_starts_without_the_cache_folder',
    'test_continued_stage_runs_each_side_on_each_tree',
    'test_clean_check_runs_beside_the_sides_and_is_reported_apart',
    'test_reused_run_stands_for_the_first_side',
    'test_engine_takes_the_cases_of_the_ported_commands',
    'test_engine_with_cache_files_of_its_own_is_compared_in_them',
    'test_engine_names_its_own_cache_file_on_stderr_where_v1_names_its',
    'test_write_outside_the_tree_is_reported',
    'test_write_is_reported_where_the_scans_see_it',
    'test_settings_that_lead_out_of_the_tree_are_not_written',
    'test_run_records_what_its_snapshot_left_out',
    'test_corpus_that_reaches_into_a_left_out_folder_is_refused_up_front',
]

# the names a second side keeps its two caches under
_OWN = cache.Names(counts='word_counts.own.json', search='search.own.db')
# a side that runs no wiki command and succeeds, for the tests that read
# what the runner does around a command
_IDLE = (sys.executable, '-c', 'pass')
# a side that runs the command it is given and prints one line more
_WORDY = """
import subprocess, sys
result = subprocess.run(sys.argv[1:], capture_output=True)
sys.stdout.buffer.write(result.stdout + b'more\\n')
sys.stderr.buffer.write(result.stderr)
sys.exit(result.returncode)
"""
# a side that runs no wiki command and prints, on the stream its first argument
# names, an error that names the path below its slot its second argument names
_NAMING = """
import os, pathlib, sys
stream, relpath = sys.argv[1:3]
path = pathlib.Path(os.environ['HOME']).parent / relpath
line = f"Error: [Errno 13] Permission denied: '{path}'\\n"
getattr(sys, stream).write(line)
"""
# a side that writes one file into its home on every command
_STRAY = 'stray'
_STRAYING = (
    sys.executable,
    '-c',
    f'import os, pathlib; pathlib.Path(os.environ["HOME"], {_STRAY!r}).write_text("x")',
)
# a side that changes, on every command, the path below its slot its first
# argument names: it writes the file anew, writes other bytes over it and puts
# its times back, puts the same bytes under a new inode, or makes a file in
# the folder and removes it again
_CHANGING = """
import os, pathlib, sys
how, relpath = sys.argv[1:3]
path = pathlib.Path(os.environ['HOME']).parent / relpath
if how == 'new':
    path.write_bytes(b'stray\\n')
elif how == 'gone':
    (path / 'stray').write_bytes(b'stray\\n')
    (path / 'stray').unlink()
elif how == 'quiet':
    status = os.stat(path)
    path.write_bytes(b'x' * status.st_size)
    os.utime(path, ns=(status.st_atime_ns, status.st_mtime_ns))
else:
    spare = path.with_name('spare')
    spare.write_bytes(path.read_bytes())
    os.replace(spare, path)
"""


def test_work_folder_below_a_wiki_is_refused(tmp_path: pathlib.Path) -> None:
    """A work folder under a declared wiki is refused before any snapshot.

    Every side runs under a scratch home, so a ``.wiki/settings.json``
    above the work folder -- the user's own config home included -- reads
    as an enclosing wiki, and each command run from inside the snapshot's
    wiki would fail the same way on both sides and compare equal.
    """
    (tmp_path / '.wiki').mkdir()
    (tmp_path / '.wiki' / 'settings.json').write_text('{}\n')
    corpus = runner.Corpus(label='example', checkout=tmp_path / 'checkout', root='wiki')
    with pytest.raises(ValueError, match='lies below'):
        runner.prepare(corpus, work=tmp_path / 'work')
    assert not (tmp_path / 'work').exists()


@_needs_git
def test_unknown_stage_is_refused(
    tmp_path: pathlib.Path,
    corpus: runner.Corpus,
) -> None:
    """A stage name the plan does not hold is an error, not an empty run.

    A run of no stage finds no difference, so a mistyped name would read
    as a pass.
    """
    plan = runner.prepare(corpus, work=tmp_path / 'work')
    with pytest.raises(ValueError, match='No stage is named'):
        runner.run(plan, [], now=NOW, only=['query', 'wirte'])


@_needs_git
def test_sides_that_fail_alike_are_reported(
    tmp_path: pathlib.Path,
    corpus: runner.Corpus,
) -> None:
    """Two sides that run no wiki command do not pass by agreeing.

    Both sides exit 1 with no output on every command, so no stream, exit
    code or tree differs between them. Each command that is built to
    succeed, or to fail as an error, is still reported on each side, and
    each search and match that is built to find something is listed as
    one that found nothing.
    """
    argv = (sys.executable, '-c', 'raise SystemExit(1)')
    broken = [side.Side(name=name, argv=argv, notice=False) for name in ('one', 'two')]
    plan = runner.prepare(corpus, work=tmp_path / 'work')
    result = runner.run(plan, broken, now=NOW, only=['query'])
    assert {difference.aspect for difference in result.differences} == {'unexpected'}
    reported = {(difference.run, difference.case) for difference in result.differences}
    for name in ('one', 'two'):
        assert {(name, 'map'), (name, 'match (')} <= reported
    # exit 1 is what a search with no match returns: the cases built to find
    # something are listed, the ones built to find nothing are not
    (stage,) = result.report['stages']
    no_hit = stage['no_hit']
    term, *_ = plan.sample.terms
    assert f'search {term}' in no_hit
    assert not any(matrix._ABSENT in name for name in no_hit)


@_needs_git
def test_cold_stage_starts_without_the_cache_folder(
    tmp_path: pathlib.Path,
    corpus: runner.Corpus,
) -> None:
    """A cold stage removes the cache folder its tree was cloned with.

    The snapshot holds the caches the checkout had, and ``write`` is the
    stage that builds both from nothing. A side that runs no wiki
    command leaves the tree as the stage gave it: without the folder.
    """
    idle = side.Side(name='idle', argv=_IDLE, notice=False)
    work = tmp_path / 'work'
    plan = runner.prepare(corpus, work=work)
    runner.run(plan, [idle], now=NOW, only=['write'], keep=True)
    assert (work / 'snapshot' / corpus.root / cache.CACHE).is_dir()
    tree = plan.kept / 'write' / 'idle' / 'tree'
    assert (tree / corpus.root).is_dir()
    assert not (tree / corpus.root / cache.CACHE).exists()


@_needs_git
def test_continued_stage_runs_each_side_on_each_tree(
    tmp_path: pathlib.Path,
    corpus: runner.Corpus,
) -> None:
    """A stage that continues another has one run per pair of sides.

    ``cross`` runs each side on the tree each side left after ``write``,
    so each engine reads the caches the other wrote. A run on the first
    side's trees alone would compare an engine only with itself.
    """
    idle = [side.Side(name=name, argv=_IDLE, notice=False) for name in ('one', 'two')]
    plan = runner.prepare(corpus, work=tmp_path / 'work')
    result = runner.run(plan, idle, now=NOW, only=['cross'])
    runs = {stage['name']: stage['runs'] for stage in result.report['stages']}
    assert runs == {
        'write': ['one', 'two'],
        'cross': ['one on one', 'one on two', 'two on one', 'two on two'],
    }


def test_clean_check_runs_beside_the_sides_and_is_reported_apart(
    tmp_path: pathlib.Path,
    corpus: runner.Corpus,
) -> None:
    """The first side under another hash seed is compared with the first side alone.

    Each other side is compared on the runs it has without the clean check:
    in ``cross`` the clean check's side runs on the first side's tree and
    its own, and only the first side runs on its tree. What it differs in
    is the clean check's, apart from the differences of the other sides,
    and a function handed each stage sees the runs of the sides alone.
    """
    one, two, other = (
        side.Side(name=name, argv=_IDLE, notice=False)
        for name in ('one', 'two', 'other')
    )
    wordy = dataclasses.replace(two, argv=(sys.executable, '-c', 'print("more")'))
    plan = runner.prepare(corpus, work=tmp_path / 'work')
    handed = []
    result = runner.run(
        plan=plan,
        sides=[one, other],
        now=NOW,
        only=['cross'],
        again=wordy,
        each=lambda stage, runs: handed.append([run.name for run in runs]),
    )
    runs = {stage['name']: stage['runs'] for stage in result.report['stages']}
    paired = ['one on one', 'one on other', 'other on one', 'other on other']
    assert runs == {'write': ['one', 'other'], 'cross': paired}
    clean = {stage['name']: stage['clean']['runs'] for stage in result.report['stages']}
    checked = ['one on one', 'one on two', 'two on one', 'two on two']
    assert clean == {'write': ['one', 'two'], 'cross': checked}
    assert handed == list(runs.values())
    assert not result.differences
    found = {(item.stage, item.run, item.aspect) for item in result.clean}
    assert ('write', 'two', 'stdout') in found
    assert ('cross', 'two on two', 'stdout') in found
    assert {run for _, run, _ in found} == {'two', 'two on one', 'two on two'}


def test_reused_run_stands_for_the_first_side(
    tmp_path: pathlib.Path,
    corpus: runner.Corpus,
) -> None:
    """A run the caller made of the first side is compared in place of a new one.

    The first side does not run that stage again, so a later side is held
    to the record it reused. A run of another side, or of a stage whose
    tree another stage continues, is refused: the reference must be the
    first side's own, on a tree the run still has.
    """
    one, two = (
        side.Side(name=name, argv=_IDLE, notice=False) for name in ('one', 'two')
    )
    wordy = dataclasses.replace(two, argv=(sys.executable, '-c', 'print("more")'))
    plan = runner.prepare(corpus, work=tmp_path / 'work')
    kept = {}
    runner.run(
        plan=plan,
        sides=[one],
        now=NOW,
        only=['write', 'full'],
        each=lambda stage, runs: kept.update({stage.name: runs[0]}),
    )
    full = {'full': kept['full']}
    reused = runner.run(plan, [one, wordy], now=NOW, only=['full'], reused=full)
    assert {item.run for item in reused.differences} == {'two'}
    (stage,) = reused.report['stages']
    assert stage['runs'] == ['one', 'two']
    write = {'write': kept['write']}
    refused = (
        ([wordy, one], ['full'], full, 'must be'),
        ([one, wordy], ['cross'], write, 'continues or is continued'),
    )
    for sides, only, given, message in refused:
        with pytest.raises(ValueError, match=message):
            runner.run(plan, sides, now=NOW, only=only, reused=given)


@_needs_git
def test_engine_takes_the_cases_of_the_ported_commands(
    tmp_path: pathlib.Path,
    corpus: runner.Corpus,
    engine: side.Side,
) -> None:
    """An engine that holds some commands runs their cases, and v1 the rest.

    The second side here prints one line more than v1 on every command it
    is given, so the cases it took are the cases that differ. With
    ``read`` and ``update --check`` ported it takes every ``read`` of
    ``query`` and the dry run of ``full``, and nothing else: v1 runs
    ``update --full`` on the engine's clone, where it leaves the tree it
    leaves on its own, so no tree differs. The report names the side that
    ran each case, how many cases of a stage the engine took and which it
    did not. With no list every case is the engine's.
    """
    wordy = dataclasses.replace(
        engine,
        name='wordy',
        argv=(sys.executable, '-c', _WORDY, *engine.argv),
    )
    plan = runner.prepare(corpus, work=tmp_path / 'work')
    commands = ['read', 'update --check']
    result = runner.run(
        plan=plan,
        sides=[engine, wordy],
        now=NOW,
        only=['query', 'full'],
        commands=commands,
    )
    assert result.report['ported'] == commands
    assert {difference.aspect for difference in result.differences} == {'stdout'}
    differing = {
        (difference.stage, difference.case) for difference in result.differences
    }
    taken = set()
    for stage in result.report['stages']:
        left = stage['engine']['left']
        assert stage['engine']['took'] == len(stage['cases']) - len(left)
        for case in stage['cases']:
            dry = case['args'][:2] == ['update', '--check']
            ported = dry or (case['args'][0] == 'read')
            ran = 'wordy' if ported else engine.name
            assert case['runs']['wordy']['side'] == ran
            assert case['runs'][engine.name]['side'] == engine.name
            assert (case['name'] in left) == (not ported)
            if ported:
                taken.add((stage['name'], case['name']))
    assert differing == taken
    assert ('full', 'update --check --full') in taken
    assert ('full', 'update --full') not in taken
    whole = runner.run(plan, [engine, wordy], now=NOW, only=['full'])
    assert 'ported' not in whole.report
    (stage,) = whole.report['stages']
    assert 'engine' not in stage
    cases = {difference.case for difference in whole.differences}
    assert cases == {'update --check --full', 'update --full'}


@_needs_git
def test_engine_with_cache_files_of_its_own_is_compared_in_them(
    tmp_path: pathlib.Path,
    corpus: runner.Corpus,
    engine: side.Side,
) -> None:
    """An engine that keeps what v1 keeps, in files of its own, shows no difference.

    The second side declares names of its own for the two caches and
    holds no command, so v1 runs every case on its clone, lent the
    clone's caches. The whole matrix then agrees: a stage on the snapshot
    starts both sides from the caches the snapshot holds, a cold stage
    builds each side's caches under its own names, and ``cross`` hands
    each side the caches the other left. The tree the second side ends
    the cold stage with holds no cache file of v1's.
    """
    own = cache.Names(counts='word_counts.own.json', search='search.own.db')
    second = dataclasses.replace(engine, name='second', caches=own)
    work = tmp_path / 'work'
    plan = runner.prepare(corpus, work=work)
    result = runner.run(plan, [engine, second], now=NOW, keep=True, commands=[])
    assert result.differences == ()
    took = [stage['engine']['took'] for stage in result.report['stages']]
    assert took == [0] * len(plan.stages)
    folder = pathlib.PurePath('tree', corpus.root, cache.CACHE)
    cold = plan.kept / 'write'
    held = sorted(os.listdir(cold / engine.name / folder))
    assert held == ['.gitignore', 'search.db', 'word_counts.json']
    held = sorted(os.listdir(cold / 'second' / folder))
    assert held == ['.gitignore', 'search.own.db', 'word_counts.own.json']
    warm = set(os.listdir(plan.kept / 'query' / 'second' / folder))
    assert {'word_counts.json', 'word_counts.own.json'} <= warm


@_needs_git
@pytest.mark.parametrize(
    argnames=('stream', 'folder', 'aspects'),
    argvalues=[
        ('stderr', '{root}/.wiki/cache', set()),
        ('stdout', '{root}/.wiki/cache', {'stdout'}),
        ('stderr', 'home/.wiki/cache', {'stderr'}),
    ],
    ids=['stderr', 'stdout', 'another folder'],
)
def test_engine_names_its_own_cache_file_on_stderr_where_v1_names_its(
    tmp_path: pathlib.Path,
    corpus: runner.Corpus,
    stream: str,
    folder: str,
    aspects: set[str],
) -> None:
    """An error that names the engine's own cache file reads as v1's that names v1's.

    Each side prints the path of its write-ahead file of the search index
    on every command, under its own name. On stderr, below the cache
    folder of the wiki the command runs on, the engine's name reads as
    v1's and the two agree. stdout is compared as printed, and so is a
    path below another folder.
    """
    relpath = folder.format(root=f'tree/{corpus.root}')
    sides = []
    for name, caches in (('v1', cache.Names()), ('own', _OWN)):
        printed = f'{relpath}/{caches.search}-wal'
        argv = (sys.executable, '-c', _NAMING, stream, printed)
        sides.append(side.Side(name=name, argv=argv, notice=False, caches=caches))
    plan = runner.prepare(corpus, work=tmp_path / 'work')
    result = runner.run(plan, sides, now=NOW, only=['full'])
    found = {
        difference.aspect
        for difference in result.differences
        if (difference.run == 'own') and (difference.aspect in ('stdout', 'stderr'))
    }
    assert found == aspects


@_needs_git
def test_write_outside_the_tree_is_reported(
    tmp_path: pathlib.Path,
    corpus: runner.Corpus,
) -> None:
    """A file a side writes into its home is a difference like one in the tree.

    The scan covers the whole slot, so a side that leaves a file in its
    home, where the other leaves none, differs in tree and touched set
    at that path.
    """
    idle = side.Side(name='idle', argv=_IDLE, notice=False)
    straying = side.Side(name='straying', argv=_STRAYING, notice=False)
    plan = runner.prepare(corpus, work=tmp_path / 'work')
    result = runner.run(plan, [idle, straying], now=NOW, only=['full'])
    found = {
        (difference.run, difference.aspect, difference.detail)
        for difference in result.differences
    }
    path = f'home/{_STRAY}'
    assert {('straying', 'tree', path), ('straying', 'touched', path)} <= found


@_needs_git
@pytest.mark.parametrize(
    argnames=('how', 'relpath', 'scanned'),
    argvalues=[
        ('new', 'tree/other/stray', True),
        ('new', 'tree/stray', False),
        ('quiet', 'tree/notes.txt', False),
        ('same', 'tree/notes.txt', False),
        ('gone', 'tree', False),
    ],
    ids=['link folder', 'new file', 'quiet write', 'new inode', 'file come and gone'],
)
def test_write_is_reported_where_the_scans_see_it(
    tmp_path: pathlib.Path,
    corpus: runner.Corpus,
    how: str,
    relpath: str,
    scanned: bool,
) -> None:
    """A write after each case is reported on its case, or else at the end.

    After each command only the wiki, the folders its settings let pages
    link into, the home and the neutral folder are scanned. A write
    anywhere else in the slot is still reported, against the stage: the
    check at its end catches a new file, other bytes behind the old
    times, the same bytes under a new inode, and a file that came and
    went, on its folder.
    """
    checkout = tmp_path / 'checkout'
    shutil.copytree(corpus.checkout, checkout, symlinks=True)
    (checkout / 'other').mkdir()
    (checkout / 'notes.txt').write_text('Notes.\n', encoding='utf-8')
    settings = checkout / corpus.root / runner.WIKI_SETTINGS
    settings.write_text('{"links": {"external": ["../other"]}}\n', encoding='utf-8')
    idle = side.Side(name='idle', argv=_IDLE, notice=False)
    argv = (sys.executable, '-c', _CHANGING, how, relpath)
    changing = side.Side(name='changing', argv=argv, notice=False)
    linked = dataclasses.replace(corpus, checkout=checkout)
    plan = runner.prepare(linked, work=tmp_path / 'work')
    result = runner.run(plan, [idle, changing], now=NOW, only=['full'])
    found = {
        (difference.case, difference.aspect)
        for difference in result.differences
        if (difference.run, difference.detail) == ('changing', relpath)
    }
    (full,) = (stage for stage in plan.stages if stage.name == 'full')
    first = full.cases[0].name
    if scanned:
        assert {(first, 'tree'), (first, 'touched')} <= found
        assert (compare.END, 'tree') not in found
    else:
        assert found == {(compare.END, 'tree')}


@_needs_git
def test_settings_that_lead_out_of_the_tree_are_not_written(
    tmp_path: pathlib.Path,
    corpus: runner.Corpus,
) -> None:
    """A stage writes no settings through a link that leaves its tree.

    A clone keeps the target of a symlink as it is written, so the settings
    of a stage would land in the file the link names: in the checkout the
    snapshot was taken from, where the target is absolute. The run is
    refused, and the file outside the tree stays as it was.
    """
    checkout = tmp_path / 'checkout'
    shutil.copytree(corpus.checkout, checkout, symlinks=True)
    outside = tmp_path / 'settings.json'
    settings = checkout / corpus.root / runner.WIKI_SETTINGS
    settings.rename(outside)
    settings.symlink_to(outside)
    held = outside.read_bytes()
    idle = side.Side(name='idle', argv=_IDLE, notice=False)
    linked = dataclasses.replace(corpus, checkout=checkout)
    plan = runner.prepare(linked, work=tmp_path / 'work')
    stage = matrix.Stage(name='set', cases=plan.stages[0].cases, settings='{}\n')
    with pytest.raises(ValueError, match='leads out of'):
        runner.run(dataclasses.replace(plan, stages=(stage,)), [idle], now=NOW)
    assert outside.read_bytes() == held


@_needs_git
def test_run_records_what_its_snapshot_left_out(
    tmp_path: pathlib.Path,
    corpus: runner.Corpus,
) -> None:
    """A run's report names the folders its snapshot left out.

    A folder git ignores outside the wiki is no part of any tree, so the
    record says which the comparison never saw.
    """
    checkout = tmp_path / 'checkout'
    shutil.copytree(corpus.checkout, checkout, symlinks=True)
    (checkout / '.gitignore').write_text('build/\n', encoding='utf-8')
    (checkout / 'build').mkdir()
    (checkout / 'build' / 'output').write_text('Output.\n', encoding='utf-8')
    idle = side.Side(name='idle', argv=_IDLE, notice=False)
    linked = dataclasses.replace(corpus, checkout=checkout)
    plan = runner.prepare(linked, work=tmp_path / 'work')
    result = runner.run(plan, [idle], now=NOW, only=['full'])
    assert result.report['snapshot_left_out'] == ['build']
    assert not (plan.work / 'snapshot' / 'build').exists()


@_needs_git
def test_corpus_that_reaches_into_a_left_out_folder_is_refused_up_front(
    tmp_path: pathlib.Path,
    corpus: runner.Corpus,
) -> None:
    """A wiki that links into a folder its snapshot leaves out fails the check.

    The check every command makes before its first corpus runs carries
    the refusal, so no corpus runs for hours before a later one is
    refused, and no work folder is left to block the next run.
    """
    checkout = tmp_path / 'checkout'
    shutil.copytree(corpus.checkout, checkout, symlinks=True)
    (checkout / '.gitignore').write_text('build/\n', encoding='utf-8')
    (checkout / 'build').mkdir()
    (checkout / 'build' / 'report.md').write_text('A report.\n', encoding='utf-8')
    page = checkout / corpus.root / 'reaching.md'
    page.write_text('See [[../build/report]].\n', encoding='utf-8')
    linked = dataclasses.replace(corpus, checkout=checkout)
    work = tmp_path / 'work'
    with pytest.raises(ValueError, match='which git ignores'):
        runner.validate(linked, work=work)
    with pytest.raises(ValueError, match='which git ignores'):
        runner.prepare(linked, work=work)
    assert not work.exists()
