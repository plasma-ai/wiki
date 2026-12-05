"""Functions for the function differential.

A second engine ports v1's functions one for one, and its probe answers for
one function at a time (``wiki _probe``). The differential puts each function
the probe answers for to the same arguments on both engines and compares
what they return: v1's function, or Python's own, in the interpreter of the
reference side (``parity/plugins/parity_probe.py``), and the engine's through
its probe. The arguments come from five sources: the calls v1's format tests
make, cases drawn from a seed, the blocks and the indexes of the corpora,
every code point for the character tables, and the requests of a file a run
is given.

An engine also answers for each pattern v1 hands to ``re``, under the name
the format map gives the pattern's text. Behind such a name stands the text
itself: the reference side runs it under ``re`` on the text of each case,
and the spans and the groups the engine finds are held to what ``re`` finds.

:class:`Probe` asks one side, :func:`hold` holds what an engine's probe
lists to the format map, and :func:`run` makes the whole comparison.
"""

from __future__ import annotations

import base64
import dataclasses
import itertools
import json
import os
import pathlib
import random
import re
import shutil
import string
import subprocess
from collections.abc import Callable, Collection, Iterable, Iterator, Mapping, Sequence
from typing import Any, Optional, Union

from . import fixtures, formatmap, inputs, replay, side, snapshot, tables, tzif
from .classify import Judge
from .formatmap import Map
from .inputs import Kind
from .routing import Route
from .runner import Corpus
from .side import Side

__all__ = []

#: the sources of the cases a function is put to
SUITE = 'suite'
GENERATED = 'generated'
CORPUS = 'corpus'
TABLES = 'tables'
GIVEN = 'given'
UNSET = 'unset'
TZDATA = 'tzdata'
SOURCES = (SUITE, GENERATED, CORPUS, TABLES, GIVEN, UNSET, TZDATA)

# the hash seeds the reference side answers under: the first gives what is
# expected, and with no second engine the second is compared with it
_SEEDS = ('1', '2')
# the script a v1 side answers through, which its interpreter runs from the
# folder of the modules it loads
_SCRIPT = pathlib.Path(__file__).parent / 'plugins' / 'parity_probe.py'
# the module whose functions the recorder records the calls of
_RECORDED = 'wiki.core.format'
# the function that cuts the frontmatter block from a file
_EXTRACT = 'extract_frontmatter'
# the functions of the reference side that run a pattern text under `re`,
# and that escape a key as v1 does where it builds a pattern for one
_SPANS = 'pattern_spans'
_ESCAPE = 're_escape'
# the parameters every pattern built for a key has: the text it runs over,
# which is the one parameter of any other pattern, and the key
_TEXT = 'text'
_KEY = 'key'
# what an answer for a pattern built for a key holds besides its operations:
# the text the engine built
_BUILT = 'pattern'
# the piece v1 puts in each brace of a template of the format map, by the
# Rust path of the piece's row: a brace that names a local of v1's names the
# piece the local holds, and two hold a piece or another by the arguments of
# the case; the key escaped stands in the brace `spelled`
_KEY_PATTERN = 'wiki_format::patterns::key_pattern'
_PIECES: Mapping[str, Callable[[Mapping[str, Any]], str]] = {
    '_key_pattern(key)': lambda args: _KEY_PATTERN,
    'key_line': lambda args: _KEY_PATTERN,
    'FIELD_EXTENT': lambda args: 'wiki_format::patterns::FIELD_EXTENT',
    '_VALUED_EXTENT': lambda args: 'wiki_format::patterns::VALUED_EXTENT',
    'opener': lambda args: (
        'wiki_format::patterns::KEY_OPENER'
        if args.get(_KEY) is None
        else 'wiki_format::patterns::key_opener'
    ),
    'items': lambda args: (
        'wiki_format::patterns::ITEM_ARM' if args.get('items') else ''
    ),
}
_SPELLED = 'spelled'
# arguments of a case under which each brace above names, between them, every
# piece it can
_EITHER: tuple[Mapping[str, Any], ...] = ({}, {_KEY: '', 'items': True})
# the letter of each flag a row of the format map may state for a pattern the
# reference side runs, in the order an engine lists them
_LETTERS = {'IGNORECASE': 'i', 'MULTILINE': 'm', 'DOTALL': 's', 'VERBOSE': 'x'}
#: the answers of a probe that are findings and no outcome of a call
FINDINGS = frozenset({'unformed', 'invalid'})

# how an engine spells the path of a method whose `impl` is written outside
# the module of its type: the module, then the type, then the method
_METHOD = re.compile(r'(?:\w+::)+<impl ((?:\w+::)+\w+)>::(\w+)')
# how many cases are asked in one run of a probe
_BATCH = 20_000
# how many differences of one function a result holds whole
_SHOWN = 20
# how many deaths of an engine's probe end the asking of one function: each
# shows whole, and a probe that dies on most of its requests is not started
# again for every one of them
_DEATHS = 20
# how many values of a pool the draws of a parameter may change
_SAMPLE = 256
# how many texts of the recorded calls the draws of a pattern's text may change
_TEXTS = 1_024
# how many bytes of a dead probe's stderr a difference quotes
_TAIL = 2_000
# seconds one run of a probe may take -- a run this long has hung
_TIMEOUT = 3_600
# the last code point
_LAST = 0x10FFFF
# the errors `re` itself raises on a pattern or a replacement it does not
# take, by the names an answer gives them: `re.error` is named
# `PatternError` from Python 3.13 on
_UNCOMPILED = frozenset({'PatternError', 'error', 'OverflowError', 'RecursionError'})
# the error Python's reader of JSON raises for a syntax error
_SYNTAX = 'JSONDecodeError'
# the name of v1's repair as its planners check and write it, whose answer is
# the block repaired, the check's verdict, the findings of the block given and
# of the block written, and whether a planner repairs the block given; and the
# options of the repair, each of which a planner sets
_REPAIRED = 'repaired'
_OPTIONS = ('title', 'category', 'order')
# the folder of a run that holds the zone files its cases draw, the first of the
# search path both sides read zone files on
_ZONES = 'zones'
# how many of the first drawn cases of a function that takes a zone are
# asked again where `PYTHONTZPATH` is not set
_UNSET = 1_000
# how many cases of a function that takes a zone, at most, give the zone the
# keys of the IANA database in turn on the zone files of the `tzdata` package,
# which gives every key one case at least
_TZDATA = 10_000
# what prints the folder of the zone files of the `tzdata` package
_PACKAGED = 'import importlib.resources as r; print(r.files("tzdata") / "zoneinfo")'
# the folder of a run that holds the fixture families a walk is put to
_FAMILIES = 'families'
# the folder of a run that holds the walk's own trees
_TREES = 'trees'
# the folder of a run that holds the fixture families with every index
# deleted, and the words a root's label takes there
_BARE = 'bare'
_BARE_LABEL = 'no indexes'
# the probe's own trees, each the files and links below a wiki's root by
# path, which no fixture family holds: a folder whose index is spelled in
# another case, which a file system that folds case reads as its index and
# one that keeps case as a page (v1's commands on it differ under two hash
# seeds where case folds, so it is no family); and the names a typed name
# resolves among: pages whose names hold a dot, a page beside a folder of its
# stem, one leaf in two folders, a link of a page's stem to another folder,
# to a file and to nothing, a folder an exclude pattern takes out, a folder
# that opens with a dot, and a wiki declared below the root; a wiki
# whose link folders are that tree, a folder that is absent, and a link
# beside the root that leads back into it, which the one path that climbs
# out of its root writes; and a wiki with a link to a folder outside it,
# whose page a row of the index there gives an authored desc
_WALKED: Mapping[str, Mapping[str, Union[bytes, fixtures.Link]]] = {
    'folded': {
        '.wiki/settings.json': b'{}\n',
        '_index.md': b'',
        'area/_Index.md': b'',
        'area/page.md': b'',
    },
    'named': {
        '.wiki/settings.json': b'{"exclude": {"patterns": ["drafts/"]}}\n',
        '_index.md': b'---\nname: Named\n---\n',
        'app.config.md': b'',
        'v1.2.md': b'',
        'team.md': b'',
        'team/_index.md': b'',
        'team/eng/oncall.md': b'',
        'team/eng/Guide.md': b'',
        'team/guide.md': b'',
        'docs/guide.md': b'',
        'docs/oncall.md.md': b'',
        'same/real/_index.md': b'',
        'same/note.md': b'',
        'same/note': fixtures.Link('real'),
        'same/file.md': b'',
        'same/file': fixtures.Link('../app.config.md'),
        'same/gone.md': b'',
        'same/gone': fixtures.Link('missing'),
        'drafts/page.md': b'',
        '.hidden/page.md': b'',
        'inner/.wiki/settings.json': b'{}\n',
        'inner/area/page.md': b'',
    },
    'aliased': {
        '.wiki/settings.json': (
            b'{"links": {"external": ["../named", "../absent", "../aliased-link"]}}\n'
        ),
        '_index.md': b'',
        'page.md': b'',
        '../aliased-link': fixtures.Link('aliased'),
    },
    'linked': {
        '.wiki/settings.json': b'{}\n',
        '_index.md': b'',
        'out': fixtures.Link('../linked-outside'),
        '../linked-outside/area/_index.md': (
            b'---\nname: area\n---\n\n# area\n\n[[out/area/page|page]]: Kept.\n\n***\n'
        ),
        '../linked-outside/area/page.md': b'---\nname: page\ndesc: Outside.\n---\n',
    },
}
# the folders of the probe's own trees that a walk starts from below a link
# out of the root, which no walk of the root reaches
_THROUGH: Mapping[str, Sequence[str]] = {'linked': ('out', 'out/area')}
# the folder below a root that a walk is put to as one that is not there
_MISSING = 'no such folder'


@dataclasses.dataclass(frozen=True)
class Case:
    """One call a function is put to.

    Attributes:
        name: The name the probe answers for the function under.
        args: The argument of every parameter, by name, as JSON data.
        source: One of :data:`SOURCES`.
        origin: Where the case comes from: the test that made the call, the
            number of the draw, the corpus and the file, or the line of the
            file of requests.

    """

    name: str
    args: Mapping[str, Any]
    source: str
    origin: str = ''


