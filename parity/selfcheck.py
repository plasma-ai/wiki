"""Functions for the harness self-check.

The self-check runs one side against itself, clean and doctored. The registry
has a check of its own: one side against a stand-in that prints what a second
engine may print, on the fixtures of each classifier.
"""

from __future__ import annotations

import dataclasses
import json
import pathlib
import re
import shutil
import struct
import sys
from collections.abc import Callable, Mapping, Sequence
from typing import Any, Optional

from . import doctor, judge, runner, standin
from .cache import CACHE, Names
from .classify import Excused
from .compare import Difference, Run
from .doctor import COUNTS_KEY, INDEX_PATH, SCHEMA_TABLE
from .matrix import _ABSENT, Case, Stage
from .runner import _SNAPSHOT, WIKI_SETTINGS, Corpus, Plan
from .side import NOTICE, Side

__all__ = []

#: the doctored checks: the name of each, what its doctored side changes
#: (a kind of :data:`doctor.KINDS`), and the stage whose last command it
#: changes it in -- nothing runs after that command, so the one change
#: cannot spread into another command's output
CHECKS = (
    ('stdout', 'stdout', 'full'),
    ('stderr', 'stderr', 'full'),
    ('exit', 'exit', 'full'),
    ('file', 'file', 'full'),
    ('mode', 'mode', 'full'),
    ('extra', 'extra', 'full'),
    ('rewrite', 'rewrite', 'full'),
    ('stray', 'extra', 'write'),
    ('counts', 'counts', 'write'),
    ('index', 'index', 'write'),
    ('cache-mode', 'mode', 'write'),
    ('schema', 'schema', 'write'),
    ('notice', 'notice', 'full'),
    ('identity', 'identity', 'full'),
    ('foreign', 'extra', 'query'),
)

#: what each tree of the registry check sets in the settings file the
#: snapshot holds, by the name of the tree: one input of one classifier, so
#: that every other setting of the wiki stays as it is
TREES: Mapping[str, Mapping[str, Any]] = {
    'snapshot': {},
    'malformed': {},
    'pattern': {'naming': {'pattern': '('}},
    'zone': {'timestamp': {'timezone': 'Parity/Zone'}},
}

#: the stages a doctored check changes a command of
STAGES = tuple(dict.fromkeys(stage for _, _, stage in CHECKS))

