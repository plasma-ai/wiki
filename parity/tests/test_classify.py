"""Test the ``parity.classify`` module.

The registry check runs each classifier on whole commands. This module
carries what one command cannot show: where the oracle-side judge draws
the line of the supported set, and the parts of each classifier's frame
that hold a difference just outside an entry apart from one inside it.
"""

from __future__ import annotations

import base64
import pathlib
from typing import Any, Optional

import pytest

from parity import cache, classify, compare, side
from parity.compare import Difference, Record, Run
from parity.judge import NESTING_LIMIT, PARSE_LIMIT
from parity.matrix import Case, Stage
from parity.side import Outcome

from .conftest import NOW, _needs_git

__all__ = [
    'test_judge_draws_the_line_of_the_supported_set',
    'test_judge_judges_nesting_by_depth_alone',
    'test_judge_calls_a_named_character_outside_the_set',
    'test_classifier_excuses_only_its_own_frame',
    'test_forbidden_exit_code_is_excused_only_with_a_refusal',
]

pytestmark = _needs_git

# every construct of the supported set in one pattern
_INSIDE = (
    r'^\A\b\B\d\D\w\W\s\S.[a-z\d^]|(?:x)(?P<n>y)(?P=n)(z)\2'
    r'(?=a)(?!b)(?<=c)(?<!d)a*?b+?c??d{1,2}\Z$'
)
# the reason the judge gives a repeat of what can match the empty text
_EMPTY_REPEAT = 'repeat of what can match the empty text'
# the reason the judge gives groups nested too deep
_DEEP = 'groups nested too deep'
# the reason the judge gives a named character
_NAMED = 'named character'
# the prefixes a library's text follows: in a malformed settings file, behind
# an invalid query, and behind an invalid pattern
_MALFORMED = b'Error: Malformed JSON in .wiki/settings.json: '
_QUERY = b"Error: Invalid FTS5 query '\"': "
_INVALID = b"Error: Invalid regex '(': "
# the text `json` raises on a settings file cut short, `{"parity": `, which v1
# prints behind its prefix
_RAISED = b'Expecting value: line 1 column 12 (char 11)\n'
# a usage error as v1 prints one that wiki's own code raised, the same in
# another layout, and one the parser detected
_USAGE = (
    b"Usage: wiki map [OPTIONS] [name]\nTry 'wiki map --help' for help.\n\n"
    b'Error: Invalid value: --depth must be >= 0.\n'
)
_KEPT = b'Error: Invalid value: --depth must be >= 0.\n\nUsage: wiki map [NAME]\n'
# the line both sides open stderr with while `WIKI_FREEZE_TIME` pins the clock
_PINNED = b'WIKI_FREEZE_TIME is set: timestamps use its fixed instant, not the clock.\n'
_PARSER = (
    b"Usage: wiki lint [OPTIONS]\nTry 'wiki lint --help' for help.\n\n"
    b'Error: No such option: --parity\n'
)
# a help page and a usage error of the root and of `install`, as v1 prints
# them, and a refusal of an argument in the other parser's words
_ROOT_PAGE = b'Usage: wiki [OPTIONS] COMMAND [ARGS]...\n\n  Wiki.\n'
_ROOT_UNKNOWN = (
    b"Usage: wiki [OPTIONS] COMMAND [ARGS]...\nTry 'wiki -h' for help.\n\n"
    b'Error: No such option: --parity\n'
)
_PAGE = b'Usage: wiki install [OPTIONS]\n\n  Install.\n'
# the help page of `install` with its options: a flag, an option that takes a
# value, and the help option
_FLAGGED = (
    b'Usage: wiki install [OPTIONS]\n\n  Install.\n\nOptions:\n'
    b'  --project   In the project.\n  --path <str>  Root.\n  -h, --help  Help.\n'
)
_UNKNOWN = (
    b"Usage: wiki install [OPTIONS]\nTry 'wiki install -h' for help.\n\n"
    b'Error: No such option: --parity (Possible options: --project)\n'
)
_VALUED = b"Error: Option '--project' does not take a value.\n"
_MISSING = (
    b"Usage: wiki install [OPTIONS]\nTry 'wiki install -h' for help.\n\n"
    b"Error: Missing argument 'NAME'.\n"
)
# v1's refusal of a letter of a short cluster, and the usage error of a command
# that has no help option, with no `Try` line
_CLUSTERED = (
    b"Usage: wiki install [OPTIONS]\nTry 'wiki install -h' for help.\n\n"
    b'Error: No such option: -x\n'
)
_BARE = b"Usage: wiki _merge [OPTIONS] BASE\n\nError: Missing argument 'BASE'.\n"
_UNEXPECTED = b"error: unexpected argument 'extra' found\n"
# v1's usage errors of an option given no value and of a short argument it
# names by its first letter, and the help page of `read` with an option that
# takes a value
_LACKS = b"Error: Option '--lines' requires an argument.\n"
_FIELD_LACKS = b"Error: Option '--field' requires an argument.\n"
_FIRST_LETTER = (
    b"Usage: wiki read [OPTIONS] {name}\nTry 'wiki read --help' for help.\n\n"
    b'Error: No such option: -2\n'
)
# help pages in the other parser's layout: a description, then the usage line
_INSTALL_SHOWN = (
    b'Install.\n\nUsage: wiki install [OPTIONS]\n\nOptions:\n  -h, --help  Help\n'
)
_READ_SHOWN = (
    b'Read.\n\nUsage: wiki read [OPTIONS] <NAME>\n\nOptions:\n  -h, --help  Help\n'
)
_MATCH_SHOWN = b'Match.\n\nUsage: wiki match [OPTIONS] <PATTERN>\n'
_ROOT_SHOWN = b'Wiki.\n\nUsage: wiki <COMMAND>\n\nCommands:\n  read  Read\n'
_READ_PAGE = (
    b'Usage: wiki read [OPTIONS] {name}\n\n  Read.\n\nOptions:\n'
    b'  --path <str>  Root.\n  -h, --help    Help.\n'
)
# a help page of `map` as v1 prints it, with a default, and one in the other
# parser's layout; and the root page with a completion option and the commands
_DEFAULTED = (
    b'Usage: wiki map [OPTIONS] [name]\n\n  Print a tree.\n\nArguments:\n'
    b'  name <str>  Restrict scope.  [required]\n\nOptions:\n'
    b'  --desc / --no-desc  Show descriptions from parent index.  [default:\n'
    b'                      desc]\n  -h, --help          Show help.\n'
)
_LAID_OUT = (
    b'Print a tree.\n\nUsage: wiki map [OPTIONS] <NAME>\n\nArguments:\n'
    b'  <NAME>\n          Restrict scope.\n\nOptions:\n      --desc\n'
    b'          Show descriptions from parent index.  [default: desc]\n\n'
    b'      --no-desc\n          Show descriptions from parent index.\n\n'
    b'  -h, --help\n          Show help.\n'
)
_COMPLETED = (
    b'Usage: wiki [OPTIONS] COMMAND [ARGS]...\n\n  Wiki.\n\nOptions:\n'
    b'  --version             Show the version.\n'
    b'  --install-completion  Install completion for\n'
    b'                        the shell.\n'
    b'  -h, --help            Show help.\n\nCommands:\n  map  Print a tree.\n'
)
# a settings file whose `timestamp.timezone` is outside the supported set
_ZONE = b'{"timestamp": {"timezone": "Parity/Other"}}'
# a pattern `re` rejects past a name it holds, and v1's hint and error for
# it, under `match` and as `naming.pattern`
_NAMED_RANGE = r'[\N{EM DASH}--]'
_REJECTED = (
    b'',
    b'Possible set difference: hint.\n'
    b"Error: Invalid regex '[\\\\N{EM DASH}--]': bad character range\n",
    2,
)
_NAMING_RANGE = b'{"naming": {"pattern": "[\\\\N{EM DASH}--]"}}'
_NAMING_ERROR = (
    b'Error: naming.pattern in .wiki/settings.json is not a valid regex: '
    b'bad character range\n'
)