@dataclasses.dataclass(frozen=True, order=True)
class Finding:
    """One way a run is not the expected one, other than a difference.

    Attributes:
        kind: ``listing`` (a probe names a function twice); ``counterpart``
            (an engine answers for a function that nothing of v1 stands
            behind); ``home`` (an engine's function is not where the format
            map sends it); ``unchecked`` (an engine answers for a writer of
            a block, and not for a name that checks it); ``unloadable`` (the
            reference side's own repair, of a block a planner repairs under
            the planner's options, writes a block the strict reader rejects
            where it accepts the block given and its check says the repair
            breaks nothing); ``unported`` (a
            function the format map or the routing table names is not
            answered, under ``every``); ``routed`` (the routing table sends
            a test to a function the engine does not answer for);
            ``parameters`` (the parameters
            :data:`parity.inputs.PARAMETERS` states for a function are not
            those of v1's); ``ungenerated`` (an answered function has no
            such row, so no case is drawn for it); ``unbound`` (a recorded
            call is one v1's signature does not take); ``unformed`` (an
            argument of a recorded call, or a value v1 returns, has no
            JSON form); ``unheld`` (an argument of a recorded call holds a
            text the engine cannot hold); ``invalid`` (a probe does not
            take a request); ``identity`` (a run of the engine's probe
            left no record of the engine it is); ``exit`` (a probe that
            answered every request ended with a failure); ``unasked`` (an
            engine's probe died so often on the cases of a function that
            the rest were not asked); ``unpooled`` (a function was given
            no block and no index of the corpora, and
            :data:`parity.inputs.UNPOOLED` does not name it); ``literal``
            (the text or the flags an engine lists for a pattern are not
            those of its row of the format map); ``operations`` (the
            operations an engine lists for a pattern are not those of its
            row, or an answer does not hold the ones it lists);
            ``template`` (a text an engine built for a key is not the one
            v1 builds for it, or the template of a pattern holds a brace
            the run puts no piece in); ``unmatched`` (no drawn case of a
            pattern held a match); or ``library`` (the text or the flags a
            row of the format map states for a pattern of the loader are
            not those the installed loader holds, or the loader holds a
            pattern no row states).
        subject: The function.
        detail: What was found.

    """

    kind: str
    subject: str
    detail: str = ''


@dataclasses.dataclass(frozen=True)
class Difference:
    """One case two sides answer differently.

    Attributes:
        case: The case.
        expected: The answer of the reference side.
        got: The answer of the other side: of the engine, or of the
            reference side under another hash seed.
        detail: Where a character table differs, which stands for the two
            answers; empty for any other case.

    """

    case: Case
    expected: Mapping[str, Any]
    got: Mapping[str, Any]
    detail: str = ''


@dataclasses.dataclass(frozen=True)
class Result:
    """What one run of the differential found.

    Attributes:
        findings: Every finding, sorted.
        differences: The differences, at most a fixed number for each
            function; the report counts them all.
        report: The run as JSON data: the functions with the cases each
            was put to by source, and what waits for an engine.

    """

    findings: tuple[Finding, ...]
    differences: tuple[Difference, ...]
    report: Mapping[str, Any]


@dataclasses.dataclass(frozen=True)
class Stated:
    """One pattern of v1 that an engine answers for, as the format map states it.

    Attributes:
        pattern: The pattern text and where v1 names it.
        home: Where the format map sends it.
        flags: The letters of the flags the text is compiled under, in the
            order ``i``, ``m``, ``s``, ``x``.
        pieces: The text of every piece of the format map, by the Rust
            path of its row, for a template to be built from.

    """

    pattern: formatmap.Pattern
    home: formatmap.Home
    flags: str
    pieces: Mapping[str, formatmap.Pattern]

    @property
    def built(self: Stated) -> bool:
        """Whether the engine builds the text for a key, so each answer states it."""
        return self.pattern.form == 'template'

    def unknown(self: Stated) -> str:
        """Return a brace of the template, or of a piece in it, that names no piece; empty for none."""
        texts = [self.pattern.text]
        while texts:
            for _, field, _, _ in string.Formatter().parse(texts.pop()):
                if (field is None) or (field == _SPELLED):
                    continue
                if field not in _PIECES:
                    return field
                paths = {_PIECES[field](args) for args in _EITHER} - {''}
                if not paths <= set(self.pieces):
                    return field
                texts.extend(
                    self.pieces[path].text
                    for path in paths
                    if self.pieces[path].form == 'template'
                )
        return ''

    def text(self: Stated, args: Mapping[str, Any], spelled: str) -> str:
        """Return the text v1 builds for the arguments of a case.

        Each brace of the template holds the piece v1 puts there, and a
        brace of a piece the key as ``re.escape`` spells it, ``spelled``.
        """
        return _built(self.pattern.text, args, spelled, self.pieces)

    def rewritten(self: Stated, text: str) -> str:
        """Return the text the engine runs where v1 runs ``text``: with the piece the row rewrites put the row's way."""
        if not self.home.rewrite:
            return text
        piece, replacement = self.home.rewrite
        return text.replace(piece, replacement)


class Probe:
    """The probe of one side, ready to be asked."""

    def __init__(
        self: Probe,
        item: Side,
        *,
        work: pathlib.Path,
        python: Optional[pathlib.Path] = None,
        counterparts: Optional[Mapping[str, str]] = None,
        seed: str = '',
        temp: Optional[pathlib.Path] = None,
        tzpath: str = '',
    ) -> None:
        """Initialize the probe.

        Args:
            item: The side.
            work: New folder for the requests, the answers and a scratch
                home.
            python: The interpreter of a v1 side, which answers through
                the script that interpreter runs. ``None`` for any other
                side, which answers through its own command line, as
                ``_probe``.
            counterparts: The function of v1 behind each name, for a v1
                side, from :func:`counterparts`.
            seed: The hash seed a v1 side answers under.
            temp: The folder for temporary files, as ``TMPDIR`` names it,
                where a function of the file system builds its trees. The
                sides of a run share one, so that a path that climbs out of
                a tree reaches the same folders on each. ``None`` for the
                one the side finds by itself.
            tzpath: The folders a zone file is looked for in, as
                ``PYTHONTZPATH`` names them; the sides of a run share them, so
                that a key names one file on each. Empty for those the side
                finds by itself.

        """
        self.item = item
        self.scripted = python is not None
        self.findings: set[Finding] = set()
        self._work = work
        self._runs = itertools.count()
        home = work / 'home'
        home.mkdir(parents=True)
        self._home = home
        self.env = side.environment(item, home, now='')
        del self.env['WIKI_FREEZE_TIME']
        if temp is not None:
            self.env['TMPDIR'] = f'{temp}'
        if tzpath:
            self.env['PYTHONTZPATH'] = tzpath
        self._command: tuple[str, ...] = (*item.argv, '_probe')
        if python is not None:
            names = work / 'names.json'
            names.write_text(json.dumps(counterparts or {}), encoding='utf-8')
            self._command = (f'{python}', f'{_SCRIPT}', f'{names}')
            self.env['PYTHONHASHSEED'] = seed

    def listing(self: Probe) -> dict[str, dict[str, Any]]:
        """Return what the probe lists for each function it answers for.

        Raises:
            RuntimeError: If the probe does not list its functions.

        """
        lines, code, error = self._run(['--list'], [])
        if code != 0:
            raise RuntimeError(
                f'Side {self.item.name!r}: the probe did not list its functions'
                f' (exit {code}): {error!r}'
            )
        listed: dict[str, dict[str, Any]] = {}
        for line in lines:
            if line['name'] in listed:
                self.findings.add(Finding('listing', line['name'], 'listed twice'))
            listed[line['name']] = line
        return listed

    def ask(
        self: Probe,
        cases: Sequence[Case],
        *,
        deaths: Optional[int] = None,
    ) -> list[dict[str, Any]]:
        """Return the answer of the probe to each case.

        A probe that ends before it has answered every request died on the
        first one it left: that case is answered ``died``, with the exit
        code and the end of stderr, and the cases after it are asked again.

        Args:
            cases: The cases.
            deaths: How many deaths end the asking, so that the cases after
                the last of them have no answer; ``None`` asks every case.

        Raises:
            RuntimeError: If a v1 side's probe dies, or if a probe answers
                more often than it is asked.

        """
        answers: list[dict[str, Any]] = []
        died = 0
        while (len(answers) < len(cases)) and (died != deaths):
            left = cases[len(answers) :]
            requests = [{'name': case.name, 'args': case.args} for case in left]
            lines, code, error = self._run([], requests)
            answers.extend(lines)
            if len(lines) < len(left):
                if self.scripted:
                    raise RuntimeError(
                        f'Side {self.item.name!r}: the probe died (exit {code}): {error!r}'
                    )
                answers.append({'died': code, 'stderr': error})
                died += 1
            elif code != 0:
                self.findings.add(
                    Finding('exit', left[-1].name, f'exit {code}: {error}')
                )
        return answers

    def library(self: Probe) -> list[dict[str, Any]]:
        """Return each pattern of the loader a v1 side reads a block with.

        Each is an object of ``library``, where the loader holds it, its
        text as ``pattern`` and its ``flags`` as letters.

        Raises:
            RuntimeError: If the probe does not list the patterns.

        """
        lines, code, error = self._run(['--library'], [])
        if code != 0:
            raise RuntimeError(
                f'Side {self.item.name!r}: the probe did not list the patterns of'
                f' its loader (exit {code}): {error!r}'
            )
        return lines

    def bind(self: Probe, calls: Sequence[Mapping[str, Any]]) -> list[dict[str, Any]]:
        """Return the request that makes each recorded call, from a v1 side."""
        return self._whole(['--bind'], calls)

    def blocks(self: Probe, paths: Sequence[pathlib.Path]) -> list[dict[str, Any]]:
        """Return the frontmatter block of each file, as a v1 side cuts it."""
        return self._whole(['--blocks'], [f'{path}' for path in paths])

    def _whole(self: Probe, options: Sequence[str], lines: Sequence[Any]) -> list[Any]:
        """Return the answers of one run that must answer every line.

        Raises:
            RuntimeError: If the run fails or leaves a line unanswered.

        """
        answers, code, error = self._run(options, lines)
        if (code != 0) or (len(answers) != len(lines)):
            raise RuntimeError(
                f'Side {self.item.name!r}: the probe failed under {options!r}'
                f' (exit {code}): {error!r}'
            )
        return answers

    def _run(
        self: Probe,
        options: Sequence[str],
        lines: Sequence[Any],
    ) -> tuple[list[Any], int, str]:
        """Run the probe on ``lines`` and return its answers, exit code and stderr.

        The folder of the run is removed once its files are read: a result
        holds each case that differs with both answers, and a run of many
        cases would otherwise keep every request it wrote.

        Raises:
            RuntimeError: If the probe runs past ``_TIMEOUT``, which keeps the
                folder of the run with its requests and the one the probe
                hung on, or writes more lines than it reads, or a line that
                is no JSON.

        """
        folder = self._work / f'{next(self._runs)}'
        folder.mkdir()
        asked = folder / 'in.jsonl'
        with open(asked, 'w', encoding='utf-8') as handle:
            for line in lines:
                handle.write(json.dumps(line) + '\n')
        env = dict(self.env)
        trace = folder / 'trace'
        if self.item.identity and not self.scripted:
            env[side.TRACE] = f'{trace}'
        try:
            with (
                open(asked, 'rb') as stdin,
                open(folder / 'out.jsonl', 'wb') as stdout,
                open(folder / 'err.txt', 'wb') as stderr,
            ):
                done = subprocess.run(
                    [*self._command, *options],
                    cwd=self._home,
                    env=env,
                    stdin=stdin,
                    stdout=stdout,
                    stderr=stderr,
                    timeout=_TIMEOUT,
                )
        except subprocess.TimeoutExpired:
            # each answer is flushed as it is written, so the first request
            # with none is the one the probe hung on
            answered = (folder / 'out.jsonl').read_bytes().count(b'\n')
            stopped = f'Side {self.item.name!r}: the probe ran past {_TIMEOUT:,} s'
            if answered >= len(lines):
                raise RuntimeError(
                    f'{stopped} after it answered all {len(lines):,} requests'
                    f' and was stopped; the requests are kept in {asked}'
                ) from None
            hung = folder / 'hung.jsonl'
            hung.write_text(json.dumps(lines[answered]) + '\n', encoding='utf-8')
            raise RuntimeError(
                f'{stopped} on request {answered + 1:,} of {len(lines):,},'
                f' {json.dumps(lines[answered])[:200]}, and was stopped; the'
                f' request is kept in {hung} and all of them in {asked}'
            ) from None
        if (side.TRACE in env) and not side._identified(trace, self.item.identity):
            detail = f'a run left no record of {dict(self.item.identity)}'
            self.findings.add(Finding('identity', self.item.name, detail))
        error = (folder / 'err.txt').read_bytes()[-_TAIL:].decode('utf-8', 'replace')
        written = (folder / 'out.jsonl').read_bytes().splitlines()
        shutil.rmtree(folder)
        answers = []
        for number, line in enumerate(written):
            try:
                answers.append(json.loads(line))
            except ValueError:
                raise RuntimeError(
                    f"Side {self.item.name!r}: line {number + 1} of the probe's"
                    f' answers is no JSON: {line[:200]!r}'
                ) from None
        if (len(answers) > len(lines)) and not {'--list', '--library'} & set(options):
            raise RuntimeError(
                f'Side {self.item.name!r}: the probe wrote {len(answers)} answers'
                f' to {len(lines)} requests.'
            )
        return answers, done.returncode, error


