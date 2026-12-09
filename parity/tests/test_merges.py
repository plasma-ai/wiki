"""Test the ``parity.merges`` module.

A history is built the way one grows: branches that each add a page and
converge the wiki, and merge commits that join them. The replay then merges
each one again with v1's own driver and runs v1 on what the merge leaves.
"""

from __future__ import annotations

import dataclasses
import json
import multiprocessing
import os
import pathlib
import queue
import shutil
import sys
import time
import types
from collections.abc import Sequence
from typing import Any

import pytest

from parity import (
    __main__ as cli,
    cache,
    compare,
    manifest,
    merges,
    oracle,
    replay,
    runner,
    selfcheck,
    side,
)

from .conftest import NOW, _declare, _git, _needs_git

__all__ = [
    'test_history_replays_alike_on_one_engine_and_fills_the_cache',
    'test_side_that_merges_differently_is_reported',
    'test_engine_is_compared_with_what_the_cache_holds',
    'test_entry_of_another_first_tree_is_reported',
    'test_workers_share_the_merges_of_a_long_history',
    'test_cache_follows_the_engine_files_and_not_the_version',
    'test_cache_key_follows_what_v1_is_handed_and_nothing_else',
    'test_cache_key_follows_the_stamp_the_merge_and_the_run',
    'test_stamp_follows_what_the_launcher_runs_and_not_where_it_lies',
    'test_entries_outlive_a_change_to_the_comparison_and_not_one_to_a_command',
    'test_wiki_a_merge_leaves_as_another_left_it_shares_the_replay',
    'test_input_is_replayed_once_across_runs_and_workers',
    'test_history_of_two_wikis_shares_the_replays_of_each_apart',
    'test_whole_replay_reports_an_entry_that_is_not_what_v1_does',
    'test_whole_replay_reports_a_side_that_answers_one_input_two_ways',
    'test_input_holds_what_a_command_on_the_wiki_reads_and_nothing_else',
    'test_path_of_an_input_that_stays_taken_ends_the_merge_in_an_error',
    'test_run_that_stores_the_passes_of_another_side_is_refused',
    'test_engine_that_holds_the_dry_run_is_compared_on_the_trees_v1_merged',
    'test_engine_names_its_own_cache_file_on_stderr_where_v1_names_its',
    'test_merges_command_replays_a_history',
    'test_merge_that_ends_in_an_error_costs_no_other_result',
    'test_merges_run_that_would_compare_nothing_is_refused',
    'test_history_of_a_checkout_that_is_no_repository_is_refused',
]

# a side whose merge driver adds a line to the file it merged, and that runs
# every other command as the side it wraps
LINE = """
import subprocess, sys
result = subprocess.run(sys.argv[1:])
if '_merge' in sys.argv:
    merged = sys.argv[sys.argv.index('_merge') + 2]
    with open(merged, 'ab') as handle:
        handle.write(b'\\n')
sys.exit(result.returncode)
"""
# a side whose merge driver merges nothing and says so
FAILING = """
import subprocess, sys
if '_merge' in sys.argv:
    sys.exit(1)
sys.exit(subprocess.run(sys.argv[1:]).returncode)
"""
# a side whose `update` also writes a file beside the wiki it runs on
STRAYING = """
import pathlib, subprocess, sys
result = subprocess.run(sys.argv[1:])
if ('update' in sys.argv) and ('--check' not in sys.argv):
    root = pathlib.Path(sys.argv[sys.argv.index('--path') + 1])
    (root.parent / 'stray.txt').write_bytes(b'')
sys.exit(result.returncode)
"""
# a side whose program is gone once it ran a command: it is handed the path
# of its own interpreter, a link, and removes it
VANISHING = """
import os, subprocess, sys
link, *command = sys.argv[1:]
result = subprocess.run(command)
if '--version' not in command:
    os.unlink(link)
sys.exit(result.returncode)
"""
# a side that runs its command and, on `update --check`, ends stderr with an
# error that names the file of its wiki's cache folder its first argument names
NAMING = """
import pathlib, subprocess, sys
name, *command = sys.argv[1:]
result = subprocess.run(command)
if ('update' in command) and ('--check' in command):
    root = pathlib.Path(command[command.index('--path') + 1])
    path = root / '.wiki' / 'cache' / name
    sys.stderr.write(f"Error: [Errno 13] Permission denied: '{path}'\\n")
sys.exit(result.returncode)
"""
# a side that prints, on each dry run of a whole wiki, how many it ran before:
# its first argument names the file that counts them
COUNTING = """
import pathlib, subprocess, sys
count, *command = sys.argv[1:]
result = subprocess.run(command)
if ('--check' in command) and ('--full' in command):
    path = pathlib.Path(count)
    done = len(path.read_bytes()) if path.exists() else 0
    path.write_bytes(b'.' * (done + 1))
    print(done)
sys.exit(result.returncode)
"""
# the names the doctored side keeps its two caches under
_OWN = cache.Names(counts='word_counts.own.json', search='search.own.db')
# the index both branches of the second merge add a row to, as a manifest path
_INDEX = 'tree/hello/guides/_index.md'
# how many merges the long history holds: more than two workers take in one
# run of neighbors each
_LONG = 17
# the wiki whose input is taken, below a folder of the tree, and the files
# its tree holds before a change
_WIKI = 'a/wiki'
_FILES = {
    f'{_WIKI}/.wiki/settings.json': '{}\n',
    f'{_WIKI}/_index.md': 'Index.\n',
    f'{_WIKI}/page.md': 'Page.\n',
    'a/other.txt': 'Other.\n',
    'b/x.txt': 'X.\n',
}


@_needs_git
def test_history_replays_alike_on_one_engine_and_fills_the_cache(
    history: runner.Corpus,
    engine: side.Side,
    tmp_path: pathlib.Path,
) -> None:
    """v1 replays every merge alike under two hash seeds, and the cache keeps it.

    The three merges are what the history was built to hold: one that
    reaches no driver, one whose driver merges an index clean, and one
    whose driver leaves a page in conflict, which ``update`` refuses. Only
    the first, which git made alone, names an input its wiki could share a
    replay on. A second run reads all three from the cache and runs no
    side: it makes each row again from what v1 left. A run at another
    instant finds none there.
    """
    (told,) = merges.histories([history])
    plan = merges.prepare(told, work=tmp_path / 'work', at=tmp_path / 'at')
    sides = selfcheck._seeded(engine)
    stamped = merges.stamp(oracle.load(), engine.name, selfcheck._seeded(engine)[0])
    store = tmp_path / 'cache'
    done = list(
        merges.run(plan, plan.merges, sides, now=NOW, store=store, stamped=stamped)
    )
    assert [item.error for item in done] == [None, None, None]
    assert [item.differences for item in done] == [(), (), ()]
    reports = {item.commit: item.report for item in done}
    first, second, third = (reports[merge.commit] for merge in plan.merges)
    assert (first['driver_calls'], first['unmerged'], first['refused']) == (0, 0, [])
    assert (second['driver_calls'], second['unmerged']) == (1, 0)
    assert (second['refused'], second['unconverged']) == ([], [])
    # one path in three stages, and a tree no update takes
    assert (third['driver_calls'], third['unmerged']) == (1, 3)
    assert third['refused'] == [history.root]
    inputs = [report['stages'][1]['input'] for report in (first, second, third)]
    assert [digest is None for digest in inputs] == [False, True, True]
    counts = merges.summary(done)
    assert (counts['merges'], counts['cached'], counts['driven']) == (3, 0, 2)
    assert (counts['conflicted'], counts['refused']) == (1, 1)
    # the cache answers a second run alone
    again = list(
        merges.run(plan, plan.merges, sides, now=NOW, store=store, stamped=stamped)
    )
    assert [item.cached for item in again] == [True, True, True]
    # each row is made anew from what v1 left: its one run, case by case
    name = sides[0].name
    for item in again:
        fresh, held = reports[item.commit], item.report
        for key in ('driver_calls', 'unmerged', 'refused', 'unconverged'):
            assert held[key] == fresh[key]
        for old, new in zip(fresh['stages'], held['stages'], strict=True):
            assert new['runs'] == [name]
            made = [case['runs'][name] for case in old['cases']]
            read = [case['runs'][name] for case in new['cases']]
            assert read == made
    # an entry is keyed on the instant
    later = '2026-01-02T03:04:06Z'
    other = list(
        merges.run(
            plan, plan.merges[:1], sides, now=later, store=store, stamped=stamped
        )
    )
    assert [item.cached for item in other] == [False]


