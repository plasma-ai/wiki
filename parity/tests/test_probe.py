"""Test the ``parity.probe`` module.

The differential is tested the way it is used: the reference side is v1 at
the oracle commit, and a second engine is a stand-in that answers as v1
does, through the script the reference side answers through, but for what a
test has it do otherwise. So each test states the one thing its engine does
differently, and reads how the run reports it.
"""

from __future__ import annotations

import dataclasses
import functools
import itertools
import json
import pathlib
import random
from collections.abc import Generator, Mapping, Sequence
from typing import Any, Optional

import pytest

from parity import (
    __main__ as cli,
    formatmap,
    inputs,
    ported,
    probe,
    record,
    routing,
    runner,
    side,
    suite,
    tzif,
)
from parity.routing import Route

from .conftest import _needs_git

__all__ = [
    'test_v1_answers_its_recorded_and_drawn_cases_alike_under_two_seeds',
    'test_faithful_engine_shows_no_difference',
    'test_engine_that_answers_otherwise_shows_that_case',
    'test_answers_are_held_by_their_json_spelling',
    'test_engine_that_dies_shows_the_case_and_answers_the_rest',
    'test_engine_that_dies_often_is_not_asked_the_rest',
    'test_refusal_is_excused_only_outside_the_supported_set',
    'test_zone_files_show_an_engine_that_reads_them_otherwise',
    'test_refusal_of_a_drawn_zone_file_is_a_difference',
    'test_syntax_error_of_json_is_held_without_its_words',
    'test_request_an_engine_does_not_take_is_a_finding',
    'test_recorded_call_that_cannot_be_asked_is_a_finding',
    'test_text_an_engine_cannot_hold_is_not_asked',
    'test_engine_without_its_identity_record_is_a_finding',
    'test_probe_that_lists_a_name_twice_or_ends_in_failure_is_a_finding',
    'test_probe_that_fails_on_a_pass_of_its_own_is_a_finding',
    'test_stated_parameters_are_held_to_v1',
    'test_listing_is_held_to_the_format_map',
    'test_method_is_held_to_its_row_by_its_type',
    'test_pattern_a_user_writes_is_held_to_its_rows',
    'test_rows_of_the_loader_are_held_to_the_installed_loader',
    'test_pattern_is_held_to_what_re_finds_with_its_text',
    'test_pattern_that_finds_otherwise_shows_the_case',
    'test_pattern_answer_is_held_to_its_listing_and_its_template',
    'test_pattern_built_in_another_form_is_held_to_v1s_text',
    'test_pattern_is_put_to_the_operations_v1_calls_alone',
    'test_pattern_no_drawn_case_reaches_is_a_finding',
    'test_template_is_built_from_the_pieces_of_the_format_map',
    'test_pools_hold_every_block_and_every_index_and_every_page_if_asked',
    'test_every_value_of_a_pool_is_a_case',
    'test_text_of_a_page_is_every_page_where_the_run_reads_them',
    'test_kind_drawn_beside_another_is_handed_its_value',
    'test_kind_that_cuts_its_pool_is_given_every_distinct_part_once',
    'test_joint_row_draws_each_case_whole_with_v1s_answers',
    'test_joint_row_asks_an_engine_the_same_requests_on_every_run',
    'test_writer_checked_answers_its_block_and_whether_it_breaks_the_one_given',
    'test_writer_is_held_to_its_checked_form',
    'test_recorded_call_of_a_writer_is_a_case_of_its_checked_form',
    'test_repaired_answers_the_planners_check_and_the_findings_of_the_write',
    'test_writer_is_held_to_every_name_that_checks_it',
    'test_repair_whose_written_block_the_reader_rejects_is_a_finding',
    'test_sides_build_their_trees_in_one_folder',
    'test_run_gives_every_side_one_folder_for_temporary_files',
    'test_function_given_no_corpus_case_is_a_finding',
    'test_pattern_built_for_a_key_is_given_the_blocks_of_a_corpus',
    'test_character_table_is_held_at_every_code_point',
    'test_given_requests_are_cases_of_their_own',
    'test_given_request_for_a_function_the_run_does_not_compare_is_refused',
    'test_probe_command_compares_v1_with_itself',
    'test_probe_command_fails_on_an_engine_that_differs',
    'test_one_seed_asks_an_engine_the_same_requests_on_every_run',
    'test_probe_command_holds_every_waiting_name_of_a_ported_crate',
    'test_probe_command_refuses_what_compares_nothing',
    'test_probe_command_refuses_a_file_of_requests_it_cannot_read',
]

# a second engine that answers as v1 does, but for what its settings name:
# `listed` is what it lists and `twice` the names it lists a second time,
# `edits` the answer it gives to a request in v1's place (`die` ends it there),
# `tables` the character tables it answers for, each with the code points it
# leaves out, `patterns` the patterns it answers for, each with what it lists
# for the pattern, the text it runs or builds and the operations it answers,
# `log` a file it writes every request to, `tmpdir` a file it writes the
# `TMPDIR` it answers under to, `zones` how it reads a zone file otherwise
# (`footless`, a drawn one v1 reads with the rule of its footer cut; `refused`,
# a drawn one not at all; `pathless`, any where `PYTHONTZPATH` is not set, on a
# search path that holds none; `early`, one of a key of the IANA database with
# the rule of its footer cut before 2038), `exit` the code it ends with once
# it has answered every request, and `failing` the pass it ends with that code
# on alone (`unset`, where `PYTHONTZPATH` is not set; `tzdata`, where it names
# the zone files of the tzdata package)
_STANDIN = """
import datetime, io, json, os, pathlib, sys, unicodedata, zoneinfo
sys.path.insert(0, {plugins!r})
import parity_probe
settings = json.loads(pathlib.Path(sys.argv[1]).read_text())
if sys.argv[2:] == ['--version']:
    print('2.0.0')
    sys.exit(0)
assert sys.argv[2] == '_probe'
if sys.argv[3:] == ['--list']:
    for name, rust in settings['listed'].items():
        stated = settings['patterns'].get(name, {{}}).get('listed', {{}})
        print(json.dumps({{'name': name, 'rust': rust, **stated}}))
    for name in settings['twice']:
        print(json.dumps({{'name': name, 'rust': settings['listed'][name]}}))
    sys.exit(0)
functions = parity_probe._functions(pathlib.Path(settings['names']))
if (settings['zones'] == 'pathless') and ('PYTHONTZPATH' not in os.environ):
    zoneinfo.reset_tzpath(to=[])
if settings['tmpdir']:
    pathlib.Path(settings['tmpdir']).write_text(os.environ.get('TMPDIR', ''))
held = {{
    'WHITESPACE': lambda char: () if char.isspace() else None,
    'DECIMAL_VALUE': lambda char: (
        None if unicodedata.decimal(char, None) is None else (int(char),)
    ),
}}
for line in sys.stdin.buffer:
    request = json.loads(line)
    if settings['log']:
        with open(settings['log'], 'ab') as log:
            log.write(line)
    edit = settings['edits'].get(json.dumps(request, sort_keys=True))
    if edit == 'die':
        sys.stdout.flush()
        print('the engine met a bug', file=sys.stderr, flush=True)
        os._exit(101)
    if edit == 'hang':
        import time
        time.sleep(60)
    zone = request['args'].get('zone') if request['name'] == 'strftime' else None
    if edit is not None:
        answer = edit
    elif (settings['zones'] in ('footless', 'refused')) and isinstance(zone, str) and zone.startswith('Drawn/'):
        answer = parity_probe._answer(functions, request)
        folder = os.environ['PYTHONTZPATH'].split(os.pathsep)[0]
        data = pathlib.Path(folder, zone).read_bytes()
        if settings['zones'] == 'refused':
            answer = {{'refused': f'the file {{zone!r}} is no zone the engine reads'}}
        elif 'returned' in answer:
            if (data[4:5] != b'\\x00') and data.endswith(b'\\n'):
                data = data[: data.rindex(b'\\n', 0, len(data) - 1)] + b'\\n\\n'
            try:
                tz = zoneinfo.ZoneInfo.from_file(io.BytesIO(data))
                moment = datetime.datetime.fromtimestamp(request['args']['instant'], tz)
                answer = {{'returned': moment.strftime(request['args']['format'])}}
            except Exception:
                pass
    elif (settings['zones'] == 'early') and isinstance(zone, str) and not zone.startswith('Drawn/') and (request['args']['instant'] < 2 ** 31):
        answer = parity_probe._answer(functions, request)
        found = [pathlib.Path(folder, zone) for folder in zoneinfo.TZPATH]
        found = [path for path in found if path.is_file()]
        if found and (answer.get('returned') is not None):
            data = found[0].read_bytes()
            if (data[4:5] != b'\\x00') and data.endswith(b'\\n'):
                data = data[: data.rindex(b'\\n', 0, len(data) - 1)] + b'\\n\\n'
            try:
                tz = zoneinfo.ZoneInfo.from_file(io.BytesIO(data))
                moment = datetime.datetime.fromtimestamp(request['args']['instant'], tz)
                answer = {{'returned': moment.strftime(request['args']['format'])}}
            except Exception:
                pass
    elif request['name'] in held:
        left = settings['tables'][request['name']]
        entries = []
        for point in range(request['args']['first'], request['args']['last'] + 1):
            value = held[request['name']](chr(point))
            if (value is None) or (point in left) or (0xD800 <= point < 0xE000):
                continue
            if value:
                entries.append([point, list(value)])
            elif entries and (entries[-1][1] == point - 1):
                entries[-1][1] = point
            else:
                entries.append([point, point])
        answer = {{'returned': entries}}
    elif request['name'] in settings['patterns']:
        mine = settings['patterns'][request['name']]
        text = mine['runs']
        if mine['builds']:
            key = request['args']['key'] if mine['key'] is None else mine['key']
            key_line = functions['_key_pattern'](key)
            text = mine['builds'].replace('KEY_LINE', key_line)
            if mine['rewrites']:
                text = text.replace(*mine['rewrites'])
        found = parity_probe.pattern_spans(
            text, mine['flags'], request['args']['text'], mine['answers']
        )
        answer = {{'returned': dict(zip(mine['answers'], found))}}
        if mine['builds']:
            stated = text if mine['states'] is None else mine['states']
            answer['returned']['pattern'] = stated
    else:
        answer = parity_probe._answer(functions, request)
    print(json.dumps(answer, sort_keys=True), flush=True)
tzpath = os.environ.get('PYTHONTZPATH')
source = ''
if tzpath is None:
    source = 'unset'
elif tzpath.endswith(os.path.join('tzdata', 'zoneinfo')):
    source = 'tzdata'
sys.exit(settings['exit'] if settings['failing'] in ('', source) else 0)
"""
# what v1 builds for a key after the pattern of the key's line, for the
# stand-in's template test: the extent of a field with a value, and the body
# of a block scalar
_VALUED = 'KEY_LINE.*\\n(?:[ \\t]+.*\\n|[ \\t]*\\n|#.*\\n)*'
_BLOCK = (
    'KEY_LINE[^\\S\\n]*(?:[&!]\\S*[ \\t]+)*([|>])([-+0-9]*)[^\\S\\n]*(.*)\\n'
    '((?:[ \\t]+.*\\n|[ \\t]*\\n)*)'
)
# the calls of two format tests, as the recorder leaves them: one names
# every argument by position, and one leaves three parameters to their
# defaults
_FORMATS = (
    {
        'function': 'quote',
        'args': ['%percent'],
        'kwargs': {'~': 'map', 'items': []},
        'outcome': {'returned': "'%percent'"},
        'count': 1,
        'tests': ['tests/test_core/test_format.py::test_quote'],
    },
    {
        'function': 'repair_frontmatter',
        'args': ['---\nname: a\n---'],
        'kwargs': {'~': 'map', 'items': [['name', 'a'], ['now', '2026-01-02']]},
        'outcome': {'returned': ''},
        'count': 1,
        'tests': ['tests/test_core/test_format.py::test_repair'],
    },
)
# what the parameters of those two functions take, and of the two names that
# check the repair
_FLAG = inputs.Kind(name='flag', draw=lambda generator, known: generator.random() < 0.5)
_REPAIR_ROW = {
    'frontmatter': inputs.TEXT,
    'name': inputs.LINE,
    'now': inputs.LINE,
    'title': _FLAG,
    'category': _FLAG,
    'order': _FLAG,
}
_ROWS = {
    'quote': {'value': inputs.LINE},
    'repair_frontmatter': _REPAIR_ROW,
    'repair_frontmatter_checked': _REPAIR_ROW,
    'repaired': _REPAIR_ROW,
}
# the names of the repair: its own, and the two that check it
_REPAIRS = ('repair_frontmatter', 'repair_frontmatter_checked', 'repaired')
# the request each of those calls makes, with every parameter by name
_QUOTE = {'name': 'quote', 'args': {'value': '%percent'}}
_REPAIR = {
    'name': 'repair_frontmatter',
    'args': {
        'frontmatter': '---\nname: a\n---',
        'name': 'a',
        'now': '2026-01-02',
        'title': False,
        'category': False,
        'order': False,
    },
}
# the processes the command records v1's format tests in: one, so the suite
# stays within its share of the processors when every worker records at once
_JOBS = 1