def counterparts(named: Map) -> dict[str, str]:
    """Return the function of v1 behind each probe name of the format map.

    Returns:
        For each function row that names a probe, the name with the
        function's module and name, a colon between them.

    """
    behind = {}
    for qualified, home in named.functions.items():
        if home.probe:
            module, _, name = qualified.rpartition('.')
            behind[home.probe] = f'{module}:{name}'
    return behind


def patterns(named: Map) -> dict[str, Stated]:
    """Return the pattern of v1 behind each probe name of the format map.

    A name stands for a pattern where its row states a text, or a template
    of one, under flags the reference side runs a text under. A name that
    the reference side lists as a function is that function first: a
    pattern a user wrote is held as a function of its own.
    """
    behind = {}
    pieces = {
        path: pattern
        for pattern, home in named.patterns
        if pattern.piece
        for path in home.rust
    }
    for pattern, home in named.patterns:
        names = pattern.flags.split('|') if pattern.flags else []
        if home.probe and all(name in _LETTERS for name in names):
            letters = ''.join(
                letter for name, letter in _LETTERS.items() if name in names
            )
            behind[home.probe] = Stated(
                pattern=pattern, home=home, flags=letters, pieces=pieces
            )
    return behind


def loaded(named: Map, library: Sequence[Mapping[str, Any]]) -> list[Finding]:
    """Hold the rows of the format map for the loader's patterns to the installed loader.

    Every pattern the loader holds has one row, which names where it holds
    it and states its text and its flags, and every such row a pattern.

    Args:
        named: The format map.
        library: What the reference side lists, from :meth:`Probe.library`.

    Returns:
        A finding for each difference.

    """
    findings = []
    rows = {
        pattern.library: pattern for pattern, _ in named.patterns if pattern.library
    }
    held: dict[str, Mapping[str, Any]] = {}
    for line in library:
        if line['library'] in held:
            detail = 'the loader holds two patterns there'
            findings.append(Finding('library', line['library'], detail))
        held[line['library']] = line
    for place, line in held.items():
        row = rows.get(place)
        if row is None:
            detail = f'the loader holds {line["pattern"]!r}, and the map has no row'
            findings.append(Finding('library', place, detail))
            continue
        flags = ''.join(
            letter for name, letter in _LETTERS.items() if name in row.flags.split('|')
        )
        if (row.text != line['pattern']) or (flags != line['flags']):
            detail = (
                f'the loader holds {line["pattern"]!r} under {line["flags"]!r}, and'
                f' the map states {row.text!r} under {flags!r}'
            )
            findings.append(Finding('library', place, detail))
    for place in sorted(set(rows) - set(held)):
        detail = 'the map has a row, and the loader holds no pattern there'
        findings.append(Finding('library', place, detail))
    return findings


def hold(
    listed: Mapping[str, Mapping[str, Any]],
    known: Mapping[str, Mapping[str, Any]],
    named: Map,
    *,
    routes: Mapping[str, Route],
    every: bool = False,
    crates: Optional[Collection[str]] = None,
) -> tuple[list[Finding], dict[str, list[str]]]:
    """Hold what an engine's probe lists to the format map and the routing table.

    Every function the engine answers for needs something of v1 behind it:
    a function of the reference side's probe, a character table, or a
    pattern text of the format map. A function and a pattern of the format
    map must be where their rows send them. A pattern is listed with the
    text and the flags its row states, or with the flags alone where the
    engine builds the text for a key, and with the operations its row
    states. A writer of a block the engine answers for is answered under
    each name that checks it too, which is held to the writer's row. A name
    of the map that the engine does not answer for waits, and so does a row
    of the routing table that sends its tests to the probe and names no
    function, each on the crates its row names.

    Args:
        listed: What the engine's probe lists, from :meth:`Probe.listing`.
        known: What the reference side's probe lists.
        named: The format map.
        routes: The routing table, by test.
        every: Whether a name that waits on a crate of ``crates`` is a
            finding.
        crates: The crates whose port is complete, from
            :func:`parity.ported.load_crates`; every crate when ``None``,
            so a caller that names none gets the strictest reading.

    Returns:
        The findings, and the names that wait: the ``functions`` and the
        ``patterns`` of the format map, the tests ``routed`` to a function
        no row names, and the ``crates`` they wait on.

    """
    findings = []
    homes = {home.probe: home for home in named.functions.values() if home.probe}
    stated = patterns(named)
    checked = _checks(known)
    for name, line in listed.items():
        if (name in known) or (name in _charts()):
            home = homes.get(known.get(name, {}).get('checks', name))
            # a name the reference side answers as a function may stand for
            # rows of patterns a user writes, which state its home
            if (home is None) and (name in stated):
                home = stated[name].home
        elif name in stated:
            home = stated[name].home
            findings.extend(_listed(name, line, stated[name]))
        else:
            home = None
            findings.append(
                Finding('counterpart', name, 'nothing of v1 stands behind it')
            )
        if (home is not None) and (_typed(line.get('rust')) not in home.rust):
            detail = (
                f'at {line.get("rust")}, and the format map names {list(home.rust)}'
            )
            findings.append(Finding('home', name, detail))
    for writer, names in checked.items():
        for name in names:
            if (writer in listed) and (name not in listed):
                detail = f'the probe does not answer for {name}'
                findings.append(Finding('unchecked', writer, detail))
    # the crates each name that may wait is ported in
    owners: dict[str, set[str]] = {}
    rows = [*named.functions.values(), *(home for _, home in named.patterns)]
    for home in rows:
        if home.probe:
            owners.setdefault(home.probe, set()).update(
                path.partition('::')[0] for path in home.rust
            )
    waiting = {
        'functions': sorted(set(homes) - set(listed)),
        'patterns': sorted(
            {home.probe for _, home in named.patterns if home.probe} - set(listed)
        ),
        'routed': [],
    }
    for test, route in sorted(routes.items()):
        if route.to != 'probe':
            continue
        if not route.target:
            waiting['routed'].append(test)
            owners[test] = {route.crate}
        elif route.target not in listed:
            detail = f'{test} is routed to it, and the probe does not answer for it'
            findings.append(Finding('routed', route.target, detail))
    if every:
        for kind, names in waiting.items():
            for name in names:
                ported = sorted(
                    owners[name] if crates is None else owners[name] & set(crates)
                )
                if ported:
                    detail = (
                        f'one of the {kind}, of {", ".join(ported)}, which is ported'
                    )
                    findings.append(Finding('unported', name, detail))
    waiting['crates'] = sorted(
        {
            crate
            for names in waiting.values()
            for name in names
            for crate in owners[name]
        }
    )
    return findings, waiting


