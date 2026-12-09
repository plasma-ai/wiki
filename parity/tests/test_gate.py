"""Test the ``parity.gate`` module.

A gate is tested on the smallest thing it runs: a daily gate with no engine
is the oracle check and the fill of the merge cache, on a history of three
merges.
"""

from __future__ import annotations

import json
import pathlib
import shutil
import sys
from typing import Optional

import pytest

from parity import __main__ as cli, gate, manifest, reach, runner

from .conftest import NOW, _declare, _needs_git

__all__ = [
    'test_daily_gate_with_no_engine_fills_the_cache_and_times_its_layers',
    'test_layers_of_the_merge_history_share_the_cache',
    'test_full_gate_holds_the_functions_on_the_corpora',
    'test_gate_holds_the_cache_and_the_engine_on_one_thread_to_its_sample',
    'test_gate_with_an_engine_runs_v1_once_on_each_input',
    'test_gate_with_no_engine_checks_the_harness_with_v1_alone',
    'test_full_gate_with_an_engine_holds_the_formatter_on_each_corpus',
    'test_doctored_digest_moves_with_the_code_the_checks_run',
    'test_recorded_digest_decides_where_the_doctored_checks_run',
    'test_record_of_the_doctored_digest_is_refused_when_malformed',
    'test_layer_runs_every_step_and_times_each',
    'test_step_hashes_in_its_share_of_the_jobs',
    'test_layer_ends_as_the_worst_of_its_steps',
    'test_gate_that_would_run_nothing_is_refused',
    'test_gate_whose_work_folder_exists_is_refused',
]


@_needs_git
def test_daily_gate_with_no_engine_fills_the_cache_and_times_its_layers(
    history: runner.Corpus,
    tmp_path: pathlib.Path,
    capsys: pytest.CaptureFixture[str],
) -> None:
    """A daily gate of v1 alone replays the merges, stores them and times itself.

    The result file holds each layer with its seconds and processor seconds,
    and each step writes its results and its log below the gate's folder. A
    second gate at the same work folder finds every merge in the cache.
    """
    argv = [
        'gate',
        'daily',
        '--corpora',
        f'{_declare(tmp_path, history)}',
        '--cache',
        f'{tmp_path / "cache"}',
        '--work',
        f'{tmp_path / "work"}',
        '--now',
        NOW,
        '--out',
    ]
    # the oracle check reads the remote, which a test cannot hold level
    assert cli.main([*argv, f'{tmp_path / "out"}']) in (0, 1)
    assert 'no engine is named' in capsys.readouterr().out
    document = json.loads((tmp_path / 'out' / 'gate.json').read_text('utf-8'))
    assert (document['gate'], document['engine']) == ('daily', None)
    oracle, merges = document['layers']
    names = (oracle['name'], merges['name'], merges['part'])
    assert names == ('oracle', 'merges', 'history')
    assert merges['exit'] == 0
    assert merges['seconds'] > 0
    # the sides are processes the step waited for
    assert merges['cpu'] > 0
    assert merges['parallelism'] == round(merges['cpu'] / merges['seconds'], 2)
    result = json.loads(
        (tmp_path / 'out' / 'merges' / 'example.json').read_text('utf-8')
    )
    assert result['counts']['merges'] == 3
    assert result['counts']['cached'] == 0
    assert 'example: 0 of 3 merges differ' in (
        tmp_path / 'out' / 'merges.txt'
    ).read_text('utf-8')
    # the same work folder gives every merge the path its entry is keyed on;
    # a gate whose oracle check failed keeps its own, with nothing of a merge
    assert not (tmp_path / 'work' / 'at').exists()
    assert not (tmp_path / 'work' / 'merges' / 'merges').exists()
    shutil.rmtree(tmp_path / 'work', ignore_errors=True)
    assert cli.main([*argv, f'{tmp_path / "again"}']) in (0, 1)
    result = json.loads(
        (tmp_path / 'again' / 'merges' / 'example.json').read_text('utf-8')
    )
    assert result['counts']['cached'] == 3