def _engine(
    tmp_path: pathlib.Path,
    reference: side.Side,
    named: formatmap.Map,
    *,
    listed: Sequence[str] = ('quote', *_REPAIRS),
    twice: Sequence[str] = (),
    edits: Sequence[tuple[Mapping[str, Any], Any]] = (),
    tables: Optional[Mapping[str, Sequence[int]]] = None,
    patterns: Optional[Mapping[str, Mapping[str, Any]]] = None,
    identity: Optional[Mapping[str, str]] = None,
    log: Optional[pathlib.Path] = None,
    tmpdir: Optional[pathlib.Path] = None,
    zones: str = '',
    code: int = 0,
    failing: str = '',
) -> side.Side:
    """Return a stand-in engine that answers for the functions ``listed``.

    Args:
        tmp_path: Folder for the stand-in's script and settings.
        reference: The v1 side, whose interpreter the stand-in runs under.
        named: The format map, which gives each function its Rust path.
        listed: The functions the stand-in lists, by probe name. A name
            that checks a writer is listed at the writer's path, and any
            other name the map does not hold at a path of its own.
        twice: The functions the stand-in lists a second time.
        edits: Pairs of a request and the answer the stand-in gives it.
        tables: The character tables the stand-in answers for, each with
            the code points it leaves out.
        patterns: The patterns the stand-in answers for besides, by probe
            name, each with what it does otherwise than a faithful engine:
            the ``pattern``, the ``flags`` and the ``operations`` it lists,
            the text it ``runs`` in the place of its row's, the text it
            ``builds`` for a key, with ``KEY_LINE`` where v1's pattern of
            the key's line goes, the ``key`` it builds that line for in
            the place of the request's, the pair of a piece of the built
            text and another it ``rewrites`` the piece as, what it
            ``states`` as the text it built in the place of the text it
            runs, and the operations it ``answers``.
        identity: The identity record the side owes and never writes.
        log: File the stand-in writes every request it reads to.
        tmpdir: File the stand-in writes the ``TMPDIR`` it answers under to.
        zones: How the stand-in reads a zone file otherwise than v1:
            ``footless``, a drawn one v1 reads with the rule of its footer
            cut, as a reader of zone files with a seeded bug would; ``refused``, a
            drawn one not at all; ``pathless``, any where ``PYTHONTZPATH``
            is not set, on a search path that holds none, as an engine whose
            own search path is wrong would; ``early``, one of a key of the
            IANA database with the rule of its footer cut before 2038, as a
            reader that takes every file to list its transitions to 2037
            would; empty for as v1 reads it.
        code: The exit code of a run that answered every request.
        failing: The pass whose runs alone end in ``code``: ``unset``, the
            one where ``PYTHONTZPATH`` is not set, or ``tzdata``, the one on
            the zone files of the ``tzdata`` package; empty for every run.

    """
    homes = {
        home.probe: home.rust[0] for home in named.functions.values() if home.probe
    }
    homes.update({f'{name}_checked': rust for name, rust in list(homes.items())})
    homes['repaired'] = homes['repair_frontmatter']
    # a pattern a user writes, and the one an exclude pattern translates to,
    # are answered as functions, at their rows' homes
    for name in ('regex_verdict', 'exclusion_verdict'):
        homes[name] = probe.patterns(named)[name].home.rust[0]
    names = tmp_path / 'standin-names.json'
    names.write_text(json.dumps(probe.counterparts(named)), encoding='utf-8')
    # a faithful engine lists a pattern as its row states it, and runs that text
    answered = {}
    for name, mine in (patterns or {}).items():
        stated = probe.patterns(named)[name]
        homes[name] = mine.get('rust', stated.home.rust[0])
        text = None if stated.built else stated.pattern.text
        stating = {
            'pattern': mine.get('pattern', text),
            'flags': mine.get('flags', stated.flags),
            'operations': mine.get('operations', list(stated.home.operations)),
        }
        answered[name] = {
            'listed': {
                key: value for key, value in stating.items() if value is not None
            },
            'runs': mine.get('runs', text),
            'builds': mine.get('builds', ''),
            'key': mine.get('key'),
            'rewrites': mine.get('rewrites'),
            'states': mine.get('states'),
            'flags': stated.flags,
            'answers': mine.get('answers', stating['operations']),
        }
    listed = [*listed, *answered]
    settings = {
        'names': f'{names}',
        'listed': {name: homes.get(name, f'wiki_pytext::{name}') for name in listed},
        'patterns': answered,
        'twice': list(twice),
        'edits': {
            json.dumps(request, sort_keys=True): answer for request, answer in edits
        },
        'tables': tables or {},
        'log': f'{log}' if log else '',
        'tmpdir': f'{tmpdir}' if tmpdir else '',
        'zones': zones,
        'exit': code,
        'failing': failing,
    }
    path = tmp_path / 'standin.json'
    path.write_text(json.dumps(settings), encoding='utf-8')
    script = tmp_path / 'standin.py'
    script.write_text(_STANDIN.format(plugins=f'{suite._PLUGINS}'), encoding='utf-8')
    return side.Side(
        name='standin',
        argv=(reference.argv[0], f'{script}', f'{path}'),
        identity=identity or {},
    )


def _turns(
    name: str, values: Sequence[Any], *, judged: str = '', worded: str = ''
) -> inputs.Kind:
    """Return a kind that gives ``values`` in turn, whatever the seed."""
    turn = itertools.cycle(values)
    return inputs.Kind(
        name=name,
        draw=lambda generator, known: next(turn),
        judged=judged,
        worded=worded,
    )


def _nested(depth: int) -> str:
    """Return a pattern of one literal inside ``depth`` nested groups."""
    return '(' * depth + 'a' + ')' * depth


def _python(reference: side.Side) -> pathlib.Path:
    """Return the interpreter of a v1 side, which its command line opens with."""
    return pathlib.Path(reference.argv[0])


@pytest.fixture
def _bound_recording(monkeypatch: pytest.MonkeyPatch) -> None:
    """Bound the processes the command records v1's format tests in.

    The command leaves their count to v1's pytest settings, a process per
    processor, under every worker of this suite at once; with the bound, the
    suite's count of workers sets its use of the processors. The recording
    does not turn on the count.
    """
    monkeypatch.setattr(record, 'run', functools.partial(record.run, jobs=_JOBS))


@pytest.fixture(scope='module')
def named() -> formatmap.Map:
    """Return the committed format map."""
    return formatmap.load()


@pytest.fixture
def unrouted(tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch) -> None:
    """Make the routing table empty, so a run sends no test to the probe.

    A stand-in answers for a few functions; a function the committed table
    sends tests to would be a finding of every run of the command.
    """
    table = tmp_path / 'routing.toml'
    table.write_text('', encoding='utf-8')
    monkeypatch.setattr(routing, 'PATH', table)


@_needs_git
def test_v1_answers_its_recorded_and_drawn_cases_alike_under_two_seeds(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """With no second engine, v1 is held to itself under two hash seeds.

    Every recorded call is bound by v1's own signature, so its case names
    the parameters the test left to their defaults, and the functions that
    have a row of parameters are also put to drawn cases. v1 answers each
    case alike under both seeds, so the run shows nothing.
    """
    result = probe.run(
        reference=engine,
        engine=None,
        python=_python(engine),
        named=named,
        formats=_FORMATS,
        cases=50,
        only=['quote', 'repair_frontmatter', 'format_link', 'nfc', 'yaml_events'],
        work=tmp_path / 'work',
    )
    assert (result.findings, result.differences) == ((), ())
    counts = {
        name: tally['cases'] for name, tally in result.report['functions'].items()
    }
    assert counts['quote'][probe.SUITE] == 1
    assert counts['repair_frontmatter'] == {
        **dict.fromkeys(probe.SOURCES, 0),
        'suite': 1,
        'generated': 50,
    }
    assert counts['format_link'][probe.GENERATED] == 50
    assert counts['nfc'][probe.GENERATED] == 50
    assert counts['yaml_events'][probe.GENERATED] == 50
    assert result.report['functions']['quote']['python'] == 'wiki.core.format.quote'


@_needs_git
def test_faithful_engine_shows_no_difference(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """An engine that answers as v1 does shows no difference and no finding.

    The functions of the format map that it does not answer for wait, and
    so do the tests the routing table sends to a probe function it does not
    name yet.
    """
    second = _engine(tmp_path, engine, named, listed=['quote', 'format_link', 'nfc'])
    route = Route(
        tests=('t::waits',),
        to='probe',
        target='',
        crate='wiki_core',
        cite='',
        reason='r',
    )
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        formats=_FORMATS,
        routes={'t::waits': route},
        parameters={**inputs.PARAMETERS, **_ROWS},
        cases=50,
        work=tmp_path / 'work',
    )
    assert (result.findings, result.differences) == ((), ())
    functions = result.report['functions']
    assert list(functions) == ['quote', 'format_link', 'nfc']
    assert functions['quote']['cases'] == {
        **dict.fromkeys(probe.SOURCES, 0),
        'suite': 1,
        'generated': 50,
    }
    assert functions['format_link']['rust'] == 'wiki_format::index::format_link'
    waiting = result.report['waiting']
    assert 'repair_frontmatter' in waiting['functions']
    assert 'quote' not in waiting['functions']
    assert waiting['patterns']
    assert waiting['routed'] == ['t::waits']


@_needs_git
def test_engine_that_answers_otherwise_shows_that_case(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A case an engine answers otherwise is a difference that holds the case.

    The engine returns another value for one recorded call and raises on
    another: each shows with its arguments, what v1 answered and what the
    engine did.
    """
    raised = {'raised': 'ValueError', 'text': 'no block'}
    edits = [(_QUOTE, {'returned': '"%percent"'}), (_REPAIR, raised)]
    second = _engine(tmp_path, engine, named, edits=edits)
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        formats=_FORMATS,
        parameters=_ROWS,
        work=tmp_path / 'work',
    )
    assert result.findings == ()
    shown = {item.case.name: item for item in result.differences}
    assert shown['quote'].case.args == _QUOTE['args']
    assert shown['quote'].case.origin == 'tests/test_core/test_format.py::test_quote'
    assert shown['quote'].expected == {'returned': "'%percent'"}
    assert shown['quote'].got == {'returned': '"%percent"'}
    assert shown['repair_frontmatter'].case.args == _REPAIR['args']
    assert shown['repair_frontmatter'].got == raised
    assert result.report['functions']['quote']['differences'] == 1


@_needs_git
def test_answers_are_held_by_their_json_spelling(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """An answer is held to v1's by its JSON spelling, not as Python compares.

    Python calls ``True`` and ``1`` equal, and ``2`` and ``2.0``. The
    engine answers a number where v1 answers a boolean, and a float where
    v1 answers an integer: each is a difference.
    """
    block = '---\nname: a\n---'
    calls = [
        {
            **_FORMATS[0],
            'function': 'repair_breaks_frontmatter',
            'args': [block, block],
            'tests': ['t::breaks'],
        },
        {
            **_FORMATS[0],
            'function': 'body_words',
            'args': ['one two'],
            'tests': ['t::words'],
        },
    ]
    breaks = {
        'name': 'repair_breaks_frontmatter',
        'args': {'before': block, 'after': block},
    }
    words = {'name': 'body_words', 'args': {'text': 'one two'}}
    parameters = {
        'repair_breaks_frontmatter': {'before': inputs.TEXT, 'after': inputs.TEXT},
        'body_words': {'text': inputs.TEXT},
    }
    second = _engine(
        tmp_path,
        engine,
        named,
        listed=list(parameters),
        edits=[(breaks, {'returned': 1}), (words, {'returned': 2.0})],
    )
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        formats=calls,
        parameters=parameters,
        work=tmp_path / 'work',
    )
    assert result.findings == ()
    shown = {
        item.case.name: (json.dumps(item.expected), json.dumps(item.got))
        for item in result.differences
    }
    assert shown == {
        'repair_breaks_frontmatter': ('{"returned": true}', '{"returned": 1}'),
        'body_words': ('{"returned": 2}', '{"returned": 2.0}'),
    }


@_needs_git
def test_engine_that_dies_shows_the_case_and_answers_the_rest(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A probe that ends on a request shows that case, and the rest is asked.

    The engine dies on the second of three calls of one function. That case
    is a difference with the exit code and what the engine last wrote to
    stderr, and the first and the third are answered and equal v1's.
    """
    calls = [
        {**_FORMATS[0], 'args': [value], 'tests': [f't::{value}']}
        for value in ('one', 'two', 'three')
    ]
    dying = {'name': 'quote', 'args': {'value': 'two'}}
    second = _engine(tmp_path, engine, named, listed=['quote'], edits=[(dying, 'die')])
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        formats=calls,
        parameters=_ROWS,
        work=tmp_path / 'work',
    )
    (item,) = result.differences
    assert item.case.args == {'value': 'two'}
    assert item.got == {'died': 101, 'stderr': 'the engine met a bug\n'}
    assert result.report['functions']['quote']['cases'][probe.SUITE] == 3
    assert result.report['functions']['quote']['differences'] == 1


@_needs_git
def test_engine_that_dies_often_is_not_asked_the_rest(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A probe that dies again and again is not started for every case left.

    Two deaths end the asking here. The engine dies on the second and the
    third of five calls of one function: both show, and the two calls after
    them are counted as not asked, which is a finding. No run of the probe
    leaves its requests behind.
    """
    monkeypatch.setattr(probe, '_DEATHS', 2)
    calls = [
        {**_FORMATS[0], 'args': [value], 'tests': [f't::{value}']}
        for value in ('one', 'two', 'three', 'four', 'five')
    ]
    edits = [
        ({'name': 'quote', 'args': {'value': value}}, 'die')
        for value in ('two', 'three')
    ]
    second = _engine(tmp_path, engine, named, listed=['quote'], edits=edits)
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        formats=calls,
        parameters=_ROWS,
        work=tmp_path / 'work',
    )
    assert [item.case.args for item in result.differences] == [
        {'value': 'two'},
        {'value': 'three'},
    ]
    tally = result.report['functions']['quote']
    assert (tally['cases'][probe.SUITE], tally['unasked']) == (3, 2)
    detail = '2 cases, after the probe died 2 times'
    assert result.findings == (probe.Finding('unasked', 'quote', detail),)
    left = [path.name for path in (tmp_path / 'work' / 'standin').iterdir()]
    assert left == ['home']


@_needs_git
def test_probe_that_hangs_stops_the_run_and_keeps_its_requests(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A probe that runs past the limit stops the run and keeps what it was asked.

    The engine hangs on the second of three calls. The run fails with an
    error that names the side and the request it hung on, which is kept in
    a file of its own beside the file of every request, so the case can be
    put to both sides again with ``--requests``.
    """
    monkeypatch.setattr(probe, '_TIMEOUT', 2)
    calls = [
        {**_FORMATS[0], 'args': [value], 'tests': [f't::{value}']}
        for value in ('one', 'two', 'three')
    ]
    hanging = {'name': 'quote', 'args': {'value': 'two'}}
    second = _engine(
        tmp_path, engine, named, listed=['quote'], edits=[(hanging, 'hang')]
    )
    with pytest.raises(
        RuntimeError, match=r"'standin': the probe ran past 2 s on request 2 of 3, "
    ) as raised:
        probe.run(
            reference=engine,
            engine=second,
            python=_python(engine),
            named=named,
            formats=calls,
            parameters=_ROWS,
            work=tmp_path / 'work',
        )
    error = f'{raised.value}'
    assert json.dumps(hanging) in error
    hung, _, every = error.rpartition(' is kept in ')[2].partition(
        ' and all of them in '
    )
    kept = [
        [
            json.loads(line)
            for line in pathlib.Path(path).read_text(encoding='utf-8').splitlines()
        ]
        for path in (hung, every)
    ]
    assert kept[0] == [hanging]
    assert hanging in kept[1]


@_needs_git
@pytest.mark.parametrize(
    argnames=('judged', 'outside', 'inside'),
    argvalues=[
        ('regex', '(?a)x', 'x+'),
        (
            'settings',
            list(b'{"naming": {"pattern": "(?a)x"}}'),
            list(b'{"naming": {"pattern": "x+"}}'),
        ),
    ],
    ids=['pattern', 'settings file'],
)
def test_refusal_is_excused_only_outside_the_supported_set(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
    judged: str,
    outside: Any,
    inside: Any,
) -> None:
    """A refusal is a difference unless the judge calls the input outside the set.

    The engine refuses two values of a parameter that takes a pattern, or
    the bytes of a settings file whose naming pattern the judge reads. v1's
    own parser calls one outside the supported set, for a flag no engine
    takes, so that refusal is excused and counted. The other pattern is
    inside the set: the engine has to run it, and the refusal shows.
    """
    calls = [
        {**_FORMATS[0], 'args': [value], 'tests': [f't::{number}']}
        for number, value in enumerate((outside, inside))
    ]
    edits = [
        ({'name': 'quote', 'args': {'value': value}}, {'refused': 'not supported'})
        for value in (outside, inside)
    ]
    second = _engine(tmp_path, engine, named, listed=['quote'], edits=edits)
    pattern = inputs.Kind(name='pattern', draw=inputs.line, judged=judged)
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        formats=calls,
        parameters={'quote': {'value': pattern}},
        work=tmp_path / 'work',
    )
    (item,) = result.differences
    assert item.case.args == {'value': inside}
    assert item.got == {'refused': 'not supported'}
    assert result.report['functions']['quote']['excused'] == 1
    assert result.findings == ()


@_needs_git
@pytest.mark.parametrize(
    argnames=('zones', 'shown'),
    argvalues=[
        ('', ''),
        ('footless', probe.GENERATED),
        ('pathless', probe.UNSET),
        ('early', probe.TZDATA),
    ],
)
def test_zone_files_show_an_engine_that_reads_them_otherwise(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
    zones: str,
    shown: str,
) -> None:
    """An engine that reads a zone file otherwise than v1 shows on the cases that meet it.

    The doctored checks of the zone files: both sides read each drawn file
    from one folder, so an engine that reads them as v1 does, and refuses
    the ones v1 refuses for v1's reason, shows nothing;
    one that misses the rule after the last transition shows the drawn
    cases of the files whose rule it misses; one whose own search path
    holds no zone shows the cases asked again where ``PYTHONTZPATH`` is not
    set, and no other; and one that misses the rule of a zone of the IANA
    database before 2038 shows the cases asked on the slim files of the
    ``tzdata`` package, since the host's files list each transition to
    2037. Each case that names a drawn file is counted under the classes
    of the file, with whether v1 refuses it.
    """
    second = _engine(tmp_path, engine, named, listed=['strftime'], zones=zones)
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        cases=300,
        work=tmp_path / 'work',
    )
    assert result.findings == ()
    tally = result.report['functions']['strftime']
    files = tally['zone_files'].values()
    refused = sum(counts['refused'] for counts in files)
    assert refused > 0
    assert refused < sum(counts['cases'] for counts in files)
    assert tally['zone_files'][tzif.CLEAN]['refused'] == 0
    assert tally['cases'][probe.UNSET]
    assert tally['cases'][probe.TZDATA] == len(inputs.zone_keys())
    assert {item.case.source for item in result.differences} == ({shown} - {''})
    for item in result.differences:
        if shown == probe.GENERATED:
            assert tzif.read(item.case.args['zone']) is not None
        else:
            assert tzif.read(item.case.args['zone']) is None