def pools(
    corpora: Iterable[Corpus],
    reference: Probe,
    *,
    work: pathlib.Path,
    pages: bool = False,
    roots: bool = False,
    planned: bool = False,
) -> tuple[dict[str, list[tuple[str, str]]], dict[str, dict[str, int]]]:
    """Read the pools of the corpora: blocks, indexes, pages if asked, trees, and roots if asked.

    Each corpus is snapshotted and read from the snapshot, which is removed
    once the pools hold its values. A pool holds a value for every Markdown
    file below the wiki root that is UTF-8 text, outside the folders whose
    names open with a dot: the frontmatter block the reference side cuts
    from the file, where it cuts one, the whole text of an index, and with
    ``pages`` the whole text of every file. The pool of trees holds the
    wiki's exclude patterns beside every path below its root, folders and
    links among them, outside the folders git keeps its own data in, in
    runs of :data:`parity.inputs.TREE_RUN` paths, each run a JSON text of
    ``patterns`` and ``paths``. With ``roots`` the pool of roots holds the
    wiki's root in the snapshot beside the root itself, each folder of the
    first level below it and a folder that is not there, each a JSON text
    of ``root`` and ``scope``, and the snapshot is kept, for the caller to
    remove. With ``planned`` too the pool of plan roots holds those, and
    the same of a second snapshot whose wiki has every index deleted, which
    is kept too.

    Args:
        corpora: The corpora.
        reference: The probe of the reference side, which cuts the blocks.
        work: New folder for the snapshots.
        pages: Whether the pool of pages holds every file's text; empty
            where not.
        roots: Whether the pool of roots holds each wiki's root; empty
            where not.
        planned: Whether the pool of plan roots holds each wiki's root and
            the root of a copy with no index, where ``roots`` is set too;
            empty where not.

    Returns:
        Each pool of :data:`parity.inputs.POOLS` as pairs of a value and
        where it comes from, and for each corpus how many ``files`` were
        read, how many are no text (``unread``), how many values each pool
        of texts took, and how many paths the pool of trees took.

    Raises:
        ValueError: If a wiki's settings give exclude patterns that are no
            list of texts.

    """
    held: dict[str, list[tuple[str, str]]] = {name: [] for name in inputs.POOLS}
    counts = {}
    work.mkdir(parents=True)
    # one snapshot serves every wiki of a checkout
    snapshots: dict[pathlib.Path, pathlib.Path] = {}
    for corpus in corpora:
        if corpus.checkout not in snapshots:
            snapshots[corpus.checkout] = work / corpus.label
            snapshot.snapshot(corpus.checkout, work / corpus.label)
        root = snapshots[corpus.checkout] / corpus.root
        paths = []
        for folder, folders, names in os.walk(root):
            folders[:] = sorted(name for name in folders if not name.startswith('.'))
            for name in sorted(names):
                path = pathlib.Path(folder, name)
                if name.endswith('.md') and not (
                    name.startswith('.') or path.is_symlink()
                ):
                    paths.append(path)
        count = {'files': len(paths), 'unread': 0, **dict.fromkeys(inputs.POOLS, 0)}
        for path, cut in zip(paths, reference.blocks(paths)):
            origin = f'{corpus.label}: {path.relative_to(root).as_posix()}'
            if 'unread' in cut:
                count['unread'] += 1
                continue
            if cut['block']:
                held[inputs.BLOCKS].append((cut['block'], origin))
                count[inputs.BLOCKS] += 1
            if path.name == inputs.INDEX_NAME:
                held[inputs.INDEXES].append((path.read_text(encoding='utf-8'), origin))
                count[inputs.INDEXES] += 1
            if pages:
                held[inputs.PAGES].append((path.read_text(encoding='utf-8'), origin))
                count[inputs.PAGES] += 1
        trees, paths = _trees(corpus, root)
        held[inputs.TREES].extend(trees)
        count[inputs.TREES] = paths
        if roots:
            rooted = _roots(corpus.label, root, levels=1)
            held[inputs.ROOTS].extend(rooted)
            count[inputs.ROOTS] = len(rooted)
        if roots and planned:
            bare = work / _BARE / corpus.label
            bare.parent.mkdir(exist_ok=True)
            snapshot.snapshot(corpus.checkout, bare)
            _unindexed(bare / corpus.root)
            label = f'{corpus.label} ({_BARE_LABEL})'
            unindexed = rooted + _roots(label, bare / corpus.root, levels=1)
            held[inputs.PLAN_ROOTS].extend(unindexed)
            count[inputs.PLAN_ROOTS] = len(unindexed)
        counts[corpus.label] = count
    if not roots:
        for tree in snapshots.values():
            shutil.rmtree(tree)
    return held, counts