@pytest.fixture(scope='module')
def judge(
    tmp_path_factory: pytest.TempPathFactory,
    engine: side.Side,
) -> classify.Judge:
    """Return the oracle side's judge, with one zone file on its search path."""
    home = tmp_path_factory.mktemp('judge')
    zones = home / 'zones'
    (zones / 'Parity').mkdir(parents=True)
    (zones / 'Parity' / 'Zone').write_bytes(b'')
    env = side.environment(engine, home, now=NOW)
    return classify.Judge(engine.judge, env={**env, 'PYTHONTZPATH': f'{zones}'})


def _settings(text: str) -> dict[str, Any]:
    """Return the request for a settings file that holds ``text``."""
    data = base64.b64encode(text.encode('utf-8')).decode('ascii')
    return {'kind': 'settings', 'data': data}


@pytest.mark.parametrize(
    argnames=('asked', 'outside'),
    argvalues=[
        # regex constructs
        ({'kind': 'regex', 'pattern': _INSIDE}, []),
        ({'kind': 'regex', 'pattern': 'a*+'}, ['possessive quantifier']),
        ({'kind': 'regex', 'pattern': '(?>a)'}, ['atomic group']),
        ({'kind': 'regex', 'pattern': '(a)(?(1)b|c)'}, ['conditional group']),
        ({'kind': 'regex', 'pattern': r'(?a)\w'}, ['flag a']),
        ({'kind': 'regex', 'pattern': r'(?a:\w)'}, ['flag a']),
        ({'kind': 'regex', 'pattern': r'(?imsx)a . b'}, []),
        # a backreference, with and without case folding in force
        ({'kind': 'regex', 'pattern': r'(a)\1'}, []),
        (
            {'kind': 'regex', 'pattern': r'(a)\1', 'flags': 'i'},
            ['backreference under flag i'],
        ),
        ({'kind': 'regex', 'pattern': r'(?i:(a)\1)'}, ['backreference under flag i']),
        ({'kind': 'regex', 'pattern': r'(?-i:(a)\1)', 'flags': 'i'}, []),
        # a repeat of what can match the empty text, and one of what cannot
        ({'kind': 'regex', 'pattern': '(a*)*'}, [_EMPTY_REPEAT]),
        ({'kind': 'regex', 'pattern': '(?:a|)+?'}, [_EMPTY_REPEAT]),
        ({'kind': 'regex', 'pattern': '(x?){2}'}, [_EMPTY_REPEAT]),
        ({'kind': 'regex', 'pattern': '(a*)?'}, []),
        ({'kind': 'regex', 'pattern': '(a+)*'}, []),
        # zones, by the files on the search path
        ({'kind': 'zone', 'key': 'Parity/Zone'}, []),
        ({'kind': 'zone', 'key': 'Parity/Other'}, ['no zone file on the search path']),
        # the fields of a settings file
        (
            _settings(
                '{"naming": {"pattern": "a*+"},'
                ' "timestamp": {"timezone": "Parity/Other"}}'
            ),
            [
                'naming.pattern: possessive quantifier',
                'timestamp.timezone: no zone file on the search path',
            ],
        ),
        (
            _settings(
                '{"naming": {"pattern": "a+"},'
                ' "timestamp": {"format": "%Y", "timezone": "Parity/Zone"}}'
            ),
            [],
        ),
    ],
    ids=[
        'whole set',
        'possessive quantifier',
        'atomic group',
        'conditional group',
        'flag a',
        'flag a in a group',
        'flags imsx',
        'backreference',
        'backreference under i',
        'backreference in an i group',
        'backreference in a group without i',
        'repeat of an empty match',
        'lazy repeat of an empty match',
        'counted repeat of an empty match',
        'one round of an empty match',
        'repeat of a match that is not empty',
        'zone with a file',
        'zone without a file',
        'fields outside the set',
        'fields inside the set',
    ],
)
def test_judge_draws_the_line_of_the_supported_set(
    judge: classify.Judge,
    asked: dict[str, Any],
    outside: list[str],
) -> None:
    """The oracle's interpreter calls an input unsupported exactly outside the set.

    Each kind of input is asked on both sides of its line. An input the
    judge wrongly calls unsupported would excuse a refusal of something
    every engine must run; one it wrongly calls supported would report a
    refusal the registry allows.
    """
    answer = judge.ask(**asked)
    assert answer['outside'] == outside
    assert answer.get('error') is None