@_needs_git
@pytest.mark.parametrize(
    ('script', 'expected', 'driven'),
    [
        (LINE, (merges.MERGE, merges.MERGE, 'tree', _INDEX), True),
        (FAILING, (merges.MERGE, merges.MERGE, 'unmerged', _INDEX), True),
        (STRAYING, ('hello', compare.END, 'tree', 'tree/stray.txt'), False),
    ],
    ids=['line', 'failing', 'straying'],
)
def test_side_that_merges_differently_is_reported(
    history: runner.Corpus,
    engine: side.Side,
    tmp_path: pathlib.Path,
    script: str,
    expected: tuple[str, str, str, str],
    driven: bool,
) -> None:
    """A side that leaves another tree or another index than v1 is reported.

    A driver that adds a line to the index it merged shows as a tree
    difference there, and one that merges nothing as index entries left
    unmerged. Neither shows on the merge that reaches no driver. A side
    whose ``update`` writes beside its wiki shows at the end of every
    merge, in the scan of the whole slot.
    """
    (told,) = merges.histories([history])
    plan = merges.prepare(told, work=tmp_path / 'work', at=tmp_path / 'at')
    doctored = _doctored(engine, tmp_path, script)
    done = list(merges.run(plan, plan.merges, [engine, doctored], now=NOW))
    found = {item.commit: item.differences for item in done}
    first, second, _ = (found[merge.commit] for merge in plan.merges)
    stage, case, aspect, detail = expected
    difference = merges.Difference(stage, 'doctored', case, aspect, detail)
    assert difference in second
    if driven:
        assert first == ()
    else:
        assert difference in first


@_needs_git
def test_engine_is_compared_with_what_the_cache_holds(
    history: runner.Corpus,
    engine: side.Side,
    tmp_path: pathlib.Path,
) -> None:
    """A second engine is compared with v1's cached run as with a live one.

    The run of v1 alone fills the cache. The run with an engine then runs
    v1 on no merge, and reports of the doctored driver what a run against
    a live v1 reports.
    """
    (told,) = merges.histories([history])
    plan = merges.prepare(told, work=tmp_path / 'work', at=tmp_path / 'at')
    stamped = merges.stamp(oracle.load(), engine.name, selfcheck._seeded(engine)[0])
    store = tmp_path / 'cache'
    sides = selfcheck._seeded(engine)
    list(merges.run(plan, plan.merges, sides, now=NOW, store=store, stamped=stamped))
    doctored = _doctored(engine, tmp_path, LINE)
    sides = [engine, doctored, replay.threaded(doctored)]
    live = list(merges.run(plan, plan.merges, sides, now=NOW, second=True))
    held = list(
        merges.run(
            plan,
            plan.merges,
            sides,
            now=NOW,
            second=True,
            store=store,
            stamped=stamped,
        )
    )
    assert [item.cached for item in held] == [True, True, True]
    assert [item.cached for item in live] == [False, False, False]
    index = merges.Difference(merges.MERGE, 'doctored', merges.MERGE, 'tree', _INDEX)
    assert index in {difference for item in held for difference in item.differences}
    assert {item.commit: sorted(item.differences) for item in held} == {
        item.commit: sorted(item.differences) for item in live
    }


@_needs_git
def test_engine_that_holds_the_dry_run_is_compared_on_the_trees_v1_merged(
    history: runner.Corpus,
    engine: side.Side,
    tmp_path: pathlib.Path,
) -> None:
    """An engine that holds the dry run alone checks the trees v1's driver merged.

    The second side's driver adds a line to every index it merges, so a
    pass it makes whole differs from v1's at that index. With the dry run
    alone ported, v1's driver makes the merge in that side's pass and v1
    runs the ``update`` there: no merge differs, the report names v1 as
    the side of the merge and of ``update``, and the engine as the side of
    the two dry runs. With the driver's command ported too, the engine's
    driver makes the merge, and the index differs again.
    """
    (told,) = merges.histories([history])
    plan = merges.prepare(told, work=tmp_path / 'work', at=tmp_path / 'at')
    doctored = _doctored(engine, tmp_path, LINE)
    sides = [engine, doctored]
    replayed = merges.run(
        plan=plan,
        merges=plan.merges,
        sides=sides,
        now=NOW,
        second=True,
        commands=['update --check'],
    )
    partial = list(replayed)
    assert [item.differences for item in partial] == [(), (), ()]
    ran = {
        (stage['name'] == merges.MERGE, case['name']): case['runs']['doctored']['side']
        for item in partial
        for stage in item.report['stages']
        for case in stage['cases']
    }
    expected = {
        (True, merges.MERGE): engine.name,
        (False, 'update --check --full'): 'doctored',
        (False, 'update --full'): engine.name,
        (False, 'update --check'): 'doctored',
    }
    assert ran == expected
    counts = merges.summary(partial)
    assert (counts['taken'], counts['cases']) == (6, 12)
    replayed = merges.run(
        plan=plan,
        merges=plan.merges,
        sides=sides,
        now=NOW,
        second=True,
        commands=['update --check', merges.DRIVER],
    )
    index = merges.Difference(merges.MERGE, 'doctored', merges.MERGE, 'tree', _INDEX)
    assert index in {difference for item in replayed for difference in item.differences}


@_needs_git
@pytest.mark.parametrize(
    argnames=('printed', 'aspects'),
    argvalues=[('search.own.db', set()), ('search.own.db.tmp', {'stderr'})],
    ids=['own file', 'another file'],
)
def test_engine_names_its_own_cache_file_on_stderr_where_v1_names_its(
    history: runner.Corpus,
    engine: side.Side,
    tmp_path: pathlib.Path,
    printed: str,
    aspects: set[str],
) -> None:
    """An error that names the engine's own cache file reads as v1's that names v1's.

    The second side keeps its caches under names of its own and holds
    ``update --check`` alone. On that command each side ends stderr with
    an error that names a file of the cache folder of the wiki it runs
    on: v1 its search index, and the engine its index under its own name,
    which reads as v1's, or another file, which differs on stderr.
    """
    (told,) = merges.histories([history])
    plan = merges.prepare(told, work=tmp_path / 'work', at=tmp_path / 'at')
    script = tmp_path / 'naming.py'
    script.write_text(NAMING, encoding='utf-8')
    printing = [(engine.name, cache.Names(), 'search.db'), ('doctored', _OWN, printed)]
    sides = []
    for name, caches, file in printing:
        argv = (sys.executable, '-P', f'{script}', file, *engine.argv)
        sides.append(dataclasses.replace(engine, name=name, argv=argv, caches=caches))
    replayed = merges.run(
        plan=plan,
        merges=plan.merges,
        sides=sides,
        now=NOW,
        second=True,
        commands=['update --check'],
    )
    done = list(replayed)
    found = {
        difference.aspect
        for item in done
        for difference in item.differences
        if difference.run == 'doctored'
    }
    assert found == aspects