def run(
    reference: Side,
    engine: Optional[Side],
    *,
    python: pathlib.Path,
    named: Map,
    formats: Sequence[Mapping[str, Any]] = (),
    corpora: Sequence[Corpus] = (),
    pages: bool = False,
    routes: Optional[Mapping[str, Route]] = None,
    routed: Iterable[str] = (),
    parameters: Optional[Mapping[str, Mapping[str, Kind]]] = None,
    unpooled: Optional[Iterable[str]] = None,
    cases: int = 0,
    seed: int = 0,
    only: Sequence[str] = (),
    given: Sequence[Case] = (),
    every: bool = False,
    crates: Optional[Collection[str]] = None,
    work: pathlib.Path,
) -> Result:
    """Put every function a probe answers for to its cases on two sides.

    With an engine, the reference side under one hash seed answers what is
    expected and the engine's probe is held to it. With none, the reference
    side under a second hash seed takes the engine's place, so a function
    whose answer turns on something its arguments do not hold shows as a
    difference.

    A pattern an engine answers for is put to drawn texts, two in five of
    which hold a text the pattern takes and one in four of which is a run
    of the characters the pattern names, and to the cases a run is given.
    Its row of ``parameters``, if it has one, states what it is put to
    instead: a pattern built for a key needs one, which names the text, the
    key and whatever else the engine builds the pattern from.

    Both sides look for a zone file first in the run's zone folder, where a
    drawn zone file a case names is written before the case is asked; each
    such case is counted under the classes of its file, with whether v1
    refuses the file. The
    first drawn cases of a function that takes a zone and name no drawn
    file are asked again of two probes where ``PYTHONTZPATH`` is not set,
    as cases of :data:`UNSET`, which hold an engine's own search path to
    the folders the interpreter is built with. Then each key of the IANA
    database is asked in turn, with the other arguments drawn, of two
    probes where the variable names the zone files of the ``tzdata``
    package the reference interpreter imports, as cases of
    :data:`TZDATA`: that package holds slim files, whose transitions end
    where the rule of the footer takes over.

    Args:
        reference: The v1 side.
        engine: The second engine, or ``None``.
        python: The interpreter of the reference side, which runs the
            script it answers through.
        named: The format map.
        formats: The calls of v1's format tests, from
            :attr:`parity.record.Recording.formats`.
        corpora: The corpora whose blocks and indexes are cases.
        pages: Whether every page of the corpora is a case too, of a
            parameter whose kind takes a page's text in place of an
            index's.
        routes: The routing table, by test.
        routed: The tests another check holds: a call of theirs that
            cannot be put to an engine is no finding.
        parameters: What each parameter of a function takes; the default
            is :data:`parity.inputs.PARAMETERS`.
        unpooled: The functions that take no block and no index; the
            default is :data:`parity.inputs.UNPOOLED`.
        cases: How many cases are drawn for each function.
        seed: The seed the cases are drawn from.
        only: The functions to compare, by probe name; the default is
            every function the second side answers for.
        given: Cases of :data:`GIVEN`, each put to its function besides
            the cases of the other sources.
        every: Whether a function that waits for the engine on a crate
            of ``crates`` is a finding.
        crates: The crates whose port is complete; every crate when
            ``None``.
        work: New folder for the run.

    Returns:
        The result.

    Raises:
        ValueError: If ``only`` names a function the second side does not
            answer for, or if a given case names a function the run does
            not compare or one that is a character table.
        RuntimeError: If a probe fails in a way that is no answer.

    """
    parameters = inputs.PARAMETERS if parameters is None else parameters
    unpooled = frozenset(inputs.UNPOOLED if unpooled is None else unpooled)
    behind = counterparts(named)
    stated = patterns(named)
    work.mkdir(parents=True)
    temp = work / 'temp'
    temp.mkdir()
    zones = work / _ZONES
    zones.mkdir()
    tzpath = os.pathsep.join((f'{zones}', _search_path(python)))
    packaged = _packaged(python) if engine is not None else ''
    folder = work / reference.name
    scripted = {
        'python': python,
        'counterparts': behind,
        'temp': temp,
        'tzpath': tzpath,
    }
    expecting = Probe(reference, work=folder, **scripted, seed=_SEEDS[0])
    known = expecting.listing()
    findings: set[Finding] = set(loaded(named, expecting.library()))
    waiting: dict[str, list[str]] = {}
    if engine is None:
        folder = work / f'{reference.name} seed {_SEEDS[1]}'
        answering = Probe(reference, work=folder, **scripted, seed=_SEEDS[1])
        listed = answering.listing()
    else:
        answering = Probe(engine, work=work / engine.name, temp=temp, tzpath=tzpath)
        listed = answering.listing()
        found, waiting = hold(
            listed, known, named, routes=routes or {}, every=every, crates=crates
        )
        findings.update(found)
    unknown = sorted(set(only) - set(listed))
    if unknown:
        raise ValueError(
            f'Side {answering.item.name!r} answers for no function named {unknown[0]!r}.'
        )
    chosen = [name for name in listed if (not only) or (name in only)]
    compared = (set(known) | set(stated)) - _charts()
    asked = sorted({case.name for case in given} - (set(chosen) & compared))
    if asked:
        raise ValueError(
            f'A given request names {asked[0]!r}, a function the run does not'
            ' compare with v1 case by case.'
        )
    # hold the stated parameters to v1's, and name what no case is drawn for
    drawn = {}
    reached = set()
    for name in chosen:
        if (name not in known) and (name not in _charts()) and (name in stated):
            if name in parameters:
                if _TEXT in parameters[name]:
                    drawn[name] = parameters[name]
                else:
                    detail = f'{list(parameters[name])} stated, and a pattern takes {_TEXT!r}'
                    findings.add(Finding('parameters', name, detail))
            elif stated[name].built:
                findings.add(
                    Finding('ungenerated', name, 'no row states its parameters')
                )
            else:
                text = inputs.reaching(stated[name].pattern.text, stated[name].flags)
                drawn[name] = {_TEXT: text}
                reached.add(name)
            # a template is built only from the pieces the run knows
            unknown = stated[name].unknown() if stated[name].built else ''
            if unknown:
                drawn.pop(name, None)
                detail = f'its template holds {{{unknown}}}, which names no piece'
                findings.add(Finding('template', name, detail))
            continue
        if name not in known:
            continue
        if name not in parameters:
            if engine is not None:
                findings.add(
                    Finding('ungenerated', name, 'no row states its parameters')
                )
        elif list(parameters[name]) != known[name]['parameters']:
            detail = (
                f'{list(parameters[name])} stated, {known[name]["parameters"]} in v1'
            )
            findings.add(Finding('parameters', name, detail))
        else:
            drawn[name] = parameters[name]
    # read the calls of the tests, the pools of the corpora and the tables
    checked = _checks(known)
    recorded, found = _recorded(
        formats,
        named,
        expecting,
        chosen,
        checked=checked,
        routed=frozenset(routed),
        text=engine is not None,
    )
    findings.update(found)
    pooled = any(kind.pool for kinds in drawn.values() for kind in kinds.values())
    taken = {kind.pool for kinds in drawn.values() for kind in kinds.values()}
    rooted = any(pool in taken for pool in inputs.ROOT_POOLS)
    planned = inputs.PLAN_ROOTS in taken
    held: dict[str, list[tuple[str, str]]] = {name: [] for name in inputs.POOLS}
    counts: dict[str, dict[str, int]] = {}
    if corpora and pooled:
        held, counts = pools(
            corpora=corpora,
            reference=expecting,
            work=work / 'corpora',
            pages=pages,
            roots=rooted,
            planned=planned,
        )
    # a function that walks a tree walks each fixture family's whole and each
    # of its own trees, from every folder of it, besides the corpora's; one
    # that plans a tree plans each family again with every index deleted
    if rooted:
        for family in fixtures.generate(work / _FAMILIES):
            root = family.checkout / family.root
            found = _roots(family.label, root, levels=None)
            held[inputs.ROOTS].extend(found)
            if planned:
                bare = work / _BARE / family.label
                bare.parent.mkdir(exist_ok=True)
                snapshot.snapshot(family.checkout, bare)
                _unindexed(bare / family.root)
                label = f'{family.label} ({_BARE_LABEL})'
                unindexed = _roots(label, bare / family.root, levels=None)
                held[inputs.PLAN_ROOTS].extend([*found, *unindexed])
        for label, files in _WALKED.items():
            root = work / _TREES / label
            for relative, data in files.items():
                (root / relative).parent.mkdir(parents=True, exist_ok=True)
                if isinstance(data, fixtures.Link):
                    (root / relative).symlink_to(data.target)
                else:
                    (root / relative).write_bytes(data)
            found = _roots(label, root, levels=None, through=_THROUGH.get(label, ()))
            held[inputs.ROOTS].extend(found)
            if planned:
                held[inputs.PLAN_ROOTS].extend(found)
    charted = [name for name in chosen if name in _charts()]
    charts = tables.read(reference) if charted else {}
    judge = Judge(reference.judge, env=expecting.env) if reference.judge else None
    spanned = [name for name in chosen if (name in drawn) and (name not in known)]
    texts = _texts(formats, held, seed=seed) if spanned else []
    keys = list(dict.fromkeys(key for text in texts for key in inputs.keys(text)))
    # put each function to its cases
    differences: list[Difference] = []
    functions = {}
    for name in chosen:
        tally: dict[str, Any] = {
            'rust': listed[name].get('rust', ''),
            'python': known.get(name, {}).get('python', ''),
            'cases': dict.fromkeys(SOURCES, 0),
            'unheld': 0,
            'excused': 0,
            'unasked': 0,
            'zone_files': {},
            'differences': 0,
        }
        functions[name] = tally
        if name in charts:
            case, expected = _chart(name, charts[name])
            tally['cases'][TABLES] += 1
            (got,) = answering.ask([case])
            if not _same(got, expected):
                tally['differences'] += 1
                detail = _first(charts[name], got)
                differences.append(Difference(case, {}, {}, detail=detail))
            continue
        kinds = drawn.get(name, {})
        if name in spanned:
            # a pattern is held by the operations the engine lists for it
            operations = [
                operation
                for operation in formatmap.OPERATIONS
                if operation in (listed[name].get('operations') or ())
            ]
            tally.update(operations=operations, matched=0, drawn_matched=0)
            if not operations:
                continue
            seeds = {
                parameter: {_TEXT: texts, _KEY: keys}.get(parameter, ())
                for parameter in kinds
            }
            stream = itertools.chain(
                _generated(name, kinds, seeds, count=cases, seed=seed),
                _pooled(name, kinds, seeds, held, seed=seed),
            )
            stream = itertools.chain(
                _fielded(stream, name, seed=seed),
                (case for case in given if case.name == name),
            )
            found, shown = _compare(
                _written(stream, kinds, zones),
                expecting,
                answering,
                text=True,
                kinds=kinds,
                judge=judge,
                tally=tally,
                stated=stated[name],
            )
            if tally['cases'][GENERATED] and not tally['drawn_matched']:
                detail = (
                    f'none of {tally["cases"][GENERATED]:,} drawn cases held a match'
                )
                findings.add(Finding('unmatched', name, detail))
        elif name in known:
            seeds = _seeds(recorded.get(name, ()), kinds, held, seed=seed)
            drawn_count = 0 if name in inputs.UNDRAWN else cases
            drawn_count = min(drawn_count, inputs.DRAWN_ON_DISK.get(name, drawn_count))
            stream = itertools.chain(
                recorded.get(name, ()),
                _generated(
                    name=name,
                    kinds=kinds,
                    known=seeds,
                    count=drawn_count,
                    seed=seed,
                    reference=expecting,
                ),
                _pooled(name, kinds, seeds, held, seed=seed, reference=expecting),
                (case for case in given if case.name == name),
            )
            found, shown = _compare(
                _written(stream, kinds, zones),
                expecting,
                answering,
                text=engine is not None,
                kinds=kinds,
                judge=judge,
                tally=tally,
            )
            # ask again where the variable is not set, so that each side looks
            # for a zone on its own search path
            if (engine is not None) and any(kind.zone_file for kind in kinds.values()):
                unset = work / UNSET / name
                expecting_unset = Probe(
                    reference,
                    work=unset / reference.name,
                    python=python,
                    counterparts=behind,
                    temp=temp,
                    seed=_SEEDS[0],
                )
                answering_unset = Probe(engine, work=unset / engine.name, temp=temp)
                count = min(cases, _UNSET)
                cases_unset = _unset(name, kinds, seeds, count=count, seed=seed)
                again, shown_again = _compare(
                    cases=cases_unset,
                    expecting=expecting_unset,
                    answering=answering_unset,
                    text=True,
                    kinds=kinds,
                    judge=judge,
                    tally=tally,
                )
                found.extend(again)
                shown.extend(shown_again)
                findings.update(expecting_unset.findings)
                findings.update(answering_unset.findings)
                # ask each key of the IANA database on the zone files of the
                # tzdata package, which the judge then searches too
                keyed = work / TZDATA / name
                expecting_keyed = Probe(
                    reference,
                    work=keyed / reference.name,
                    python=python,
                    counterparts=behind,
                    temp=temp,
                    seed=_SEEDS[0],
                    tzpath=packaged,
                )
                judge_keyed = None
                if reference.judge:
                    judge_keyed = Judge(reference.judge, env=expecting_keyed.env)
                count = min(cases, _TZDATA)
                cases_keyed = _keyed(name, kinds, seeds, count=count, seed=seed)
                answering_keyed = Probe(
                    engine,
                    work=keyed / engine.name,
                    temp=temp,
                    tzpath=packaged,
                )
                again, shown_again = _compare(
                    cases=cases_keyed,
                    expecting=expecting_keyed,
                    answering=answering_keyed,
                    text=True,
                    kinds=kinds,
                    judge=judge_keyed,
                    tally=tally,
                )
                found.extend(again)
                shown.extend(shown_again)
                findings.update(expecting_keyed.findings)
                findings.update(answering_keyed.findings)
        else:
            continue
        findings.update(found)
        differences.extend(shown)
        # a function that takes a block or an index is given those of the
        # corpora, and so is a pattern whose row states what it is put to
        if corpora and (name in drawn) and (name not in unpooled | reached):
            if not tally['cases'][CORPUS]:
                detail = 'no parameter was given a block or an index of a corpus'
                findings.add(Finding('unpooled', name, detail))
    findings.update(expecting.findings)
    findings.update(answering.findings)
    # the trees a walk read are many and large: the run's result holds what
    # it found in them
    if rooted:
        shutil.rmtree(work / _FAMILIES)
        shutil.rmtree(work / _TREES)
        if planned:
            shutil.rmtree(work / _BARE)
        if corpora:
            shutil.rmtree(work / 'corpora')
    report = {
        'seed': seed,
        'drawn': cases,
        'functions': functions,
        'waiting': waiting,
        'corpora': counts,
    }
    return Result(
        findings=tuple(sorted(findings)),
        differences=tuple(differences),
        report=report,
    )


# ------ helper functions


def _checks(known: Mapping[str, Mapping[str, Any]]) -> dict[str, list[str]]:
    """Return the names that check each writer, from what the reference side lists."""
    checked: dict[str, list[str]] = {}
    for name, line in known.items():
        if 'checks' in line:
            checked.setdefault(line['checks'], []).append(name)
    return checked


def _unloadable(case: Case, expected: Mapping[str, Any]) -> bool:
    """Return whether the reference side's answer to a case of :data:`_REPAIRED` breaks the guarantee of a write.

    The guarantee: where a planner repairs a block under its options, the
    strict reader accepts the block given and the check says the repair
    breaks nothing, the reader accepts the block written too.
    """
    returned = expected.get('returned')
    if not isinstance(returned, list):
        return False
    _, breaks, before, written, planned = returned
    options = all(case.args.get(option) is True for option in _OPTIONS)
    return planned and options and (breaks is False) and (not before) and bool(written)


def _charts() -> frozenset[str]:
    """Return the names of the character tables an engine holds."""
    return frozenset(table.name for table in tables.TABLES if table.engine)


def _typed(path: Any) -> Any:
    """Return the path a listed function is held to its row by: a method under its type.

    An engine lists a method whose ``impl`` stands in another module than
    its type as that module, ``<impl`` and the type's path ``>``, and the
    method. The format map names a method by its type alone, whichever
    module holds the ``impl``, so such a path is read as the type's path
    and the method. Any other path is read as it is.
    """
    found = _METHOD.fullmatch(path) if isinstance(path, str) else None
    return path if found is None else f'{found[1]}::{found[2]}'


def _listed(name: str, line: Mapping[str, Any], stated: Stated) -> list[Finding]:
    """Hold what an engine lists for a pattern to the pattern's row of the format map.

    The text and the flags are the row's: a text the engine builds for a
    key is listed with its flags alone. The operations are those the row
    states, each once.
    """
    findings = []
    text = None if stated.built else stated.rewritten(stated.pattern.text)
    if line.get('pattern') != text:
        detail = f'{line.get("pattern")!r} listed, and the format map states {text!r}'
        if stated.built:
            detail = (
                f'{line.get("pattern")!r} listed, and the format map states a template'
            )
        findings.append(Finding('literal', name, detail))
    if line.get('flags') != stated.flags:
        detail = (
            f'the flags {line.get("flags")!r} listed, and the format map states'
            f' {stated.flags!r}'
        )
        findings.append(Finding('literal', name, detail))
    operations = line.get('operations')
    if not (
        isinstance(operations, list)
        and (len(set(operations)) == len(operations))
        and (set(operations) == set(stated.home.operations))
    ):
        detail = (
            f'{operations!r} listed, and the format map states'
            f' {list(stated.home.operations)}'
        )
        findings.append(Finding('operations', name, detail))
    return findings