# the two sides of one engine differ only in their hash seed
_SEEDS = ('1', '2')
# the names a side keeps its caches under where a check gives it its own
_OWN = Names(counts='word_counts.parity.json', search='search.parity.db')
# the paths a doctored side acts on, relative to the wiki root
_EXTRA = 'parity_doctored.md'
_COUNTS = f'{CACHE}/word_counts.json'
_SEARCH = f'{CACHE}/search.db'
# where the trees of a failed check are filed, below the work folder
_FAILED = 'failed'
# the check whose doctored side is a second engine with cache names of its own
_FOREIGN = 'foreign'
# the name of the stand-in side, and of a stage of the registry check
_STANDIN = 'stand-in'
_STAGE = 'registry {tree}'
# the tree whose settings file ends one character early
_CUT = 'malformed'
# the wiki-written prefix of malformed settings, as an expression, and as a
# stand-in changes it
_PREFIX = r'Error: Malformed JSON in \.wiki/settings\.json: '
_RENAMED = 'Error: Malformed JSON in settings.json: '
# what a stand-in changes: a whole stream, the text behind each wiki-written
# prefix, and the frame of a usage error
_WHOLE = r'(?s)\A.*\Z'
_PATTERN_TEXT = r"(?m)^(Error: Invalid regex '\(': ).*$"
_SETTINGS_TEXT = rf'(?m)^({_PREFIX}).*$'
_NAMING_TEXT = (
    r'(?m)^(Error: naming\.pattern in \.wiki/settings\.json is not a valid regex: ).*$'
)
_QUERY_TEXT = r"""(?m)^(Error: Invalid FTS5 query '"': ).*$"""
_FRAME = r"Usage: .*\nTry '.*' for help\.\n\n(Error: .*\n)"
_REFRAMED = "\n\nUsage: wiki [OPTIONS]\n\nFor more information, try '--help'.\n"
# a help page with its usage line moved to the end, as another layout, and the
# text of one of `lint`'s options, which a page that says less leaves out
_USAGE_LAST = r'(?s)\A(Usage: [^\n]*\n)(.*)\Z'
_SENTENCE = r'Print only the closing issue/note summary\.'
# a refusal: nothing on stdout, one error line behind the notice, exit code 2
_NOTICE = re.escape(NOTICE.decode('ascii'))
_KEPT = rf'(?s)\A({_NOTICE})?.*\Z'
_REFUSED = {
    'stdout': [_WHOLE, ''],
    'stderr': [_KEPT, r'\1Error: Refused by the stand-in.\n'],
    'exit': 2,
}
# a refusal of a settings field, in a line that names the field
_REFUSED_ZONE = {
    'stdout': [_WHOLE, ''],
    'stderr': [_KEPT, r'\1Error: timestamp.timezone refused by the stand-in.\n'],
    'exit': 2,
}
# what a parser that acts on each argument as it reaches it answers where v1's
# reads the whole command line first: the help page of the command the help
# option stands in (the root's, `install`'s or `read`'s), the version, or a
# refusal of an argument, framed as its usage error, behind any notice
_ROOT_PAGE = {
    'stdout': [_WHOLE, 'Wiki command-line interface.\n\nUsage: wiki <COMMAND>\n'],
    'stderr': [_WHOLE, ''],
    'exit': 0,
}
_PAGE = {
    'stdout': [_WHOLE, 'Install the wiki skill.\n\nUsage: wiki install [OPTIONS]\n'],
    'stderr': [_WHOLE, ''],
    'exit': 0,
}
_READ_PAGE = {
    'stdout': [
        _WHOLE,
        'Return content for a named wiki entry.\n\nUsage: wiki read [OPTIONS] <NAME>\n',
    ],
    'stderr': [_WHOLE, ''],
    'exit': 0,
}
_VERSIONED = {'stdout': [_WHOLE, '2.0.0\n'], 'stderr': [_WHOLE, ''], 'exit': 0}
_UNEXPECTED = "\\1error: unexpected argument '{arg}' found" + _REFRAMED
# a pattern of groups nested as deep as a second engine compiles them
_NESTED = '(' * judge.NESTING_LIMIT + _ABSENT + ')' * judge.NESTING_LIMIT
# a named character, which a pattern holds or a comment group of it hides
_NAMED = r'\N{LATIN SMALL LETTER Z}'
# a zone file that only the `tzdata` package holds: TZif, one type, UTC
_ZONES = 'zones'
_TZIF = (
    b'TZif'
    + bytes(16)
    + struct.pack('>6L', 0, 0, 0, 0, 1, 4)
    + struct.pack('>lBB', 0, 0, 0)
    + b'UTC\x00'
)


@dataclasses.dataclass(frozen=True)
class Check:
    """One part of the self-check.

    Attributes:
        name: ``clean``, ``doctored`` and the name of the check, or
            ``registry`` and the name of the tree.
        expected: The differences the harness must report, and no other.
        found: The differences it reported.
        report: The matrix run as JSON data.
        streams: The streams of each case whose streams differ, as a
            matrix run returns them.
        registered: The commands whose differences the harness must excuse
            under a registry entry, and no other.
        excused: The commands it excused.

    """

    name: str
    expected: tuple[Difference, ...]
    found: tuple[Difference, ...]
    report: Mapping[str, Any]
    streams: Mapping[str, bytes]
    registered: tuple[Excused, ...] = ()
    excused: tuple[Excused, ...] = ()

    @property
    def passed(self: Check) -> bool:
        """Return whether the harness reported and excused exactly what it must."""
        reported = sorted(self.expected) == sorted(self.found)
        return reported and (sorted(self.registered) == sorted(self.excused))


@dataclasses.dataclass(frozen=True)
class Fixture:
    """One command that a classifier of the registry is checked on.

    Attributes:
        name: Label of the fixture, and the name of its case.
        entry: Id of the registry entry whose classifier it checks.
        tree: Name of the tree it runs on, a key of :data:`TREES`.
        args: The wiki arguments, without ``--path``.
        edit: What the stand-in changes in the command's answer, as
            :mod:`parity.standin` reads it.
        codes: The exit codes the real side may end the command with.
        notice: Whether the command reads the clock.
        inside: Folder below the wiki root to run from, with no ``--path``,
            as for a case; ``None`` runs from a neutral folder with
            ``--path``.
        shows: For a negative fixture, a difference just outside the
            entry's scope: the aspect and detail of each difference the
            harness must report. Empty for a fixture the classifier must
            excuse.

    """

    name: str
    entry: str
    tree: str
    args: tuple[str, ...]
    edit: Mapping[str, Any]
    codes: frozenset[int]
    notice: bool = True
    inside: Optional[str] = None
    shows: tuple[tuple[str, str], ...] = ()