@_needs_git
def test_entry_of_another_first_tree_is_reported(
    history: runner.Corpus,
    engine: side.Side,
    tmp_path: pathlib.Path,
) -> None:
    """A cached pass that started from another tree than the engine's is reported.

    An entry holds of its first tree only the digest. Under another file
    mode mask git checks out the first parent with other modes, so the
    engine starts the merge from a tree the entry does not describe. The
    stamp is the one the entry was made under: a run takes its own under
    its own mask, and then finds no entry.
    """
    (told,) = merges.histories([history])
    plan = merges.prepare(told, work=tmp_path / 'work', at=tmp_path / 'at')
    stamped = merges.stamp(oracle.load(), engine.name, selfcheck._seeded(engine)[0])
    store = tmp_path / 'cache'
    sides = selfcheck._seeded(engine)
    first = plan.merges[:1]
    list(merges.run(plan, first, sides, now=NOW, store=store, stamped=stamped))
    other = dataclasses.replace(engine, name='other')
    # the workers are processes of this one, and take its mask
    mask = os.umask(0o077)
    try:
        (held,) = merges.run(
            plan,
            first,
            [engine, other],
            now=NOW,
            second=True,
            store=store,
            stamped=stamped,
        )
    finally:
        os.umask(mask)
    assert held.cached
    moved = merges.Difference(merges.MERGE, engine.name, compare.BASELINE, 'tree')
    assert moved in held.differences


@_needs_git
def test_workers_share_the_merges_of_a_long_history(
    engine: side.Side,
    tmp_path: pathlib.Path,
) -> None:
    """Two workers replay a history between them, and every merge ends once.

    The history holds more merges than two runs of neighbors, so a worker
    takes a second run when its first is done. Its tree declares no wiki:
    a merge is the checkout and git's own merge, which is all the workers
    need to hand each other the slots. Each worker leaves the folder of
    the merges empty, and the cache answers a second run alone.
    """
    checkout = tmp_path / 'checkout'
    checkout.mkdir()
    _git(checkout, 'init', '-q', '-b', 'main')
    (checkout / 'base.txt').write_text('base\n', encoding='utf-8')
    _git(checkout, 'add', '-A')
    _git(checkout, 'commit', '-q', '-m', 'base')
    for number in range(_LONG):
        _git(checkout, 'checkout', '-q', '-b', f'branch-{number}')
        (checkout / f'{number}.txt').write_text(f'{number}\n', encoding='utf-8')
        _git(checkout, 'add', '-A')
        _git(checkout, 'commit', '-q', '-m', f'{number}')
        _git(checkout, 'checkout', '-q', 'main')
        _git(checkout, 'merge', '-q', '--no-ff', '-m', f'{number}', f'branch-{number}')
    long = runner.Corpus(label='long', checkout=checkout, root='wiki')
    (told,) = merges.histories([long])
    plan = merges.prepare(told, work=tmp_path / 'work', at=tmp_path / 'at')
    assert len(plan.merges) == _LONG
    sides = selfcheck._seeded(engine)
    stamped = merges.stamp(oracle.load(), engine.name, selfcheck._seeded(engine)[0])
    store = tmp_path / 'cache'
    done = list(
        merges.run(
            plan, plan.merges, sides, now=NOW, store=store, stamped=stamped, jobs=2
        )
    )
    assert sorted(item.commit for item in done) == sorted(
        merge.commit for merge in plan.merges
    )
    assert {(item.error, item.differences, item.cached) for item in done} == {
        (None, (), False)
    }
    assert list((tmp_path / 'at').iterdir()) == []
    again = list(
        merges.run(
            plan, plan.merges, sides, now=NOW, store=store, stamped=stamped, jobs=2
        )
    )
    assert [item.cached for item in again] == [True] * _LONG


@_needs_git
def test_cache_follows_the_engine_files_and_not_the_version(
    tmp_path: pathlib.Path,
) -> None:
    """The cache key moves with an engine file, and with nothing else of v1.

    A release that changes the version line, a skill or a file outside the
    package leaves every cached run of v1 valid; a change to an engine file
    or to a package pin does not.
    """
    checkout = tmp_path / 'oracle'
    files = {
        'wiki/__init__.py': "__version__ = '1.0.0'\nname = 'wiki'\n",
        'wiki/core.py': 'value = 1\n',
        'wiki/skills/skill.md': 'A skill.\n',
        'README.md': 'About.\n',
    }
    pins = tmp_path / 'pins.txt'
    pins.write_text('pyyaml==6.0\n', encoding='utf-8')

    def stamped(changes: dict[str, str]) -> merges.Stamp:
        """Commit the files with ``changes`` and return the stamp of that commit."""
        if not checkout.exists():
            checkout.mkdir()
            _git(checkout, 'init', '-q', '-b', 'main')
        for relpath, text in {**files, **changes}.items():
            path = checkout / relpath
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding='utf-8')
        _git(checkout, 'add', '-A')
        _git(checkout, 'commit', '-q', '--allow-empty', '-m', 'files')
        build = oracle.Build('oracle', '3.14.6', '16.0.0', '0.2.5', pins)
        named = oracle.Oracle(
            path=tmp_path / 'oracle.toml',
            repo=tmp_path,
            checkout=checkout,
            commit=_git(checkout, 'rev-parse', 'HEAD'),
            version='1.0.0',
            base='main',
            pending=None,
            builds={'oracle': build},
            unmerged={},
        )
        return merges.stamp(named, 'oracle', side.Side(name='kept', argv=('wiki',)))

    base = stamped({})
    released = {'wiki/__init__.py': "__version__ = '1.1.0'\nname = 'wiki'\n"}
    assert stamped(released) == base
    assert stamped({'wiki/skills/skill.md': 'Another skill.\n'}) == base
    assert stamped({'README.md': 'More.\n'}) == base
    assert stamped({'wiki/core.py': 'value = 2\n'}).engine != base.engine
    renamed = {'wiki/__init__.py': "__version__ = '1.0.0'\nname = 'other'\n"}
    assert stamped(renamed).engine != base.engine
    pins.write_text('pyyaml==6.1\n', encoding='utf-8')
    moved = stamped({})
    assert (moved.engine, moved.constraints != base.constraints) == (base.engine, True)