def _compare(
    cases: Iterable[Case],
    expecting: Probe,
    answering: Probe,
    *,
    text: bool,
    kinds: Mapping[str, Kind],
    judge: Optional[Judge],
    tally: dict[str, Any],
    stated: Optional[Stated] = None,
) -> tuple[list[Finding], list[Difference]]:
    """Ask two probes for the cases of one function, a batch at a time.

    Args:
        cases: The cases.
        expecting: The probe whose answers are expected.
        answering: The probe that is held to them.
        text: Whether the answering side is an engine, which is asked only
            what its text can hold.
        kinds: What each parameter of the function takes, for a refusal.
        judge: The judge of the reference side, or ``None``.
        tally: The counts of the function, which the cases are added to.
        stated: The pattern the cases are those of, which the reference
            side answers for by its text; ``None`` for a function, which
            the reference side answers for by the same request.

    Returns:
        One finding of each kind the answers hold, and the first
        differences.

    """
    found: dict[str, Finding] = {}
    differences = []
    stream = iter(cases)
    died = 0
    for batch in _batches(stream):
        kept = [(not text) or inputs.held(case.args) for case in batch]
        asked = [index for index, keep in enumerate(kept) if keep]
        given = answering.ask([batch[index] for index in asked], deaths=_DEATHS - died)
        died += sum('died' in answer for answer in given)
        # a probe that died too often leaves the cases after its last answer
        if len(given) < len(asked):
            tally['unasked'] += len(batch) - asked[len(given)]
            batch = batch[: asked[len(given)]]
        answers = iter(given)
        if stated is None:
            referred = [(answer, '') for answer in expecting.ask(batch)]
        else:
            referred = _referred(batch, kept, expecting, stated)
        for case, (expected, runs), keep in zip(batch, referred, kept):
            tally['cases'][case.source] += 1
            if (case.name == _REPAIRED) and _unloadable(case, expected):
                detail = f'{case.origin}: {json.dumps(case.args, sort_keys=True)}'
                found.setdefault('unloadable', Finding('unloadable', case.name, detail))
            if not keep:
                tally['unheld'] += 1
                continue
            got = next(answers)
            # an answer that is no outcome of the call is compared with nothing
            unanswered = False
            for item, answer in ((expecting.item, expected), (answering.item, got)):
                for kind in sorted(FINDINGS & answer.keys()):
                    unanswered = True
                    detail = f'{item.name}: {answer[kind]}'
                    found.setdefault(kind, Finding(kind, case.name, detail))
            if unanswered:
                continue
            _zoned(case, kinds, expected, tally)
            same = _same(got, expected)
            if stated is not None:
                same, kind, detail, expected = _spans(
                    stated, tally['operations'], got, expected, runs
                )
                matched = _matched(expected)
                tally['matched'] += matched
                if case.source == GENERATED:
                    tally['drawn_matched'] += matched
                if kind:
                    found.setdefault(kind, Finding(kind, case.name, detail))
            if same:
                continue
            # the words of a library's own error are no engine's to repeat
            if ('raised' in got) and _uncompiled(expected, kinds):
                tally['excused'] += 1
                continue
            if _unparsed(got, expected, kinds):
                tally['excused'] += 1
                continue
            if ('refused' in got) and _outside(case, kinds, judge):
                tally['excused'] += 1
                continue
            tally['differences'] += 1
            if tally['differences'] <= _SHOWN:
                differences.append(Difference(case, expected, got))
        if died == _DEATHS:
            tally['unasked'] += sum(1 for _ in stream)
            if tally['unasked']:
                detail = (
                    f'{tally["unasked"]:,} cases, after the probe died {died} times'
                )
                found['unasked'] = Finding('unasked', batch[0].name, detail)
            break
    return list(found.values()), differences


def _built(
    template: str,
    args: Mapping[str, Any],
    spelled: str,
    pieces: Mapping[str, formatmap.Pattern],
) -> str:
    """Return the text v1 builds from ``template`` for the arguments of a case.

    Each brace holds the piece :data:`_PIECES` names for it, itself built
    where it is a template, and the brace ``spelled`` holds ``spelled``.
    """
    parts = []
    for literal, field, _, _ in string.Formatter().parse(template):
        parts.append(literal)
        if field == _SPELLED:
            parts.append(spelled)
        elif (field is not None) and _PIECES[field](args):
            piece = pieces[_PIECES[field](args)]
            if piece.form == 'template':
                parts.append(_built(piece.text, args, spelled, pieces))
            else:
                parts.append(piece.text)
    return ''.join(parts)


def _referred(
    batch: Sequence[Case],
    kept: Sequence[bool],
    expecting: Probe,
    stated: Stated,
) -> list[tuple[dict[str, Any], str]]:
    """Return what ``re`` finds for each case of a pattern by its row's operations, and the text it runs.

    The text is the one the format map states, or for a pattern built for a
    key the one v1 builds for the arguments of the case, with the key
    escaped by the reference side as v1 escapes it. The reference side runs
    it under the row's flags, by the operations v1 calls on it and no other.
    A case the engine was not asked has no such answer.

    Args:
        batch: The cases.
        kept: Whether the engine was asked each case.
        expecting: The probe of the reference side.
        stated: The pattern.

    """
    # escape each key of the batch as v1 does
    keys = sorted(
        {
            case.args[_KEY]
            for case, keep in zip(batch, kept)
            if keep and stated.built and isinstance(case.args.get(_KEY), str)
        }
    )
    spelled = {}
    if keys:
        cases = [
            dataclasses.replace(batch[0], name=_ESCAPE, args={_TEXT: key})
            for key in keys
        ]
        for key, answer in zip(keys, expecting.ask(cases)):
            spelled[key] = answer.get('returned')
    # run the text of each case
    texts = ['' for _ in batch]
    asked, places = [], []
    for place, (case, keep) in enumerate(zip(batch, kept)):
        if not keep:
            continue
        pattern = stated.pattern.text
        if stated.built:
            key = case.args.get(_KEY)
            escaped = spelled.get(key) if isinstance(key, str) else ''
            if not isinstance(escaped, str):
                continue
            pattern = stated.text(case.args, escaped)
        texts[place] = pattern
        text = case.args.get(_TEXT)
        if isinstance(text, str):
            args = {
                'pattern': pattern,
                'flags': stated.flags,
                'text': text,
                'operations': list(stated.home.operations),
            }
            asked.append(dataclasses.replace(case, name=_SPANS, args=args))
            places.append(place)
    expected: list[dict[str, Any]] = [{} for _ in batch]
    if asked:
        for place, answer in zip(places, expecting.ask(asked)):
            expected[place] = answer
    return list(zip(expected, texts))


def _spans(
    stated: Stated,
    operations: Sequence[str],
    got: Mapping[str, Any],
    expected: Mapping[str, Any],
    runs: str,
) -> tuple[bool, str, str, Mapping[str, Any]]:
    """Hold an engine's answer for a pattern to what ``re`` finds with v1's text.

    An answer holds each operation the engine lists for the pattern, and
    for a pattern built for a key the text it built, which is the one v1
    builds, with the piece its row rewrites put the row's way. Each listed
    operation that v1 calls on the pattern is held to what ``re`` finds by
    it with v1's text; one v1 never calls is the listing's finding, and the
    reference side is not asked it.

    Args:
        stated: The pattern.
        operations: The operations the engine lists.
        got: The engine's answer.
        expected: The reference side's answer, from :func:`_referred`.
        runs: The text of v1 the reference side ran, from
            :func:`_referred`.

    Returns:
        Whether the answer agrees; the kind and the detail of the finding
        the answer is, each empty where it is none; and what ``re`` finds
        by the listed operations, with the text the engine should build for
        a key, which a difference shows as expected.

    """
    found: dict[str, Any] = dict(
        zip(stated.home.operations, expected.get('returned') or ())
    )
    compared = [name for name in operations if name in found]
    builds = stated.rewritten(runs)
    if found:
        held = {name: found[name] for name in compared}
        expected = {'returned': {**held, _BUILT: builds} if stated.built else held}
    if 'returned' not in got:
        return False, '', '', expected
    value = got['returned']
    names = sorted({*operations, _BUILT} if stated.built else operations)
    if not (isinstance(value, dict) and (sorted(value) == names)):
        held = sorted(value) if isinstance(value, dict) else type(value).__name__
        detail = f'an answer holds {held}, and the pattern is listed with {names}'
        return False, 'operations', detail, expected
    if stated.built and (value[_BUILT] != builds):
        detail = f'{value[_BUILT]!r} built, and v1 builds {runs!r}'
        if builds != runs:
            detail += f', which its row rewrites as {builds!r}'
        return False, 'template', detail, expected
    same = bool(found) and all(_same(value[name], found[name]) for name in compared)
    return same, '', '', expected


def _matched(expected: Mapping[str, Any]) -> bool:
    """Return whether ``re`` found a match by one of the operations of an answer."""
    returned = expected.get('returned')
    return isinstance(returned, dict) and any(
        returned[name] for name in formatmap.OPERATIONS if name in returned
    )


def _same(got: Any, expected: Any) -> bool:
    """Return whether two answers are one, each value by its own JSON spelling.

    Python calls ``True`` and ``1`` equal, ``1`` and ``1.0``, and ``-0.0``
    and ``0``, and calls no NaN equal to itself. The JSON text of an answer
    holds each of those apart from the others and spells every NaN alike.
    """
    return json.dumps(got, sort_keys=True) == json.dumps(expected, sort_keys=True)


def _batches(cases: Iterable[Case]) -> Iterator[list[Case]]:
    """Yield the cases in the runs one run of a probe is asked."""
    stream = iter(cases)
    while batch := list(itertools.islice(stream, _BATCH)):
        yield batch


def _recorded(
    formats: Sequence[Mapping[str, Any]],
    named: Map,
    reference: Probe,
    chosen: Sequence[str],
    *,
    checked: Mapping[str, Sequence[str]],
    routed: frozenset[str],
    text: bool,
) -> tuple[dict[str, list[Case]], list[Finding]]:
    """Return the recorded calls of the chosen functions as cases, by function.

    A call is bound by v1's own signature, so a case names every parameter,
    the ones the test left to their defaults among them. A call of a writer
    of a block is a case of each name that checks it too, the names
    ``checked`` gives it. A call the signature does not take, one with no
    JSON form and,
    where ``text`` says the other side is an engine, one whose arguments
    hold a text the engine cannot hold are findings unless every test that
    made the call is routed.
    """
    calls = []
    for entry in formats:
        home = named.functions.get(f'{_RECORDED}.{entry["function"]}')
        if home is None:
            continue
        names = [
            name
            for name in (home.probe, *checked.get(home.probe, ()))
            if name in chosen
        ]
        if names:
            calls.append((home.probe, names, entry))
    formed = [call for call in calls if not _unformed(call[2])]
    requests = [
        {'name': name, 'args': entry['args'], 'kwargs': entry['kwargs']}
        for name, _, entry in formed
    ]
    recorded: dict[str, list[Case]] = {}
    findings = []
    for _, names, entry in calls:
        if _unformed(entry) and not replay._all_routed(entry['tests'], routed):
            findings.append(Finding('unformed', names[0], _unformed(entry)))
    for (_, names, entry), bound in zip(
        formed, reference.bind(requests) if requests else ()
    ):
        exempt = replay._all_routed(entry['tests'], routed)
        test = entry['tests'][0]
        if 'invalid' in bound:
            if not exempt:
                detail = f'{test}: {bound["invalid"]}'
                findings.append(Finding('unbound', names[0], detail))
            continue
        if text and not (exempt or inputs.held(bound['args'])):
            findings.append(Finding('unheld', names[0], test))
        for name in names:
            case = Case(name=name, args=bound['args'], source=SUITE, origin=test)
            recorded.setdefault(name, []).append(case)
    return recorded, findings