@_needs_git
def test_refusal_of_a_drawn_zone_file_is_a_difference(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """An engine that refuses a drawn zone file in words of its own differs on every case that names one.

    The engine refuses every drawn file as an input it does not run. v1
    reads such a file or refuses it with a reason, which an engine answers
    as v1's error with that reason, and the judge finds the file on the
    search path: so no refusal is excused, whatever the classes of the
    file, a file v1 refuses among them.
    """
    second = _engine(tmp_path, engine, named, listed=['strftime'], zones='refused')
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        cases=300,
        work=tmp_path / 'work',
    )
    assert result.findings == ()
    tally = result.report['functions']['strftime']
    files = tally['zone_files'].values()
    assert sum(counts['refused'] for counts in files) > 0
    assert tally['differences'] == sum(counts['cases'] for counts in files)
    assert tally['excused'] == 0
    for item in result.differences:
        assert tzif.read(item.case.args['zone']) is not None
        assert 'refused' in item.got


@_needs_git
def test_error_of_re_is_held_without_its_words(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A pattern ``re`` rejects is one an engine rejects too, in words of its own.

    ``re`` raises an error of its own on the first four patterns. The
    engine raises on two of them, once in other words and once under
    another type: both agree with the reference side and are counted. It
    refuses the third, which the judge calls inside the set since ``re``
    rejects it and its groups nest no deeper than a second engine's parser
    reads, and returns a value for the fourth: both show. ``re`` runs the
    fifth, so an engine that raises on it shows too. The engine refuses the
    next pattern twice: under the flag ``i`` the judge calls it outside the
    set, for a backreference compared without case, and under no flag it
    shows. It refuses two patterns ``re`` rejects after their groups: the
    judge calls the one nested 101 deep outside the set, past what that
    parser reads, and the one nested 100 deep shows. ``regex_verdict`` of a
    pattern nested past Python's own stack raises ``RecursionError``, and an
    engine's refusal of it is judged as any refusal is, by depth.
    """
    words = {'raised': 'PatternError', 'text': 'words of its own'}
    drawn = [
        ('(', '', words),
        ('a{4294967295}', '', words),
        (')', '', {'refused': 'not supported'}),
        ('[z-a]', '', {'returned': None}),
        ('x+', '', words),
        ('(a)\\1', 'i', {'refused': 'not supported'}),
        ('(a)\\1', '', {'refused': 'not supported'}),
        (_nested(101) + '(', '', {'refused': 'not supported'}),
        (_nested(100) + '(', '', {'refused': 'not supported'}),
    ]
    edits = [
        (
            {
                'name': 're_search',
                'args': {'pattern': pattern, 'flags': flags, 'text': 'x'},
            },
            answer,
        )
        for pattern, flags, answer in drawn
    ]
    second = _engine(tmp_path, engine, named, listed=['re_search'], edits=edits)
    row = {
        'pattern': _turns('pattern', [case[0] for case in drawn], judged='regex'),
        'flags': _turns('flags', [case[1] for case in drawn], judged='flags'),
        'text': _turns('text', ['x']),
    }
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        parameters={'re_search': row},
        cases=len(drawn),
        work=tmp_path / 'work',
    )
    shown = [
        (item.case.args['pattern'], item.case.args['flags'])
        for item in result.differences
    ]
    assert shown == [
        (')', ''),
        ('[z-a]', ''),
        ('x+', ''),
        ('(a)\\1', ''),
        (_nested(100) + '(', ''),
    ]
    assert result.differences[0].expected['raised'] == 'PatternError'
    assert result.report['functions']['re_search']['excused'] == 4
    assert result.findings == ()
    deep = {'pattern': _nested(3_000), 'flags': '', 'texts': ['a']}
    edits = [({'name': 'regex_verdict', 'args': deep}, {'refused': 'not supported'})]
    second = _engine(tmp_path, engine, named, listed=['regex_verdict'], edits=edits)
    row = {
        'pattern': _turns('pattern', [deep['pattern']], judged='regex'),
        'flags': _turns('flags', [''], judged='flags'),
        'texts': _turns('texts', [deep['texts']]),
    }
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        parameters={'regex_verdict': row},
        cases=1,
        work=tmp_path / 'verdict',
    )
    assert result.differences == ()
    assert result.report['functions']['regex_verdict']['excused'] == 1
    assert result.findings == ()


@_needs_git
def test_syntax_error_of_json_is_held_without_its_words(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A syntax error of JSON is one an engine raises too, in words of its own.

    v1's strict reader raises ``json.loads``'s own syntax error on the first
    two texts and refuses the constant of the last two in its own words. The
    engine raises a syntax error of other words on the first, which agrees
    and is counted, and refuses the second in v1's words for a constant,
    which shows. On the third it raises a syntax error where v1 refuses, and
    on the fourth it refuses in other words: v1's words are compared whole,
    so both show.
    """
    drawn = [
        ('[1,', {'raised': 'JSONDecodeError', 'text': 'words of its own'}),
        ('[2,', {'raised': 'ValueError', 'text': 'NaN is not a JSON number'}),
        ('[NaN]', {'raised': 'JSONDecodeError', 'text': 'words of its own'}),
        ('[Infinity]', {'raised': 'ValueError', 'text': 'words of its own'}),
    ]
    edits = [
        ({'name': 'strict_loads', 'args': {'text': text}}, answer)
        for text, answer in drawn
    ]
    second = _engine(tmp_path, engine, named, listed=['strict_loads'], edits=edits)
    row = {'text': _turns('text', [text for text, _ in drawn], worded='json')}
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        parameters={'strict_loads': row},
        cases=len(drawn),
        work=tmp_path / 'work',
    )
    shown = [item.case.args['text'] for item in result.differences]
    assert shown == ['[2,', '[NaN]', '[Infinity]']
    assert result.differences[0].expected['raised'] == 'JSONDecodeError'
    assert result.report['functions']['strict_loads']['excused'] == 1
    assert result.findings == ()


@_needs_git
def test_request_an_engine_does_not_take_is_a_finding(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """An engine that does not take a request of v1's is a finding, not a difference.

    The engine reads other parameters than v1's function has, so it answers
    the request as one it does not take: the function is not wired to v1's
    signature, and no outcome was compared.
    """
    edits = [(_QUOTE, {'invalid': 'the request gives no argument for `text`'})]
    second = _engine(tmp_path, engine, named, listed=['quote'], edits=edits)
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        formats=_FORMATS,
        parameters=_ROWS,
        work=tmp_path / 'work',
    )
    detail = 'standin: the request gives no argument for `text`'
    assert result.findings == (probe.Finding('invalid', 'quote', detail),)
    assert result.differences == ()