@_needs_git
def test_layers_of_the_merge_history_share_the_cache(
    history: runner.Corpus,
    tmp_path: pathlib.Path,
) -> None:
    """The layers that replay merges read what another layer of a gate stored.

    The layers of the merge history run as a gate orders them, with the
    second interpreter of v1 as the engine. A first daily gate meets every
    merge as a new one: the engine runs beside v1, and v1 alone then
    stores them. The next daily gate finds no new merge. A full gate reads
    v1's part of every merge from the cache, with and without the engine.
    """
    corpora = _declare(tmp_path, history)

    def replayed(kind: str, name: str) -> dict[str, tuple[int, int]]:
        """Run the gate's history layers; return each one's merges and cached ones."""
        planned = gate.layers(
            kind,
            corpora=corpora,
            labels=[history.label],
            loop=[],
            work=tmp_path / 'work',
            out=tmp_path / name,
            cache=tmp_path / 'cache',
            engine='alt',
            now=NOW,
        )
        counts = {}
        for done in gate.run([layer for layer in planned if layer.part == 'history']):
            assert done.code == 0, done.layer.steps[0].log.read_text('utf-8')
            path = tmp_path / name / done.layer.name / f'{history.label}.json'
            held = json.loads(path.read_text('utf-8'))['counts']
            counts[done.layer.name] = (held['merges'], held['cached'])
        return counts

    first = replayed(gate.DAILY, 'first')
    assert list(first) == ['merges-engine', 'merges']
    assert first == {'merges-engine': (3, 0), 'merges': (3, 0)}
    assert replayed(gate.DAILY, 'second') == {'merges-engine': (0, 0), 'merges': (3, 3)}
    full = replayed(gate.FULL, 'full')
    assert list(full) == ['merges', 'merges-engine']
    assert full == {'merges': (3, 3), 'merges-engine': (3, 3)}


def test_full_gate_holds_the_functions_on_the_corpora(tmp_path: pathlib.Path) -> None:
    """A full gate runs the function differential on the blocks, indexes and pages of its corpora.

    v1 is held to itself with the rest of the harness's own check, and an
    engine is held to v1 function by function in one step that reads every
    corpus of the gate, every page among it, and draws no case: CI and the
    nightly job hold it to v1 on the drawn ones. A daily gate compares
    commands alone, so it reads no page as a case. Either gate hands the
    matrix its engine as ``--engine``, so the engine takes the cases of the
    ported commands and no other.
    """

    def planned(kind: str) -> dict[str, tuple[str, ...]]:
        """Return the command of each layer of a gate that holds the differential."""
        layers = gate.layers(
            kind,
            corpora=tmp_path / 'corpora.toml',
            labels=['one', 'two'],
            loop=[],
            work=tmp_path / 'work',
            out=tmp_path / 'out',
            cache=tmp_path / 'cache',
            engine='rust',
            everywhere=False,
        )
        return {
            layer.name: (layer.part, *layer.steps[0].argv[:-4])
            for layer in layers
            if layer.name.startswith(('probe', 'matrix'))
        }

    read = (
        '--corpora',
        f'{tmp_path / "corpora.toml"}',
        '--pages',
        '--corpus',
        'one',
        '--corpus',
        'two',
    )
    compared = ('corpora', 'matrix', '--engine', 'rust', *read[:2], '--corpus', 'one')
    full = {
        'probe': ('self-check', 'probe', *read),
        'matrix': (*compared, '--doctored'),
        'probe-engine': ('corpora', 'probe', '--engine', 'rust', *read, '--cases', '0'),
    }
    assert planned(gate.FULL) == full
    assert planned(gate.DAILY) == {'matrix': compared}


def test_gate_holds_the_cache_and_the_engine_on_one_thread_to_its_sample(
    tmp_path: pathlib.Path,
) -> None:
    """The fixed sample of the merges is where a gate checks the cache and one thread.

    A full gate replays the sample whole on v1 against what the cache
    holds, so an entry that is no longer what v1 does fails it. Either
    gate replays the sample whole on the engine too, and runs the engine
    on one thread there alone; the layer that fills the cache takes none
    of these.
    """

    def planned(kind: str) -> dict[str, tuple[str, ...]]:
        """Return the command of each layer of a gate that replays merges."""
        layers = gate.layers(
            kind,
            corpora=tmp_path / 'corpora.toml',
            labels=['one'],
            loop=[],
            work=tmp_path / 'work',
            out=tmp_path / 'out',
            cache=tmp_path / 'cache',
            engine='rust',
            sample=7,
        )
        return {
            layer.name: layer.steps[0].argv[:-4]
            for layer in layers
            if layer.name.startswith('merges')
        }

    cache = ('--cache', f'{tmp_path / "cache"}')
    full = planned(gate.FULL)
    assert full['merges-sample'][-5:] == ('--sample', '7', *cache, '--whole')
    sampled = ('--whole-sample', '7', '--one-thread', '7')
    assert full['merges-engine'][-6:] == (*sampled, *cache)
    assert full['merges'][-2:] == cache
    assert not {'--one-thread', '--whole', '--whole-sample'} & {*full['merges']}
    daily = planned(gate.DAILY)
    assert daily['merges-engine'][-7:] == (*sampled, *cache, '--new')


