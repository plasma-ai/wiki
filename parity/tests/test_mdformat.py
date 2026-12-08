"""Test the ``parity.mdformat`` module.

The formatter is the repository's own hook, in a venv each module run makes,
and the sides are v1 from the oracle checkout. The wikis are the example
wiki with a page whose row in the root index is longer than the formatter's
width, and a page whose body is: one committed as ``update`` leaves it, and
one committed as the hook leaves it. A third adds pages whose first heading
the formatter rewrites to a ``#`` heading: one underlined, also with its text
in a code block, one whose ``#`` is followed by a tab, one underlined in a list
item, and display equations that hold a line of only ``=``, on a page with no
heading, above the page's own and in a list item.
"""

from __future__ import annotations

import dataclasses
import json
import os
import pathlib
import shutil
import sys
from collections.abc import Mapping, Sequence
from typing import Optional

import pytest

from parity import __main__ as cli, mdformat, ported, runner, selfcheck, side

from .conftest import NOW, REPO_ROOT, _declare, _git, _needs_git

__all__ = [
    'test_formatter_is_the_repository_hook',
    'test_formatter_takes_every_markdown_file_outside_dot_folders',
    'test_wiki_of_v1_is_a_fixed_point_of_the_formatter',
    'test_v1_retitles_the_heading_the_formatter_makes_of_an_underlined_one',
    'test_each_rule_reports_the_run_that_breaks_it',
    'test_heading_the_formatter_respells_is_the_authors',
    'test_control_reports_an_update_that_undoes_the_formatter',
    'test_mdformat_command_holds_v1_and_runs_the_control',
    'test_mdformat_command_compares_v1_with_an_engine',
    'test_mdformat_command_fails_a_corpus_or_a_control_that_breaks_a_rule',
    'test_run_that_would_hold_nothing_is_refused',
]