#: the fixtures of the registry: for each classifier, the differences it
#: must excuse and at least one just outside its scope that it must not
FIXTURES = (
    # D1: the same error with a library's text in other words
    Fixture(
        name='pattern text',
        entry='D1',
        tree='snapshot',
        args=('match', '('),
        edit={'stderr': [_PATTERN_TEXT, r'\1unclosed group']},
        codes=frozenset({2}),
    ),
    Fixture(
        name='query text',
        entry='D1',
        tree='snapshot',
        args=('search', '"', '--raw'),
        edit={'stderr': [_QUERY_TEXT, r'\1unclosed string']},
        codes=frozenset({2}),
    ),
    Fixture(
        name='settings text',
        entry='D1',
        tree='malformed',
        args=('lint',),
        edit={'stderr': [_SETTINGS_TEXT, r'\1EOF at column 11']},
        codes=frozenset({2}),
    ),
    Fixture(
        name='changed prefix',
        entry='D1',
        tree='malformed',
        args=('update', '--check'),
        edit={'stderr': [_PREFIX, _RENAMED]},
        codes=frozenset({2}),
        shows=(('stderr', ''),),
    ),
    Fixture(
        name='naming text',
        entry='D1',
        tree='pattern',
        args=('lint',),
        edit={'stderr': [_NAMING_TEXT, r'\1unclosed group']},
        codes=frozenset({2}),
    ),
    # D2: the same usage error or help page in another layout
    Fixture(
        name='parser message',
        entry='D2',
        tree='snapshot',
        args=('lint', '--parity'),
        edit={'stderr': [_WHOLE, f"error: unexpected argument '--parity'{_REFRAMED}"]},
        codes=frozenset({2}),
        notice=False,
    ),
    Fixture(
        name='parameter message',
        entry='D2',
        tree='snapshot',
        args=('search', _ABSENT, '--limit', '0'),
        edit={'stderr': [_FRAME, rf'\1{_REFRAMED}']},
        codes=frozenset({2}),
    ),
    Fixture(
        name='changed parameter message',
        entry='D2',
        tree='snapshot',
        args=('map', '--depth', '-1'),
        edit={'stderr': [_FRAME, f'Error: Invalid value: Reworded.{_REFRAMED}']},
        codes=frozenset({2}),
        shows=(('stderr', ''),),
    ),
    Fixture(
        name='help page',
        entry='D2',
        tree='snapshot',
        args=('lint', '--help'),
        edit={'stdout': [_USAGE_LAST, r'\2\n\1']},
        codes=frozenset({0}),
        notice=False,
    ),
    Fixture(
        name='help page without a sentence',
        entry='D2',
        tree='snapshot',
        args=('lint', '-h'),
        edit={'stdout': [_SENTENCE, '']},
        codes=frozenset({0}),
        notice=False,
        shows=(('stdout', ''),),
    ),
    # D2: where the parsers read one command line in another order, a help
    # page, the version or a refusal, and beside each a shape that keeps the
    # answer v1 gives
    Fixture(
        name='help before an unknown option',
        entry='D2',
        tree='snapshot',
        args=('--help', '--parity'),
        edit=_ROOT_PAGE,
        codes=frozenset({2}),
        notice=False,
        inside='',
    ),
    Fixture(
        name='version before an unknown option',
        entry='D2',
        tree='snapshot',
        args=('--version', '--parity'),
        edit=_VERSIONED,
        codes=frozenset({2}),
        notice=False,
        inside='',
    ),
    Fixture(
        name='command help before an unknown option',
        entry='D2',
        tree='snapshot',
        args=('install', '--help', '--parity'),
        edit=_PAGE,
        codes=frozenset({2}),
        notice=False,
        inside='',
    ),
    Fixture(
        name='help before a flag given a value',
        entry='D2',
        tree='snapshot',
        args=('install', '--help', '--project=x'),
        edit=_PAGE,
        codes=frozenset({2}),
        notice=False,
        inside='',
    ),
    Fixture(
        name='short help before a flag given a value',
        entry='D2',
        tree='snapshot',
        args=('install', '-h', '--link=1'),
        edit=_PAGE,
        codes=frozenset({2}),
        notice=False,
        inside='',
    ),
    Fixture(
        name='unknown option before help',
        entry='D2',
        tree='snapshot',
        args=('install', '--parity', '--help'),
        edit=_PAGE,
        codes=frozenset({2}),
        notice=False,
        inside='',
        shows=(('stdout', ''), ('stderr', ''), ('exit', ''), ('unexpected', 'exit 0')),
    ),
    Fixture(
        name='extra argument before help',
        entry='D2',
        tree='snapshot',
        args=('install', 'extra', '--help'),
        edit={
            'stdout': [_WHOLE, ''],
            'stderr': [_KEPT, _UNEXPECTED.format(arg='extra')],
            'exit': 2,
        },
        codes=frozenset({0}),
        notice=False,
        inside='',
    ),
    Fixture(
        name='help before an extra argument',
        entry='D2',
        tree='snapshot',
        args=('install', '--help', 'extra'),
        edit={
            'stdout': [_WHOLE, ''],
            'stderr': [_KEPT, _UNEXPECTED.format(arg='extra')],
            'exit': 2,
        },
        codes=frozenset({0}),
        notice=False,
        inside='',
        shows=(('stdout', ''), ('stderr', ''), ('exit', ''), ('unexpected', 'exit 2')),
    ),
    Fixture(
        name='help before the letter a cluster refuses',
        entry='D2',
        tree='snapshot',
        args=('install', '-hp'),
        edit=_PAGE,
        codes=frozenset({2}),
        notice=False,
        inside='',
    ),
    Fixture(
        name='flag before an extra argument',
        entry='D2',
        tree='snapshot',
        args=('install', '--project', 'extra', '--help'),
        edit={
            'stdout': [_WHOLE, ''],
            'stderr': [_KEPT, _UNEXPECTED.format(arg='extra')],
            'exit': 2,
        },
        codes=frozenset({0}),
        notice=False,
        inside='',
    ),
    Fixture(
        name='lone dash before help',
        entry='D2',
        tree='snapshot',
        args=('install', '-', '--help'),
        edit={
            'stdout': [_WHOLE, ''],
            'stderr': [_KEPT, _UNEXPECTED.format(arg='-')],
            'exit': 2,
        },
        codes=frozenset({0}),
        notice=False,
        inside='',
    ),
    Fixture(
        name='separator before command help',
        entry='D2',
        tree='snapshot',
        args=('--', 'install', '--help'),
        edit={
            'stdout': [_WHOLE, ''],
            'stderr': [_KEPT, _UNEXPECTED.format(arg='install')],
            'exit': 2,
        },
        codes=frozenset({0}),
        notice=False,
        inside='',
    ),
    Fixture(
        name='separator before the version',
        entry='D2',
        tree='snapshot',
        args=('--', '--version'),
        edit={
            'stdout': [_WHOLE, ''],
            'stderr': [_KEPT, _UNEXPECTED.format(arg='--version')],
            'exit': 2,
        },
        codes=frozenset({0}),
        notice=False,
        inside='',
    ),
    Fixture(
        name='separator before a command',
        entry='D2',
        tree='snapshot',
        args=('--', 'lint'),
        edit={
            'stdout': [_WHOLE, ''],
            'stderr': [_KEPT, _UNEXPECTED.format(arg='lint')],
            'exit': 2,
        },
        codes=frozenset({0, 1}),
        inside='',
        shows=(('stdout', ''), ('stderr', ''), ('exit', ''), ('unexpected', 'exit 2')),
    ),
    # D20: where the parsers read a command line with a valued option in
    # another order, a help page or a refusal, and beside them a shape that
    # keeps the answer v1 gives
    Fixture(
        name='help before an option that lacks its value',
        entry='D20',
        tree='snapshot',
        args=('read', '--help', '--lines'),
        edit=_READ_PAGE,
        codes=frozenset({2}),
        notice=False,
        inside='',
    ),
    Fixture(
        name='extra argument beside a valued option before help',
        entry='D20',
        tree='snapshot',
        args=('read', 'page', 'extra', '--path', 'elsewhere', '--help'),
        edit={
            'stdout': [_WHOLE, ''],
            'stderr': [_KEPT, _UNEXPECTED.format(arg='extra')],
            'exit': 2,
        },
        codes=frozenset({0}),
        notice=False,
        inside='',
    ),
    Fixture(
        name='option that lacks its value before help',
        entry='D20',
        tree='snapshot',
        args=('read', '--lines', '--help'),
        edit=_READ_PAGE,
        codes=frozenset({2}),
        notice=False,
        inside='',
        shows=(('stdout', ''), ('stderr', ''), ('exit', ''), ('unexpected', 'exit 0')),
    ),
    # D3: a refusal of input that v1 runs
    Fixture(
        name='regex construct',
        entry='D3',
        tree='snapshot',
        args=('match', f'{_ABSENT}*+'),
        edit=_REFUSED,
        codes=frozenset({0, 1}),
    ),
    Fixture(
        name='supported construct',
        entry='D3',
        tree='snapshot',
        args=('match', f'{_ABSENT}+'),
        edit=_REFUSED,
        codes=frozenset({0, 1}),
        shows=(('stderr', ''), ('exit', ''), ('unexpected', 'exit 2')),
    ),
    Fixture(
        name='regex nesting',
        entry='D3',
        tree='snapshot',
        args=('match', f'({_NESTED})'),
        edit=_REFUSED,
        codes=frozenset({0, 1}),
    ),
    Fixture(
        name='supported nesting',
        entry='D3',
        tree='snapshot',
        args=('match', _NESTED),
        edit=_REFUSED,
        codes=frozenset({0, 1}),
        shows=(('stderr', ''), ('exit', ''), ('unexpected', 'exit 2')),
    ),
    Fixture(
        name='named character',
        entry='D3',
        tree='snapshot',
        args=('match', f'{_NAMED}{_ABSENT}'),
        edit=_REFUSED,
        codes=frozenset({0, 1}),
    ),
    Fixture(
        name='commented name',
        entry='D3',
        tree='snapshot',
        args=('match', f'(?#{_NAMED}){_ABSENT}'),
        edit=_REFUSED,
        codes=frozenset({0, 1}),
        shows=(('stderr', ''), ('exit', ''), ('unexpected', 'exit 2')),
    ),
    Fixture(
        name='rejected name',
        entry='D3',
        tree='snapshot',
        args=('match', r'[\N{EM DASH}--]'),
        edit=_REFUSED,
        codes=frozenset({2}),
    ),
    Fixture(
        name='rejected pattern',
        entry='D3',
        tree='snapshot',
        args=('match', '[a--]('),
        edit=_REFUSED,
        codes=frozenset({2}),
        shows=(('stderr', ''),),
    ),
    Fixture(
        name='named zone',
        entry='D3',
        tree='zone',
        args=('lint',),
        edit=_REFUSED_ZONE,
        codes=frozenset({0, 1}),
    ),
    Fixture(
        name='unnamed field',
        entry='D3',
        tree='zone',
        args=('map',),
        edit=_REFUSED,
        codes=frozenset({0}),
        shows=(('stdout', ''), ('stderr', ''), ('exit', ''), ('unexpected', 'exit 2')),
    ),
)