def _nested(depth: int, after: str = '') -> str:
    """Return a pattern of ``depth`` nested groups, then ``after``."""
    return '(' * depth + 'a' + ')' * depth + after


@pytest.mark.parametrize(
    argnames=('pattern', 'error', 'outside'),
    argvalues=[
        (_nested(NESTING_LIMIT), False, []),
        (_nested(NESTING_LIMIT + 1), False, [_DEEP]),
        # a branch of a conditional is a level too
        (
            '(a)(?(1)' + _nested(NESTING_LIMIT) + ')',
            False,
            ['conditional group', _DEEP],
        ),
        # Python's own error past the groups, where the engine reads to it
        (_nested(PARSE_LIMIT, '[('), True, []),
        (_nested(PARSE_LIMIT + 1, '[('), True, [_DEEP]),
        # nesting past the interpreter's stack
        (_nested(3_000), True, [_DEEP]),
    ],
    ids=[
        'nesting the engine compiles',
        'nesting past it',
        'nesting in a conditional',
        'error after the nesting the engine reads',
        'error after nesting past it',
        'nesting past the stack',
    ],
)
def test_judge_judges_nesting_by_depth_alone(
    judge: classify.Judge,
    pattern: str,
    error: bool,
    outside: list[str],
) -> None:
    """Groups nested deeper than an engine compiles put a pattern outside the set.

    The depth is the parser's, as far as it reads: groups nested deeper
    than an engine's parser reads put the pattern outside the set whatever
    ``re`` makes of it, so a refusal there is excused where Python raises
    an error past the groups, or runs out of its own stack.
    """
    answer = judge.ask(kind='regex', pattern=pattern)
    assert answer['outside'] == outside
    assert (answer['error'] is not None) == error


@pytest.mark.parametrize(
    argnames=('pattern', 'flags', 'error', 'outside'),
    argvalues=[
        (r'\N{LATIN SMALL LETTER A}', '', False, [_NAMED]),
        (r'[\N{LATIN SMALL LETTER A}-z]', '', False, [_NAMED]),
        # a name `re` does not hold
        (r'\N{PARITY NO SUCH NAME}', '', True, [_NAMED]),
        # a range with a named end, out of order
        (r'[b-\N{LATIN SMALL LETTER A}]', '', True, [_NAMED]),
        (r'[\N{PARITY NO SUCH NAME}-a]', '', True, [_NAMED]),
        # a named character in a class under a scoped verbose flag, where `#`
        # opens no comment
        ('(?x:[#\\N{PARITY NO SUCH NAME}] # \\N{X}\n)', '', True, [_NAMED]),
        # spellings that name no character
        ('(?x) # \\N{PARITY NO SUCH NAME}\na', '', False, []),
        (r'# \N{PARITY NO SUCH NAME}', 'x', False, []),
        (r'(?#\N{PARITY NO SUCH NAME})a', '', False, []),
        (r'\\N{2}', '', False, []),
        # an error of another kind past a named character, and one the parser
        # stops at before it
        (r'\N{PARITY NO SUCH NAME}(', '', True, [_NAMED]),
        (r'[\N{LATIN SMALL LETTER A}z-a]', '', True, [_NAMED]),
        (r')\N{LATIN SMALL LETTER A}', '', True, []),
        (r'\N{LATIN SMALL LETTER A', '', True, []),
    ],
    ids=[
        'named character',
        'named range',
        'unknown name',
        'named range out of order',
        'unknown name in a range',
        'class under a scoped verbose flag',
        'verbose comment',
        'comment under the flag x',
        'comment group',
        'escaped backslash',
        'error past an unknown name',
        'bad range beside a named character',
        'error before a named character',
        'name cut short',
    ],
)
def test_judge_calls_a_named_character_outside_the_set(
    judge: classify.Judge,
    pattern: str,
    flags: str,
    error: bool,
    outside: list[str],
) -> None:
    r"""A named character, ``\N{...}``, puts a pattern outside the set where the parser reads one.

    An engine with no table of names refuses it whatever ``re`` makes of
    the pattern, since it cannot tell which error Python gives past the
    name; a pattern whose parser stops before a name stays inside.
    """
    answer = judge.ask(kind='regex', pattern=pattern, flags=flags)
    assert answer['outside'] == outside
    assert (answer['error'] is not None) == error