# a page whose desc makes its row in the root index longer than 80 columns
_LONG = """\
---
desc: A page whose desc runs past the eighty columns at which the formatter wraps a row.
---

# Long

A page with a long row.
"""
# a page whose body has a line longer than 80 columns, which the formatter wraps
_PROSE = """\
---
desc: A page of prose.
---

# Prose

A paragraph whose one line runs well past the eighty columns at which the formatter wraps it.
"""
# a page whose first heading is underlined, and whose text is not the page's
# name: the formatter rewrites it to a `#` heading on one line
_UNDERLINED = """\
---
desc: A page whose heading is underlined.
---

Underlined Heading
==================

A page whose heading the formatter rewrites.
"""
# a page whose first heading has a tab after its `#`, and whose text is not the
# page's name: the formatter rewrites it to a `#` heading with a space
_TABBED = """\
---
desc: A page whose heading has a tab.
---

#\tTabbed Heading

A page whose heading the formatter rewrites.
"""
# a page whose first heading is underlined in a list item: the formatter
# rewrites it to a `#` heading three spaces in, which v1 reads as the page's
_LISTED = """\
---
desc: A page whose heading is in a list.
---

1. An item.

   Listed Heading
   ==============

A page whose heading the formatter rewrites.
"""
# a page whose first heading is underlined, with the same text as a `#` line in
# a code block below, which v1 does not read as a heading
_FENCED = """\
---
desc: A page whose code block holds its heading.
---

Fenced Heading
==============

```
# Fenced Heading
```
"""
# a display equation that holds a line of only `=`: the formatter reads the
# lines above it as an underlined heading, and writes `# $$ a + b`
_EQUATION = """\
$$
a + b
=
c
$$
"""
# a page with no heading and a display equation, the shape the real wikis hold
_EQUATED = f"""\
---
desc: A page with a display equation.
---

A page whose equation the formatter rewrites.

{_EQUATION}"""
# a page whose display equation lies above its own heading: the heading the
# formatter makes is the first, and the page's own stands below it
_TITLED = f"""\
---
title: Titled
desc: A page with an equation above its heading.
---

{_EQUATION}
# Titled

A page whose equation the formatter rewrites.
"""
# a page whose display equation lies in a list item, which the formatter writes
# three spaces in
_ITEMIZED = """\
---
desc: A page with an equation in a list item.
---

1. An item.

   $$
   a + b
   =
   c
   $$

A page whose equation the formatter rewrites.
"""
# a side that runs v1 and changes what the variable `DOCTOR` names in one
# command on a wiki: `exit` sets the exit code to 1, a file name gets a line,
# and a file name with `=` and a line gets that line over its first `#` heading
_DOCTORED = """
import os, subprocess, sys
args = sys.argv[1:]
result = subprocess.run(args, capture_output=True)
code = result.returncode
action, target = os.environ['DOCTOR'].split(':')
command = []
if ('update' in args) and ('--path' in args):
    command = args[args.index('update') : args.index('--path')]
if command == target.split(','):
    if action == 'exit':
        code = 1
    else:
        root = args[args.index('--path') + 1]
        name, _, heading = action.partition('=')
        path = os.path.join(root, name)
        if heading:
            with open(path, encoding='utf-8') as handle:
                lines = handle.read().split(chr(10))
            at = next(at for at, line in enumerate(lines) if line.startswith('# '))
            lines[at] = heading
            with open(path, 'w', encoding='utf-8') as handle:
                handle.write(chr(10).join(lines))
        else:
            with open(path, 'a', encoding='utf-8') as handle:
                handle.write('A line the side adds.' + chr(10))
sys.stdout.buffer.write(result.stdout)
sys.stderr.buffer.write(result.stderr)
sys.exit(code)
"""
# the instant the sides run at: after the one the wikis were stamped at, so
# that a restamp writes
_LATER = '2026-03-04T05:06:07Z'
# a stand-in for the control's doctored side that doctors nothing
_PASSING = """
import subprocess, sys
sys.exit(subprocess.run(sys.argv[3:]).returncode)
"""
# the hook's own lines in the repository's pre-commit config
_HOOKS = REPO_ROOT / '.pre-commit-config.yaml'
_REPO = '- repo: https://github.com/hukkin/mdformat'


@pytest.fixture(scope='module')
def formatter(tmp_path_factory: pytest.TempPathFactory) -> mdformat.Formatter:
    """Return the formatter, in a venv of its own."""
    return mdformat.build(tmp_path_factory.mktemp('mdformat') / 'formatter')


@pytest.fixture(scope='module')
def written(
    tmp_path_factory: pytest.TempPathFactory,
    engine: side.Side,
) -> runner.Corpus:
    """Return a committed wiki as ``update`` leaves it, which the formatter changes."""
    folder = tmp_path_factory.mktemp('written')
    return _wiki(folder, engine)


@pytest.fixture(scope='module')
def hooked(
    tmp_path_factory: pytest.TempPathFactory,
    engine: side.Side,
    formatter: mdformat.Formatter,
) -> runner.Corpus:
    """Return a committed wiki as the hook leaves it, which the formatter keeps."""
    folder = tmp_path_factory.mktemp('hooked')
    return _wiki(folder, engine, formatter=formatter)


@pytest.fixture(scope='module')
def underlined(
    tmp_path_factory: pytest.TempPathFactory,
    engine: side.Side,
) -> runner.Corpus:
    """Return a committed wiki as ``update`` leaves it, with headings v1 skips."""
    folder = tmp_path_factory.mktemp('underlined')
    pages = {
        'underlined.md': _UNDERLINED,
        'tabbed.md': _TABBED,
        'listed.md': _LISTED,
        'fenced.md': _FENCED,
        'equated.md': _EQUATED,
        'titled.md': _TITLED,
        'itemized.md': _ITEMIZED,
    }
    return _wiki(folder, engine, pages=pages)