def run(
    corpus: Corpus,
    base: Side,
    *,
    work: pathlib.Path,
    now: str,
    seed: int = 0,
) -> list[Check]:
    """Check the harness on ``corpus`` with one engine on both sides.

    Args:
        corpus: The wiki to run on.
        base: The engine both sides run.
        work: New folder for the snapshot and the clones. It is removed at
            the end when every check passed. Otherwise it keeps the
            snapshot and, under ``failed/<check>``, the trees of every run
            of each failed check.
        now: RFC 3339 instant for ``WIKI_FREEZE_TIME``.
        seed: Seed of the matrix sample.

    Returns:
        The clean check, then one check per row of :data:`CHECKS`. The
        ``notice`` row is left out for an engine that prints no notice, and
        the ``identity`` row for one that writes no identity record.

    """
    plan = runner.prepare(corpus, work=work, seed=seed)
    records: dict[str, Run] = {}
    result = [clean(plan, base, now=now, keep=True, records=records)]
    _settle(plan, result[-1])
    result.extend(checks(plan, base, records, now=now))
    if all(check.passed for check in result):
        runner.discard(plan)
    return result


def checks(
    plan: Plan,
    base: Side,
    records: Mapping[str, Run],
    *,
    now: str,
) -> list[Check]:
    """Run each doctored check of ``base`` against the clean check's records.

    The undoctored side of a check is the first side of the clean check,
    whose run of the check's stage is compared again in place of being run
    again: the same engine on the same snapshot, which the clean check has
    shown answers alike under two hash seeds. A check that failed keeps
    the trees of its doctored side under ``failed/<check>`` in the plan's
    work folder; one that passed leaves none.

    Args:
        plan: The snapshot the clean check ran on.
        base: The engine both sides run.
        records: The first side's run of each stage of :data:`STAGES`, by
            the stage's name, from :func:`clean`.
        now: RFC 3339 instant for ``WIKI_FREEZE_TIME``.

    Returns:
        One check per row of :data:`CHECKS`. The ``notice`` row is left out
        for an engine that prints no notice, and the ``identity`` row for
        one that writes no identity record.

    """
    result = []
    for name, kind, stage in CHECKS:
        if (kind == 'notice') and not base.notice:
            continue
        if (kind == 'identity') and not base.identity:
            continue
        check = doctored(plan, base, name, now=now, keep=True, reference=records[stage])
        result.append(check)
        _settle(plan, check)
    return result