def _unformed(entry: Mapping[str, Any]) -> str:
    """Return why a recorded call has no JSON form; empty if it has one."""
    return entry.get('unformed') or entry['outcome'].get('unformed') or ''


def _seeds(
    recorded: Sequence[Case],
    kinds: Mapping[str, Kind],
    held: Mapping[str, Sequence[tuple[str, str]]],
    *,
    seed: int,
) -> dict[str, list[Any]]:
    """Return the values each parameter is known to take, for the draws to change.

    They are the distinct values the recorded calls give the parameter, in
    their order, and a sample of the pool of the parameter's kind, each
    value cut into its parts where the kind cuts them. A part that is a
    whole case gives each parameter its argument.
    """
    known: dict[str, list[Any]] = {}
    for parameter in kinds:
        values = {
            json.dumps(case.args[parameter]): case.args[parameter] for case in recorded
        }
        known[parameter] = list(values.values())
    for parameter, kind in kinds.items():
        pool = _pool(kind, held)
        if pool:
            generator = random.Random(f'{seed}/{kind.pool}')
            sample = generator.sample(range(len(pool)), min(_SAMPLE, len(pool)))
            for index in sample:
                for part in _parts(kind, pool[index][0]):
                    given = part if kind.whole else {parameter: part}
                    for name, value in given.items():
                        known[name].append(value)
    return known


def _texts(
    formats: Sequence[Mapping[str, Any]],
    held: Mapping[str, Sequence[tuple[str, str]]],
    *,
    seed: int,
) -> list[str]:
    """Return the texts the draws of a pattern's text may change.

    They are a sample of the texts the recorded calls hand to v1's format
    functions, a block, a line or a page each, and a sample of every pool of
    texts the run read, each a text an engine can hold.
    """
    found: dict[str, None] = {}
    for entry in formats:
        named = [item for _, item in entry['kwargs'].get('items', ())]
        for value in _strings([entry['args'], named]):
            if inputs.held(value):
                found.setdefault(value)
    generator = random.Random(f'{seed}/texts')
    texts = list(found)
    if len(texts) > _TEXTS:
        texts = generator.sample(texts, _TEXTS)
    for name in inputs.TEXT_POOLS:
        pool = held.get(name, ())
        sample = generator.sample(range(len(pool)), min(_SAMPLE, len(pool)))
        texts.extend(pool[index][0] for index in sample)
    return texts


def _strings(value: Any) -> Iterator[str]:
    """Yield every text JSON data holds as a value, in the form of a recorded call."""
    if isinstance(value, str):
        yield value
    elif isinstance(value, list):
        for item in value:
            yield from _strings(item)
    elif isinstance(value, dict):
        yield from _strings(value.get('items', []))


def _fielded(cases: Iterable[Case], name: str, *, seed: int) -> Iterator[Case]:
    """Yield the cases of a pattern, half of those that name a key with a text that holds it.

    A key drawn by itself is seldom one its text holds, and a pattern built
    for a key the text lacks finds nothing. A drawn text takes a field of
    the key, from :func:`parity.inputs.field`. A text of a corpus keeps its
    bytes, and the case takes one of the keys the text holds.
    """
    generator = random.Random(f'{seed}/{name}/fields')
    for case in cases:
        key, text = case.args.get(_KEY), case.args.get(_TEXT)
        if isinstance(key, str) and isinstance(text, str) and generator.random() < 0.5:
            args = dict(case.args)
            if case.source != CORPUS:
                field = inputs.field(generator, key)
                args[_TEXT] = inputs.planted(generator, text, field)
            elif inputs.keys(text):
                args[_KEY] = generator.choice(inputs.keys(text))
            case = dataclasses.replace(case, args=args)
        yield case


def _generated(
    name: str,
    kinds: Mapping[str, Kind],
    known: Mapping[str, Sequence[Any]],
    *,
    count: int,
    seed: int,
    reference: Optional[Probe] = None,
) -> Iterator[Case]:
    """Yield ``count`` cases drawn for the function ``name`` from ``seed``.

    The draws of a joint row ask ``reference``, the probe of the reference
    side.
    """
    if not kinds:
        return
    generator = random.Random(f'{seed}/{name}')
    if isinstance(kinds, inputs.Joint):
        unjoined = (
            Case(name=name, args={}, source=GENERATED, origin=f'draw {number}')
            for number in range(count)
        )
        yield from _joined(kinds, unjoined, known, generator, reference)
        return
    for number in range(count):
        args = _drawn(generator, kinds, known, {})
        yield Case(name=name, args=args, source=GENERATED, origin=f'draw {number}')


def _unset(
    name: str,
    kinds: Mapping[str, Kind],
    known: Mapping[str, Sequence[Any]],
    *,
    count: int,
    seed: int,
) -> Iterator[Case]:
    """Yield the cases of the first ``count`` drawn for ``name`` that name no drawn zone file, as cases of :data:`UNSET`."""
    for case in _generated(name, kinds, known, count=count, seed=seed):
        if not any(
            (kind.zone_file is not None)
            and (kind.zone_file(case.args[parameter]) is not None)
            for parameter, kind in kinds.items()
        ):
            yield dataclasses.replace(case, source=UNSET)


def _keyed(
    name: str,
    kinds: Mapping[str, Kind],
    known: Mapping[str, Sequence[Any]],
    *,
    count: int,
    seed: int,
) -> Iterator[Case]:
    """Yield cases of ``name`` whose zone takes each key of the IANA database in turn, as cases of :data:`TZDATA`.

    The other arguments are drawn, and there are ``count`` cases, or one
    for each key where the keys are more.
    """
    generator = random.Random(f'{seed}/{name}/{TZDATA}')
    keys = inputs.zone_keys()
    zoned = [parameter for parameter, kind in kinds.items() if kind.zone_file]
    for number in range(max(count, len(keys))):
        given = dict.fromkeys(zoned, keys[number % len(keys)])
        args = _drawn(generator, kinds, known, given)
        yield Case(name=name, args=args, source=TZDATA, origin=f'draw {number}')


def _pooled(
    name: str,
    kinds: Mapping[str, Kind],
    known: Mapping[str, Sequence[Any]],
    held: Mapping[str, Sequence[tuple[str, str]]],
    *,
    seed: int,
    reference: Optional[Probe] = None,
) -> Iterator[Case]:
    """Yield a case for every value of the pool of each parameter that has one.

    The parameter takes the value, every other parameter whose kind fixes
    its value takes that one, one whose kind copies the parameter it is
    drawn beside takes the value too, and the rest are drawn. A parameter
    whose kind cuts the values takes each distinct part once, with the first
    value that holds it as the case's origin. The draws of a joint row ask
    ``reference``, the probe of the reference side.
    """
    generator = random.Random(f'{seed}/{name}/{CORPUS}')
    unjoined = (
        Case(name=name, args=args, source=CORPUS, origin=origin)
        for args, origin in _pool_values(kinds, held)
    )
    if isinstance(kinds, inputs.Joint):
        yield from _joined(kinds, unjoined, known, generator, reference)
        return
    for case in unjoined:
        args = _drawn(generator, kinds, known, case.args)
        yield dataclasses.replace(case, args=args)


def _pool(
    kind: Kind, held: Mapping[str, Sequence[tuple[str, str]]]
) -> Sequence[tuple[str, str]]:
    """Return the values of the pool ``kind`` takes: its wider pool where the run read it."""
    return held.get(kind.wider) or held.get(kind.pool, ())


def _pool_values(
    kinds: Mapping[str, Kind],
    held: Mapping[str, Sequence[tuple[str, str]]],
) -> Iterator[tuple[dict[str, Any], str]]:
    """Yield the arguments each value of a pool gives a case, with the file the value comes from.

    The parameter whose kind names the pool takes the value or its part,
    every other parameter whose kind fixes its value takes that one, one
    whose kind copies the parameter it is drawn beside takes the value too,
    and the one the kind locates the value by takes the path of its file. A
    part that is a whole case gives every parameter its argument.
    """
    for taking, kind in kinds.items():
        fixed = {
            parameter: other.fixed
            for parameter, other in kinds.items()
            if (parameter != taking) and (other.fixed is not None)
        }
        copied = [
            parameter
            for parameter, other in kinds.items()
            if other.copied and (other.beside == taking)
        ]
        given: set[str] = set()
        for value, origin in _pool(kind, held):
            for part in _parts(kind, value):
                if kind.cut is not None:
                    spelled = json.dumps(part)
                    if spelled in given:
                        continue
                    given.add(spelled)
                if kind.whole:
                    yield dict(part), origin
                    continue
                args = {**fixed, **dict.fromkeys(copied, part), taking: part}
                if kind.located:
                    # a text's origin is its corpus's label and its file's path
                    # below the wiki's root, as `pools` writes it
                    _, _, args[kind.located] = origin.partition(': ')
                yield args, origin