def test_formatter_is_the_repository_hook() -> None:
    """The formatter is the hook the repository runs on its own Markdown.

    Its venv pins the hook's version of ``mdformat`` and each plugin the
    hook adds, and it runs with the hook's arguments.
    """
    lines = _HOOKS.read_text(encoding='utf-8').splitlines()
    block = lines[lines.index(f'  {_REPO}') + 1 :]
    block = block[: next(at for at, line in enumerate(block) if '- repo:' in line)]
    rev = next(line.split(':')[1].strip() for line in block if 'rev:' in line)
    # the items of each list of the hook, as written there
    items: dict[str, list[str]] = {}
    for line in block:
        if line.strip().endswith(':'):
            key = line.strip().rstrip(':')
        elif line.strip().startswith('- ') and 'id:' not in line:
            items.setdefault(key, []).append(line.strip()[2:].strip('"'))
    pinned = mdformat.CONSTRAINTS.read_text(encoding='utf-8').splitlines()
    pins = dict(line.split('==') for line in pinned if not line.startswith('#'))
    assert pins['mdformat'] == rev
    assert set(items['additional_dependencies']) <= set(pins)
    assert items['args'] == list(mdformat.ARGS)


@_needs_git
def test_formatter_takes_every_markdown_file_outside_dot_folders(
    tmp_path: pathlib.Path,
    formatter: mdformat.Formatter,
) -> None:
    """The formatter takes the regular ``.md`` files of a wiki, as the hook does.

    It leaves out a dot folder, a symlink and a file of another kind. A
    file that is no UTF-8 is refused with the reason and left as it was.
    A second tree that holds the same files takes the same answers.
    """
    long = (
        'A line that runs well past the eighty columns at which the formatter wraps it.'
    )
    files = {
        'page.md': f'# Page\n\n{long} {long}\n',
        'kept.md': '# Kept\n\nShort.\n',
        '.hidden/page.md': f'# Hidden\n\n{long} {long}\n',
        'notes.txt': f'{long} {long}\n',
    }
    trees = []
    for name in ('one', 'two'):
        checkout = tmp_path / name
        for relpath, text in files.items():
            path = checkout / 'wiki' / relpath
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding='utf-8')
        (checkout / 'wiki' / 'bytes.md').write_bytes(b'# Bytes\n\n\xff\n')
        os.symlink('page.md', checkout / 'wiki' / 'link.md')
        trees.append(checkout)
    answers = [mdformat.apply(formatter, tree, root='wiki') for tree in trees]
    assert answers[0] == answers[1]
    done = answers[0]
    assert done.files == 3
    assert set(done.changed) == {'page.md'}
    assert set(done.refused) == {'bytes.md'}
    for tree in trees:
        wiki = tree / 'wiki'
        assert (wiki / 'page.md').read_text(encoding='utf-8') != files['page.md']
        for relpath in ('kept.md', '.hidden/page.md', 'notes.txt'):
            assert (wiki / relpath).read_text(encoding='utf-8') == files[relpath]
        assert (wiki / 'bytes.md').read_bytes() == b'# Bytes\n\n\xff\n'


@_needs_git
def test_wiki_of_v1_is_a_fixed_point_of_the_formatter(
    tmp_path: pathlib.Path,
    engine: side.Side,
    formatter: mdformat.Formatter,
    written: runner.Corpus,
) -> None:
    """v1 reads back what the formatter makes of a wiki, and writes it only to stamp it.

    On the wiki as ``update`` leaves it, the formatter wraps the long row
    and the long line of prose, and ``update --full`` restamps both files.
    On the tree with every index deleted, ``update`` writes the long row
    again, the formatter wraps it, and ``update`` reads the wrapped row
    back as the row it wrote.
    """
    trial = mdformat.run(
        corpus=written,
        sides=selfcheck._seeded(engine),
        formatter=formatter,
        work=tmp_path,
        now=_LATER,
        second=False,
    )
    assert not trial.failed, (trial.result.differences, trial.findings)
    for row in trial.runs['fixed'].values():
        assert row['restamped'] == ['_index.md', 'prose.md']
        assert row['reformatted'] == []
    for row in trial.runs['unindexed fixed'].values():
        assert row['restamped'] == ['prose.md']
        assert row['reformatted'] == ['_index.md']