def _record(
    tmp_path: pathlib.Path,
    stdout: bytes,
    stderr: bytes,
    code: int,
    *,
    touched: tuple[str, ...] = (),
    settings: Optional[bytes] = None,
) -> Record:
    """Return what one command did, on a tree with no caches."""
    return Record(
        outcome=Outcome(stdout=stdout, stderr=stderr, code=code),
        touched=touched,
        changes={},
        view=cache.view(tmp_path, {}),
        settings=settings,
    )


@pytest.mark.parametrize(
    argnames=('args', 'settings', 'first', 'second', 'touched', 'entry'),
    argvalues=[
        # D3: v1 ran, the other side refused input outside the set
        (('match', 'a*+'), None, (b'x\n', b'', 0), (b'', b'Error: No.\n', 2), (), 'D3'),
        (
            ('match', 'a*+'),
            None,
            (b'x\n', b'', 0),
            (b'x', b'Error: No.\n', 2),
            (),
            None,
        ),
        (
            ('match', 'a*+'),
            None,
            (b'x\n', b'', 0),
            (b'', b'Error: No.\n', 2),
            ('tree/page.md',),
            None,
        ),
        (
            ('match', 'a*+'),
            None,
            (b'x\n', b'', 0),
            (b'', b'Error: No.\nmore\n', 2),
            (),
            None,
        ),
        (('match', 'a*+'), None, (b'', b'x\n', 2), (b'', b'Error: No.\n', 2), (), None),
        (('match', 'a*+'), None, (b'x\n', b'', 0), (b'', b'Error: No.\n', 1), (), None),
        # D3: v1 rejected a pattern outside the set whatever `re` makes of it
        (('match', _NAMED_RANGE), None, _REJECTED, (b'', b'Error: No.\n', 2), (), 'D3'),
        (
            ('match', _NAMED_RANGE),
            None,
            (b'', _REJECTED[1] + b'more\n', 2),
            (b'', b'Error: No.\n', 2),
            (),
            None,
        ),
        (('match', '[a--]('), None, _REJECTED, (b'', b'Error: No.\n', 2), (), None),
        (
            ('lint',),
            _NAMING_RANGE,
            (b'', _NAMING_ERROR, 2),
            (b'', b'Error: naming.pattern: No.\n', 2),
            (),
            'D3',
        ),
        (
            ('lint',),
            _NAMING_RANGE,
            (b'', _NAMING_ERROR, 2),
            (b'', b'Error: No.\n', 2),
            (),
            None,
        ),
        # D3: the pattern is the first positional argument, under its flags
        (
            ('match', '--field', 'desc', '--', 'a*+', 'folder'),
            None,
            (b'x\n', b'', 0),
            (b'', b'Error: No.\n', 2),
            (),
            'D3',
        ),
        (
            ('match', '--field', 'a*+', 'a+'),
            None,
            (b'x\n', b'', 0),
            (b'', b'Error: No.\n', 2),
            (),
            None,
        ),
        (
            ('match', '-ai', r'(a)\1'),
            None,
            (b'x\n', b'', 0),
            (b'', b'Error: No.\n', 2),
            (),
            'D3',
        ),
        (
            ('match', '-af', 'i', r'(a)\1'),
            None,
            (b'x\n', b'', 0),
            (b'', b'Error: No.\n', 2),
            (),
            None,
        ),
        (
            ('match', '--ignore-case', r'(a)\1'),
            None,
            (b'x\n', b'', 0),
            (b'', b'Error: No.\n', 2),
            (),
            'D3',
        ),
        # D3: a settings field is refused in a line that names it
        (
            ('read', 'page'),
            _ZONE,
            (b'x\n', b'', 0),
            (b'', b'Error: timestamp.timezone: No.\n', 2),
            (),
            'D3',
        ),
        (
            ('read', 'page'),
            _ZONE,
            (b'x\n', b'', 0),
            (b'', b'Error: naming.pattern: No.\n', 2),
            (),
            None,
        ),
        (
            ('read', 'page'),
            _ZONE,
            (b'', b'Error: Wiki entry not found: page\n', 2),
            (b'', b'Error: timestamp.timezone: No.\n', 2),
            (),
            'D3',
        ),
        (
            ('read', 'page'),
            _ZONE,
            (b'', b'Error: Wiki entry not found: page\n', 2),
            (b'', b'Error: naming.pattern: No.\n', 2),
            (),
            None,
        ),
        # D1: a text after the prefix, where v1's is what its own reader raises
        (
            ('lint',),
            b'{"parity": ',
            (b'', _MALFORMED + _RAISED, 2),
            (b'', _MALFORMED + b'two\n', 2),
            (),
            'D1',
        ),
        (
            ('lint',),
            b'{"parity": ',
            (b'', _MALFORMED + _RAISED, 2),
            (b'', _MALFORMED + b'\n', 2),
            (),
            None,
        ),
        (
            ('lint',),
            b'{"parity": ',
            (b'', _MALFORMED + _RAISED, 2),
            (b'', _MALFORMED + b'two\nmore\n', 2),
            (),
            None,
        ),
        (
            ('lint',),
            b'{"parity": ',
            (b'', _MALFORMED + _RAISED + b'more\n', 2),
            (b'', _MALFORMED + b'two\n', 2),
            (),
            None,
        ),
        (
            ('lint',),
            b'{"parity": ',
            (b'', _MALFORMED + _RAISED, 2),
            (b'', _MALFORMED + b'two\n', 1),
            (),
            None,
        ),
        (
            ('lint',),
            b'{"parity": 1}',
            (b'', _MALFORMED + _RAISED, 2),
            (b'', _MALFORMED + b'two\n', 2),
            (),
            None,
        ),
        # D1: no library's text, where v1 refuses the JSON text in words of its
        # own before `json` raises on it
        (
            ('lint',),
            b'{"parity": ' + b'9' * 4301 + b'}',
            (b'', _MALFORMED + b'number too large to represent\n', 2),
            (b'', _MALFORMED + b'two\n', 2),
            (),
            None,
        ),
        (
            ('lint',),
            b'{"parity": NaN,}',
            (b'', _MALFORMED + b'NaN is not a JSON number\n', 2),
            (b'', _MALFORMED + b'two\n', 2),
            (),
            None,
        ),
        (
            ('lint',),
            b'{"a": 1, "a": 2} x',
            (b'', _MALFORMED + b"duplicate key 'a'\n", 2),
            (b'', _MALFORMED + b'two\n', 2),
            (),
            None,
        ),
        (
            ('lint',),
            b'[' * 130 + b'x',
            (b'', _MALFORMED + b'nested more than 127 levels deep\n', 2),
            (b'', _MALFORMED + b'two\n', 2),
            (),
            None,
        ),
        # D1: a text after the query, behind v1's own prefix
        (
            ('search', '"', '--raw'),
            None,
            (b'', _QUERY + b'one\n', 2),
            (b'', _QUERY + b'two\n', 2),
            (),
            'D1',
        ),
        (
            ('search', '"', '--raw'),
            None,
            (b'', _QUERY + b'one\n', 2),
            (b'', b"Error: Invalid query '\"': two\n", 2),
            (),
            None,
        ),
        # D1: the text `re` raises on the pattern, behind v1's own prefix
        (
            ('match', '('),
            None,
            (b'', _INVALID + b'missing ), unterminated subpattern at position 0\n', 2),
            (b'', _INVALID + b'unclosed group\n', 2),
            (),
            'D1',
        ),
        (
            ('match', '('),
            None,
            (b'', b'Error: missing ), unterminated subpattern at position 0\n', 2),
            (b'', b'Error: unclosed group\n', 2),
            (),
            None,
        ),
        # D1: v1's text is another error than its `re` raises on the pattern
        (
            ('match', '('),
            None,
            (b'', _INVALID + b'No wiki found.\n', 2),
            (b'', _INVALID + b'Nothing here.\n', 2),
            (),
            None,
        ),
        # D2: the message line of wiki's own code, alone
        (('map', '--depth', '-1'), None, (b'', _USAGE, 2), (b'', _KEPT, 2), (), 'D2'),
        (
            ('map', '--depth', '-1'),
            None,
            (b'', _USAGE, 2),
            (b'', _KEPT + b'note: more\n', 2),
            (),
            None,
        ),
        (('map', '--depth', '-1'), None, (b'', _USAGE, 1), (b'', _KEPT, 1), (), None),
        (
            ('map', '--depth', '-1'),
            None,
            (b'', _USAGE, 2),
            (b'', _KEPT, 2),
            ('tree/page.md',),
            None,
        ),
        (
            ('map', '--depth', '-1'),
            None,
            (b'x\n', _USAGE, 2),
            (b'x\n', _KEPT, 2),
            (),
            None,
        ),
        (
            ('map', '--depth', '-1'),
            None,
            (b'', _PINNED + _USAGE, 2),
            (b'', _PINNED + _KEPT, 2),
            (),
            'D2',
        ),
        (
            ('map', '--depth', '-1'),
            None,
            (b'', _PINNED + _USAGE, 2),
            (b'', _KEPT, 2),
            (),
            None,
        ),
        # D2: the message line of the parser, in the other parser's words
        (
            ('lint', '--parity'),
            None,
            (b'', _PARSER, 2),
            (b'', b"error: unexpected argument '--parity'\n", 2),
            (),
            'D2',
        ),
        (('lint', '--parity'), None, (b'', _PARSER, 2), (b'', b'', 2), (), None),
        (
            ('install', '--project=x'),
            None,
            (b'', _VALUED, 2),
            (b'', b"error: unexpected value 'x' for '--project' found\n", 2),
            (),
            'D2',
        ),
        (
            ('_merge',),
            None,
            (b'', _BARE, 2),
            (b'', b"error: the argument '<BASE>' is required\n", 2),
            (),
            'D2',
        ),
        (
            ('read', 'page'),
            None,
            (b'', b'Error: No wiki found.\n', 2),
            (b'', b'Error: No wiki here.\n', 2),
            (),
            None,
        ),
        # D2: a help page only where help was asked for and shown
        (('lint', '--help'), None, (b'Usage: a\n', b'', 0), (b'b\n', b'', 0), (), 'D2'),
        (('lint',), None, (b'Usage: a\n', b'', 0), (b'b\n', b'', 0), (), None),
        (('lint', '--help'), None, (b'Usage: a\n', b'', 2), (b'b\n', b'', 2), (), None),
        (
            ('search', '--', '--help'),
            None,
            (b'a\n', b'', 0),
            (b'b\n', b'', 0),
            (),
            None,
        ),
        (('lint', '--help'), None, (b'Usage: a\n', b'', 0), (b'', b'', 0), (), None),
        (('lint', '-h'), None, (b'Usage: a\n', b'', 0), (b'b\n', b'', 0), (), 'D2'),
        (('map', '--help'), None, (_DEFAULTED, b'', 0), (_LAID_OUT, b'', 0), (), 'D2'),
        (
            ('map', '--help'),
            None,
            (_DEFAULTED, b'', 0),
            (_LAID_OUT.replace(b'  [default: desc]', b''), b'', 0),
            (),
            None,
        ),
        (
            ('map', '--help'),
            None,
            (_DEFAULTED, b'', 0),
            (_LAID_OUT.replace(b'--no-desc', b'--none'), b'', 0),
            (),
            None,
        ),
        (
            ('map', '--help'),
            None,
            (_DEFAULTED, b'', 0),
            (_LAID_OUT.replace(b'Restrict scope.', b'Scope.'), b'', 0),
            (),
            None,
        ),
        (
            ('--help',),
            None,
            (_COMPLETED, b'', 0),
            (
                b'Wiki.\n\nOptions:\n  --version\n    Show the version.\n  -h, --help\n    Show help.\n',
                b'',
                0,
            ),
            (),
            'D2',
        ),
        # D2: the help page as the usage error of a run with no command
        ((), None, (b'', _ROOT_PAGE, 2), (b'', b'Wiki.\n', 2), (), 'D2'),
        (('--',), None, (b'', _ROOT_PAGE, 2), (b'', b'Wiki.\n', 2), (), 'D2'),
        (('lint',), None, (b'', _ROOT_PAGE, 2), (b'', b'Wiki.\n', 2), (), None),
        ((), None, (b'', _ROOT_PAGE, 2), (b'', b'', 2), (), None),
        # D2: the parser's order, a help or the version option first
        (
            ('install', '--help', '--parity'),
            None,
            (b'', _UNKNOWN, 2),
            (_INSTALL_SHOWN, b'', 0),
            (),
            'D2',
        ),
        (
            ('install', '--help', '--parity'),
            None,
            (b'', _UNKNOWN, 2),
            (b'Installed wiki -> .claude/skills/wiki.\n', b'', 0),
            (),
            None,
        ),
        (
            ('install', '--help', '--parity'),
            None,
            (b'', _UNKNOWN, 2),
            (_READ_SHOWN, b'', 0),
            (),
            None,
        ),
        (
            ('--help', '--parity'),
            None,
            (b'', _ROOT_UNKNOWN, 2),
            (_ROOT_SHOWN, b'', 0),
            (),
            'D2',
        ),
        (
            ('--help', '--parity'),
            None,
            (b'', _ROOT_UNKNOWN, 2),
            (_INSTALL_SHOWN, b'', 0),
            (),
            None,
        ),
        (
            ('install', '-h', '--project=x'),
            None,
            (b'', _VALUED, 2),
            (_INSTALL_SHOWN, b'', 0),
            (),
            'D2',
        ),
        (
            ('install', '--project', '-hx'),
            None,
            (b'', _CLUSTERED, 2),
            (_INSTALL_SHOWN, b'', 0),
            (),
            'D2',
        ),
        (
            ('install', '-xh'),
            None,
            (b'', _CLUSTERED, 2),
            (_INSTALL_SHOWN, b'', 0),
            (),
            None,
        ),
        (
            ('--version', '--parity'),
            None,
            (b'', _ROOT_UNKNOWN, 2),
            (b'2.0.0\n', b'', 0),
            (),
            'D2',
        ),
        (
            ('--version', '--parity'),
            None,
            (b'', _ROOT_UNKNOWN, 2),
            (b'2.0.0\nmore\n', b'', 0),
            (),
            None,
        ),
        (
            ('install', '--parity', '--help'),
            None,
            (b'', _UNKNOWN, 2),
            (_INSTALL_SHOWN, b'', 0),
            (),
            None,
        ),
        (
            ('--help', 'install', '--parity'),
            None,
            (b'', _UNKNOWN, 2),
            (_INSTALL_SHOWN, b'', 0),
            (),
            None,
        ),
        (
            ('install', '--version', '--parity'),
            None,
            (b'', _UNKNOWN, 2),
            (b'2.0.0\n', b'', 0),
            (),
            None,
        ),
        (
            ('install', '--help', '--parity'),
            None,
            (b'', _MISSING, 2),
            (_INSTALL_SHOWN, b'', 0),
            (),
            None,
        ),
        (
            ('install', '--help', '--parity'),
            None,
            (b'', _UNKNOWN, 2),
            (_INSTALL_SHOWN, b'note\n', 0),
            (),
            None,
        ),
        (
            ('install', '--help', '--', '--parity'),
            None,
            (b'', _UNKNOWN, 2),
            (_INSTALL_SHOWN, b'', 0),
            (),
            None,
        ),
        (
            ('install', '--help', '--parity'),
            None,
            (b'', _UNKNOWN, 2),
            (_INSTALL_SHOWN, b'', 0),
            ('tree/page.md',),
            None,
        ),
        # D2: the first letter of a short argument v1 refuses, behind help
        (
            ('read', '--help', '-2:'),
            None,
            (b'', _FIRST_LETTER, 2),
            (_READ_SHOWN, b'', 0),
            (),
            'D2',
        ),
        (
            ('read', '-2:', '--help'),
            None,
            (b'', _FIRST_LETTER, 2),
            (_READ_SHOWN, b'', 0),
            (),
            None,
        ),
        # D20: a help option before an option that lacks its value
        (
            ('read', '--help', '--lines'),
            None,
            (b'', _LACKS, 2),
            (_READ_SHOWN, b'', 0),
            (),
            'D20',
        ),
        (
            ('match', '-h', '--field'),
            None,
            (b'', _FIELD_LACKS, 2),
            (_MATCH_SHOWN, b'', 0),
            (),
            'D20',
        ),
        (
            ('read', '--help', '--lines'),
            None,
            (b'', _LACKS, 2),
            (b'Read.\nthe text of the page\n', b'', 0),
            (),
            None,
        ),
        (
            ('read', '--help', '--lines'),
            None,
            (b'', _LACKS, 2),
            (_MATCH_SHOWN, b'', 0),
            (),
            None,
        ),
        (
            ('read', '--lines', '--help'),
            None,
            (b'', _LACKS, 2),
            (_READ_SHOWN, b'', 0),
            (),
            None,
        ),
        (
            ('read', '--help', '--lines'),
            None,
            (b'', _LACKS, 2),
            (_READ_SHOWN, b'x\n', 0),
            (),
            None,
        ),
        # D20: an argument too many beside a valued option, before help
        (
            ('read', 'p', 'extra', '--path', 'x', '--help'),
            None,
            (_READ_PAGE, b'', 0),
            (b'', _UNEXPECTED, 2),
            (),
            'D20',
        ),
        (
            ('read', 'p', 'extra', '--path=x', '--help'),
            None,
            (_READ_PAGE, b'', 0),
            (b'', _UNEXPECTED, 2),
            (),
            'D20',
        ),
        (
            ('read', 'p', '--path', 'x', '--help'),
            None,
            (_READ_PAGE, b'', 0),
            (b'', _UNEXPECTED, 2),
            (),
            None,
        ),
        (
            ('read', 'p', 'extra', '--path', '--help'),
            None,
            (_READ_PAGE, b'', 0),
            (b'', _UNEXPECTED, 2),
            (),
            None,
        ),
        # D2: the parser's order, an argument too many first
        (
            ('install', 'extra', '--help'),
            None,
            (_PAGE, b'', 0),
            (b'', _UNEXPECTED, 2),
            (),
            'D2',
        ),
        (
            ('search', 'a', 'b', 'extra', '-h'),
            None,
            (b'Usage: wiki search [OPTIONS] QUERY [NAME]\n', b'', 0),
            (b'', _UNEXPECTED, 2),
            (),
            'D2',
        ),
        (
            ('read', 'page', '--help'),
            None,
            (b'Usage: wiki read [OPTIONS] NAME\n', b'', 0),
            (b'', _UNEXPECTED, 2),
            (),
            None,
        ),
        (
            ('wiki', 'extra', '--help'),
            None,
            (_ROOT_PAGE, b'', 0),
            (b'', _UNEXPECTED, 2),
            (),
            None,
        ),
        (
            ('install', '--project', 'extra', '--help'),
            None,
            (_PAGE, b'', 0),
            (b'', _UNEXPECTED, 2),
            (),
            None,
        ),
        (
            ('install', '--project', 'extra', '-hh'),
            None,
            (_FLAGGED, b'', 0),
            (b'', _UNEXPECTED, 2),
            (),
            'D2',
        ),
        (
            ('install', '--path', 'extra', '--help'),
            None,
            (_FLAGGED, b'', 0),
            (b'', _UNEXPECTED, 2),
            (),
            None,
        ),
        (
            ('install', '-', '--help'),
            None,
            (_FLAGGED, b'', 0),
            (b'', _UNEXPECTED, 2),
            (),
            'D2',
        ),
        (
            ('install', '--help', 'extra'),
            None,
            (_PAGE, b'', 0),
            (b'', _UNEXPECTED, 2),
            (),
            None,
        ),
        (
            ('install', 'extra', '--help'),
            None,
            (_PAGE, b'', 0),
            (b'x\n', _UNEXPECTED, 2),
            (),
            None,
        ),
        # D2: the parser's order, a `--` first
        (
            ('--', 'install', '--help'),
            None,
            (_PAGE, b'', 0),
            (b'', _UNEXPECTED, 2),
            (),
            'D2',
        ),
        (
            ('--', '--version'),
            None,
            (b'1.0\n', b'', 0),
            (b'', _UNEXPECTED, 2),
            (),
            'D2',
        ),
        (
            ('--', '-hh'),
            None,
            (_ROOT_PAGE, b'', 0),
            (b'', _UNEXPECTED, 2),
            (),
            'D2',
        ),
        (
            ('--', 'lint'),
            None,
            (b'No issues found.\n', b'', 0),
            (b'', _UNEXPECTED, 2),
            (),
            None,
        ),
        (
            ('--', 'install', '--', '--help'),
            None,
            (_PAGE, b'', 0),
            (b'', _UNEXPECTED, 2),
            (),
            None,
        ),
    ],
    ids=[
        'refusal',
        'refusal that printed',
        'refusal that wrote',
        'refusal in two lines',
        'refusal where v1 refused',
        'refusal with another exit code',
        'refusal where v1 rejected the name',
        'refusal where v1 printed past its error',
        'refusal where v1 rejected a pattern inside the set',
        'field refused where v1 rejected its name',
        'field unnamed where v1 rejected its name',
        'pattern behind options',
        'pattern that is an option value',
        'pattern under a short flag',
        'pattern beside a short value',
        'pattern under a long flag',
        'field refused by name',
        'field refused under another name',
        'field refused where v1 failed on its own',
        'field unnamed where v1 failed on its own',
        'malformed text',
        'malformed with no text',
        'malformed with a line behind the text',
        "malformed with a line behind v1's text",
        'malformed with another exit code',
        'malformed where v1 reads',
        'malformed past the digit limit',
        'malformed by NaN',
        'malformed by a key named twice',
        'malformed past the depth limit',
        'query text',
        'query text behind another prefix',
        'pattern text',
        'pattern text behind no prefix',
        'another error',
        'kept message',
        'kept message with more',
        'usage error that exits 1',
        'usage error that wrote',
        'usage error that printed',
        'kept message behind the pinned clock',
        'kept message where v1 alone pinned the clock',
        'parser message',
        'parser message with no words',
        'parser message with no frame',
        'parser message with no help option',
        'error of a command with no frame',
        'help page',
        'page without help',
        'help that exits 2',
        'page that is no help',
        'help with no page',
        'short help page',
        'help page with its default',
        'help page without its default',
        'help page without an option',
        'help page without an argument text',
        'root page without its completion options and commands',
        'empty command line',
        'lone separator',
        'help page as the error of a command',
        'help page as an error with no words',
        'help before an unknown option',
        'product before an unknown option',
        "another command's page before an unknown option",
        'root help before an unknown option',
        "command page as the root's before an unknown option",
        'short help before a flag given a value',
        'help before the letter a cluster refuses',
        'letter a cluster refuses before help',
        'version before an unknown option',
        'version in two lines',
        'unknown option before help',
        'help at another level',
        'version behind a command',
        'help before another usage error',
        'help with a line on stderr',
        'option behind a separator',
        'help that wrote',
        'help before the first letter v1 refuses',
        'first letter v1 refuses before help',
        'help before an option that lacks its value',
        'short help before an option that lacks its value',
        'product before an option that lacks its value',
        "another command's page before an option that lacks its value",
        'option that lacks its value before help',
        'help before a lacking option with a line on stderr',
        'argument too many beside a valued option',
        'argument too many beside a valued option with an equals sign',
        'valued option and no argument too many',
        'valued option whose value is the help option',
        'argument too many before help',
        'argument past the optional one',
        'argument the command takes',
        'root page',
        'option the page does not list among the arguments',
        'flag among the arguments',
        'option with a value among the arguments',
        'lone dash as an argument',
        'help before an argument too many',
        'refused argument that printed',
        'separator before command help',
        'separator before the version',
        'separator before a short cluster',
        'separator before a command',
        'help behind a second separator',
    ],
)
def test_classifier_excuses_only_its_own_frame(
    tmp_path: pathlib.Path,
    judge: classify.Judge,
    args: tuple[str, ...],
    settings: Optional[bytes],
    first: tuple[bytes, bytes, int],
    second: tuple[bytes, bytes, int],
    touched: tuple[str, ...],
    entry: Optional[str],
) -> None:
    """A command is excused under an entry only when the whole frame holds.

    Each excused command stands beside neighbors that differ from it in
    one part of the frame: a refusal that printed, wrote, ran long, met a
    v1 that refused too or named another settings field, or met a v1 that
    rejected a pattern but printed past its error, rejected one inside the
    set, or rejected a settings field's pattern the refusal does not name; a library's text
    with no text, with a line behind it, with another exit code, behind
    another prefix or none, where v1's own reader does not raise, or where
    v1 words its own refusal of the JSON text before its reader raises (an
    integer past the digit limit, NaN, a key named twice, deep nesting); a
    usage error that wrote, printed, said nothing or holds a line beside
    the kept message, or that a pinned clock's line opens on one side
    alone; a page where no help was asked for or none was shown, and a help
    page as the usage error of a command line that holds a command. Where
    the parsers read in another order, a page or a version stands for v1's
    usage error only behind a help or the version
    option that comes first at the refused option's level, or an ``h``
    that comes first in the refused letter's cluster; a refusal for v1's
    help page only past the arguments its usage line names, beside the
    flags its page lists and before any other option; and a refusal of a
    first ``--`` only where v1 printed a page or the version.
    Every neighbor stays a difference. The pattern of a ``match``
    command is found as the command line finds it.
    """
    one = _record(tmp_path, *first, settings=settings)
    two = _record(tmp_path, *second, touched=touched, settings=settings)
    names = ('stdout', 'stderr', 'exit')
    aspects = {name for name, a, b in zip(names, first, second) if a != b}
    if touched:
        aspects.add('touched')
    command = classify.Command(
        args=args,
        first=one,
        second=two,
        aspects=frozenset(aspects),
    )
    assert classify.explain(command, judge) == entry