@pytest.mark.parametrize(
    argnames=('kind', 'everywhere', 'doctored'),
    argvalues=[
        (gate.FULL, False, ['two']),
        (gate.FULL, True, ['one', 'two', 'three']),
        (gate.DAILY, True, []),
    ],
    ids=['full', 'moved', 'daily'],
)
def test_gate_with_an_engine_runs_v1_once_on_each_input(
    tmp_path: pathlib.Path,
    kind: str,
    everywhere: bool,
    doctored: list[str],
) -> None:
    """With an engine, the corpus layers hold v1 against itself, and no layer repeats them.

    The matrix, the families and the perturbation each run v1 under two
    hash seeds beside the engine, so a full gate has no self-check, family
    or perturbation layer of v1 alone. The doctored checks ride on the
    families and on the matrix of the first loop corpus, or of every corpus
    once the comparison code moved; a daily gate runs none.
    """
    layers = gate.layers(
        kind,
        corpora=tmp_path / 'corpora.toml',
        labels=['one', 'two', 'three'],
        loop=['two', 'three'],
        work=tmp_path / 'work',
        out=tmp_path / 'out',
        cache=tmp_path / 'cache',
        engine='rust',
        everywhere=everywhere,
    )
    named = {layer.name: layer for layer in layers}
    alone = {'selfcheck', 'fixtures', 'perturb-corpus', 'perturb-loop'}
    assert not alone & set(named)
    (matrix,) = (layer for layer in layers if layer.name == 'matrix')
    marked = [step.name for step in matrix.steps if '--doctored' in step.argv]
    assert marked == doctored
    (families,) = named['fixtures-engine'].steps
    assert ('--doctored' in families.argv) == (kind == gate.FULL)


def test_gate_with_no_engine_checks_the_harness_with_v1_alone(
    tmp_path: pathlib.Path,
) -> None:
    """With no engine, a full gate runs the self-check on every corpus, and v1 alone."""
    layers = gate.layers(
        gate.FULL,
        corpora=tmp_path / 'corpora.toml',
        labels=['one', 'two'],
        loop=['two'],
        work=tmp_path / 'work',
        out=tmp_path / 'out',
        cache=tmp_path / 'cache',
    )
    named = {layer.name: layer for layer in layers}
    assert [step.name for step in named['selfcheck'].steps] == ['one', 'two']
    assert {'fixtures', 'perturb-corpus', 'perturb-loop'} <= set(named)
    assert not any(layer.part == 'corpora' for layer in layers)


@pytest.mark.parametrize(
    argnames=('kind', 'engine'),
    argvalues=[(gate.FULL, 'rust'), (gate.FULL, None), (gate.DAILY, 'rust')],
)
def test_full_gate_with_an_engine_holds_the_formatter_on_each_corpus(
    tmp_path: pathlib.Path,
    kind: str,
    engine: Optional[str],
) -> None:
    """A full gate with an engine runs the formatter check on each corpus.

    The layer has a step for each corpus, after the function differential
    and before the merge history, and hands it the engine and the gate's
    clock. A full gate of v1 alone and a daily gate have no such layer.
    """
    layers = gate.layers(
        kind,
        corpora=tmp_path / 'corpora.toml',
        labels=['one', 'two'],
        loop=[],
        work=tmp_path / 'work',
        out=tmp_path / 'out',
        cache=tmp_path / 'cache',
        engine=engine,
        now=NOW,
    )
    names = [layer.name for layer in layers]
    if (kind, engine) != (gate.FULL, 'rust'):
        assert 'mdformat-engine' not in names
        return
    assert names.index('probe-engine') < names.index('mdformat-engine')
    assert names.index('mdformat-engine') < names.index('merges')
    layer = layers[names.index('mdformat-engine')]
    assert layer.part == 'corpora'
    assert [step.name for step in layer.steps] == ['one', 'two']
    corpora = ('--corpora', f'{tmp_path / "corpora.toml"}')
    for step in layer.steps:
        folder = pathlib.Path('mdformat-engine') / step.name
        chosen = ('--engine', 'rust', *corpora, '--now', NOW, '--corpus', step.name)
        places = ('--work', f'{tmp_path / "work" / folder}')
        places += ('--out', f'{tmp_path / "out" / folder}')
        assert step.argv == ('mdformat', *chosen, *places)