@pytest.mark.parametrize(
    argnames=('name', 'value', 'moves'),
    argvalues=[
        # what git and v1 are handed: the commands that make the tree, the
        # driver's line, the merge, a wiki's commands, the variables, the home
        ('merges._REPOSITORY', (('config', 'gc.auto', '1'),), True),
        ('merges._checkout', lambda first: (('checkout', '-f', first),), True),
        ('merges._DRIVER_ARGS', '_merge %O %A %B', True),
        ('merges._IDENTITY', {'GIT_AUTHOR_NAME': 'other'}, True),
        ('merges._merge_command', lambda parents: ['merge', *parents], True),
        ('merges._command', lambda case, wiki: [*case.args, f'{wiki}'], True),
        ('side._TZ', 'UTC', True),
        ('merges._HOME_FILES', {'.gitconfig': b'[core]\n'}, True),
        ('merges._HOLDS', 0, True),
        # how a pass is compared, reported and dealt out
        ('compare.stage', lambda stage, runs, folder: [], False),
        ('merges._report', lambda *args, **kwargs: {}, False),
        ('runner._stage_report', lambda *args, **kwargs: {}, False),
        ('classify.apply', lambda stage, runs, found, judge: (found, []), False),
        ('merges._NEIGHBORS', 2, False),
        ('side.TIMEOUT', 60, False),
    ],
)
def test_cache_key_follows_what_v1_is_handed_and_nothing_else(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    name: str,
    value: Any,
    moves: bool,
) -> None:
    """A key moves with what a pass hands git and v1, and with nothing else.

    The key of a merge and the key of a wiki's input are made of the values
    a pass runs with, so a change to one of those leaves no entry valid.
    How the passes are compared, reported and dealt to the workers is no
    part of an entry: it holds what v1 left, and a run compares it anew.
    """
    told = merges.History(label='example', checkout=tmp_path, roots=('hello',))
    plan = merges.Plan(
        history=told,
        work=tmp_path / 'work',
        at=tmp_path / 'at',
        head='',
        merges=(),
    )
    merge = merges.Merge(commit='a' * 40, parents=('b' * 40, 'c' * 40))
    stamped = _stamped()

    def keys() -> tuple[dict[str, Any], dict[str, Any], str]:
        """Return the key of the merge, the key of an input of its wiki, and the fingerprint."""
        return (
            merges._key(plan, merge, stamped, now=NOW),
            merges._input_key(plan, 'hello', 'd' * 64, stamped, now=NOW),
            merges.fingerprint(stamped),
        )

    base = keys()
    module, _, attribute = name.partition('.')
    monkeypatch.setattr(sys.modules[f'parity.{module}'], attribute, value)
    moved = keys()
    if not moves:
        assert moved == base
        return
    # the commands of the merge itself are no part of a wiki's input; the
    # config they leave in the repository is
    merged = ('_checkout', '_IDENTITY', '_merge_command')
    assert moved[0] != base[0]
    assert (moved[1] != base[1]) == (attribute not in merged)
    assert moved[2] != base[2]


def test_cache_key_follows_the_stamp_the_merge_and_the_run(
    tmp_path: pathlib.Path,
) -> None:
    """A key moves with every field of the stamp, with the merge and with the run.

    The fingerprint moves with the stamp too, and with nothing of a run.
    """
    told = merges.History(label='example', checkout=tmp_path, roots=('hello',))
    plan = merges.Plan(
        history=told,
        work=tmp_path / 'work',
        at=tmp_path / 'at',
        head='',
        merges=(),
    )
    merge = merges.Merge(commit='a' * 40, parents=('b' * 40, 'c' * 40))
    stamped = _stamped()
    base = merges._key(plan, merge, stamped, now=NOW)
    seeded = dataclasses.replace(stamped.side, env={'PYTHONHASHSEED': '2'})
    others = [
        dataclasses.replace(stamped, engine='other'),
        dataclasses.replace(stamped, constraints='other'),
        dataclasses.replace(stamped, python='3.13.0'),
        dataclasses.replace(stamped, git='git version 0'),
        dataclasses.replace(stamped, system='other'),
        dataclasses.replace(stamped, umask=0o077),
        dataclasses.replace(stamped, launch=('python', 'other.py')),
        dataclasses.replace(stamped, launcher='other'),
        dataclasses.replace(stamped, side=seeded),
    ]
    for other in others:
        assert merges._key(plan, merge, other, now=NOW) != base
        assert merges.fingerprint(other) != merges.fingerprint(stamped)
    # the merge, the instant, the path it runs at and the roots of the history
    assert merges._key(plan, merge, stamped, now='2026-01-02T03:04:06Z') != base
    parents = dataclasses.replace(merge, parents=('b' * 40, 'e' * 40))
    assert merges._key(plan, parents, stamped, now=NOW) != base
    elsewhere = dataclasses.replace(plan, at=tmp_path / 'elsewhere')
    assert merges._key(elsewhere, merge, stamped, now=NOW) != base
    rooted = dataclasses.replace(told, roots=('hello', 'other'))
    wider = dataclasses.replace(plan, history=rooted)
    assert merges._key(wider, merge, stamped, now=NOW) != base
    # a side whose name alone differs is handed the same
    named = dataclasses.replace(stamped.side, name='other')
    renamed = dataclasses.replace(stamped, side=named)
    assert merges._key(plan, merge, renamed, now=NOW) == base
    assert merges.fingerprint(renamed) == merges.fingerprint(stamped)