@_needs_git
def test_v1_retitles_the_heading_the_formatter_makes_of_an_underlined_one(
    tmp_path: pathlib.Path,
    engine: side.Side,
    formatter: mdformat.Formatter,
    underlined: runner.Corpus,
) -> None:
    """v1 rewrites the ``#`` heading the formatter makes, which the result lists apart.

    v1 reads neither an underlined heading, nor one with a tab after its
    ``#``, nor the lines of a display equation over a line of only ``=``
    as the page's heading, so ``update`` leaves the pages alone. The
    formatter rewrites each to a ``#`` line, in a list item three spaces
    in, which v1 then reads, and ``update --full`` replaces the line with
    the page's name. That holds where the heading's text is a line of a
    code block too, and above a heading of the page's own, which stands.
    Every run of v1 shows it on the seven pages, as ``retitled``, and the
    run passes.
    """
    trial = mdformat.run(
        corpus=underlined,
        sides=selfcheck._seeded(engine),
        formatter=formatter,
        work=tmp_path,
        now=_LATER,
        second=False,
    )
    assert not trial.failed, (trial.result.differences, trial.findings)
    pages = [
        'equated',
        'fenced',
        'itemized',
        'listed',
        'tabbed',
        'titled',
        'underlined',
    ]
    for stage in ('fixed', 'unindexed fixed'):
        for row in trial.runs[stage].values():
            assert row['retitled'] == [f'{page}.md' for page in pages]


@_needs_git
@pytest.mark.parametrize(
    argnames=('wiki', 'doctor', 'finding'),
    argvalues=[
        ('hooked', 'exit:update,--check,--full', ('unchecked', '')),
        ('hooked', 'world.md:update,--full', ('unformatted', 'world.md')),
        ('written', 'prose.md:update,--full', ('overwritten', 'prose.md')),
        ('written', 'prose.md=# Other:update,--full', ('overwritten', 'prose.md')),
        ('hooked', 'exit:update,--check', ('unsettled', '')),
    ],
)
def test_each_rule_reports_the_run_that_breaks_it(
    tmp_path: pathlib.Path,
    request: pytest.FixtureRequest,
    engine: side.Side,
    formatter: mdformat.Formatter,
    wiki: str,
    doctor: str,
    finding: tuple[str, str],
) -> None:
    """A side that breaks a rule on a formatted tree is reported on each of its runs.

    ``update --check --full`` that reports work where the formatter changed
    no file, a write to a file the formatter left alone, a write past the
    stamp to a file only the formatter changed, and a last ``update
    --check`` that reports work each show on every run of the doctored
    side, on both trees, and on no run of v1. A write over a heading the
    formatter did not make is no ``retitled`` one.
    """
    corpus = request.getfixturevalue(wiki)
    one, two = selfcheck._seeded(engine)
    argv = (sys.executable, '-c', _DOCTORED, *two.argv)
    env = {**two.env, 'DOCTOR': doctor}
    doctored = dataclasses.replace(two, name='doctored', argv=argv, env=env)
    trial = mdformat.run(
        corpus=corpus,
        sides=[one, doctored],
        formatter=formatter,
        work=tmp_path,
        now=_LATER,
        second=False,
    )
    kind, path = finding
    for stage in ('fixed', 'unindexed fixed'):
        for producer in (one, doctored):
            run = f'{doctored.name} on {producer.name}'
            assert mdformat.Finding(kind, stage, run, path) in trial.findings
    assert all(item.run.startswith(doctored.name) for item in trial.findings)