@pytest.mark.parametrize(
    argnames=('module', 'old', 'new', 'moves'),
    argvalues=[
        ('judge.py', 'NESTING_LIMIT = 20', 'NESTING_LIMIT = 21', True),
        ('launcher.py', "ENGINE = 'python'", "ENGINE = 'python3'", True),
        ('gate.py', "_SELF = 'self-check'", "_SELF = 'self-checks'", False),
        ('__main__.py', "_PERTURB = 'perturb'", "_PERTURB = 'perturbed'", False),
    ],
    ids=['judge', 'launcher', 'gate', 'command line'],
)
def test_doctored_digest_moves_with_the_code_the_checks_run(
    tmp_path: pathlib.Path,
    module: str,
    old: str,
    new: str,
    moves: bool,
) -> None:
    """An edit to a program v1's side runs moves the digest; one to the gate does not.

    The doctored checks run v1 through the launcher, and the classifiers ask
    the judge about the wiki's own settings, so either can change what a
    doctored check catches. The gate and the command line only hand the
    checks their corpora and print their verdicts.
    """
    folder = tmp_path / 'parity'
    ignored = shutil.ignore_patterns('tests', '__pycache__')
    shutil.copytree(reach.FOLDER, folder, ignore=ignored)
    before = reach.digest(gate._DOCTORED, folder=folder)
    path = folder / module
    text = path.read_text(encoding='utf-8')
    assert text.count(old) == 1
    path.write_text(text.replace(old, new), encoding='utf-8')
    after = reach.digest(gate._DOCTORED, folder=folder)
    assert (after != before) == moves