def clean(
    plan: Plan,
    base: Side,
    *,
    now: str,
    keep: bool = False,
    records: Optional[dict[str, Run]] = None,
) -> Check:
    """Run the whole matrix with ``base`` on both sides, under two hash seeds.

    Args:
        plan: The snapshot to run on.
        base: The engine both sides run.
        now: RFC 3339 instant for ``WIKI_FREEZE_TIME``.
        keep: Whether to leave the tree of every run in the plan's
            :attr:`~parity.runner.Plan.kept` folder.
        records: A dict that takes the first side's run of each stage of
            :data:`STAGES`, for :func:`checks`. ``None`` keeps none.

    Returns:
        The check, which expects no difference.

    """
    each = None if records is None else _recorder(records)
    found = runner.run(plan, _seeded(base), now=now, keep=keep, each=each)
    return Check(
        name='clean',
        expected=(),
        found=found.differences,
        report=found.report,
        streams=found.streams,
        excused=found.excused,
    )


def doctored(
    plan: Plan,
    base: Side,
    name: str,
    *,
    now: str,
    keep: bool = False,
    reference: Optional[Run] = None,
) -> Check:
    """Run one stage with ``base`` against a doctored copy of itself.

    The doctored side changes one thing in the stage's last command. In the
    ``foreign`` check it is a second engine that keeps its caches under
    names of its own and holds the command of that last case alone: v1 runs
    every other case on its clone, and in its own case it writes one of
    v1's cache files.

    Args:
        plan: The snapshot to run on.
        base: The engine both sides run.
        name: Name of a row of :data:`CHECKS`.
        now: RFC 3339 instant for ``WIKI_FREEZE_TIME``.
        keep: Whether to leave the tree of every run in the plan's
            :attr:`~parity.runner.Plan.kept` folder.
        reference: The undoctored side's run of the stage, which the
            doctored run is compared against in place of a new one: the
            first side's run of the clean check. ``None`` runs it.

    Returns:
        The check, which expects exactly the differences the one change
        must show as.

    Raises:
        ValueError: If the stage runs its last command twice: the doctored
            side tells its target by the command's arguments.

    """
    # find the stage's last command
    ((kind, stage),) = ((kind, stage) for check, kind, stage in CHECKS if check == name)
    (planned,) = (planned for planned in plan.stages if planned.name == stage)
    case = planned.cases[-1]
    target = runner.command(case, plan.root)
    commands = [runner.command(other, plan.root) for other in planned.cases]
    if commands.count(target) != 1:
        raise ValueError(f'Stage {stage!r} runs its last command more than once.')
    # wrap the second side in the doctor
    one, two = _seeded(base)
    # -P keeps the harness's own modules off the wrapper's import path
    argv = (
        sys.executable,
        '-P',
        f'{doctor.__file__}',
        kind,
        json.dumps(target),
        f'{plan.root / _acts_on(name)}',
        f'{len(two.argv)}',
        *two.argv,
    )
    changed = dataclasses.replace(two, name=f'doctored {name}', argv=argv)
    commands = None
    if name == _FOREIGN:
        changed = dataclasses.replace(changed, caches=_OWN)
        commands = [case.args[0]]
    expected = tuple(
        Difference(stage, changed.name, case.name, aspect, detail)
        for aspect, detail in _shows_as(name, kind, case, plan.corpus)
    )
    # run the one stage, the doctored side alone where the other's run is given
    found = runner.run(
        plan=plan,
        sides=[one, changed],
        now=now,
        only=[stage],
        keep=keep,
        commands=commands,
        reused=None if reference is None else {stage: reference},
    )
    return Check(
        name=f'doctored {name}',
        expected=expected,
        found=found.differences,
        report=found.report,
        streams=found.streams,
        excused=found.excused,
    )