@_needs_git
def test_heading_the_formatter_respells_is_the_authors(
    tmp_path: pathlib.Path,
    engine: side.Side,
    formatter: mdformat.Formatter,
    hooked: runner.Corpus,
) -> None:
    """A write over a heading v1 read before the formatter respelled it is reported.

    A side whose ``update`` leaves a page's heading one space in, with
    other text than the page's name, leaves a tree on which the formatter
    only takes the space away. ``update --full`` then writes the page's
    name over the author's heading on every run of that tree, which is
    ``undone``, and no ``retitled`` write.
    """
    one, two = selfcheck._seeded(engine)
    argv = (sys.executable, '-c', _DOCTORED, *two.argv)
    env = {**two.env, 'DOCTOR': 'world.md= # Other:update'}
    doctored = dataclasses.replace(two, name='doctored', argv=argv, env=env)
    trial = mdformat.run(
        corpus=hooked,
        sides=[one, doctored],
        formatter=formatter,
        work=tmp_path,
        now=_LATER,
        second=False,
    )
    for stage in ('fixed', 'unindexed fixed'):
        for name in (one.name, doctored.name):
            run = f'{name} on {doctored.name}'
            finding = mdformat.Finding('undone', stage, run, 'world.md')
            assert finding in trial.findings
            assert trial.runs[stage][run]['retitled'] == []


@_needs_git
def test_control_reports_an_update_that_undoes_the_formatter(
    tmp_path: pathlib.Path,
    engine: side.Side,
    formatter: mdformat.Formatter,
) -> None:
    """A side whose ``update --full`` joins the rows the formatter wrapped is reported.

    The control finds it undone at the root index on each run of the
    doctored side, and nowhere else, and removes its folder.
    """
    passed, trial = mdformat.control(
        base=engine,
        formatter=formatter,
        work=tmp_path / 'control',
        now=_LATER,
    )
    assert passed, (trial.result.differences, trial.findings)
    assert {item.kind for item in trial.findings} == {'undone'}
    assert not (tmp_path / 'control').exists()


@_needs_git
def test_mdformat_command_holds_v1_and_runs_the_control(
    tmp_path: pathlib.Path,
    hooked: runner.Corpus,
    capsys: pytest.CaptureFixture[str],
) -> None:
    """The command passes v1 on a wiki the hook formatted, and reports its control.

    It writes a result file for the corpus and one for the run, names the
    formatter's version, and removes its work folder.
    """
    corpora = _declare(tmp_path, hooked)
    out = tmp_path / 'out'
    work = tmp_path / 'work'
    argv = [
        'mdformat',
        *('--corpora', f'{corpora}', '--work', f'{work}', '--out', f'{out}'),
        *('--now', _LATER),
    ]
    assert cli.main(argv) == 0
    printed = capsys.readouterr().out
    assert 'mdformat: control: reported' in printed
    assert f'{hooked.label}: 0 differences, 0 findings' in printed
    result = json.loads((out / f'{hooked.label}.json').read_text(encoding='utf-8'))
    assert result['formatter'].startswith('mdformat ')
    assert set(result['runs']) == {'fixed', 'unindexed fixed'}
    run = json.loads((out / 'mdformat.json').read_text(encoding='utf-8'))
    assert run['control']['passed']
    assert run['failed'] == []
    assert not (work / 'mdformat').exists()