@pytest.mark.parametrize(
    argnames=('settings', 'first', 'second', 'entry', 'kept'),
    argvalues=[
        (
            _ZONE,
            (b'x\n', b'', 0),
            (b'', b'Error: timestamp.timezone: No.\n', 2),
            'D3',
            [],
        ),
        (
            b'{"parity": ',
            (b'', _MALFORMED + _RAISED, 2),
            (b'', _MALFORMED + b'two\n', 2),
            'D1',
            ['one', 'two'],
        ),
    ],
    ids=['refusal', 'text'],
)
def test_forbidden_exit_code_is_excused_only_with_a_refusal(
    tmp_path: pathlib.Path,
    judge: classify.Judge,
    settings: bytes,
    first: tuple[bytes, bytes, int],
    second: tuple[bytes, bytes, int],
    entry: str,
    kept: list[str],
) -> None:
    """An exit code its case forbids passes only as the end of a registered refusal.

    The case allows exit code 0. A refusal the registry allows ends with
    exit code 2 where v1 ended with 0, and that code is excused with the
    rest of the command. Two sides that both end with 2 and differ in a
    library's text are excused in that text alone: neither ran the command
    the case is built for, and each is still reported.
    """
    stage = Stage(name='stage', cases=(Case(name='lint', args=('lint',)),))
    runs = [
        Run(
            name=name,
            baseline={},
            view=cache.view(tmp_path, {}),
            records=(_record(tmp_path, *outcome, settings=settings),),
            final={},
        )
        for name, outcome in (('one', first), ('two', second))
    ]
    found = compare.stage(stage, runs, folder='tree/wiki/.wiki/cache')
    assert Difference('stage', 'two', 'lint', 'unexpected', 'exit 2') in found
    left, excused = classify.apply(stage, runs, found, judge=judge)
    assert excused == [classify.Excused('stage', 'two', 'lint', entry)]
    expected = [
        Difference('stage', name, 'lint', 'unexpected', 'exit 2') for name in kept
    ]
    assert left == expected