def _joined(
    row: inputs.Joint,
    cases: Iterable[Case],
    known: Mapping[str, Sequence[Any]],
    generator: random.Random,
    reference: Optional[Probe],
) -> Iterator[Case]:
    """Yield each case with the arguments a joint row draws for it beside those it is given.

    The draws of a batch of cases run side by side: each runs until it asks
    v1 something or returns, the questions of the batch go to ``reference``,
    the probe of the reference side, in one run, and each draw is sent its
    answer. So the reference side runs once for each round of questions of
    a batch, and a seed gives one sequence of cases, since v1 answers a
    question alike every time.

    Raises:
        ValueError: If a draw asks a question and no reference is given.

    """
    for batch in _batches(cases):
        drawing = [row.draw(generator, known, case.args) for case in batch]
        drawn: list[dict[str, Any]] = [{} for _ in batch]
        answers: list[Any] = [None for _ in batch]
        waiting = list(range(len(batch)))
        while waiting:
            asked = []
            for index in waiting:
                try:
                    question = drawing[index].send(answers[index])
                except StopIteration as stop:
                    drawn[index] = stop.value
                else:
                    asked.append((index, question))
            if asked:
                if reference is None:
                    raise ValueError(
                        f'A draw of {batch[0].name!r} asks v1, and no side answers.'
                    )
                questions = [
                    Case(name=question.name, args=question.args, source=GENERATED)
                    for _, question in asked
                ]
                for (index, _), answer in zip(asked, reference.ask(questions)):
                    answers[index] = answer
            waiting = [index for index, _ in asked]
        for case, args in zip(batch, drawn):
            ordered = {parameter: args[parameter] for parameter in row}
            yield dataclasses.replace(case, args=ordered)


def _trees(corpus: Corpus, root: pathlib.Path) -> tuple[list[tuple[str, str]], int]:
    """Return the values of the pool of trees at ``root``, and how many paths they hold.

    Each value is a JSON text, with where it comes from: the wiki's exclude
    patterns, as its settings list them, and a run of the paths below
    ``root``, relative to it, in the order of a walk that sorts each folder
    and does not enter a folder git keeps its own data in.

    Raises:
        ValueError: If the settings give exclude patterns that are no list
            of texts.

    """
    settings = root / '.wiki' / 'settings.json'
    patterns: Any = []
    if settings.is_file():
        stated = json.loads(settings.read_text(encoding='utf-8'))
        patterns = stated.get('exclude', {}).get('patterns', [])
    listed = isinstance(patterns, list)
    if not (listed and all(isinstance(item, str) for item in patterns)):
        message = f'Corpus {corpus.label!r} lists exclude patterns that are no texts.'
        raise ValueError(message)
    paths = []
    for folder, folders, names in os.walk(root):
        folders[:] = sorted(name for name in folders if name != '.git')
        below = pathlib.Path(folder).relative_to(root)
        for name in sorted([*folders, *names]):
            paths.append((below / name).as_posix())
    values = []
    for start in range(0, len(paths), inputs.TREE_RUN):
        run = paths[start : start + inputs.TREE_RUN]
        value = json.dumps({'patterns': patterns, 'paths': run})
        values.append((value, f'{corpus.label}: {run[0]}'))
    return values, len(paths)


def _roots(
    label: str,
    root: pathlib.Path,
    *,
    levels: Optional[int],
    through: Sequence[str] = (),
) -> list[tuple[str, str]]:
    """Return the values of the pool of roots at ``root``: its absolute path beside each folder a walk starts from.

    The folders are the root itself, each folder below it that a walk that
    follows no link and enters no folder whose name opens with a dot
    reaches, to ``levels`` below the root or to every depth where
    ``levels`` is ``None``, each folder of ``through``, and a folder that is
    not there, which a walk reads as absent. A folder whose name is no UTF-8
    is left out: a scope is a text a user typed.
    """
    absolute = root.absolute()
    scopes = ['']
    for folder, folders, _ in os.walk(absolute):
        below = pathlib.Path(folder).relative_to(absolute)
        reached = (levels is None) or (len(below.parts) < levels)
        entered = []
        for name in folders:
            linked = os.path.islink(os.path.join(folder, name))
            if reached and not (name.startswith('.') or linked):
                entered.append(name)
        folders[:] = sorted(entered)
        for name in folders:
            scope = (below / name).as_posix()
            if inputs.held(scope):
                scopes.append(scope)
    scopes.extend(through)
    scopes.append(_MISSING)
    values = []
    for scope in scopes:
        value = json.dumps({'root': f'{absolute}', 'scope': scope})
        shown = scope or '.'
        values.append((value, f'{label}: {shown}'))
    return values


def _unindexed(root: pathlib.Path) -> None:
    """Delete every index below the wiki's root ``root``, outside the folders whose names open with a dot."""
    for folder, folders, names in os.walk(root):
        folders[:] = [name for name in folders if not name.startswith('.')]
        if inputs.INDEX_NAME in names:
            os.remove(os.path.join(folder, inputs.INDEX_NAME))


def _parts(kind: Kind, value: str) -> Sequence[Any]:
    """Return the parts a parameter of ``kind`` takes from ``value`` of its pool: the value whole where the kind cuts none."""
    return (value,) if kind.cut is None else kind.cut(value)


def _drawn(
    generator: random.Random,
    kinds: Mapping[str, Kind],
    known: Mapping[str, Sequence[Any]],
    given: Mapping[str, Any],
) -> dict[str, Any]:
    """Return the arguments of a case: those ``given``, and each other one drawn.

    A parameter is drawn in the order of the row, but one whose kind is
    drawn beside another parameter comes after the rest and is handed that
    parameter's value.
    """
    args = dict(given)
    for parameter, kind in kinds.items():
        if (parameter not in args) and not kind.beside:
            args[parameter] = kind.draw(generator, known[parameter])
    for parameter, kind in kinds.items():
        if parameter not in args:
            args[parameter] = kind.draw(generator, known[parameter], args[kind.beside])
    return {parameter: args[parameter] for parameter in kinds}


def _chart(
    name: str,
    entries: Mapping[int, Sequence[int]],
) -> tuple[Case, dict[str, Any]]:
    """Return the case that asks for a whole character table, and its answer.

    A set is answered as the ranges of the code points it holds, and a
    mapping as each code point it holds with what the code point maps to.
    """
    table = next(table for table in tables.TABLES if table.name == name)
    case = Case(name=name, args={'first': 0, 'last': _LAST}, source=TABLES)
    if table.holds == tables.SET:
        return case, {'returned': [list(pair) for pair in tables._ranges(entries)]}
    return case, {
        'returned': [[point, list(entries[point])] for point in sorted(entries)]
    }


def _first(entries: Mapping[int, Sequence[int]], got: Mapping[str, Any]) -> str:
    """Return the first code point at which an answer is not a character table."""
    answered: dict[int, tuple[int, ...]] = {}
    try:
        for first, second in got['returned']:
            if isinstance(second, list):
                answered[first] = tuple(second)
            else:
                answered.update(dict.fromkeys(range(first, second + 1), ()))
    except (KeyError, TypeError, ValueError):
        return f'no table: {json.dumps(got)[:200]}'
    differing = tables._differing(answered, entries)
    return f'U+{differing[0]:04X}, the first of {len(differing)} code points'


def _uncompiled(expected: Mapping[str, Any], kinds: Mapping[str, Kind]) -> bool:
    """Return whether the reference side raised an error of ``re``'s own on a pattern.

    Only a function with a parameter that takes a pattern counts. An engine
    that raises on such a case agrees with the reference side, whatever
    type and text it gives the error: the registry's entry for a library's
    text excuses both.
    """
    if expected.get('raised') not in _UNCOMPILED:
        return False
    return any(kind.judged == 'regex' for kind in kinds.values())


def _unparsed(
    got: Mapping[str, Any], expected: Mapping[str, Any], kinds: Mapping[str, Kind]
) -> bool:
    """Return whether both sides raised a syntax error of JSON on a JSON text.

    Only a function with a parameter that takes a JSON text counts. The
    reference side's error is then the one plain ``json.loads`` raises, the
    library's words, which the registry's entry for a library's text lets
    an engine word its own way. A refusal v1 words itself, a ``ValueError``,
    is compared whole, and so is a syntax error against any other answer.
    """
    if not any(kind.worded == 'json' for kind in kinds.values()):
        return False
    return got.get('raised') == expected.get('raised') == _SYNTAX


def _search_path(python: pathlib.Path) -> str:
    """Return the folders the interpreter ``python`` looks for a zone file in where ``PYTHONTZPATH`` is not set."""
    found = subprocess.run(
        [
            f'{python}',
            '-c',
            'import sysconfig; print(sysconfig.get_config_var("TZPATH") or "")',
        ],
        capture_output=True,
        encoding='utf-8',
        check=True,
    )
    return found.stdout.strip()


def _packaged(python: pathlib.Path) -> str:
    """Return the folder of the zone files of the ``tzdata`` package the interpreter ``python`` imports."""
    cmd = [f'{python}', '-c', _PACKAGED]
    found = subprocess.run(cmd, capture_output=True, encoding='utf-8', check=True)
    return found.stdout.strip()


def _written(
    cases: Iterable[Case], kinds: Mapping[str, Kind], zones: pathlib.Path
) -> Iterator[Case]:
    """Yield each case once the drawn zone files it names are written below ``zones``."""
    for case in cases:
        for parameter, kind in kinds.items():
            if kind.zone_file is None:
                continue
            file = kind.zone_file(case.args.get(parameter))
            if file is None:
                continue
            path = zones / case.args[parameter]
            if not path.exists():
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(file.data)
        yield case


def _zoned(
    case: Case,
    kinds: Mapping[str, Kind],
    expected: Mapping[str, Any],
    tally: dict[str, Any],
) -> None:
    """Count a case that names a drawn zone file under the classes of the file.

    The count holds how many cases name a file of those classes, and in how
    many of them v1 refuses the file: the reference side raised. A run
    therefore shows which classes of drawn file its cases reached, and
    which of them v1 refuses.
    """
    for parameter, kind in kinds.items():
        if kind.zone_file is None:
            continue
        file = kind.zone_file(case.args[parameter])
        if file is None:
            continue
        classes = '+'.join(file.classes) or tzif.CLEAN
        counts = tally['zone_files'].setdefault(classes, {'cases': 0, 'refused': 0})
        counts['cases'] += 1
        counts['refused'] += 'raised' in expected


def _outside(case: Case, kinds: Mapping[str, Kind], judge: Optional[Judge]) -> bool:
    """Return whether an engine may refuse the case: an input is outside the set.

    Only a parameter whose kind the registry's refusal entry is about counts,
    and only where the judge of the reference side calls its argument
    outside the supported set. A pattern is judged under the flags the case
    gives the parameters whose kind is ``flags``.
    """
    if judge is None:
        return False
    letters = ''.join(
        case.args[parameter]
        for parameter, kind in kinds.items()
        if kind.judged == 'flags'
    )
    for parameter, kind in kinds.items():
        value = case.args[parameter]
        if kind.judged == 'regex':
            verdict = judge.ask(kind='regex', pattern=value, flags=letters)
        elif kind.judged == 'zone':
            verdict = judge.ask(kind='zone', key=value)
        elif kind.judged == 'settings':
            data = base64.b64encode(bytes(value)).decode('ascii')
            verdict = judge.ask(kind='settings', data=data)
        else:
            continue
        if verdict['outside']:
            return True
    return False