@_needs_git
def test_mdformat_command_compares_v1_with_an_engine(
    tmp_path: pathlib.Path,
    engine: side.Side,
    underlined: runner.Corpus,
    capsys: pytest.CaptureFixture[str],
    whole: tuple[str, ...],
) -> None:
    """With an engine the command compares v1, the engine and the engine on one thread.

    The engine makes every write of its own runs, and its ``update --full``
    retitles each heading the formatter made, as v1's does. The run has no
    control, which holds v1 alone.
    """
    corpora = _declare(tmp_path, underlined)
    out = tmp_path / 'out'
    argv = [
        'mdformat',
        *('--engine', 'engine', '--sides', f'{_sides(tmp_path, engine)}'),
        *('--corpora', f'{corpora}', '--work', f'{tmp_path / "work"}'),
        *('--out', f'{out}', '--now', _LATER),
    ]
    assert cli.main(argv) == 0
    assert 'control' not in capsys.readouterr().out
    result = json.loads((out / f'{underlined.label}.json').read_text(encoding='utf-8'))
    runs = {'engine on engine', 'engine on one thread on engine'}
    assert runs <= set(result['runs']['fixed'])
    retitled = {len(row['retitled']) for row in result['runs']['fixed'].values()}
    assert retitled == {7}
    # v1 runs no case of a run of the engine's, on any stage
    ran = {
        row['side']
        for stage in result['stages']
        for case in stage['cases']
        for name, row in case['runs'].items()
        if not name.startswith('oracle')
    }
    assert ran == {'engine', 'engine on one thread'}
    run = json.loads((out / 'mdformat.json').read_text(encoding='utf-8'))
    assert run['control'] is None


@_needs_git
@pytest.mark.parametrize(argnames='broken', argvalues=['corpus', 'control'])
def test_mdformat_command_fails_a_corpus_or_a_control_that_breaks_a_rule(
    tmp_path: pathlib.Path,
    engine: side.Side,
    hooked: runner.Corpus,
    capsys: pytest.CaptureFixture[str],
    monkeypatch: pytest.MonkeyPatch,
    whole: tuple[str, ...],
    broken: str,
) -> None:
    """A corpus that shows a finding, or a control that misses one, fails the run.

    An engine whose last ``update --check`` reports work fails its corpus:
    the run exits 1, the corpus's result file lists the findings, and its
    trees stay to be read. A control whose doctored side doctors nothing
    reports nothing, and the run exits 1 with the control failed.
    """
    corpora = _declare(tmp_path, hooked)
    work = tmp_path / 'work'
    out = tmp_path / 'out'
    picked = []
    if broken == 'corpus':
        doctored = [sys.executable, '-c', _DOCTORED, *engine.argv]
        sides = _sides(tmp_path, engine, argv=doctored, doctor='exit:update,--check')
        picked = ['--engine', 'engine', '--sides', f'{sides}']
    else:
        passing = tmp_path / 'passing.py'
        passing.write_text(_PASSING, encoding='utf-8')
        monkeypatch.setattr(mdformat, '_UNWRAP', passing)
    argv = [
        'mdformat',
        *('--corpora', f'{corpora}', *picked),
        *('--work', f'{work}', '--out', f'{out}', '--now', _LATER),
    ]
    assert cli.main(argv) == 1
    printed = capsys.readouterr().out
    run = json.loads((out / 'mdformat.json').read_text(encoding='utf-8'))
    if broken == 'corpus':
        assert run['failed'] == [hooked.label]
        result = json.loads((out / f'{hooked.label}.json').read_text(encoding='utf-8'))
        kinds = {finding['kind'] for finding in result['findings']}
        assert kinds == {'unsettled'}
        kept = work / 'mdformat' / 'runs' / hooked.label
        assert any(kept.rglob('_index.md'))
    else:
        assert 'mdformat: control: FAILED' in printed
        assert run['failed'] == []
        assert not run['control']['passed']
        assert run['control']['findings'] == []