def test_recorded_digest_decides_where_the_doctored_checks_run(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A full gate runs the doctored checks everywhere unless its digest is recorded.

    With no digest recorded, or another than the code's, they run on every
    corpus; with the code's own, on the first loop corpus alone.
    """
    proven = tmp_path / 'doctored.toml'
    monkeypatch.setattr(gate, 'PROVEN', proven)

    def doctored() -> list[str]:
        """Return the corpora whose matrix step runs the doctored checks."""
        layers = gate.layers(
            gate.FULL,
            corpora=tmp_path / 'corpora.toml',
            labels=['one', 'two', 'three'],
            loop=['two'],
            work=tmp_path / 'work',
            out=tmp_path / 'out',
            cache=tmp_path / 'cache',
            engine='rust',
        )
        (matrix,) = (layer for layer in layers if layer.name == 'matrix')
        return [step.name for step in matrix.steps if '--doctored' in step.argv]

    proven.write_text('# none recorded\n', encoding='utf-8')
    assert gate.recorded() is None
    assert doctored() == ['one', 'two', 'three']
    proven.write_text(f'reached = "{"0" * 64}"\n', encoding='utf-8')
    assert gate.recorded() == '0' * 64
    assert doctored() == ['one', 'two', 'three']
    proven.write_text(f'reached = "{gate.reached()}"\n', encoding='utf-8')
    assert doctored() == ['two']


@pytest.mark.parametrize(
    argnames=('text', 'message'),
    argvalues=[
        ('passed = true\n', "unknown key 'passed'"),
        ('reached = "abc"\n', 'must be a sha256 digest'),
        ('reached = 1\n', 'must be a sha256 digest'),
    ],
    ids=['unknown key', 'short digest', 'number'],
)
def test_record_of_the_doctored_digest_is_refused_when_malformed(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    text: str,
    message: str,
) -> None:
    """A record of the digest that holds anything else is refused, not read as none."""
    proven = tmp_path / 'doctored.toml'
    proven.write_text(text, encoding='utf-8')
    monkeypatch.setattr(gate, 'PROVEN', proven)
    with pytest.raises(ValueError, match=message):
        gate.recorded()


def test_layer_runs_every_step_and_times_each(tmp_path: pathlib.Path) -> None:
    """A layer is as its steps ended: each ran, printed to its own log and is timed.

    One step passes and one is a command line the harness refuses with exit
    2, which is then the layer's.
    """
    passing = gate.Step(
        name='passing',
        argv=(
            'oracle',
            'check',
            '--skip',
            'base',
            '--skip',
            'level',
            '--skip',
            'removed',
        ),
        log=tmp_path / 'passing.txt',
    )
    refused = gate.Step(
        name='refused',
        argv=('matrix',),
        log=tmp_path / 'refused.txt',
    )
    layer = gate.Layer(name='layer', part='self-check', steps=(passing, refused))
    (done,) = gate.run([layer])
    assert [(step.name, step.code) for step in done.steps] == [
        ('passing', 0),
        ('refused', 2),
    ]
    assert done.code == 2
    assert 'the following arguments are required' in refused.log.read_text('utf-8')
    assert passing.log.is_file()
    assert done.seconds >= max(step.seconds for step in done.steps)


@pytest.mark.parametrize(
    argnames=('jobs', 'expected'),
    argvalues=[(6, ['2', '2', '2']), (2, ['1', '1', '1']), (None, ['', '', ''])],
    ids=['six jobs', 'fewer jobs than steps', 'no jobs'],
)
def test_step_hashes_in_its_share_of_the_jobs(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    jobs: Optional[int],
    expected: list[str],
) -> None:
    """Each step of a layer is handed its share of the gate's jobs to hash in.

    The steps that run at once divide the jobs among them, each at least
    one thread; with no job count a step inherits the gate's environment.
    The interpreter here is a program that prints the share it was handed.
    """
    printer = tmp_path / 'printer'
    printer.write_text(f'#!/bin/sh\necho "${manifest.THREADS}"\n', encoding='utf-8')
    printer.chmod(0o755)
    monkeypatch.setattr(sys, 'executable', f'{printer}')
    monkeypatch.delenv(manifest.THREADS, raising=False)
    steps = []
    for index in range(3):
        log = tmp_path / f'{index}.txt'
        steps.append(gate.Step(name=f'{index}', argv=('matrix',), log=log))
    layer = gate.Layer(name='layer', part='corpora', steps=tuple(steps))
    (done,) = gate.run([layer], jobs=jobs)
    assert [step.code for step in done.steps] == [0, 0, 0]
    shares = [step.log.read_text('utf-8').strip() for step in steps]
    assert shares == expected


@pytest.mark.parametrize(
    ('codes', 'expected'),
    [
        ((0, 0), 0),
        ((0, 1), 1),
        ((1, 2), 2),
        ((0, 3), 2),
        ((-9, 0), 2),
        ((-9, 1), 2),
    ],
)
def test_layer_ends_as_the_worst_of_its_steps(
    tmp_path: pathlib.Path,
    codes: tuple[int, ...],
    expected: int,
) -> None:
    """A layer exits 0, 1 for a result that is not the expected one, or 2.

    A step that a signal ended has a negative code. It is an error, as
    every code above 1 is, whatever the other steps showed.
    """
    steps = tuple(
        gate.Step(name=f'{index}', argv=(), log=tmp_path / f'{index}.txt')
        for index, _ in enumerate(codes)
    )
    layer = gate.Layer(name='layer', part='self-check', steps=steps)
    timed = tuple(
        gate.Timed(name=step.name, code=code, seconds=1.0, cpu=1.0)
        for step, code in zip(steps, codes)
    )
    done = gate.Done(layer=layer, steps=timed, seconds=1.0, load=1.0, load_end=1.0)
    assert done.code == expected


@pytest.mark.parametrize(
    ('extra', 'message'),
    [
        (['--corpus', 'missing'], 'declares no corpus named'),
        (['--loop', 'missing'], 'which the gate does not run on'),
        (['--fresh', '0'], '--fresh must be at least 1'),
        (['--sample', '0'], '--sample must be at least 1'),
        (['--jobs', '0'], '--jobs must be at least 1'),
        (['--engine', 'oracle'], 'the side v1 runs as'),
        (['--engine', 'missing'], 'No side is named'),
    ],
)
def test_gate_that_would_run_nothing_is_refused(
    history: runner.Corpus,
    tmp_path: pathlib.Path,
    capsys: pytest.CaptureFixture[str],
    extra: list[str],
    message: str,
) -> None:
    """A gate the harness cannot run exits 2 before a step starts."""
    argv = [
        'gate',
        'full',
        '--corpora',
        f'{_declare(tmp_path, history)}',
        '--cache',
        f'{tmp_path / "cache"}',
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
    assert not (tmp_path / 'out').exists()


@_needs_git
def test_gate_whose_work_folder_exists_is_refused(
    history: runner.Corpus,
    tmp_path: pathlib.Path,
    capsys: pytest.CaptureFixture[str],
) -> None:
    """A gate claims its work folder in one step, before a step starts.

    A folder that exists is another gate's, or the trees a failed gate
    left, so the gate exits 2 and writes no result.
    """
    (tmp_path / 'work').mkdir()
    argv = [
        'gate',
        'full',
        '--corpora',
        f'{_declare(tmp_path, history)}',
        '--cache',
        f'{tmp_path / "cache"}',
        '--work',
        f'{tmp_path / "work"}',
        '--out',
        f'{tmp_path / "out"}',
    ]
    with pytest.raises(SystemExit) as exited:
        cli.main(argv)
    assert exited.value.code == 2
    assert 'exists; the gate makes it new' in capsys.readouterr().err
    assert not (tmp_path / 'out').exists()