def registry(
    corpus: Corpus,
    base: Side,
    *,
    work: pathlib.Path,
    now: str,
) -> list[Check]:
    """Check the classifiers of the registry on ``corpus`` with one engine.

    Args:
        corpus: The wiki to run on. The fixtures bring their own inputs
            and arguments, so any wiki proves them.
        base: The engine both sides run: by itself as the reference, and
            behind a stand-in. Its judge answers the classifiers.
        work: New folder for the snapshot and the clones. It is removed at
            the end when every check passed. Otherwise it keeps the
            snapshot and, under ``failed/<check>``, the trees of every run
            of each failed check.
        now: RFC 3339 instant for ``WIKI_FREEZE_TIME``.

    Returns:
        One check per tree of :data:`TREES`.

    """
    plan = runner.prepare(corpus, work=work)
    result = []
    for tree in TREES:
        result.append(fixtures(plan, base, tree, now=now, keep=True))
        _settle(plan, result[-1])
    if all(check.passed for check in result):
        runner.discard(plan)
    return result


def fixtures(
    plan: Plan,
    base: Side,
    tree: str,
    *,
    now: str,
    keep: bool = False,
) -> Check:
    """Run the fixtures of one tree with ``base`` against a stand-in.

    The stand-in runs ``base`` and answers each fixture's command as its
    edit says. Both sides run with no zone file on the search path of
    ``zoneinfo`` and with a ``tzdata`` package that holds one zone, so the
    interpreter loads a zone an engine that reads zone files cannot.

    Args:
        plan: The snapshot to run on.
        base: The engine both sides run.
        tree: Name of a tree of :data:`TREES`.
        now: RFC 3339 instant for ``WIKI_FREEZE_TIME``.
        keep: Whether to leave the tree of every run in the plan's
            :attr:`~parity.runner.Plan.kept` folder.

    Returns:
        The check, which expects each fixture excused under its entry, or
        reported with exactly the differences a negative fixture shows.

    """
    chosen = [fixture for fixture in FIXTURES if fixture.tree == tree]
    cases = tuple(
        Case(
            name=fixture.name,
            args=fixture.args,
            inside=fixture.inside,
            codes=fixture.codes,
            notice=fixture.notice,
        )
        for fixture in chosen
    )
    name = _STAGE.format(tree=tree)
    stage = Stage(name=name, cases=cases, settings=_settings(plan, tree))
    # write a zone the interpreter loads from the package, and no file to
    # find it in
    zones = plan.work / _ZONES
    zone = zones / 'tzdata' / 'zoneinfo' / 'Parity' / 'Zone'
    empty = zones / 'none'
    if not zone.exists():
        zone.parent.mkdir(parents=True)
        zone.write_bytes(_TZIF)
        empty.mkdir()
        # NOTE: each folder is a package of its own, so that the interpreter
        #   imports this `tzdata` ahead of one a side's venv holds: a folder
        #   with no `__init__.py` gives way to a package further down the path
        for folder in zone.parents[:3]:
            (folder / '__init__.py').touch()
    env = {'PYTHONPATH': f'{zones}', 'PYTHONTZPATH': f'{empty}'}
    one, two = (
        dataclasses.replace(seeded, env={**seeded.env, **env})
        for seeded in _seeded(base)
    )
    edits = [
        [runner.command(case, plan.root), fixture.edit]
        for case, fixture in zip(cases, chosen)
    ]
    # -P keeps the harness's own modules off the wrapper's import path
    argv = (
        sys.executable,
        '-P',
        f'{standin.__file__}',
        json.dumps(edits),
        f'{len(two.argv)}',
        *two.argv,
    )
    other = dataclasses.replace(two, name=_STANDIN, argv=argv)
    expected = tuple(
        Difference(stage.name, other.name, fixture.name, aspect, detail)
        for fixture in chosen
        for aspect, detail in fixture.shows
    )
    registered = tuple(
        Excused(stage.name, other.name, fixture.name, fixture.entry)
        for fixture in chosen
        if not fixture.shows
    )
    staged = dataclasses.replace(plan, stages=(stage,))
    found = runner.run(staged, [one, other], now=now, keep=keep)
    return Check(
        name=stage.name,
        expected=expected,
        found=found.differences,
        report=found.report,
        streams=found.streams,
        registered=registered,
        excused=found.excused,
    )