@_needs_git
@pytest.mark.parametrize(
    argnames=('broken', 'message'),
    argvalues=[
        ('corpus', 'declares no corpus named'),
        ('twice', 'names a corpus twice'),
        ('engine', 'the side v1 runs as'),
        ('work', 'the harness makes it new'),
        ('uv', 'needs uv on PATH'),
        ('unported', "leaves ['update', 'update --full'] to v1"),
    ],
)
def test_run_that_would_hold_nothing_is_refused(
    tmp_path: pathlib.Path,
    engine: side.Side,
    hooked: runner.Corpus,
    capsys: pytest.CaptureFixture[str],
    monkeypatch: pytest.MonkeyPatch,
    broken: str,
    message: str,
) -> None:
    """A run that would hold nothing exits 2 with a message, before it writes anything.

    An unknown corpus, a corpus named twice, an engine that is v1 itself,
    a work folder that exists, a host with no uv to make the formatter's
    venv, and an engine that leaves the writes of ``update`` to v1 each
    leave every folder as it stood.
    """
    corpora = _declare(tmp_path, hooked)
    work = tmp_path / 'work'
    out = tmp_path / 'out'
    picked = []
    if broken == 'corpus':
        picked = ['--corpus', 'absent']
    elif broken == 'twice':
        picked = ['--corpus', hooked.label, '--corpus', hooked.label]
    elif broken == 'engine':
        picked = ['--engine', 'oracle']
    elif broken == 'work':
        (work / 'mdformat').mkdir(parents=True)
    elif broken == 'uv':
        monkeypatch.setattr(shutil, 'which', lambda name: None)
    elif broken == 'unported':
        listed = tmp_path / 'ported.toml'
        listed.write_text('commands = ["update --check"]\n', encoding='utf-8')
        monkeypatch.setattr(ported, 'PATH', listed)
        picked = ['--engine', 'engine', '--sides', f'{_sides(tmp_path, engine)}']
    argv = [
        'mdformat',
        *('--corpora', f'{corpora}', *picked),
        *('--work', f'{work}', '--out', f'{out}'),
    ]
    held = sorted(tmp_path.rglob('*'))
    with pytest.raises(SystemExit) as raised:
        cli.main(argv)
    assert raised.value.code == 2
    assert message in capsys.readouterr().err
    assert sorted(tmp_path.rglob('*')) == held


# ------ helper functions


def _sides(
    folder: pathlib.Path,
    engine: side.Side,
    *,
    argv: Optional[Sequence[str]] = None,
    doctor: Optional[str] = None,
) -> pathlib.Path:
    """Write a sides file whose side ``engine`` runs v1, and return its path.

    ``argv`` replaces the side's command, and ``doctor`` sets its variable
    ``DOCTOR``, for a side that breaks a rule.
    """
    if argv is None:
        argv = engine.argv
    text = f'[engine]\nargv = {json.dumps(list(argv))}\n'
    if doctor is not None:
        text += f'env = {{ DOCTOR = {json.dumps(doctor)} }}\n'
    path = folder / 'sides.toml'
    path.write_text(text, encoding='utf-8')
    return path


def _wiki(
    folder: pathlib.Path,
    engine: side.Side,
    *,
    formatter: Optional[mdformat.Formatter] = None,
    pages: Optional[Mapping[str, str]] = None,
) -> runner.Corpus:
    """Write the example wiki with a long row and a long line of prose, and commit it.

    ``pages`` adds more pages, by their path below the wiki root. ``update``
    converges the wiki first. With ``formatter`` the formatter then runs
    over it, as the hook runs before a commit.
    """
    checkout = folder / 'checkout'
    root = checkout / 'hello'
    ignore = shutil.ignore_patterns('cache', '.obsidian')
    shutil.copytree(REPO_ROOT / 'examples' / 'hello', root, ignore=ignore)
    (root / 'long.md').write_text(_LONG, encoding='utf-8')
    (root / 'prose.md').write_text(_PROSE, encoding='utf-8')
    for relpath, text in (pages or {}).items():
        (root / relpath).write_text(text, encoding='utf-8')
    home = folder / 'home'
    home.mkdir()
    env = side.environment(engine, home, now=NOW)
    updated = side.run(engine, ['update', '--path', f'{root}'], cwd=home, env=env)
    assert updated.code == 0, updated.stderr
    if formatter is not None:
        mdformat.apply(formatter, checkout, root='hello')
    _git(checkout, 'init', '-q', '-b', 'main')
    _git(checkout, 'add', '-A')
    _git(checkout, 'commit', '-q', '-m', 'wiki')
    return runner.Corpus(label='example', checkout=checkout, root='hello')