@_needs_git
def test_recorded_call_that_cannot_be_asked_is_a_finding(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A recorded call that makes no request is a finding, and no case.

    One call gives more arguments than v1's signature takes. One has an
    argument with no JSON form, and one a returned value with none. None is
    a finding where the routing table names every test that made it.
    """
    calls = [
        {**_FORMATS[0], 'args': ['a', 'b'], 'tests': ['t::two']},
        {
            'function': 'quote',
            'unformed': 'No JSON form for a PosixPath.',
            'outcome': {'returned': ''},
            'count': 1,
            'tests': ['t::path'],
        },
        {
            **_FORMATS[0],
            'outcome': {'unformed': 'No JSON form for a Match.'},
            'tests': ['t::match'],
        },
    ]
    arguments = {
        'python': _python(engine),
        'named': named,
        'formats': calls,
        'only': ['quote'],
    }
    result = probe.run(engine, None, **arguments, work=tmp_path / 'work')
    assert result.findings == (
        probe.Finding(
            'unbound', 'quote', 't::two: TypeError: too many positional arguments'
        ),
        probe.Finding('unformed', 'quote', 'No JSON form for a Match.'),
        probe.Finding('unformed', 'quote', 'No JSON form for a PosixPath.'),
    )
    assert result.report['functions']['quote']['cases'][probe.SUITE] == 0
    routed = probe.run(
        reference=engine,
        engine=None,
        **arguments,
        routed=['t::two', 't::path', 't::match'],
        work=tmp_path / 'routed',
    )
    assert routed.findings == ()


@_needs_git
def test_text_an_engine_cannot_hold_is_not_asked(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A call whose argument holds half a surrogate pair is not put to an engine.

    Python holds such a text and an engine whose text is UTF-8 does not. The
    call is counted, and it is a finding unless the routing table names
    every test that made it. v1 alone is asked it like any other call.
    """
    lone = chr(0xD800)
    calls = [{**_FORMATS[0], 'args': [f'a{lone}'], 'tests': ['t::lone']}]
    second = _engine(tmp_path, engine, named, listed=['quote'])
    arguments = {
        'python': _python(engine),
        'named': named,
        'formats': calls,
        'parameters': _ROWS,
    }
    result = probe.run(engine, second, **arguments, work=tmp_path / 'engine')
    assert result.findings == (probe.Finding('unheld', 'quote', 't::lone'),)
    assert result.report['functions']['quote']['unheld'] == 1
    routed = probe.run(
        reference=engine,
        engine=second,
        **arguments,
        routed=['t::lone'],
        work=tmp_path / 'routed',
    )
    assert routed.findings == ()
    alone = probe.run(engine, None, **arguments, only=['quote'], work=tmp_path / 'v1')
    assert (alone.findings, alone.differences) == ((), ())
    assert alone.report['functions']['quote']['unheld'] == 0


@_needs_git
def test_engine_without_its_identity_record_is_a_finding(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A run of an engine's probe that leaves no identity record is a finding."""
    owed = {'engine': 'rust', 'version': '2.0.0', 'build': 'abc'}
    second = _engine(tmp_path, engine, named, listed=['quote'], identity=owed)
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        formats=_FORMATS,
        parameters=_ROWS,
        work=tmp_path / 'work',
    )
    detail = f'a run left no record of {owed}'
    assert result.findings == (probe.Finding('identity', 'standin', detail),)


@_needs_git
def test_probe_that_lists_a_name_twice_or_ends_in_failure_is_a_finding(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A name listed twice is a finding, and so is a failure after the last answer.

    The engine lists one function twice, answers its one request as v1 does
    and then exits 1: no answer differs, and the run still is not the
    expected one.
    """
    second = _engine(tmp_path, engine, named, listed=['quote'], twice=['quote'], code=1)
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        formats=_FORMATS,
        parameters=_ROWS,
        work=tmp_path / 'work',
    )
    assert result.differences == ()
    assert result.findings == (
        probe.Finding('exit', 'quote', 'exit 1: '),
        probe.Finding('listing', 'quote', 'listed twice'),
    )


@_needs_git
@pytest.mark.parametrize(argnames='failing', argvalues=[probe.UNSET, probe.TZDATA])
def test_probe_that_fails_on_a_pass_of_its_own_is_a_finding(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
    failing: str,
) -> None:
    """A failure after the last answer is a finding on each pass of the zones.

    The engine answers every case of ``strftime`` as v1 does, and exits 1
    on one pass alone: the one asked again where ``PYTHONTZPATH`` is not
    set, or the one on the zone files of the ``tzdata`` package. No answer
    differs, and the run still is not the expected one.
    """
    second = _engine(
        tmp_path=tmp_path,
        reference=engine,
        named=named,
        listed=['strftime'],
        code=1,
        failing=failing,
    )
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        cases=30,
        work=tmp_path / 'work',
    )
    assert result.differences == ()
    assert result.findings == (probe.Finding('exit', 'strftime', 'exit 1: '),)


@_needs_git
def test_stated_parameters_are_held_to_v1(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A function an engine answers for needs a row of v1's own parameters.

    A row that names other parameters than v1's signature draws no case,
    and neither does a function with no row: each is a finding, so no
    ported function goes without drawn cases.
    """
    second = _engine(tmp_path, engine, named)
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        parameters={'quote': {'text': inputs.LINE}},
        cases=10,
        work=tmp_path / 'work',
    )
    assert result.findings == (
        probe.Finding('parameters', 'quote', "['text'] stated, ['value'] in v1"),
        *(
            probe.Finding('ungenerated', name, 'no row states its parameters')
            for name in sorted(_REPAIRS)
        ),
    )
    cases = [tally['cases'] for tally in result.report['functions'].values()]
    assert cases == [dict.fromkeys(probe.SOURCES, 0)] * 4


def test_method_is_held_to_its_row_by_its_type(named: formatmap.Map) -> None:
    """A method is held to its row by the path of its type, whichever module holds its ``impl``.

    An engine lists a method whose ``impl`` stands outside the module of
    its type under that module, and the format map names it by its type
    alone. A method of another type is not where its row sends it.
    """
    known = {'frontmatter_issues': {}, 'is_nonmapping_frontmatter': {}}
    read = 'wiki_format::frontmatter::read::<impl wiki_format::frontmatter::'
    listed = {
        'frontmatter_issues': {
            'name': 'frontmatter_issues',
            'rust': f'{read}Frontmatter>::issues',
        },
        'is_nonmapping_frontmatter': {
            'name': 'is_nonmapping_frontmatter',
            'rust': f'{read}Block>::is_nonmapping',
        },
    }
    findings, _ = probe.hold(listed, known, named, routes={})
    row = 'wiki_format::frontmatter::Frontmatter::is_nonmapping'
    detail = f"at {read}Block>::is_nonmapping, and the format map names ['{row}']"
    assert findings == [probe.Finding('home', 'is_nonmapping_frontmatter', detail)]


def test_pattern_a_user_writes_is_held_to_its_rows(named: formatmap.Map) -> None:
    """A name the reference side answers as a function is held to the home its pattern rows state.

    ``regex_verdict`` has no function of v1 behind it: the rows of a
    pattern a user writes state its home. An engine that lists it at
    another path is not where those rows send it.
    """
    known = {'regex_verdict': {}}
    rows = list(probe.patterns(named)['regex_verdict'].home.rust)
    listed = {
        'regex_verdict': {'name': 'regex_verdict', 'rust': rows[0]},
    }
    findings, _ = probe.hold(listed, known, named, routes={})
    assert findings == []
    listed['regex_verdict']['rust'] = 'wiki_pytext::re::compile'
    findings, _ = probe.hold(listed, known, named, routes={})
    detail = f'at wiki_pytext::re::compile, and the format map names {rows}'
    assert findings == [probe.Finding('home', 'regex_verdict', detail)]


def test_listing_is_held_to_the_format_map(named: formatmap.Map) -> None:
    """What an engine lists is held to the format map and the routing table.

    A function has to be where its row sends it, and something of v1 has to
    stand behind every name: a function of the reference side, a character
    table, or a pattern text of the format map. A pattern is listed with
    the text and the flags of its row, or with the flags alone where the
    engine builds the text for a key, and with the operations its row
    states, those v1 calls on it. A test routed to a function the engine
    does not answer for is a finding.
    Under ``every``, so is each name that waits on a crate whose port is
    complete; the names of the other crates wait.
    """
    known = {'quote': {}, 'nfc': {}}
    stated = probe.patterns(named)
    listed = {
        'quote': {'name': 'quote', 'rust': 'wiki_format::quote'},
        'nfc': {'name': 'nfc', 'rust': 'wiki_pytext::unicode::nfc'},
        'WHITESPACE': {
            'name': 'WHITESPACE',
            'rust': 'wiki_pytext::unicode::WHITESPACE',
        },
        'KEY_LINE': {
            'name': 'KEY_LINE',
            'rust': 'wiki_format::patterns::KEY_LINE',
            'pattern': stated['KEY_LINE'].pattern.text,
            'flags': '',
            'operations': ['match'],
        },
        'FENCE_OPEN': {
            'name': 'FENCE_OPEN',
            'rust': 'wiki_format::patterns::FENCE_OPEN',
            'pattern': stated['FENCE_OPEN'].pattern.text,
            'flags': '',
            'operations': ['match'],
        },
        'key_value': {
            'name': 'key_value',
            'rust': 'wiki_format::patterns::key_value',
            'flags': 'm',
            'operations': ['search', 'fullmatch'],
        },
        'LINE_BOM': {
            'name': 'LINE_BOM',
            'rust': 'wiki_format::LINE_BOM',
            'pattern': '^\\ufeff',
            'flags': '',
            'operations': ['search', 'scan'],
        },
        'HEADING': {
            'name': 'HEADING',
            'rust': 'wiki_format::patterns::HEADING',
            'pattern': '^ {0,3}# (.+)',
            'flags': '',
            'operations': [],
        },
        'plain_body': {
            'name': 'plain_body',
            'rust': 'wiki_format::patterns::plain_body',
            'pattern': 'a text',
            'flags': 'm',
            'operations': ['search'],
        },
        'NO_SUCH_PATTERN': {
            'name': 'NO_SUCH_PATTERN',
            'rust': 'wiki_format::patterns::X',
        },
    }
    routes = {
        't::held': Route(
            tests=('t::held',),
            to='probe',
            target='quote',
            crate='',
            cite='',
            reason='r',
        ),
        't::lost': Route(
            tests=('t::lost',),
            to='probe',
            target='words',
            crate='',
            cite='',
            reason='r',
        ),
        't::rust': Route(
            tests=('t::rust',), to='rust', target='', crate='', cite='', reason='r'
        ),
    }
    findings, waiting = probe.hold(listed, known, named, routes=routes)
    home = "at wiki_format::quote, and the format map names ['wiki_format::frontmatter::scalar::quote']"
    heading = stated['HEADING'].pattern.text
    assert findings == [
        probe.Finding('home', 'quote', home),
        probe.Finding(
            'operations',
            'key_value',
            "['search', 'fullmatch'] listed, and the format map states ['search']",
        ),
        probe.Finding(
            'literal',
            'LINE_BOM',
            "the flags '' listed, and the format map states 'm'",
        ),
        probe.Finding(
            'operations',
            'LINE_BOM',
            "['search', 'scan'] listed, and the format map states ['finditer']",
        ),
        probe.Finding(
            'home',
            'LINE_BOM',
            "at wiki_format::LINE_BOM, and the format map names ['wiki_format::patterns::LINE_BOM']",
        ),
        probe.Finding(
            'literal',
            'HEADING',
            f"'^ {{0,3}}# (.+)' listed, and the format map states {heading!r}",
        ),
        probe.Finding(
            'operations', 'HEADING', "[] listed, and the format map states ['match']"
        ),
        probe.Finding(
            'literal',
            'plain_body',
            "'a text' listed, and the format map states a template",
        ),
        probe.Finding(
            'counterpart', 'NO_SUCH_PATTERN', 'nothing of v1 stands behind it'
        ),
        probe.Finding(
            'routed',
            'words',
            't::lost is routed to it, and the probe does not answer for it',
        ),
    ]
    assert 'quote' not in waiting['functions']
    assert 'unquote' in waiting['functions']
    assert 'KEY_LINE' not in waiting['patterns']
    assert 'LINK_ROW' in waiting['patterns']
    assert waiting['routed'] == []
    # under every, a name that waits is a finding where a crate its row
    # names is ported, and a name of a crate still being ported waits
    waits = Route(
        tests=('t::waits',),
        to='probe',
        target='',
        crate='wiki_core',
        cite='',
        reason='r',
    )
    routes = {'t::waits': waits}
    _, waiting = probe.hold(listed, known, named, routes=routes)
    assert {'wiki_cli', 'wiki_core', 'wiki_format'} <= set(waiting['crates'])
    unported = {}
    for crates in [(), ('wiki_format',), ported.members(), None]:
        strict, _ = probe.hold(
            listed, known, named, routes=routes, every=True, crates=crates
        )
        unported[crates] = [
            finding.subject for finding in strict if finding.kind == 'unported'
        ]
    assert unported[()] == []
    assert 'unquote' in unported[('wiki_format',)]
    assert 'LINK_ROW' in unported[('wiki_format',)]
    for name in ('translate', 'CONFLICT_MARKER', 'INTEGER', 't::waits'):
        assert name not in unported[('wiki_format',)]
    assert unported[ported.members()] == [
        *waiting['functions'],
        *waiting['patterns'],
        *waiting['routed'],
    ]
    # a caller that names no crates holds every one
    assert unported[None] == unported[ported.members()]
    # a ported crate is held under every alone
    lax, _ = probe.hold(listed, known, named, routes=routes, crates=ported.members())
    assert [finding for finding in lax if finding.kind == 'unported'] == []


def test_rows_of_the_loader_are_held_to_the_installed_loader(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """Each pattern of the loader v1 reads a block with has its row, with the loader's text.

    The committed map states each text and its flags as the installed
    loader holds them. A loader that holds another text or other flags, a
    pattern no row states, a place no row holds a pattern of, and a place
    that holds two are each a finding.
    """
    reference = probe.Probe(
        engine,
        work=tmp_path / 'probe',
        python=_python(engine),
        counterparts=probe.counterparts(named),
    )
    library = reference.library()
    places = [line['library'] for line in library]
    assert 'yaml.constructor.SafeConstructor.timestamp_regexp' in places
    assert probe.loaded(named, library) == []
    # a loader of another version: a text, flags, a pattern and a place
    # changed, and a place that holds two
    changed = [dict(line) for line in library]
    changed[0]['pattern'] += '|maybe'
    changed[1]['flags'] = ''
    added = {'library': 'yaml.reader.Reader.ANOTHER', 'pattern': 'x', 'flags': ''}
    gone = changed.pop()
    found = probe.loaded(named, [*changed, added, changed[2]])
    assert [(finding.kind, finding.subject) for finding in found] == [
        ('library', changed[2]['library']),
        ('library', changed[0]['library']),
        ('library', changed[1]['library']),
        ('library', added['library']),
        ('library', gone['library']),
    ]


@_needs_git
def test_pattern_is_held_to_what_re_finds_with_its_text(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A pattern an engine answers for is put to drawn texts and held to ``re``.

    The reference side runs the text the format map states under the row's
    flags, and for a pattern built for a key the text v1 builds for the
    case. Each operation the row states is compared, those v1 calls on the
    pattern, and the reference side runs no other. Two drawn texts in five hold
    a text the pattern takes, one in four is a run of the characters it
    names, and half the cases of a key hold a field of the key, so every
    pattern is held on matches too.
    """
    second = _engine(
        tmp_path,
        engine,
        named,
        listed=[],
        patterns={
            'LINK_ROW': {},
            'LINE_BOM': {},
            'CODE_SPAN': {},
            'FENCE_OPEN': {},
            'key_value': {
                'builds': 'KEY_LINE[^\\S\\n]*(.*)$',
                'rewrites': list(probe.patterns(named)['key_value'].home.rewrite),
            },
        },
    )
    rows = {'key_value': {'text': inputs.PASSAGE, 'key': inputs.KEY}}
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        formats=_FORMATS,
        parameters={**inputs.PARAMETERS, **rows},
        cases=200,
        work=tmp_path / 'work',
    )
    assert (result.findings, result.differences) == ((), ())
    functions = result.report['functions']
    assert list(functions) == [
        'LINK_ROW',
        'LINE_BOM',
        'CODE_SPAN',
        'FENCE_OPEN',
        'key_value',
    ]
    for tally in functions.values():
        assert tally['cases'][probe.GENERATED] == 200
        assert 0 < tally['matched'] <= 200
    assert functions['LINK_ROW']['operations'] == ['match']
    assert functions['LINE_BOM']['operations'] == ['finditer']
    assert functions['LINE_BOM']['rust'] == 'wiki_format::patterns::LINE_BOM'
    assert 'LINK_ROW' not in result.report['waiting']['patterns']
    assert 'HEADING' in result.report['waiting']['patterns']


@_needs_git
def test_pattern_that_finds_otherwise_shows_the_case(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A pattern that finds another span or group is a difference that holds the case.

    The engine lists the text of its row and runs one whose first group
    takes all it can. A difference shows what ``re`` finds by each
    operation the engine answers. A request a run is given is a case of the
    pattern too.
    """
    greedy = '^\\[\\[(.+)\\|(.+?)\\]\\](?::\\s*(.*))?$'
    second = _engine(
        tmp_path, engine, named, listed=[], patterns={'LINK_ROW': {'runs': greedy}}
    )
    asked = probe.Case('LINK_ROW', {'text': '[[a|b|c]]: d'}, probe.GIVEN, 'line 1')
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        cases=200,
        given=[asked],
        work=tmp_path / 'work',
    )
    assert result.findings == ()
    tally = result.report['functions']['LINK_ROW']
    assert tally['cases'] == {
        **dict.fromkeys(probe.SOURCES, 0),
        'generated': 200,
        'given': 1,
    }
    assert tally['differences'] == len(result.differences) > 0
    (shown,) = (item for item in result.differences if item.case == asked)
    assert shown.expected == {
        'returned': {'match': [[[0, 12], [2, 3], [4, 7], [11, 12]], []]}
    }
    assert shown.got['returned']['match'] == [[[0, 12], [2, 5], [6, 7], [11, 12]], []]


@_needs_git
def test_pattern_answer_is_held_to_its_listing_and_its_template(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """An answer holds the operations its pattern is listed with, and the text v1 builds.

    An engine that leaves an operation out of its answers is a finding. So
    is one that builds for a key another text than v1 builds: one that
    lacks a part of the row's template, one with another piece in a brace,
    one built for a fixed key, which no case names, and an answer whose text
    is no text at all.
    The reference side runs v1's text, so each answer of another text is a
    difference. A pattern built for a key needs a row that states what it
    is put to, with the text among it.
    """
    second = _engine(
        tmp_path,
        engine,
        named,
        listed=[],
        patterns={
            'LINK_ROW': {'answers': ['search', 'match']},
            'key_value': {'builds': 'KEY_LINE(.*)$'},
            'field_extent': {'builds': 'KEY_LINE(.*)\\n(?:x)*'},
            'valued_extent': {'builds': _VALUED, 'key': 'fixed'},
            'block_body': {'builds': _BLOCK, 'states': 7},
            'plain_body': {},
            'keyed_value': {},
        },
    )
    rows = {
        name: row for name, row in inputs.PARAMETERS.items() if name != 'plain_body'
    }
    block = {
        'text': _turns('text', ['k: |-\n  a\n  b\n', 'x: 1\nk: >\n  c\n']),
        'key': _turns('key', ['k']),
    }
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        parameters={**rows, 'keyed_value': {'key': inputs.KEY}, 'block_body': block},
        cases=20,
        work=tmp_path / 'work',
    )
    assert [(finding.kind, finding.subject) for finding in result.findings] == [
        ('operations', 'LINK_ROW'),
        ('parameters', 'keyed_value'),
        ('template', 'block_body'),
        ('template', 'field_extent'),
        ('template', 'key_value'),
        ('template', 'valued_extent'),
        ('ungenerated', 'plain_body'),
    ]
    details = {
        (finding.kind, finding.subject): finding.detail for finding in result.findings
    }
    assert details['operations', 'LINK_ROW'] == (
        "an answer holds ['match', 'search'], and the pattern is listed with ['match']"
    )
    assert details['template', 'block_body'].startswith('7 built, and v1 builds')
    assert details['template', 'field_extent'].startswith("'^(?:[&!]")
    assert "(?:x)*' built, and v1 builds" in details['template', 'field_extent']
    assert details['parameters', 'keyed_value'] == (
        "['key'] stated, and a pattern takes 'text'"
    )
    functions = result.report['functions']
    for name in (
        'LINK_ROW',
        'key_value',
        'field_extent',
        'valued_extent',
        'block_body',
    ):
        assert functions[name]['differences'] == 20
    assert functions['plain_body']['cases'][probe.GENERATED] == 0


@_needs_git
def test_pattern_built_in_another_form_is_held_to_v1s_text(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A row that rewrites a piece of v1's text asks the engine for v1's text with the piece put its way.

    An engine that builds that text agrees on every case, since each
    operation is held to what ``re`` finds with v1's text. One that builds
    v1's text itself is a finding, which names the text the row asks for.
    """
    stated = probe.patterns(named)
    extent = 'KEY_LINE(.*)\\n(?:[ \\t]+.*\\n|[ \\t]*\\n|-(?:[ \\t].*)?\\n|#.*\\n)*'
    second = _engine(
        tmp_path,
        engine,
        named,
        listed=[],
        patterns={
            'field_extent': {
                'builds': extent,
                'rewrites': list(stated['field_extent'].home.rewrite),
            },
            'valued_extent': {'builds': _VALUED},
        },
    )
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        parameters=inputs.PARAMETERS,
        cases=20,
        work=tmp_path / 'work',
    )
    assert [(finding.kind, finding.subject) for finding in result.findings] == [
        ('template', 'valued_extent'),
    ]
    detail = result.findings[0].detail
    assert ', which its row rewrites as ' in detail
    rewritten = '(?:[ \\t].*|)' + _VALUED.removeprefix('KEY_LINE.*')
    assert detail.endswith(repr(rewritten)[1:])
    functions = result.report['functions']
    assert functions['field_extent']['differences'] == 0
    assert functions['valued_extent']['differences'] == 20


@_needs_git
def test_pattern_is_put_to_the_operations_v1_calls_alone(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """The reference side runs a pattern by the operations v1 calls on it, and by no other.

    v1 only searches with the extent of a field that has a value. Its
    ``fullmatch`` of a text of lines each indented a space more than the
    last, with no newline at the end, splits each indent as many ways as it
    has spaces and runs past any limit, so a probe that asked it would stop
    at the hour, here cut to a minute. The case is answered at once and
    agrees.
    """
    monkeypatch.setattr(probe, '_TIMEOUT', 60)
    stated = probe.patterns(named)
    second = _engine(
        tmp_path,
        engine,
        named,
        listed=[],
        patterns={
            'valued_extent': {
                'builds': _VALUED,
                'rewrites': list(stated['valued_extent'].home.rewrite),
            },
        },
    )
    text = '\n'.join(' ' * depth + f'a{depth % 3}:' for depth in range(16))
    asked = probe.Case(
        'valued_extent', {'text': text, 'key': 'a0'}, probe.GIVEN, 'line 1'
    )
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        parameters=inputs.PARAMETERS,
        given=[asked],
        work=tmp_path / 'work',
    )
    assert (result.findings, result.differences) == ((), ())
    tally = result.report['functions']['valued_extent']
    assert tally['operations'] == ['search']
    assert (tally['cases'][probe.GIVEN], tally['matched']) == (1, 1)


@_needs_git
def test_pattern_no_drawn_case_reaches_is_a_finding(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A pattern whose drawn cases hold no match is held to nothing, which is a finding.

    A row that states what a pattern is put to takes the place of the draws
    that plant a text the pattern takes, so it has to reach the pattern
    itself. A given case that matches leaves the draws held to nothing all
    the same, and counts among the matches of the pattern.
    """
    second = _engine(tmp_path, engine, named, listed=[], patterns={'LINK_ROW': {}})
    rows = {'LINK_ROW': {'text': _turns('text', ['no link row', 'nor here'])}}
    unmatched = probe.Finding(
        'unmatched', 'LINK_ROW', 'none of 30 drawn cases held a match'
    )
    asked = probe.Case('LINK_ROW', {'text': '[[a|b]]: c'}, probe.GIVEN, 'line 1')
    for given, matched in (((), 0), ((asked,), 1)):
        result = probe.run(
            reference=engine,
            engine=second,
            python=_python(engine),
            named=named,
            parameters={**inputs.PARAMETERS, **rows},
            cases=30,
            given=given,
            work=tmp_path / f'work{matched}',
        )
        assert result.findings == (unmatched,)
        assert result.differences == ()
        assert result.report['functions']['LINK_ROW']['matched'] == matched


def test_template_is_built_from_the_pieces_of_the_format_map(
    named: formatmap.Map,
) -> None:
    """The text v1 builds for a key holds, in each brace, the piece v1 puts there.

    A brace that names a local of v1's holds the piece the local holds,
    and two hold one piece or another by the arguments of the case: the
    opener of any key where the case gives none, and the arm of a sequence
    item where the case asks for it. Every template of the format map is
    built from pieces it states. A template with a brace that names no
    piece is no pattern a run can build.
    """
    stated = probe.patterns(named)
    pieces = {
        home.rust[0]: pattern.text for pattern, home in named.patterns if pattern.piece
    }
    built = {name: item for name, item in stated.items() if item.built}
    assert {name for name, item in built.items() if item.unknown()} == {
        'regex_verdict',
        'exclusion_verdict',
    }
    key_line = pieces['wiki_format::patterns::key_pattern'].replace(
        '{spelled}', 'a\\.b'
    )
    value = built['key_value'].text({'key': 'a.b'}, 'a\\.b')
    assert value == key_line + '[^\\S\\n]*(.*)$'
    arm = pieces['wiki_format::patterns::ITEM_ARM']
    assert arm in built['plain_body'].text({'key': 'k', 'items': True}, 'k')
    assert arm not in built['plain_body'].text({'key': 'k', 'items': False}, 'k')
    extent = built['field_extent'].text({'key': 'k'}, 'k')
    assert extent.endswith(pieces['wiki_format::patterns::FIELD_EXTENT'])
    opener = pieces['wiki_format::patterns::KEY_OPENER']
    assert opener in built['keyed_value'].text({'key': None}, '')
    assert opener not in built['keyed_value'].text({'key': 'k'}, 'k')
    assert '{' not in built['keyed_value'].text({'key': 'k'}, 'k')
    doctored = dataclasses.replace(
        built['key_value'],
        pattern=dataclasses.replace(
            built['key_value'].pattern, text='{key_line}{tail}'
        ),
    )
    assert doctored.unknown() == 'tail'


# the exclude patterns of the corpus of `_wiki`, and every path below its
# root, in the order of a walk
_EXCLUDED = ['folder/bare.md', '*.json']
_TREE = [
    '.wiki',
    '_index.md',
    'folder',
    'link.md',
    'page.md',
    '.wiki/hidden.md',
    '.wiki/settings.json',
    'folder/_index.md',
    'folder/bare.md',
    'folder/bytes.md',
]


def _wiki(tmp_path: pathlib.Path) -> runner.Corpus:
    """Return a corpus of five Markdown files, three of them with a block."""
    root = tmp_path / 'checkout' / 'wiki'
    (root / 'folder').mkdir(parents=True)
    (root / '.wiki').mkdir()
    files = {
        '_index.md': '---\nname: wiki\n---\n# wiki\n',
        'page.md': '---\nname: page\n---\nbody\n',
        'folder/_index.md': '---\nname: folder\n---\n# folder\n',
        'folder/bare.md': 'no block\n',
        '.wiki/hidden.md': '---\nname: hidden\n---\n',
        '.wiki/settings.json': json.dumps({'exclude': {'patterns': _EXCLUDED}}),
    }
    for relpath, text in files.items():
        (root / relpath).write_text(text, encoding='utf-8')
    (root / 'folder' / 'bytes.md').write_bytes(b'---\nname: \xff\n---\n')
    (root / 'link.md').symlink_to(root / 'page.md')
    return runner.Corpus(label='small', checkout=tmp_path / 'checkout', root='wiki')


@_needs_git
def test_pools_hold_every_block_and_every_index_and_every_page_if_asked(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """The pools of a corpus are the blocks v1 cuts and the texts of the indexes, and of every page if asked.

    A file below a folder whose name opens with a dot is not read, and
    neither is a link. A file with no block gives none, and a file that is
    no UTF-8 text is counted and gives nothing. The pools of pages and of
    roots are empty unless the run asks for them. The pool of trees puts the
    wiki's exclude patterns beside every path below its root, in the order
    of a walk.
    """
    reference = probe.Probe(
        engine,
        work=tmp_path / 'probe',
        python=_python(engine),
        counterparts=probe.counterparts(named),
    )
    held, counts = probe.pools([_wiki(tmp_path)], reference, work=tmp_path / 'corpora')
    tree = json.dumps({'patterns': _EXCLUDED, 'paths': _TREE})
    assert held[inputs.TREES] == [(tree, 'small: .wiki')]
    assert held[inputs.BLOCKS] == [
        ('---\nname: wiki\n---', 'small: _index.md'),
        ('---\nname: page\n---', 'small: page.md'),
        ('---\nname: folder\n---', 'small: folder/_index.md'),
    ]
    assert held[inputs.INDEXES] == [
        ('---\nname: wiki\n---\n# wiki\n', 'small: _index.md'),
        ('---\nname: folder\n---\n# folder\n', 'small: folder/_index.md'),
    ]
    assert held[inputs.PAGES] == []
    assert held[inputs.ROOTS] == []
    assert held[inputs.PLAN_ROOTS] == []
    counted = {
        'files': 5,
        'unread': 1,
        'blocks': 3,
        'indexes': 2,
        'trees': 10,
        'roots': 0,
        'plan roots': 0,
    }
    assert counts == {'small': {**counted, 'pages': 0}}
    every, counts = probe.pools(
        [_wiki(tmp_path / 'again')], reference, work=tmp_path / 'every', pages=True
    )
    assert every[inputs.PAGES] == [
        ('---\nname: wiki\n---\n# wiki\n', 'small: _index.md'),
        ('---\nname: page\n---\nbody\n', 'small: page.md'),
        ('---\nname: folder\n---\n# folder\n', 'small: folder/_index.md'),
        ('no block\n', 'small: folder/bare.md'),
    ]
    assert {name: every[name] for name in (inputs.BLOCKS, inputs.INDEXES)} == {
        name: held[name] for name in (inputs.BLOCKS, inputs.INDEXES)
    }
    assert counts == {'small': {**counted, 'pages': 4}}


@_needs_git
def test_plan_roots_hold_each_root_and_a_copy_with_no_index(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """The pool of plan roots holds the pool of roots, then the same of a copy whose wiki has no index.

    Every index below the copy's root is deleted, but in a folder whose
    name opens with a dot, which a walk never enters. A run that walks a
    tree and plans none makes no copy.
    """
    reference = probe.Probe(
        item=engine,
        work=tmp_path / 'probe',
        python=_python(engine),
        counterparts=probe.counterparts(named),
    )
    corpus = _wiki(tmp_path)
    hidden = corpus.checkout / corpus.root / '.wiki' / '_index.md'
    hidden.write_text('', encoding='utf-8')
    walked, _ = probe.pools([corpus], reference, work=tmp_path / 'walked', roots=True)
    assert walked[inputs.PLAN_ROOTS] == []
    assert not (tmp_path / 'walked' / 'bare').exists()
    work = tmp_path / 'corpora'
    held, counts = probe.pools([corpus], reference, work=work, roots=True, planned=True)
    roots = held[inputs.ROOTS]
    scopes = ['.', 'folder', 'no such folder']
    assert [origin for _, origin in roots] == [f'small: {scope}' for scope in scopes]
    assert held[inputs.PLAN_ROOTS][: len(roots)] == roots
    bare = held[inputs.PLAN_ROOTS][len(roots) :]
    expected = [f'small (no indexes): {scope}' for scope in scopes]
    assert [origin for _, origin in bare] == expected
    root = pathlib.Path(json.loads(bare[0][0])['root'])
    found = root.rglob('_index.md')
    indexes = sorted(path.relative_to(root).as_posix() for path in found)
    assert indexes == ['.wiki/_index.md']
    assert (root / 'page.md').is_file()
    assert counts['small']['plan roots'] == len(roots) + len(bare)


@_needs_git
def test_every_value_of_a_pool_is_a_case(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A parameter whose kind names a pool is given every value of the pool.

    One function takes a block and another the text of an index beside a
    parameter that is drawn: each is put to one case for every value its
    pool holds, with the file the value comes from as the case's origin.
    """
    parameters = {
        'read_frontmatter_name': {'frontmatter': inputs.BLOCK},
        'parse_index': {'text': inputs.INDEX, 'delimiter': inputs.LINE},
    }
    edit = (
        {
            'name': 'read_frontmatter_name',
            'args': {'frontmatter': '---\nname: page\n---'},
        },
        {'returned': 'another'},
    )
    second = _engine(tmp_path, engine, named, listed=list(parameters), edits=[edit])
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        corpora=[_wiki(tmp_path)],
        parameters=parameters,
        work=tmp_path / 'work',
    )
    functions = result.report['functions']
    assert functions['read_frontmatter_name']['cases'][probe.CORPUS] == 3
    assert functions['parse_index']['cases'][probe.CORPUS] == 2
    assert result.report['corpora']['small']['blocks'] == 3
    (item,) = result.differences
    assert (item.case.source, item.case.origin) == (probe.CORPUS, 'small: page.md')
    assert item.expected == {'returned': 'page'}


@_needs_git
def test_a_tree_is_put_whole_to_its_function(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A value of the pool of trees is a whole case: exclude patterns beside paths.

    Each run is put to the function once, with both arguments from the
    pool, so every path of the tree meets the patterns its wiki lists.
    """
    monkeypatch.setattr(inputs, 'TREE_RUN', 4)
    parameters = {'exclusion_verdict': inputs.PARAMETERS['exclusion_verdict']}
    log = tmp_path / 'requests.jsonl'
    second = _engine(tmp_path, engine, named, listed=list(parameters), log=log)
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        corpora=[_wiki(tmp_path)],
        parameters=parameters,
        cases=0,
        work=tmp_path / 'work',
    )
    assert (result.findings, result.differences) == ((), ())
    assert result.report['functions']['exclusion_verdict']['cases'][probe.CORPUS] == 3
    asked = [json.loads(line)['args'] for line in log.read_text().splitlines()]
    runs = [_TREE[start : start + 4] for start in (0, 4, 8)]
    assert asked == [{'patterns': _EXCLUDED, 'paths': run} for run in runs]


@_needs_git
def test_a_walk_is_put_to_every_root_of_its_pool_alone(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A walk is put to each root of a corpus, of each fixture family and of its own trees, and to no drawn case.

    A corpus gives its root from the root itself, from each folder of the
    first level and from a folder that is not there, and a family or a tree
    of the walk's own the same from each of its folders. Each case names a
    root both sides read at one absolute path, a difference names the case's
    root and folder, and the trees are removed when the run ends.
    """
    parameters = {'walk': inputs.PARAMETERS['walk']}
    work = tmp_path / 'work'
    root = work / 'corpora' / 'small' / 'wiki'
    asked = {'name': 'walk', 'args': {'root': f'{root}', 'scope': 'folder'}}
    log = tmp_path / 'requests.jsonl'
    second = _engine(
        tmp_path=tmp_path,
        reference=engine,
        named=named,
        listed=list(parameters),
        edits=[(asked, {'returned': []})],
        log=log,
    )
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        corpora=[_wiki(tmp_path)],
        parameters=parameters,
        cases=10,
        work=work,
    )
    assert result.findings == ()
    (item,) = result.differences
    assert (item.case.source, item.case.origin) == (probe.CORPUS, 'small: folder')
    tally = result.report['functions']['walk']['cases']
    assert tally[probe.GENERATED] == 0
    requests = [json.loads(line)['args'] for line in log.read_text().splitlines()]
    assert tally[probe.CORPUS] == len(requests)
    scopes = {request['scope'] for request in requests if request['root'] == f'{root}'}
    assert scopes == {'', 'folder', 'no such folder'}
    below = work / 'families'
    roots = {pathlib.Path(request['root']) for request in requests} - {root}
    inside = [path for path in roots if path.is_relative_to(below)]
    families = {path.relative_to(below).parts[0] for path in inside}
    assert {'names', 'nested', 'plain'} <= families
    assert work / 'trees' / 'folded' in roots
    assert not (work / 'families').exists()
    assert not (work / 'trees').exists()
    assert not (work / 'corpora').exists()


@_needs_git
def test_a_name_is_resolved_below_every_root_and_drawn_no_more_than_its_cap(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A function that reads a tree on disk takes each root of its pool once and a capped count of drawn cases.

    Each root is a corpus's, a fixture family's or one of the probe's own
    trees, among them the tree of names, whose links are written as links;
    a drawn case takes a root the pool holds and a name drawn beside it.
    """
    monkeypatch.setitem(inputs.DRAWN_ON_DISK, 'resolve_path', 3)
    parameters = {'resolve_path': inputs.PARAMETERS['resolve_path']}
    work = tmp_path / 'work'
    log = tmp_path / 'requests.jsonl'
    second = _engine(tmp_path, engine, named, listed=list(parameters), log=log)
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        corpora=[_wiki(tmp_path)],
        parameters=parameters,
        cases=10,
        work=work,
    )
    assert (result.findings, result.differences) == ((), ())
    tally = result.report['functions']['resolve_path']['cases']
    assert tally[probe.GENERATED] == 3
    lines = log.read_text(encoding='utf-8').splitlines()
    requests = [json.loads(line)['args'] for line in lines]
    assert len(requests) == tally[probe.GENERATED] + tally[probe.CORPUS]
    roots = [pathlib.Path(request['root']) for request in requests]
    drawn = roots[: tally[probe.GENERATED]]
    pooled = roots[tally[probe.GENERATED] :]
    assert len(set(pooled)) == len(pooled)
    own = {work / 'trees' / 'named', work / 'corpora' / 'small' / 'wiki'}
    assert own <= set(pooled)
    assert set(drawn) <= set(pooled)


@pytest.mark.parametrize(('pages', 'paged'), [(False, 2), (True, 4)])
@_needs_git
def test_text_of_a_page_is_every_page_where_the_run_reads_them(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
    pages: bool,
    paged: int,
) -> None:
    """A parameter that takes a page's text is given every page where the run reads them, and the indexes otherwise.

    So is one that takes the lines of a file. The text of an index is no
    page's text for its other readers, which take the indexes either way.
    """
    parameters = {
        'parse_page': {'text': inputs.PAGE},
        'mask_code': {'text': inputs.MARKDOWN},
        'extract_frontmatter': {'lines': inputs.FILE_LINES},
        'parse_index': {'text': inputs.INDEX, 'delimiter': inputs.LINE},
    }
    second = _engine(tmp_path, engine, named, listed=list(parameters))
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        corpora=[_wiki(tmp_path)],
        pages=pages,
        parameters=parameters,
        work=tmp_path / 'work',
    )
    assert (result.findings, result.differences) == ((), ())
    functions = result.report['functions']
    corpus = {name: tally['cases'][probe.CORPUS] for name, tally in functions.items()}
    read = dict.fromkeys(('parse_page', 'mask_code', 'extract_frontmatter'), paged)
    assert corpus == {**read, 'parse_index': 2}
    assert result.report['corpora']['small']['pages'] == (paged if pages else 0)


def test_sides_build_their_trees_in_one_folder(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A side builds a tree of files in the folder for temporary files it is given.

    A path that climbs out of its tree reaches that folder, and the tree is
    removed once the side has answered.
    """
    temp = tmp_path / 'temp'
    temp.mkdir()
    reference = probe.Probe(
        engine,
        work=tmp_path / 'probe',
        python=_python(engine),
        counterparts=probe.counterparts(named),
        temp=temp,
    )
    case = probe.Case(
        name='os_path_realpath',
        args={'tree': [['dir', 'a']], 'path': 'a/../../x'},
        source=probe.GENERATED,
    )
    (answer,) = reference.ask([case])
    climbed = f'{temp.resolve()}/x'
    assert answer == {'returned': [climbed, climbed]}
    assert list(temp.iterdir()) == []


def test_run_gives_every_side_one_folder_for_temporary_files(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A run gives both of its sides one folder of its own for temporary files.

    A path that climbs out of its tree reaches that folder on each side, so
    the two answers name it alike, and the engine is started with it.
    """
    request = {
        'name': 'os_path_realpath',
        'args': {'tree': [['dir', 'a']], 'path': 'a/../../x'},
    }
    tmpdir = tmp_path / 'tmpdir'
    second = _engine(
        tmp_path, engine, named, listed=['os_path_realpath'], tmpdir=tmpdir
    )
    work = tmp_path / 'work'
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        cases=1,
        given=[probe.Case(**request, source=probe.GIVEN)],
        work=work,
    )
    assert (result.findings, result.differences) == ((), ())
    assert result.report['functions']['os_path_realpath']['cases']['given'] == 1
    assert tmpdir.read_text(encoding='utf-8') == f'{work / "temp"}'


def test_kind_drawn_beside_another_is_handed_its_value() -> None:
    """A kind drawn beside another parameter is drawn after it and handed its value.

    It is so in a drawn case and in a case given a value of a pool, and the
    case names its parameters in the order of the row all the same.
    """
    shout = inputs.Kind(
        name='shout',
        draw=lambda generator, known, text: text.upper(),
        beside='text',
    )
    known = {'loud': [], 'text': ['a']}
    drawn = list(
        probe._generated(
            'f', {'loud': shout, 'text': inputs.LINE}, known, count=50, seed=0
        )
    )
    assert all(list(case.args) == ['loud', 'text'] for case in drawn)
    assert all(case.args['loud'] == case.args['text'].upper() for case in drawn)
    (pooled,) = probe._pooled(
        'f',
        {'loud': shout, 'text': inputs.BLOCK},
        known,
        {inputs.BLOCKS: [('---\nname: a\n---', 'small: a.md')]},
        seed=0,
    )
    assert pooled.args == {'loud': '---\nNAME: A\n---', 'text': '---\nname: a\n---'}


def test_kind_that_cuts_its_pool_is_given_every_distinct_part_once() -> None:
    """A parameter whose kind cuts the values of its pool takes each distinct part once.

    The case's origin is the file of the first value that holds the part,
    and the values a draw changes are the parts of the sample.
    """
    pool = [('---\na: b\n---', 'small: a.md'), ('---\nc: d\n---', 'small: c.md')]
    kinds = {'line': inputs.BLOCK_LINE}
    pooled = probe._pooled('f', kinds, {'line': []}, {inputs.BLOCKS: pool}, seed=0)
    assert [(case.args['line'], case.origin) for case in pooled] == [
        ('---', 'small: a.md'),
        ('a: b', 'small: a.md'),
        ('c: d', 'small: c.md'),
    ]
    known = probe._seeds((), kinds, {inputs.BLOCKS: pool}, seed=0)
    assert sorted(known['line']) == ['---', '---', '---', '---', 'a: b', 'c: d']


def _quoted(
    generator: random.Random,
    known: Mapping[str, Sequence[Any]],
    given: Mapping[str, Any],
) -> Generator[inputs.Asked, Mapping[str, Any], dict[str, Any]]:
    """Draw a value, or take the one given, and ask v1 how it quotes it."""
    value = given.get('value') or generator.choice(('a', '%b'))
    answer = yield inputs.Asked(name='quote', args={'value': value})
    return {'quoted': answer['returned'], 'value': value}


@_needs_git
def test_joint_row_draws_each_case_whole_with_v1s_answers(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A joint row draws a case whole, with v1's answer to what its draw asks.

    One seed gives one sequence of cases, and a case names its parameters
    in the order of the row, a drawn case and a case given a value of a
    pool alike. A draw that asks v1 with no reference side is an error.
    """
    row = inputs.Joint(
        kinds={'value': inputs.BLOCK, 'quoted': inputs.TEXT}, draw=_quoted
    )
    reference = probe.Probe(
        engine,
        work=tmp_path / 'probe',
        python=_python(engine),
        counterparts=probe.counterparts(named),
    )
    known: dict[str, list[Any]] = {'value': [], 'quoted': []}
    runs = [
        list(probe._generated('f', row, known, count=30, seed=0, reference=reference))
        for _ in range(2)
    ]
    assert runs[0] == runs[1]
    assert all(list(case.args) == ['value', 'quoted'] for case in runs[0])
    assert {(case.args['value'], case.args['quoted']) for case in runs[0]} == {
        ('a', 'a'),
        ('%b', "'%b'"),
    }
    block = '---\nname: a\n---'
    pool = {inputs.BLOCKS: [(block, 'small: a.md')]}
    (pooled,) = probe._pooled('f', row, known, pool, seed=0, reference=reference)
    asked = probe.Case(name='quote', args={'value': block}, source=probe.GENERATED)
    (answer,) = reference.ask([asked])
    assert pooled.args == {'value': block, 'quoted': answer['returned']}
    assert (pooled.source, pooled.origin) == (probe.CORPUS, 'small: a.md')
    with pytest.raises(ValueError, match='asks v1'):
        list(probe._generated('f', row, known, count=1, seed=0))


def test_writer_checked_answers_its_block_and_whether_it_breaks_the_one_given(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A writer of a block checked answers what v1's writer writes and v1's verdict on it.

    The verdict is that of v1's check that a repair breaks a block, put to
    the block written and the block the writer was given, or the empty block
    for a new page's. The second name takes the writer's parameters, and the
    error v1's writer raises is its answer.
    """
    reference = probe.Probe(
        engine,
        work=tmp_path / 'probe',
        python=_python(engine),
        counterparts=probe.counterparts(named),
    )
    whole = '---\nname: n\ndesc: d\ncreated: c\nupdated: u\n---'
    calls = [
        ('restamp_checked', {'frontmatter': whole, 'key': 'updated', 'now': 'x'}),
        (
            'restamp_checked',
            {'frontmatter': '---\nname: n\n---', 'key': 'updated', 'now': 'x'},
        ),
        (
            'build_frontmatter_checked',
            {'name': 'p', 'created': 'c', 'updated': 'u', 'desc': '...'},
        ),
        (
            'restamp_updated_checked',
            {'frontmatter': '---\nname: n\nupdated:', 'now': 'x'},
        ),
    ]
    cases = [
        probe.Case(name=name, args=args, source=probe.GENERATED) for name, args in calls
    ]
    answers = reference.ask(cases)
    built = (
        '---\nname: p\ndesc: ...\ntags: []\nsources: []\ncreated: c\nupdated: u\n---'
    )
    assert answers[:3] == [
        {'returned': [whole.replace('updated: u', 'updated: x'), False]},
        {'returned': ['---\nname: n\nupdated: x\n---', True]},
        {'returned': [built, False]},
    ]
    assert answers[3]['raised'] == 'IndexError'
    listed = reference.listing()
    assert listed['_fill_stamp_checked']['parameters'] == [
        'frontmatter',
        'key',
        'now',
        'before',
    ]
    assert listed['restamp_checked']['python'] == (
        'wiki.core.format.restamp+repair_breaks_frontmatter'
    )


def test_function_that_takes_a_loader_is_given_the_one_v1_composes_with(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """v1's count of nesting stands behind its name without its loader parameter.

    The reference side gives it the loader v1's reader of a block chooses,
    so it is listed with the body alone and a request states no loader: a
    body nested a level past the bound names its line, and one at the
    bound none.
    """
    reference = probe.Probe(
        engine,
        work=tmp_path / 'probe',
        python=_python(engine),
        counterparts=probe.counterparts(named),
    )
    listed = reference.listing()['_nested_too_deep']
    assert listed['parameters'] == ['body']
    assert listed['python'] == 'wiki.core.format._nested_too_deep'
    cases = [
        probe.Case(
            name='_nested_too_deep',
            args={'body': f'a: 1\nk: {"[" * depth}x\n'},
            source=probe.GENERATED,
        )
        for depth in (100, 101)
    ]
    assert reference.ask(cases) == [{'returned': None}, {'returned': 1}]


def test_writer_is_held_to_its_checked_form(named: formatmap.Map) -> None:
    """An engine that answers for a writer of a block answers for its checked form too.

    The reference side lists the writer behind a checked form, and the
    checked form is held to the writer's row.
    """
    known = {
        'restamp': {},
        'restamp_checked': {'checks': 'restamp'},
        'restamp_updated': {},
        'restamp_updated_checked': {'checks': 'restamp_updated'},
    }
    frontmatter = 'wiki_format::frontmatter::Frontmatter'
    listed = {
        'restamp': {'name': 'restamp', 'rust': f'{frontmatter}::restamp'},
        'restamp_updated': {
            'name': 'restamp_updated',
            'rust': f'{frontmatter}::restamp_updated',
        },
        'restamp_updated_checked': {
            'name': 'restamp_updated_checked',
            'rust': f'{frontmatter}::restamp',
        },
    }
    findings, _ = probe.hold(listed, known, named, routes={})
    home = (
        f'at {frontmatter}::restamp, and the format map names'
        f" ['{frontmatter}::restamp_updated']"
    )
    assert findings == [
        probe.Finding('home', 'restamp_updated_checked', home),
        probe.Finding(
            'unchecked', 'restamp', 'the probe does not answer for restamp_checked'
        ),
    ]


@_needs_git
def test_recorded_call_of_a_writer_is_a_case_of_its_checked_form(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A call v1's tests make of a writer of a block is a suite case of its checked form too.

    So the verdict on the block the call writes is held to v1's: the engine
    writes the block v1 writes and gives the other verdict, which shows
    under the checked form alone.
    """
    block = '---\nname: n\ndesc: d\ncreated: c\nupdated: u\n---'
    written = block.replace('updated: u', 'updated: now')
    calls = (
        {
            'function': 'restamp_updated',
            'args': [block, 'now'],
            'kwargs': {'~': 'map', 'items': []},
            'outcome': {'returned': written},
            'count': 1,
            'tests': ['tests/test_core/test_format.py::test_restamp'],
        },
    )
    request = {
        'name': 'restamp_updated_checked',
        'args': {'frontmatter': block, 'now': 'now'},
    }
    answer = {'returned': [written, True]}
    listed = ['restamp_updated', 'restamp_updated_checked']
    second = _engine(tmp_path, engine, named, listed=listed, edits=[(request, answer)])
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        formats=calls,
        work=tmp_path / 'work',
    )
    assert result.findings == ()
    functions = result.report['functions']
    for name in listed:
        assert functions[name]['cases'][probe.SUITE] == 1
    (shown,) = result.differences
    assert (shown.case.name, shown.case.source) == (request['name'], probe.SUITE)
    assert shown.expected == {'returned': [written, False]}


def test_repaired_answers_the_planners_check_and_the_findings_of_the_write(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """The repair as v1's planners check and write it answers the block repaired, the verdict, two lists of findings and whether a planner repairs the block.

    The verdict is v1's check put to the block given and the block repaired
    and restamped; the findings are the strict reader's on the block given
    and on the block written, restamped, ordered and rid of stray blank
    lines; and a planner repairs a closed block that composes as a mapping a
    writer can address, or that the reader rejects, and never an empty one.
    The reference side lists the name as checking the repair, with the
    repair's parameters, and an error of the repair is its answer.
    """
    reference = probe.Probe(
        engine,
        work=tmp_path / 'probe',
        python=_python(engine),
        counterparts=probe.counterparts(named),
    )
    options = {'title': True, 'category': True, 'order': True}
    calls = [
        {'frontmatter': '---\nk: v\n\nname: a\n---', 'name': 'n', 'now': 'x'},
        {'frontmatter': '---\nk: [\n---', 'name': 'n', 'now': 'x'},
        {'frontmatter': '---\nk: v\ndesc:', 'name': 'n', 'now': 'x'},
        {'frontmatter': '---\n{k: v}\n---', 'name': 'n', 'now': 'x'},
        {'frontmatter': '', 'name': 'n', 'now': 'x'},
    ]
    cases = [
        probe.Case(name='repaired', args={**args, **options}, source=probe.GENERATED)
        for args in calls
    ]
    answers = reference.ask(cases)
    repaired = '---\nname: n\ndesc: ...\nk: v\ncreated: x\nupdated: x\n---'
    assert answers[0] == {'returned': [repaired, False, [], [], True]}
    _, breaks, before, written, planned = answers[1]['returned']
    assert (breaks, bool(before), bool(written), planned) == (False, True, True, True)
    assert answers[2] == {'raised': 'IndexError', 'text': 'list index out of range'}
    assert answers[3]['returned'][4] is False
    assert answers[4]['returned'][4] is False
    listed = reference.listing()
    assert listed['repaired']['checks'] == 'repair_frontmatter'
    assert listed['repaired']['parameters'] == list(_REPAIR_ROW)


def test_writer_is_held_to_every_name_that_checks_it(named: formatmap.Map) -> None:
    """An engine that answers for the repair answers for both names that check it.

    Each is held to the repair's row, and each name it does not answer for
    is a finding of its own.
    """
    known = {name: {'checks': 'repair_frontmatter'} for name in _REPAIRS[1:]}
    known['repair_frontmatter'] = {}
    rust = 'wiki_format::frontmatter::Frontmatter::repair'
    listed = {
        name: {'name': name, 'rust': rust}
        for name in ('repair_frontmatter', 'repaired')
    }
    findings, _ = probe.hold(listed, known, named, routes={})
    assert findings == [
        probe.Finding(
            'unchecked',
            'repair_frontmatter',
            'the probe does not answer for repair_frontmatter_checked',
        ),
    ]


@_needs_git
def test_repair_whose_written_block_the_reader_rejects_is_a_finding(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A case whose expected answer breaks the guarantee of a write is a finding, whatever the other side answers.

    The guarantee: where a planner repairs a block under its options, the
    reader accepts the block given and the check of the repair holds, the
    reader accepts the block written. The expected side here writes a block
    its reader rejects, as a v1 that broke the guarantee would; a case where
    the block given has a finding, where the check says the repair breaks
    the block, where no planner repairs it, or where an option is off, is no
    such case.
    """
    block = '---\nname: a\n---'
    issue = {'~': 'tuple', 'items': [2, 'a finding', 'parse']}
    answers = {
        'first': [block, False, [], [issue], True],
        'given': [block, False, [issue], [issue], True],
        'broken': [block, True, [], [issue], True],
        'kept': [block, False, [], [issue], False],
        'unordered': [block, False, [], [issue], True],
    }
    options = {'title': True, 'category': True, 'order': True}
    cases = []
    edits = []
    for tag, answer in answers.items():
        args = {**_REPAIR['args'], **options, 'frontmatter': block, 'name': tag}
        args['order'] = tag != 'unordered'
        cases.append(probe.Case(name='repaired', args=args, source=probe.GIVEN))
        edits.append(({'name': 'repaired', 'args': args}, {'returned': answer}))
    standin = _engine(tmp_path, engine, named, edits=edits)
    expecting, answering = (
        probe.Probe(standin, work=tmp_path / name)
        for name in ('expecting', 'answering')
    )
    tally = {
        'cases': dict.fromkeys(probe.SOURCES, 0),
        **dict.fromkeys(('unheld', 'excused', 'unasked', 'differences'), 0),
    }
    found, shown = probe._compare(
        cases,
        expecting,
        answering,
        text=True,
        kinds=_REPAIR_ROW,
        judge=None,
        tally=tally,
    )
    (finding,) = found
    assert (finding.kind, finding.subject) == ('unloadable', 'repaired')
    assert '"name": "first"' in finding.detail
    assert (shown, tally['differences']) == ([], 0)


@_needs_git
def test_joint_row_asks_an_engine_the_same_requests_on_every_run(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """Two runs from one seed ask an engine the same cases of a joint row, which a faithful engine answers alike.

    The check of a repair is put to blocks and to what v1's repair writes of
    them, which each run asks v1 for again.
    """
    rows = {'repair_breaks_frontmatter': inputs.PARAMETERS['repair_breaks_frontmatter']}
    asked = []
    for number in (1, 2):
        folder = tmp_path / f'run {number}'
        folder.mkdir()
        log = folder / 'requests.jsonl'
        listed = ['repair_breaks_frontmatter']
        second = _engine(folder, engine, named, listed=listed, log=log)
        result = probe.run(
            reference=engine,
            engine=second,
            python=_python(engine),
            named=named,
            parameters=rows,
            cases=40,
            work=folder / 'work',
        )
        assert (result.findings, result.differences) == ((), ())
        cases = result.report['functions']['repair_breaks_frontmatter']['cases']
        assert cases[probe.GENERATED] == 40
        asked.append(log.read_text(encoding='utf-8').splitlines())
    assert asked[0] == asked[1]
    assert len(asked[0]) == 40


@pytest.mark.parametrize(
    ('name', 'parameter', 'value'),
    [
        ('parse_index', 'delimiter', '***'),
        ('escape_desc', 'delimiter', '***'),
        ('render_index', 'delimiter', '***'),
    ],
)
def test_corpus_case_gives_the_value_v1_callers_give(
    name: str,
    parameter: str,
    value: Any,
) -> None:
    """A corpus case gives a parameter whose kind fixes its value that value, and a drawn case draws it.

    So every index of a pool is read with v1's delimiter.
    """
    kinds = inputs.PARAMETERS[name]
    pool = [
        (
            f'# A\n\n[[a/|a]]: The a.\n[[b|b]]: The {number}.\n\n***\n',
            f'small: {number}.md',
        )
        for number in range(40)
    ]
    held = {inputs.INDEXES: pool, inputs.BLOCKS: [('---\nname: a\n---', 'small: a.md')]}
    known = probe._seeds((), kinds, held, seed=0)
    pooled = list(probe._pooled(name, kinds, known, held, seed=0))
    assert len(pooled) >= len(pool)
    assert all(case.args[parameter] == value for case in pooled)
    drawn = probe._generated(name, kinds, known, count=200, seed=0)
    assert any(case.args[parameter] != value for case in drawn)


def test_corpus_case_checks_a_file_at_its_own_path() -> None:
    """A corpus case gives the parameter a kind locates its text by the path of the file the text comes from, and a drawn case draws it.

    So each index of a pool is checked as an index and each page as a
    page, a path that holds a colon and a space among them.
    """
    kinds = inputs.PARAMETERS['lint_file']
    pool = [
        ('# A\n\n[[b|b]]: The b.\n\n***\n', 'small: _index.md'),
        ('# A\n\n[[c|c]]: The c\n\n***\n', 'small: a/_index.md'),
        ('---\nname: b\ndesc: A b.\n---\n\n# B\n', 'small: a/b.md'),
        ('---\nname: c\n---\n\n# C\n', 'small: notes: c.md'),
    ]
    held = {inputs.INDEXES: pool}
    known = probe._seeds((), kinds, held, seed=0)
    pooled = list(probe._pooled('lint_file', kinds, known, held, seed=0))
    assert [(case.args['text'], case.origin) for case in pooled] == pool
    paths = ['_index.md', 'a/_index.md', 'a/b.md', 'notes: c.md']
    assert [case.args['path'] for case in pooled] == paths
    assert all(case.args['planned'] == case.args['text'] for case in pooled)
    assert all(case.args['format'] == inputs._DEFAULT_FORMAT for case in pooled)
    drawn = probe._generated('lint_file', kinds, known, count=200, seed=0)
    assert all(case.args['path'] in inputs._LINTED_PATHS for case in drawn)


@pytest.mark.parametrize(
    ('name', 'parameter', 'chain'),
    [
        ('parse_regions', 'masked', ['mask_code']),
        ('no_lint_lines', 'masked', ['mask_code']),
        ('escaped_wikilink_lines', 'masked', ['mask_code']),
        ('hyphen_dangle_lines', 'masked', ['mask_code']),
        ('wrapped_marker_lines', 'masked', ['mask_code']),
        ('mask_comments', 'text', ['mask_code']),
        ('mask_indented_code', 'text', ['mask_code', 'mask_comments']),
    ],
)
def test_corpus_case_gives_a_scan_the_index_as_lint_masks_it(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
    name: str,
    parameter: str,
    chain: list[str],
) -> None:
    """A corpus case gives a scan, or a mask after the first, what v1's masks make of an index.

    Each mask of the chain is asked of the reference side in turn, as
    ``lint`` puts a page through them, so every index reaches the scan in
    the form ``lint`` gives it. ``wrapped_marker_lines`` reads the index
    itself as the raw text, and a drawn case draws that text beside the
    masked one.
    """
    kinds = inputs.PARAMETERS[name]
    index = '# A\n\n`[[a|b]]` <!-- c -->\n\n    code\n- item\n  more\n'
    held = {inputs.INDEXES: [(index, 'small: a.md')]}
    reference = probe.Probe(
        engine,
        work=tmp_path / 'probe',
        python=_python(engine),
        counterparts=probe.counterparts(named),
    )
    known = probe._seeds((), kinds, held, seed=0)
    (pooled,) = probe._pooled(name, kinds, known, held, seed=0, reference=reference)
    masked = index
    for mask in chain:
        asked = probe.Case(name=mask, args={'text': masked}, source=probe.GENERATED)
        (answer,) = reference.ask([asked])
        masked = answer['returned']
    assert masked != index
    assert pooled.args[parameter] == masked
    if name == 'wrapped_marker_lines':
        assert pooled.args['text'] == index
        drawn = probe._generated(name, kinds, known, count=200, seed=0)
        assert any(case.args['text'] != case.args['masked'] for case in drawn)


@_needs_git
def test_function_given_no_corpus_case_is_a_finding(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """On corpora, a function with a row is given a block or an index of theirs.

    The row of a function that reads a block states its parameter as a
    plain text, so no block of the corpus is put to it: a finding. A
    function the run names as one that takes no block and no index is not
    held to it.
    """
    parameters = {
        'read_frontmatter_name': {'frontmatter': inputs.TEXT},
        'quote': {'value': inputs.LINE},
    }
    second = _engine(tmp_path, engine, named, listed=list(parameters))
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        corpora=[_wiki(tmp_path)],
        parameters=parameters,
        unpooled=['quote'],
        work=tmp_path / 'work',
    )
    detail = 'no parameter was given a block or an index of a corpus'
    assert result.findings == (
        probe.Finding('unpooled', 'read_frontmatter_name', detail),
    )


@_needs_git
def test_pattern_built_for_a_key_is_given_the_blocks_of_a_corpus(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A pattern whose row names a pool is put to every value of the pool.

    A block of a corpus keeps its bytes, and half such cases take a key the
    block holds, so the pattern built for the key finds its field. A
    pattern with no row of its own takes no block, and that is no finding.
    """
    builds = 'KEY_LINE[^\\S\\n]*(.*)$'
    rewrites = list(probe.patterns(named)['key_value'].home.rewrite)
    patterns = {'LINK_ROW': {}, 'key_value': {'builds': builds, 'rewrites': rewrites}}
    second = _engine(tmp_path, engine, named, listed=[], patterns=patterns)
    rows = {'key_value': {'text': inputs.BLOCK, 'key': inputs.KEY}}
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        corpora=[_wiki(tmp_path)],
        parameters={**inputs.PARAMETERS, **rows},
        seed=3,
        work=tmp_path / 'work',
    )
    assert (result.findings, result.differences) == ((), ())
    functions = result.report['functions']
    assert functions['key_value']['cases'][probe.CORPUS] == 3
    assert functions['key_value']['matched'] > 0
    assert functions['LINK_ROW']['cases'][probe.CORPUS] == 0


@_needs_git
def test_character_table_is_held_at_every_code_point(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """A character table an engine answers for is what the interpreter holds.

    The engine answers for a set and for a mapping over every code point.
    The mapping is the interpreter's. The set lacks two code points, so it
    shows as one difference that names the first of them.
    """
    second = _engine(
        tmp_path,
        engine,
        named,
        listed=['WHITESPACE', 'DECIMAL_VALUE'],
        tables={'WHITESPACE': [0x85, 0x3000], 'DECIMAL_VALUE': []},
    )
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        work=tmp_path / 'work',
    )
    assert result.findings == ()
    (item,) = result.differences
    assert item.case.name == 'WHITESPACE'
    assert item.case.args == {'first': 0, 'last': 0x10FFFF}
    assert item.detail == 'U+0085, the first of 2 code points'
    cases = {name: tally['cases'] for name, tally in result.report['functions'].items()}
    assert cases['DECIMAL_VALUE'][probe.TABLES] == 1


@_needs_git
def test_given_requests_are_cases_of_their_own(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
) -> None:
    """Each request a run is given is a case of its own source.

    The engine answers one of the two requests otherwise: it shows as a
    difference with the line of the file it comes from, and both count as
    given, beside the cases drawn for the function.
    """
    requests = [
        {'name': 'yaml_events', 'args': {'text': 'a: b'}},
        {'name': 'yaml_events', 'args': {'text': '!<%C0%80> a'}},
    ]
    given = [
        probe.Case(**request, source=probe.GIVEN, origin=f'requests: line {number}')
        for number, request in enumerate(requests, start=1)
    ]
    other = {'returned': [['UnicodeDecodeError', [192, 128], 0, 2]]}
    second = _engine(
        tmp_path, engine, named, listed=['yaml_events'], edits=[(requests[1], other)]
    )
    result = probe.run(
        reference=engine,
        engine=second,
        python=_python(engine),
        named=named,
        cases=5,
        given=given,
        work=tmp_path / 'work',
    )
    assert result.findings == ()
    (item,) = result.differences
    assert (item.case.source, item.case.origin) == (probe.GIVEN, 'requests: line 2')
    assert item.got == other
    assert result.report['functions']['yaml_events']['cases'] == {
        **dict.fromkeys(probe.SOURCES, 0),
        'generated': 5,
        'given': 2,
    }


@pytest.mark.parametrize(
    ('listed', 'only', 'name'),
    [
        (['yaml_events'], [], 'nfc'),
        (['yaml_events', 'nfc'], ['yaml_events'], 'nfc'),
        (['WHITESPACE'], [], 'WHITESPACE'),
    ],
    ids=['unanswered', 'left-out', 'table'],
)
@_needs_git
def test_given_request_for_a_function_the_run_does_not_compare_is_refused(
    tmp_path: pathlib.Path,
    engine: side.Side,
    named: formatmap.Map,
    listed: Sequence[str],
    only: Sequence[str],
    name: str,
) -> None:
    """A given request must name a function the run compares case by case.

    One the engine does not answer for, one ``only`` leaves out and a
    character table, which is compared whole, are each refused before a
    case is asked.
    """
    second = _engine(tmp_path, engine, named, listed=listed, tables={name: []})
    given = [probe.Case(name=name, args={}, source=probe.GIVEN)]
    with pytest.raises(ValueError, match=f'names {name!r}'):
        probe.run(
            reference=engine,
            engine=second,
            python=_python(engine),
            named=named,
            only=only,
            given=given,
            work=tmp_path / 'work',
        )


@pytest.mark.usefixtures('_bound_recording')
@_needs_git
def test_probe_command_compares_v1_with_itself(
    tmp_path: pathlib.Path,
    capsys: pytest.CaptureFixture[str],
) -> None:
    """The command records v1's format tests and holds v1 to itself.

    Every call of the chosen functions that the tests make is a case, and
    so are the cases drawn for the functions with a row of parameters. The
    result file states the sides, the seed and the cases by source, and a
    run that shows nothing removes its work folder.
    """
    out = tmp_path / 'out'
    argv = ['probe', '--name', 'quote', '--name', 'format_link', '--cases', '20']
    code = cli.main([*argv, '--work', f'{tmp_path / "work"}', '--out', f'{out}'])
    printed = capsys.readouterr().out
    assert code == 0, printed
    document = json.loads((out / 'probe.json').read_text(encoding='utf-8'))
    assert [item['name'] for item in document['sides']] == ['oracle']
    assert (document['seed'], document['drawn']) == (0, 20)
    functions = document['functions']
    assert functions['quote']['cases'][probe.SUITE] > 0
    assert functions['format_link']['cases'][probe.GENERATED] == 20
    assert (document['findings'], document['differences']) == ([], [])
    assert 'probe: oracle: 2 functions' in printed
    assert 'probe: 0 differences' in printed
    assert not (tmp_path / 'work' / 'probe').exists()


@pytest.mark.usefixtures('_bound_recording')
@_needs_git
def test_probe_command_fails_on_an_engine_that_differs(
    tmp_path: pathlib.Path,
    capsys: pytest.CaptureFixture[str],
    engine: side.Side,
    named: formatmap.Map,
    unrouted: None,
) -> None:
    """The command exits 1 on a difference, prints it and keeps its work folder.

    The engine is a side the sides file declares. Its probe answers for one
    character table, which lacks a code point the interpreter holds.
    """
    second = _engine(
        tmp_path,
        engine,
        named,
        listed=['WHITESPACE'],
        tables={'WHITESPACE': [0x3000]},
    )
    sides = tmp_path / 'sides.toml'
    sides.write_text(f'[standin]\nargv = {json.dumps(second.argv)}\n', encoding='utf-8')
    argv = ['probe', '--engine', 'standin', '--sides', f'{sides}', '--cases', '0']
    out = tmp_path / 'out'
    code = cli.main([*argv, '--work', f'{tmp_path / "work"}', '--out', f'{out}'])
    printed = capsys.readouterr().out
    assert code == 1, printed
    assert 'probe: standin: 1 functions, 1 cases' in printed
    assert 'probe: WHITESPACE: 1 difference\n' in printed
    assert '  tables: U+3000, the first of 1 code points\n' in printed
    assert 'probe: 1 difference\n' in printed
    document = json.loads((out / 'probe.json').read_text(encoding='utf-8'))
    assert document['findings'] == []
    (item,) = document['differences']
    assert item['case']['name'] == 'WHITESPACE'
    assert (tmp_path / 'work' / 'probe').is_dir()


@pytest.mark.usefixtures('_bound_recording')
@_needs_git
def test_one_seed_asks_an_engine_the_same_requests_on_every_run(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
    engine: side.Side,
    named: formatmap.Map,
    unrouted: None,
) -> None:
    """Two runs of the command from one seed ask an engine the same requests.

    The calls v1's format tests make of the function hold stamps v1 wrote
    during the tests, and a draw changes the values of those calls. Each
    run records the tests under one fixed clock, so the second run, a
    moment later, records the same calls and draws the same cases.
    """
    row = {'frontmatter': inputs.BLOCK, 'now': inputs.LINE}
    rows = {'restamp_updated': row, 'restamp_updated_checked': row}
    monkeypatch.setattr(inputs, 'PARAMETERS', rows)
    asked = []
    for number in (1, 2):
        folder = tmp_path / f'run {number}'
        folder.mkdir()
        log = folder / 'requests.jsonl'
        listed = ['restamp_updated', 'restamp_updated_checked']
        second = _engine(folder, engine, named, listed=listed, log=log)
        sides = folder / 'sides.toml'
        sides.write_text(
            f'[standin]\nargv = {json.dumps(second.argv)}\n', encoding='utf-8'
        )
        argv = ['probe', '--engine', 'standin', '--sides', f'{sides}', '--cases', '50']
        folders = ['--work', f'{folder / "work"}', '--out', f'{folder / "out"}']
        code = cli.main([*argv, *folders])
        assert code == 0, capsys.readouterr().out
        asked.append(log.read_text(encoding='utf-8').splitlines())
    first, second = asked
    assert first == second
    # the recorded calls, with the stamps of the fixed clock, and the 50 drawn
    assert len(first) > 50
    assert any(f'updated: {cli._NOW}' in line for line in first)


@pytest.mark.usefixtures('_bound_recording')
@_needs_git
def test_probe_command_holds_every_waiting_name_of_a_ported_crate(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
    engine: side.Side,
    named: formatmap.Map,
    unrouted: None,
) -> None:
    """Under ``--every`` the command fails on each waiting name of a ported crate.

    The list of ported crates names the format crate alone, and the engine
    answers for one function of it, so each other function of the crate is
    an ``unported`` finding, while a function of a crate still being ported
    waits. Without ``--every`` the same engine passes.
    """
    path = tmp_path / 'ported.toml'
    path.write_text(
        'commands = ["--version"]\ncrates = ["wiki_format"]\n', encoding='utf-8'
    )
    monkeypatch.setattr(ported, 'PATH', path)
    second = _engine(tmp_path, engine, named, listed=['quote'])
    sides = tmp_path / 'sides.toml'
    sides.write_text(f'[standin]\nargv = {json.dumps(second.argv)}\n', encoding='utf-8')
    argv = ['probe', '--engine', 'standin', '--sides', f'{sides}', '--cases', '0']
    printed = {}
    for every in ([], ['--every']):
        out = tmp_path / f'out{len(every)}'
        folders = ['--work', f'{tmp_path / f"work{len(every)}"}', '--out', f'{out}']
        code = cli.main([*argv, *every, *folders])
        printed[bool(every)] = capsys.readouterr().out
        assert code == len(every), printed[bool(every)]
    lines = printed[True].splitlines()
    detail = 'one of the functions, of wiki_format, which is ported'
    assert f'  unported: unquote: {detail}' in lines
    assert not any(line.startswith('  unported: translate:') for line in lines)
    assert 'unported' not in printed[False]


@pytest.mark.parametrize(
    ('argv', 'message'),
    [
        (
            ['--name', 'no_such_function'],
            "answers for no function named 'no_such_function'",
        ),
        (['--every'], '--every holds an engine to the format map'),
        (['--engine', 'oracle'], "--engine names 'oracle', the side v1 runs as"),
        (['--seed', '1', '--fresh'], '--fresh draws the seed'),
        (['--engine', 'no-such-side'], "No side is named 'no-such-side'"),
        (['--pages'], '--pages reads the pages of the corpora'),
    ],
    ids=['name', 'every', 'reference', 'seed', 'side', 'pages'],
)
@pytest.mark.usefixtures('_bound_recording')
@_needs_git
def test_probe_command_refuses_what_compares_nothing(
    tmp_path: pathlib.Path,
    capsys: pytest.CaptureFixture[str],
    argv: Sequence[str],
    message: str,
) -> None:
    """A run that would compare nothing exits 2 with the reason."""
    folders = ['--work', f'{tmp_path / "work"}', '--out', f'{tmp_path / "out"}']
    with pytest.raises(SystemExit) as raised:
        cli.main(['probe', *argv, *folders])
    assert raised.value.code == 2
    assert message in capsys.readouterr().err


@pytest.mark.parametrize(
    'line',
    ['no json', '["yaml_events", {}]', '{"name": "nfc"}', '{"name": 1, "args": {}}'],
    ids=['text', 'list', 'no-args', 'name'],
)
def test_probe_command_refuses_a_file_of_requests_it_cannot_read(
    tmp_path: pathlib.Path,
    capsys: pytest.CaptureFixture[str],
    line: str,
) -> None:
    """A line of the file that is no request exits 2 and names the line."""
    requests = tmp_path / 'requests.jsonl'
    requests.write_text(f'{{"name": "nfc", "args": {{"text": "a"}}}}\n{line}\n')
    folders = ['--work', f'{tmp_path / "work"}', '--out', f'{tmp_path / "out"}']
    with pytest.raises(SystemExit) as raised:
        cli.main(['probe', '--requests', f'{requests}', *folders])
    assert raised.value.code == 2
    assert 'Line 2 of' in capsys.readouterr().err