# ------ helper functions


def _recorder(records: dict[str, Run]) -> Callable[[Stage, Sequence[Run]], None]:
    """Return a function that keeps the first run of each stage of :data:`STAGES`."""

    def keep(stage: Stage, runs: Sequence[Run]) -> None:
        """Keep the first run of ``stage`` in ``records``, for a doctored check."""
        if stage.name in STAGES:
            records[stage.name] = runs[0]

    return keep


def _settle(plan: Plan, check: Check) -> None:
    """Remove the trees a passed check kept, and file those of a failed one."""
    if check.passed:
        shutil.rmtree(plan.kept)
        return
    target = plan.work / _FAILED / check.name
    target.parent.mkdir(exist_ok=True)
    plan.kept.rename(target)


def _settings(plan: Plan, tree: str) -> Optional[str]:
    """Return the text of the settings file ``tree`` starts with.

    ``None`` for the tree that keeps the file the snapshot holds.
    """
    path = plan.work / _SNAPSHOT / plan.corpus.root / WIKI_SETTINGS
    text = path.read_text(encoding='utf-8')
    if tree == _CUT:
        return text.rstrip()[:-1]
    if not TREES[tree]:
        return None
    held = json.loads(text)
    for key, value in TREES[tree].items():
        # keep the members of a block that the tree does not set
        if isinstance(value, dict) and isinstance(held.get(key), dict):
            value = {**held[key], **value}
        held[key] = value
    return json.dumps(held, indent=2) + '\n'