def test_stamp_follows_what_the_launcher_runs_and_not_where_it_lies(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """The stamp names the side's command line by what it holds.

    The launcher counts as the source Python writes back from it, so a
    comment leaves the stamp and a statement moves it. A harness folder or
    an oracle checkout that lies elsewhere holds the same, and keeps it.
    """
    source = pathlib.Path(merges.__file__).with_name('launcher.py')
    named = oracle.load()

    def stamped(folder: str, text: str) -> merges.Stamp:
        """Return the stamp of a side whose launcher holds ``text`` in ``folder``."""
        harness = tmp_path / folder / 'parity'
        checkout = tmp_path / folder / 'oracle'
        harness.mkdir(parents=True, exist_ok=True)
        (harness / 'launcher.py').write_text(text, encoding='utf-8')
        monkeypatch.setattr(merges, '_HARNESS', harness)
        python = f'{checkout / "bin" / "python"}'
        kept = side.Side(name='kept', argv=(python, '-P', f'{harness / "launcher.py"}'))
        moved = dataclasses.replace(named, checkout=checkout)
        # the engine files are read from the real checkout, at its commit
        engine = merges.stamp(named, 'oracle', kept).engine
        found = merges._launch(kept, moved)
        return dataclasses.replace(
            merges.stamp(named, 'oracle', kept),
            engine=engine,
            launch=found[0],
            launcher=found[1],
            side=side.Side(name='kept', argv=()),
        )

    text = source.read_text(encoding='utf-8')
    base = stamped('one', text)
    assert base.launch == ('<oracle>/bin/python', '-P', '<harness>/launcher.py')
    assert stamped('two', text) == base
    assert stamped('one', f'# a note\n{text}\n\n\n# another\n') == base
    assert stamped('one', f'{text}\n_ = 0\n').launcher != base.launcher


@_needs_git
def test_entries_outlive_a_change_to_the_comparison_and_not_one_to_a_command(
    history: runner.Corpus,
    engine: side.Side,
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A filled cache answers after the comparison changed, and not after a command did.

    The workers run in the test's own process, where a changed definition
    reaches them. With another comparison and another report every merge
    still comes from the cache, and its row is made anew. With another
    driver line no entry is read: v1 would be handed another command.
    """
    context = types.SimpleNamespace(Queue=queue.Queue, Process=_InProcess)
    monkeypatch.setattr(multiprocessing, 'get_context', lambda method: context)
    (told,) = merges.histories([history])
    plan = merges.prepare(told, work=tmp_path / 'work', at=tmp_path / 'at')
    sides = selfcheck._seeded(engine)
    stamped = merges.stamp(oracle.load(), engine.name, sides[0])
    store = tmp_path / 'cache'
    known = {'now': NOW, 'store': store, 'stamped': stamped}
    filled = list(merges.run(plan, plan.merges, sides, **known))
    assert [item.differences for item in filled] == [(), (), ()]
    # another comparison and another report: the entries stand
    report = runner._stage_report

    def reported(*args: Any, **kwargs: Any) -> dict[str, Any]:
        return {**report(*args, **kwargs), 'added': True}

    monkeypatch.setattr(compare, 'stage', lambda stage, runs, folder: [])
    monkeypatch.setattr(runner, '_stage_report', reported)
    again = list(merges.run(plan, plan.merges, sides, **known))
    assert [item.cached for item in again] == [True, True, True]
    assert all(stage['added'] for item in again for stage in item.report['stages'])
    # another driver line: no entry is v1's answer to it
    monkeypatch.setattr(merges, '_DRIVER_ARGS', '_merge %O %A %B %L %P ')
    assert merges.stored(plan, plan.merges, now=NOW, store=store, stamped=stamped) == []


@_needs_git
def test_wiki_a_merge_leaves_as_another_left_it_shares_the_replay(
    corpus: runner.Corpus,
    engine: side.Side,
    tmp_path: pathlib.Path,
) -> None:
    """Merges that hand a wiki the same input share one replay of its commands.

    The first two merges each add a file outside the wiki, in a folder
    beside it and in the folder above it: the second shares the replay of
    the first on both sides. The third adds a file to the wiki and the
    fourth the ignore rules of the folder above it, which git reads for
    the wiki, so each hands the wiki an input of its own and replays. A
    shared wiki is recorded on its merge as the replay left it, and the
    cache then holds the input once. An engine that leaves no identity
    record takes v1's count of the driver's calls, and shares as v1 does;
    its side on one thread replays the merges of the sample alone, and the
    merges of a sample replayed whole share no replay.
    """
    added = ('src/one.txt', 'top.txt', f'{corpus.root}/guides/raw.txt', '.gitignore')
    (told,) = merges.histories([_grown(tmp_path, corpus, added)])
    plan = merges.prepare(told, work=tmp_path / 'work', at=tmp_path / 'at')
    sides = selfcheck._seeded(engine)
    names = [item.name for item in sides]
    stamped = merges.stamp(oracle.load(), engine.name, sides[0])
    store = tmp_path / 'cache'
    known = {'now': NOW, 'store': store, 'stamped': stamped}
    done = list(merges.run(plan, plan.merges, sides, **known))
    assert [(item.error, item.differences) for item in done] == [(None, ())] * 4
    reports = {item.commit: item.report for item in done}
    wikis = [reports[merge.commit]['stages'][1] for merge in plan.merges]
    assert [wiki['shared'] for wiki in wikis] == [[], names, [], []]
    inputs = [wiki['input'] for wiki in wikis]
    assert inputs[0] == inputs[1]
    assert len(set(inputs)) == 3
    assert all(len(digest) == 64 for digest in inputs)
    # the shared wiki is recorded as the replay left it
    assert wikis[1]['cases'] == wikis[0]['cases']
    counts = merges.summary(done)
    assert (counts['wikis'], counts['shared']) == (4, 1)
    assert list((tmp_path / 'at').iterdir()) == []
    # four merges and three inputs
    assert len([path for path in store.rglob('*') if path.is_file()]) == 7
    # a whole replay runs every command again, and finds what the cache and
    # the run's first replay of the input held
    whole = list(merges.run(plan, plan.merges, sides, whole=True, **known))
    assert [(item.error, item.differences) for item in whole] == [(None, ())] * 4
    assert merges.summary(whole)['shared'] == 0
    # an engine takes v1's part from the cache, and shares its own replay
    other = dataclasses.replace(engine, name='other', identity={})
    lone = replay.threaded(other)
    replayed = merges.run(
        plan=plan,
        merges=plan.merges,
        sides=[engine, other],
        second=True,
        lone=[lone],
        one_in=2,
        **known,
    )
    held = list(replayed)
    assert [(item.cached, item.differences) for item in held] == [(True, ())] * 4
    rows = {item.commit: item.report['stages'][1] for item in held}
    assert 'other' in rows[plan.merges[1].commit]['shared']
    sampled = {merge.commit for merge in merges.sample(plan.merges, 2)}
    ran = {item.commit for item in held if lone.name in item.report['seconds']}
    assert ran == sampled
    # the merges of a sample replayed whole share nothing, on any side
    entire = merges.run(
        plan=plan,
        merges=plan.merges,
        sides=[engine, other],
        second=True,
        whole_in=1,
        **known,
    )
    rerun = list(entire)
    assert [(item.cached, item.differences) for item in rerun] == [(True, ())] * 4
    assert merges.summary(rerun)['shared'] == 0


@_needs_git
def test_input_is_replayed_once_across_runs_and_workers(
    corpus: runner.Corpus,
    engine: side.Side,
    tmp_path: pathlib.Path,
) -> None:
    """The cache answers for an input another run stored, and two workers replay one once.

    Every merge of the history adds a file beside the wiki, so all hand
    it one input. A run stores the first merge. A second run, with a work
    folder of its own and so no replay of its own, replays the second
    merge and takes the wiki's commands from the cache on both sides. Two
    workers of a run with no cache then come to the input at once: they
    take turns at its path, and the one that waited takes what the other
    left, unless the other was done before it looked.
    """
    added = [f'src/{number}.txt' for number in range(6)]
    (told,) = merges.histories([_grown(tmp_path, corpus, added)])
    sides = selfcheck._seeded(engine)
    stamped = merges.stamp(oracle.load(), engine.name, sides[0])
    store = tmp_path / 'cache'
    known = {'now': NOW, 'store': store, 'stamped': stamped}
    plan = merges.prepare(told, work=tmp_path / 'work', at=tmp_path / 'at')
    first, second, *rest = plan.merges
    list(merges.run(plan, [first], sides, **known))
    # the cache holds the input, and not the second merge
    later = merges.prepare(told, work=tmp_path / 'later', at=tmp_path / 'at')
    (done,) = merges.run(later, [second], sides, **known)
    assert (done.cached, done.error, done.differences) == (False, None, ())
    assert done.report['stages'][1]['shared'] == [item.name for item in sides]
    held = merges.stored(later, plan.merges, now=NOW, store=store, stamped=stamped)
    assert held == [first, second]
    # two workers, each with two merges of the one input
    apart = merges.prepare(told, work=tmp_path / 'apart', at=tmp_path / 'at')
    ended = list(merges.run(apart, rest, sides, now=NOW, jobs=2))
    assert {(item.error, item.differences) for item in ended} == {(None, ())}
    counts = merges.summary(ended)
    assert counts['wikis'] - counts['shared'] in (1, 2)
    assert list((tmp_path / 'at').iterdir()) == []


@_needs_git
def test_history_of_two_wikis_shares_the_replays_of_each_apart(
    corpus: runner.Corpus,
    engine: side.Side,
    tmp_path: pathlib.Path,
) -> None:
    """Each wiki of a tree that holds two shares the replays of its own inputs.

    The checkout holds a copy of the wiki beside it. The first two merges
    each add a file outside both wikis: both replay on the first and share
    on the second. The third adds a page to the first wiki, which replays
    while the copy shares. The fill, a whole replay and an engine that
    takes v1's part from the cache show no difference. A merge whose tree
    holds a wiki inside another names no input for either.
    """
    ignore = shutil.ignore_patterns('cache')
    source = tmp_path / 'source'
    shutil.copytree(corpus.checkout, source, symlinks=True)
    shutil.copytree(source / corpus.root, source / 'copy', ignore=ignore)
    _git(source, 'add', '-A')
    _git(source, 'commit', '-q', '-m', 'copy')
    added = ('src/one.txt', 'src/two.txt', f'{corpus.root}/guides/raw.txt')
    beside = dataclasses.replace(corpus, checkout=source)
    grown = _grown(tmp_path / 'two', beside, added)
    roots = (corpus.root, 'copy')
    told = merges.History(label='two', checkout=grown.checkout, roots=roots)
    plan = merges.prepare(told, work=tmp_path / 'work', at=tmp_path / 'at')
    sides = selfcheck._seeded(engine)
    names = [item.name for item in sides]
    stamped = merges.stamp(oracle.load(), engine.name, sides[0])
    known = {'now': NOW, 'store': tmp_path / 'cache', 'stamped': stamped}
    done = list(merges.run(plan, plan.merges, sides, **known))
    assert [(item.error, item.differences) for item in done] == [(None, ())] * 3
    reports = {item.commit: item.report for item in done}
    shared = [
        [wiki['shared'] for wiki in reports[merge.commit]['stages'][1:]]
        for merge in plan.merges
    ]
    assert shared == [[[], []], [names, names], [[], names]]
    counts = merges.summary(done)
    assert (counts['wikis'], counts['shared']) == (6, 3)
    whole = list(merges.run(plan, plan.merges, sides, whole=True, **known))
    assert [(item.error, item.differences) for item in whole] == [(None, ())] * 3
    other = dataclasses.replace(engine, name='other')
    held = list(merges.run(plan, plan.merges, [engine, other], second=True, **known))
    assert [(item.cached, item.differences) for item in held] == [(True, ())] * 3
    # a wiki inside the other
    nested = tmp_path / 'nested'
    shutil.copytree(corpus.checkout, nested, symlinks=True)
    inner = f'{corpus.root}/inner'
    shutil.copytree(corpus.checkout / corpus.root, nested / inner, ignore=ignore)
    _git(nested, 'add', '-A')
    _git(nested, 'commit', '-q', '-m', 'inner')
    inside = dataclasses.replace(corpus, checkout=nested)
    grown = _grown(tmp_path / 'inside', inside, ('src/one.txt',))
    roots = (corpus.root, inner)
    told = merges.History(label='inside', checkout=grown.checkout, roots=roots)
    plan = merges.prepare(told, work=tmp_path / 'inside-work', at=tmp_path / 'at')
    (ran,) = merges.run(plan, plan.merges, sides, now=NOW)
    assert (ran.error, ran.differences) == (None, ())
    assert [wiki['input'] for wiki in ran.report['stages'][1:]] == [None, None]


@_needs_git
def test_whole_replay_reports_an_entry_that_is_not_what_v1_does(
    corpus: runner.Corpus,
    engine: side.Side,
    tmp_path: pathlib.Path,
) -> None:
    """A whole replay holds the cache against v1 as it runs, and reports a stale entry.

    Both merges of the history hand the wiki one input. The first merge is
    stored, and the entry of its input is written again with another
    stdout for the wiki's first command. A run that reads the cache alone
    answers from it. A whole replay of the first merge, or of the sample
    that holds it, runs v1 and reports that command under the run
    ``cache``, with what each run printed. So does a whole replay of the
    second merge, which the cache does not hold: it stores nothing, and
    the entry stays as it was found.
    """
    (told,) = merges.histories([_grown(tmp_path, corpus, ('src/one.txt', 'top.txt'))])
    plan = merges.prepare(told, work=tmp_path / 'work', at=tmp_path / 'at')
    sides = selfcheck._seeded(engine)
    stamped = merges.stamp(oracle.load(), engine.name, sides[0])
    store = tmp_path / 'cache'
    known = {'now': NOW, 'store': store, 'stamped': stamped}
    first, second = plan.merges
    list(merges.run(plan, [first], sides, **known))
    entry = merges._load_merge(store, plan, first, stamped, now=NOW)
    assert entry is not None
    (row,) = entry['stages']
    held = merges._input_key(plan, row['root'], row['input'], stamped, now=NOW)
    check, *rest = row['cases']
    stale = ({**check, 'stdout': b'stale\n'}, *rest)
    merges._write(store, {'key': held, 'cases': stale})
    (again,) = merges.run(plan, [first], sides, **known)
    assert again.cached
    name = 'update --check --full'
    expected = merges.Difference(corpus.root, 'cache', name, 'stdout')
    (whole,) = merges.run(plan, [first], sides, whole=True, **known)
    (sampled,) = merges.run(plan, [first], sides, whole_in=1, **known)
    # a merge the cache does not hold, on a run with no replay of its own
    later = merges.prepare(told, work=tmp_path / 'later', at=tmp_path / 'at')
    (new,) = merges.run(later, [second], sides, whole=True, **known)
    for done in (whole, sampled, new):
        assert done.differences == (expected,)
        wiki = done.report['stages'][1]
        assert wiki['runs'] == [*(item.name for item in sides), 'cache']
        stem = f'{corpus.root}/000 cache'
        assert done.streams[f'{stem}.out'] == b'stale\n'
    assert merges.stored(later, plan.merges, **known) == [first]
    assert merges._load(store, held)['cases'] == stale


@_needs_git
def test_whole_replay_reports_a_side_that_answers_one_input_two_ways(
    corpus: runner.Corpus,
    engine: side.Side,
    tmp_path: pathlib.Path,
) -> None:
    """A whole replay holds a side's replay of an input against its earlier one.

    Both merges of the history hand the wiki one input. The second side
    leaves no identity record, and prints how many dry runs it made
    before, so its two replays of the input differ: the second merge
    reports the earlier replay under a run of its own. v1 answers alike
    both times.
    """
    (told,) = merges.histories([_grown(tmp_path, corpus, ('src/one.txt', 'top.txt'))])
    plan = merges.prepare(told, work=tmp_path / 'work', at=tmp_path / 'at')
    script = tmp_path / 'counting.py'
    script.write_text(COUNTING, encoding='utf-8')
    argv = (sys.executable, '-P', f'{script}', f'{tmp_path / "count"}', *engine.argv)
    counting = dataclasses.replace(engine, name='counting', argv=argv, identity={})
    replayed = merges.run(
        plan=plan,
        merges=plan.merges,
        sides=[engine, counting],
        now=NOW,
        second=True,
        whole=True,
    )
    done = {item.commit: item for item in replayed}
    first, second = (done[merge.commit] for merge in plan.merges)
    assert first.report['stages'][1]['input'] == second.report['stages'][1]['input']
    assert {item.run for item in first.differences} == {'counting'}
    assert {item.run for item in second.differences} == {'counting', 'counting earlier'}
    case = 'update --check --full'
    earlier = merges.Difference(corpus.root, 'counting earlier', case, 'stdout')
    assert earlier in second.differences


@_needs_git
@pytest.mark.parametrize(
    argnames=('steps', 'expected'),
    argvalues=[
        # what no command on the wiki reads
        ([('write', 'a/other.txt', 'Changed.\n')], 'same'),
        ([('write', 'b/new.txt', 'New.\n')], 'same'),
        ([('write', 'b/x.txt', 'Changed.\n'), ('git', 'commit', '-qam', 'x')], 'same'),
        # the wiki, what a command reads in a folder above it, and what git
        # holds of it
        ([('write', f'{_WIKI}/page.md', 'Changed.\n')], 'moved'),
        ([('chmod', _WIKI, '700')], 'moved'),
        ([('write', 'a/_index.md', 'Index.\n')], 'moved'),
        ([('write', '.gitignore', '*.tmp\n')], 'moved'),
        ([('write', 'a/.gitattributes', '* -text\n')], 'moved'),
        ([('write', '.wiki/settings.json', '{}\n')], 'moved'),
        # the same names in another case, which a file system that ignores
        # case reads as well
        ([('write', 'a/_INDEX.md', 'Index.\n')], 'moved'),
        ([('write', '.GitIgnore', '*.tmp\n')], 'moved'),
        ([('write', '.WIKI/settings.json', '{}\n')], 'moved'),
        ([('git', 'rm', '-q', '--cached', f'{_WIKI}/page.md')], 'moved'),
        (
            [
                ('write', f'{_WIKI}/page.md', 'Changed.\n'),
                ('git', 'commit', '-qam', 'page'),
                ('git', 'checkout', 'HEAD~1', '--', f'{_WIKI}/page.md'),
            ],
            'moved',
        ),
        # a path through which a command would read what the digest does not
        ([('link', f'{_WIKI}/link.md', 'page.md')], None),
        ([('link', 'a/.gitignore', '../b/x.txt')], None),
        ([('link', 'b/into', '../a/wiki')], None),
        ([('fifo', f'{_WIKI}/pipe')], None),
        ([('link', 'c', 'a'), ('root', 'c/wiki')], None),
    ],
    ids=[
        'file beside',
        'file elsewhere',
        'commit elsewhere',
        'page',
        'root mode',
        'index above',
        'ignore rules above',
        'attributes above',
        'settings above',
        'index above in another case',
        'ignore rules above in another case',
        'settings above in another case',
        'index entry',
        'head tree',
        'link in the wiki',
        'linked ignore rules above',
        'link into the wiki',
        'fifo in the wiki',
        'root through a link',
    ],
)
def test_input_holds_what_a_command_on_the_wiki_reads_and_nothing_else(
    tmp_path: pathlib.Path,
    steps: list[tuple[str, ...]],
    expected: Any,
) -> None:
    """A wiki's input moves with what its commands read, and with nothing else.

    A file beside the wiki or elsewhere, and a commit that changes no path
    of the wiki, leave the input. A page of the wiki, the mode of its root,
    an index, ignore rules, attributes or a settings marker in a folder
    above it, in any case, an index entry and the tree ``HEAD`` names at
    the wiki move it, though the last two leave every byte of the tree. A
    link the digest would have to read through, and a path that is neither
    file nor folder, leave the wiki no input to share.
    """
    slot = tmp_path / 'slot'
    tree = slot / runner._TREE
    for relpath, text in _FILES.items():
        (tree / relpath).parent.mkdir(parents=True, exist_ok=True)
        (tree / relpath).write_text(text, encoding='utf-8')
    _git(tree, 'init', '-q', '-b', 'main')
    _git(tree, 'add', '-A')
    _git(tree, 'commit', '-q', '-m', 'tree')
    skip = frozenset({f'{runner._TREE}/.git'})
    base = merges._input(slot, _WIKI, manifest.scan(slot, skip=skip))
    assert base is not None
    root = _WIKI
    for kind, *args in steps:
        if kind == 'write':
            relpath, text = args
            (tree / relpath).parent.mkdir(parents=True, exist_ok=True)
            (tree / relpath).write_text(text, encoding='utf-8')
        elif kind == 'git':
            _git(tree, *args)
        elif kind == 'link':
            relpath, target = args
            (tree / relpath).symlink_to(target)
        elif kind == 'fifo':
            os.mkfifo(tree / args[0])
        elif kind == 'chmod':
            relpath, mode = args
            (tree / relpath).chmod(int(mode, 8))
        else:
            (root,) = args
    found = merges._input(slot, root, manifest.scan(slot, skip=skip))
    if expected is None:
        assert found is None
    else:
        assert (found == base) == (expected == 'same')
        assert found is not None


@_needs_git
def test_path_of_an_input_that_stays_taken_ends_the_merge_in_an_error(
    history: runner.Corpus,
    engine: side.Side,
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A worker waits for the path of an input for as long as its commands may run.

    The merge git makes alone hands its wiki an input. Once a folder stands
    at that path and nothing frees it, a run with no replay of the input
    gives up when the three commands would have timed out, and the merge
    ends in an error. Each look here counts as longer than that, and the
    wait between two looks takes no time.
    """
    context = types.SimpleNamespace(Queue=queue.Queue, Process=_InProcess)
    monkeypatch.setattr(multiprocessing, 'get_context', lambda method: context)
    (told,) = merges.histories([history])
    plan = merges.prepare(told, work=tmp_path / 'work', at=tmp_path / 'at')
    sides = selfcheck._seeded(engine)
    first = plan.merges[:1]
    (done,) = merges.run(plan, first, sides, now=NOW)
    digest = done.report['stages'][1]['input']
    (tmp_path / 'at' / digest / 'held').mkdir(parents=True)
    # a run of its own holds no replay of the input, and goes to its path
    later = merges.prepare(told, work=tmp_path / 'later', at=tmp_path / 'at')
    monkeypatch.setattr(merges, '_TURN', 3 * side.TIMEOUT + 1)
    clock = types.SimpleNamespace(monotonic=time.monotonic, sleep=lambda seconds: None)
    monkeypatch.setattr(merges, 'time', clock)
    (stuck,) = merges.run(later, first, sides, now=NOW)
    place = tmp_path / 'at' / digest
    expected = f'RuntimeError: The path of input {digest} stayed taken: {place}.'
    assert stuck.error == expected


def test_run_that_stores_the_passes_of_another_side_is_refused(
    tmp_path: pathlib.Path,
) -> None:
    """A run stores its passes only where its first side is the side the key names."""
    told = merges.History(label='example', checkout=tmp_path, roots=('hello',))
    plan = merges.Plan(
        history=told,
        work=tmp_path / 'work',
        at=tmp_path / 'at',
        head='',
        merges=(),
    )
    other = side.Side(name='other', argv=('python', 'other.py'))
    known = {'now': NOW, 'store': tmp_path / 'cache', 'stamped': _stamped()}
    with pytest.raises(ValueError, match="keyed on side 'kept'"):
        list(merges.run(plan, [], [other], **known))


@_needs_git
def test_merges_command_replays_a_history(
    history: runner.Corpus,
    tmp_path: pathlib.Path,
) -> None:
    """The command replays every merge, writes the result file and exits 0.

    The fixed sample is drawn by commit, so a sample of one merge in one
    is the whole history. A run that passed removes its work folder. A
    second run reads a merge from the cache, and a whole replay of it runs
    v1 again and finds the entry is what v1 does.
    """
    corpora = _declare(tmp_path, history)
    argv = [
        'merges',
        '--corpora',
        f'{corpora}',
        '--work',
        f'{tmp_path / "work"}',
        '--out',
        f'{tmp_path / "out"}',
        '--cache',
        f'{tmp_path / "cache"}',
        '--sample',
        '1',
        '--now',
        NOW,
    ]
    assert cli.main(argv) == 0
    document = json.loads((tmp_path / 'out' / 'example.json').read_text('utf-8'))
    assert document['history_merges'] == 3
    assert document['counts']['merges'] == 3
    assert (document['counts']['driven'], document['counts']['conflicted']) == (2, 1)
    assert [row['cached'] for row in document['merges']] == [False, False, False]
    keyed = 'constraints engine fingerprint git launch launcher python system umask'
    assert sorted(document['cache']) == keyed.split()
    assert not (tmp_path / 'work' / 'merges').exists()
    # a second run names one merge, and the cache holds it
    commit = document['merges'][1]['commit']
    argv[argv.index('--out') + 1] = f'{tmp_path / "again"}'
    assert cli.main([*argv, '--commit', commit[:12]]) == 0
    document = json.loads((tmp_path / 'again' / 'example.json').read_text('utf-8'))
    assert [(row['commit'], row['cached']) for row in document['merges']] == [
        (commit, True)
    ]
    argv[argv.index('--out') + 1] = f'{tmp_path / "whole"}'
    assert cli.main([*argv, '--commit', commit[:12], '--whole']) == 0
    document = json.loads((tmp_path / 'whole' / 'example.json').read_text('utf-8'))
    rows = [(row['commit'], row['cached']) for row in document['merges']]
    assert rows == [(commit, False)]
    assert document['counts']['differing'] == 0


@_needs_git
def test_merge_that_ends_in_an_error_costs_no_other_result(
    history: runner.Corpus,
    engine: side.Side,
    tmp_path: pathlib.Path,
    whole: tuple[str, ...],
) -> None:
    """A merge a side cannot run is recorded, the others run on, and the run exits 2.

    The engine's program is gone after its first command, so every merge
    ends in an error on that side. Each has its row all the same: the
    worker starts the next merge in a new repository. The run leaves its
    work folder and hands the folder of the merges back empty.
    """
    script = tmp_path / 'vanishing.py'
    script.write_text(VANISHING, encoding='utf-8')
    link = tmp_path / 'python'
    link.symlink_to(sys.executable)
    argv = [f'{link}', '-P', f'{script}', f'{link}', *engine.argv]
    listed = ', '.join(json.dumps(part) for part in argv)
    sides = tmp_path / 'sides.toml'
    sides.write_text(f'[vanishing]\nargv = [{listed}]\n', encoding='utf-8')
    argv = [
        'merges',
        '--corpora',
        f'{_declare(tmp_path, history)}',
        '--sides',
        f'{sides}',
        '--engine',
        'vanishing',
        '--at',
        f'{tmp_path / "at"}',
        '--work',
        f'{tmp_path / "work"}',
        '--out',
        f'{tmp_path / "out"}',
        '--now',
        NOW,
    ]
    assert cli.main(argv) == 2
    document = json.loads((tmp_path / 'out' / 'example.json').read_text('utf-8'))
    assert document['counts']['errors'] == 3
    errors = [row['error'] for row in document['merges']]
    assert [error.partition(':')[0] for error in errors] == ['FileNotFoundError'] * 3
    assert (tmp_path / 'work' / 'merges').is_dir()
    assert not (tmp_path / 'at').exists()


@pytest.mark.parametrize(
    ('extra', 'message'),
    [
        (['--sample', '0'], '--sample must be at least 1'),
        (['--whole-sample', '0'], '--whole-sample must be at least 1'),
        (['--one-thread', '0'], '--one-thread must be at least 1'),
        (['--one-thread', '20'], 'names the merges an engine runs on one thread'),
        (['--jobs', '0'], '--jobs must be at least 1'),
        (['--corpus', 'missing'], 'declares no corpus named'),
        (['--corpus', 'example', '--corpus', 'example'], 'names a corpus twice'),
        (['--engine', 'oracle'], 'the side v1 runs as'),
        (['--engine', 'missing'], 'No side is named'),
        (['--commit', 'deadbeef'], 'names no merge commit'),
    ],
)
def test_merges_run_that_would_compare_nothing_is_refused(
    history: runner.Corpus,
    tmp_path: pathlib.Path,
    capsys: pytest.CaptureFixture[str],
    extra: list[str],
    message: str,
) -> None:
    """A run that would replay nothing exits 2 before it snapshots a repository."""
    corpora = _declare(tmp_path, history)
    argv = [
        'merges',
        '--corpora',
        f'{corpora}',
        '--work',
        f'{tmp_path / "work"}',
        '--out',
        f'{tmp_path / "out"}',
        *extra,
    ]
    with pytest.raises(SystemExit) as exited:
        cli.main(argv)
    assert exited.value.code == 2
    assert message in capsys.readouterr().err
    assert not (tmp_path / 'work').exists()


def test_history_of_a_checkout_that_is_no_repository_is_refused(
    tmp_path: pathlib.Path,
) -> None:
    """A wiki outside any repository has no merge to replay."""
    plain = runner.Corpus(label='plain', checkout=tmp_path, root='wiki')
    with pytest.raises(ValueError, match='lies in no repository'):
        merges.histories([plain])


# ------ helper functions


class _InProcess:
    """A worker process that runs its target in the caller, when it starts."""

    def __init__(
        self: _InProcess,
        target: Any,
        args: tuple[Any, ...],
        kwargs: dict[str, Any],
    ) -> None:
        self.target = target
        self.args = args
        self.kwargs = kwargs
        self.exitcode = None

    def start(self: _InProcess) -> None:
        """Run the target to its end."""
        self.target(*self.args, **self.kwargs)
        self.exitcode = 0

    def is_alive(self: _InProcess) -> bool:
        """Return whether the target runs: never, once it was started."""
        return False

    def join(self: _InProcess) -> None:
        """Return at once: the target ended when it was started."""

    def terminate(self: _InProcess) -> None:
        """Return at once: the target ended when it was started."""


def _stamped() -> merges.Stamp:
    """Return a stamp made by hand, of a side that runs nothing."""
    return merges.Stamp(
        engine='engine',
        constraints='constraints',
        python='3.14.0',
        git='git version 2',
        system='system',
        umask=0o022,
        launch=('python', 'launcher.py'),
        launcher='launcher',
        side=side.Side(name='kept', argv=('python', 'launcher.py')),
    )


def _grown(
    folder: pathlib.Path,
    corpus: runner.Corpus,
    added: Sequence[str],
) -> runner.Corpus:
    """Return a copy of ``corpus`` whose history merges one branch for each path of ``added``.

    Each branch adds its file and is merged at once, so git makes every
    merge alone and the main line holds one file more after each.
    """
    checkout = folder / 'checkout'
    shutil.copytree(corpus.checkout, checkout, symlinks=True)
    for number, relpath in enumerate(added):
        _git(checkout, 'checkout', '-q', '-b', f'branch-{number}')
        (checkout / relpath).parent.mkdir(exist_ok=True)
        (checkout / relpath).write_text(f'{number}\n', encoding='utf-8')
        _git(checkout, 'add', '-A')
        _git(checkout, 'commit', '-q', '-m', relpath)
        _git(checkout, 'checkout', '-q', 'main')
        _git(checkout, 'merge', '-q', '--no-ff', '-m', relpath, f'branch-{number}')
    return runner.Corpus(label='grown', checkout=checkout, root=corpus.root)


def _doctored(engine: side.Side, folder: pathlib.Path, text: str) -> side.Side:
    """Return ``engine`` behind the wrapper script ``text``, as the side ``doctored``."""
    script = folder / 'doctored.py'
    script.write_text(text, encoding='utf-8')
    argv = (sys.executable, '-P', f'{script}', *engine.argv)
    return dataclasses.replace(engine, name='doctored', argv=argv)