def _seeded(base: Side) -> list[Side]:
    """Return ``base`` twice, each under its own fixed hash seed."""
    return [
        dataclasses.replace(
            base,
            name=f'{base.name} seed {value}',
            env={**base.env, 'PYTHONHASHSEED': value},
        )
        for value in _SEEDS
    ]


def _acts_on(name: str) -> str:
    """Return the path the doctored side of check ``name`` acts on, below the wiki root."""
    if name in ('extra', 'stray'):
        return _EXTRA
    if name in ('counts', 'cache-mode', _FOREIGN):
        return _COUNTS
    if name in ('index', 'schema'):
        return _SEARCH
    return WIKI_SETTINGS


def _shows_as(
    name: str,
    kind: str,
    case: Case,
    corpus: Corpus,
) -> list[tuple[str, str]]:
    """Return the aspect and detail of each difference a doctored command must show."""
    if kind in ('stdout', 'stderr', 'notice', 'identity'):
        return [(kind, '')]
    # the low bit flips in the one exit code the case allows
    if kind == 'exit':
        (code,) = case.codes
        return [('exit', ''), ('unexpected', f'exit {code ^ 1}')]
    if kind == 'counts':
        return [('cache', f'word_counts.json: {COUNTS_KEY}')]
    if kind == 'index':
        return [
            ('cache', f'search.db: files: {INDEX_PATH}'),
            ('cache', f'search.db: notes_fts: {INDEX_PATH}'),
        ]
    if kind == 'schema':
        return [('cache', f'search.db: schema: {SCHEMA_TABLE}')]
    target = _acts_on(name)
    # a cache file of v1's, written by a side that keeps its own
    if name == _FOREIGN:
        return [('cache', f'{target[len(CACHE) + 1 :]}: a file of another side')]
    # a path of the cache folder is compared by the cache rule alone
    if target.startswith(f'{CACHE}/'):
        return [('cache', f'file list: {target[len(CACHE) + 1 :]}')]
    relpath = runner.manifest_path(corpus, target)
    # a byte or a mode changed in place leaves the file's inode and mtime
    if kind in ('file', 'mode'):
        return [('tree', relpath)]
    # the same bytes under a new inode leave the manifest as it was
    if kind == 'rewrite':
        return [('touched', relpath)]
    result = [('tree', relpath), ('touched', relpath)]
    if not case.writes:
        result.append(('wrote', relpath))
    return result
