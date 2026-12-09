"""Functions for classifying the registered differences.

A classifier reads one command as two sides ran it and says whether its
registry entry explains everything the two did differently. The first run of
a stage is the reference: the classifiers take it for v1, and ask the judge
of its side what v1's own interpreter makes of the command's input.
"""

from __future__ import annotations

import base64
import dataclasses
import json
import re
import subprocess
from collections.abc import Callable, Iterable, Mapping, Sequence
from typing import Any, Optional

from .compare import Difference, Record, Run
from .matrix import Stage

__all__ = []

# the aspects that compare a later run with the first
_PAIRED = ('stdout', 'stderr', 'exit', 'tree', 'touched', 'cache')
# the label of an error line, and the wiki-written prefixes a library's text
# follows; the last two name the pattern or the query in its repr
_ERROR = b'Error: '
_NAMING = b'Error: naming.pattern in .wiki/settings.json is not a valid regex: '
_MALFORMED = b'Error: Malformed JSON in .wiki/settings.json: '
_INVALID = re.compile(
    rb'^Error: Invalid regex (?:\'(?:[^\'\\\n]|\\.)*\'|"(?:[^"\\\n]|\\.)*"): ',
    re.MULTILINE,
)
_QUERY = re.compile(
    rb'^Error: Invalid FTS5 query (?:\'(?:[^\'\\\n]|\\.)*\'|"(?:[^"\\\n]|\\.)*"): ',
    re.MULTILINE,
)
# the label of a reason the pattern of a `match` command is outside the set
_PATTERN = 'pattern: '
# a usage error as v1 prints it, with no `Try` line for a command that has no
# help option, and the message of one wiki's own code raises
_USAGE = re.compile(
    rb"\AUsage: [^\n]*\n(?:Try '[^\n]*' for help\.\n)?\nError: (?P<message>.*)\n\Z",
    re.DOTALL,
)
_PARAMETER = b'Invalid value: '
# the line both sides open stderr with while `WIKI_FREEZE_TIME` pins the clock,
# ahead of a usage error a command raises
_PINNED = b'WIKI_FREEZE_TIME is set: timestamps use its fixed instant, not the clock.\n'
# the usage errors v1's parser prints with no frame: a value an option lacks,
# and a value given to a flag
_UNFRAMED = re.compile(
    rb"\AError: (?P<message>Option '[^'\n]+' "
    rb'(?:requires (?:an argument|[0-9]+ arguments)|does not take a value)\.)\n\Z'
)
# the lines that frame a usage error, in either layout
_FRAMING = (b'Usage:', b"Try '", b'For more information')
# the options that ask for a help page, the root's option that asks for the
# version, and the argument that ends the options of a command line
_HELP = ('--help', '-h')
_VERSION = '--version'
_END = '--'
# the message of a usage error that names an option v1's parser refuses: one
# it does not know, and a flag given a value
_REFUSED_OPTION = re.compile(
    rb'\ANo such option: (?P<unknown>\S+)(?: \(Possible options: [^\n]*\))?\Z'
    rb"|\AOption '(?P<flag>[^'\n]+)' does not take a value\.\Z"
)
# the message of a usage error that names an option given no value
_LACKING = re.compile(
    rb"\AOption '(?P<option>[^'\n]+)' requires (?:an argument|[0-9]+ arguments)\.\Z",
)
# the first line of a command's help page as v1 prints it: the command, and
# the metavar of each argument it takes
_USAGE_LINE = re.compile(rb'\AUsage: \S+ (?P<command>\S+) \[OPTIONS\](?P<taken>.*)')
# the usage line of a help page in either layout, at the start of any line of
# it: the program, then what follows it
_SHOWN_USAGE = re.compile(rb'^Usage: \S+(?P<rest>[^\n]*)$', re.MULTILINE)
# the heading of a help page's options, an option line under it that names a
# flag (its names, with no metavar before the gap to its help text), and what
# parts the names of one option
_OPTIONS = b'\nOptions:\n'
_FLAG_LINE = re.compile(rb'^  (?P<names>-\S*(?:(?:, | / )-\S*)*)(?:  |$)', re.MULTILINE)
_FLAG_NAMES = re.compile(rb', | / ')
# a section heading of a help page as v1 prints it, an entry under one (its
# names, then a gap of two spaces or more before its text), an option's name
# among an entry's names, and the marker v1 puts after an argument's text
# that clap's layout says another way
_SECTION = re.compile(rb'\A[A-Z][a-z]+:\Z')
_ENTRY = re.compile(rb'\A  (?P<names>\S+(?: \S+)*)(?: {2,}(?P<text>.*))?\Z')
_NAME = re.compile(rb'(?<![\w-])--?\w[\w-]*')
_REQUIRED = b'[required]'
# the section of v1's root page that lists commands a second engine may not
# have, and typer's two completion options, which no second engine has
_COMMANDS = b'Commands:'
_COMPLETION = (b'--install-completion', b'--show-completion')
# a refusal: one error line
_REFUSAL = re.compile(rb'\AError: [^\n]+\n\Z')
# the options of `match` that take a value
_VALUED = ('--path', '--field')
# the option of `init` that takes the settings of the new wiki
_SETTINGS = '--settings'


class Judge:
    """The reference side's interpreter, asked what it makes of an input."""

    def __init__(self: Judge, argv: Sequence[str], *, env: Mapping[str, str]) -> None:
        """Initialize the judge.

        Args:
            argv: The whole command of the side's judge.
            env: The environment the side's commands run under.

        """
        self._argv = tuple(argv)
        self._env = dict(env)
        self._answers: dict[str, dict[str, Any]] = {}

    def ask(self: Judge, **request: Any) -> dict[str, Any]:
        """Return the judge's answer to one request, asked once."""
        line = json.dumps(request, sort_keys=True)
        if line not in self._answers:
            result = subprocess.run(
                self._argv,
                input=f'{line}\n',
                env=self._env,
                capture_output=True,
                encoding='utf-8',
                check=True,
            )
            self._answers[line] = json.loads(result.stdout)
        return self._answers[line]


@dataclasses.dataclass(frozen=True)
class Command:
    """One command as two sides ran it.

    Attributes:
        args: The wiki arguments, without ``--path``.
        first: What the command did on the reference side.
        second: What it did on the other side.
        aspects: The aspects the two differ in.

    """

    args: tuple[str, ...]
    first: Record
    second: Record
    aspects: frozenset[str]


@dataclasses.dataclass(frozen=True, order=True)
class Excused:
    """One command whose differences a registry entry explains.

    Attributes:
        stage: Name of the stage.
        run: Name of the run that differs from the stage's first run.
        case: Name of the case.
        entry: Id of the registry entry.

    """

    stage: str
    run: str
    case: str
    entry: str


def library_text(command: Command, judge: Optional[Judge]) -> bool:
    """Return whether the sides differ only in text a library wrote (D1).

    The two stderr streams may part once: at the end of a wiki-written
    prefix, with a library's text after it on both sides.
    """
    if command.aspects != {'stderr'}:
        return False
    first = command.first.outcome.stderr
    second = command.second.outcome.stderr
    pattern = _pattern(command.args, judge)
    settings = _settings(command.first.settings, judge)
    naming = settings['pattern']
    # excuse the text of an invalid pattern or of malformed settings, where
    # v1's is what its own `re` or `json` raises with: v1 refuses some JSON
    # text in words of its own before `json` raises on it
    invalid = [(opened[0], pattern) for opened in _INVALID.finditer(first)]
    for prefix, verdict in (*invalid, (_NAMING, naming), (_MALFORMED, settings)):
        if (verdict is None) or (verdict['error'] is None):
            continue
        tails = _tails(first, second, prefix)
        if (tails is not None) and (tails[0] == verdict['error'].encode('utf-8')):
            return True
    # excuse the text of SQLite behind an invalid query
    for opened in _QUERY.finditer(first):
        if _tails(first, second, opened[0]) is not None:
            return True
    return False


def usage(command: Command, judge: Optional[Judge]) -> bool:
    """Return whether the sides differ only in the parser's layout or order (D2).

    A help page keeps its exit code and its stream, and so does the page a
    run with no command prints as its usage error. A usage error keeps
    exit code 2, its stream and an empty stdout; a message wiki's own code
    raised keeps its line, and one the parser detected is the parser's.
    Where the sides differ in the exit code too, the parsers read one
    command line in another order (:func:`_reordered`).
    """
    first, second = command.first.outcome, command.second.outcome
    if 'exit' in command.aspects:
        return _reordered(command)
    if command.aspects == {'stdout'}:
        asked = any(_asks(arg) for arg in command.args)
        shown = asked and (first.code == second.code == 0)
        page = first.stdout
        return shown and page.startswith(b'Usage: ') and _keeps(page, second.stdout)
    if (command.aspects != {'stderr'}) or not (first.code == second.code == 2):
        return False
    if first.stdout or second.stdout:
        return False
    # a pinned clock's line opens both sides' stderr ahead of the error alike
    shown, said = first.stderr, second.stderr
    if shown.startswith(_PINNED) and said.startswith(_PINNED):
        shown, said = shown[len(_PINNED) :], said[len(_PINNED) :]
    error = _USAGE.match(shown) or _UNFRAMED.match(shown)
    # a run with no command prints the help page as its usage error
    if error is None:
        bare = command.args in ((), (_END,))
        return bare and shown.startswith(b'Usage: ') and _keeps(shown, said)
    # leave the parser's own message to the second side's parser
    if not error['message'].startswith(_PARAMETER):
        return bool(said)
    lines = [
        line
        for line in said.splitlines(keepends=True)
        if line.strip() and not line.startswith(_FRAMING)
    ]
    return b''.join(lines) == _ERROR + error['message'] + b'\n'


def _keeps(page: bytes, other: bytes) -> bool:
    """Return whether the help page ``other`` keeps what v1's ``page`` says.

    The layout is the parser's, but the page keeps v1's description, the
    name of each option, and the text of each argument and option with its
    ``[default: ...]`` marker: a page that leaves out an option, its text
    or its default says less than v1's. Texts are compared without their
    whitespace, since v1 wraps a hyphenated word at its hyphen. The
    commands of the root page and typer's completion options are left out,
    and so is the ``[required]`` marker, which clap's layout states by its
    brackets.
    """
    if not other:
        return False
    # the description's paragraphs and each entry's text, each a list of
    # lines, and the names of the options
    texts: list[list[bytes]] = [[]]
    names: list[bytes] = []
    section, skipped = None, False
    for line in page.splitlines()[1:]:
        if _SECTION.match(line) is not None:
            section, skipped = line, line == _COMMANDS
            texts.append([])
            continue
        if not line.strip():
            if section is None:
                texts.append([])
            continue
        entry = _ENTRY.match(line) if section is not None else None
        if entry is not None:
            given = _NAME.findall(entry['names'])
            completion = any(name in _COMPLETION for name in given)
            skipped = (section == _COMMANDS) or completion
            if skipped:
                continue
            names.extend(given)
            texts.append([])
            line = entry['text'] or b''
        if not skipped:
            texts[-1].append(line.replace(_REQUIRED, b''))
    said = b''.join(other.split())
    pieces = [b''.join(b''.join(text).split()) for text in texts]
    if not all(piece in said for piece in pieces):
        return False
    return all(
        re.search(rb'(?<![\w-])' + re.escape(name) + rb'(?![\w-])', other) is not None
        for name in names
    )


def _reordered(command: Command) -> bool:
    """Return whether the two parsers read one command line in another order (D2).

    v1's parser reads a whole command line before it acts on a help or the
    version option, and checks for arguments a command does not take after
    that; a second engine's acts on each argument as it reaches it. Three
    shapes part the two, and the sides may differ there in the exit code
    and both streams, and in nothing else:

    - a help or the version option before an option v1 refuses, unknown
      or a flag given a value, at one level of the command line: v1 exits
      2 with the usage error, and the other side prints the help page of
      the command the option stands in, or the version;
    - an argument more than a command takes before its help option: v1
      prints the help page, and the other side refuses the argument;
    - ``--`` first, where v1 prints a help page or the version: v1 reads
      the next argument as the command or as a root option, and the
      other side refuses it.
    """
    if command.aspects - {'stdout', 'stderr', 'exit'}:
        return False
    first, second = command.first.outcome, command.second.outcome
    args = list(command.args)
    head = args[: args.index(_END)] if _END in args else args
    if (first.code, second.code) == (2, 0):
        if first.stdout or second.stderr or not second.stdout:
            return False
        return _answered(head, first.stderr, second.stdout)
    if (first.code, second.code) != (0, 2):
        return False
    if first.stderr or second.stdout or not second.stderr:
        return False
    if args[:1] == [_END]:
        return _separated(args[1:], first.stdout)
    return _extra(head, first.stdout)


def valued_order(command: Command, judge: Optional[Judge]) -> bool:
    """Return whether the parsers read a valued option in another order (D20).

    Two shapes part the two parsers where an option that takes a value
    takes part, and the sides may differ there in the exit code and both
    streams, and in nothing else:

    - a help option before an option that takes a value and lacks it, as
      the last argument, at one level of the command line: v1 exits 2 with
      ``Option '<option>' requires an argument.``, and the other side
      prints the help page of the command the help option stands in;
    - an argument more than a command takes, before its help option, among
      flags and valued options with their values, one at least: v1 prints
      the help page, and the other side refuses the argument.
    """
    if command.aspects - {'stdout', 'stderr', 'exit'}:
        return False
    first, second = command.first.outcome, command.second.outcome
    args = list(command.args)
    head = args[: args.index(_END)] if _END in args else args
    if (first.code, second.code) == (2, 0):
        if first.stdout or second.stderr or not second.stdout:
            return False
        return _lacking(head, first.stderr, second.stdout)
    if (first.code, second.code) != (0, 2):
        return False
    if first.stderr or second.stdout or not second.stderr:
        return False
    return _extra_valued(head, first.stdout)


def refusal(command: Command, judge: Optional[Judge]) -> bool:
    """Return whether the second side refused input outside the supported set (D3).

    The second side wrote nothing, printed one error line and exited 2.
    Either v1 ran the command, and v1's own interpreter calls an input of
    the command unsupported; or v1 rejected a pattern as invalid, in its
    last line, and the judge calls that pattern outside the set whatever
    ``re`` makes of it. A settings field is refused in a line that names
    the field, whether v1 ran the command or ended 2 on an error of its
    own, which it meets after the field it takes.
    """
    first, second = command.first.outcome, command.second.outcome
    if second.code != 2:
        return False
    if second.stdout or command.second.touched or command.second.changes:
        return False
    if _REFUSAL.match(second.stderr) is None:
        return False
    if first.code not in (0, 1, 2):
        return False
    settings = _settings(command.first.settings, judge)
    # hold the refusal of a settings field to the field's name: v1 checks the
    # fields in every command that reads policy, so any other error of those
    # commands would pass for one
    if any(field.encode('utf-8') in second.stderr for field in settings['fields']):
        return True
    if first.code == 2:
        pattern = _pattern(command.args, judge)
        return _rejected(first.stderr, second.stderr, settings, pattern)
    pattern = _pattern(command.args, judge)
    return bool(pattern and pattern['outside'])


def _rejected(
    first: bytes,
    second: bytes,
    settings: Mapping[str, Any],
    pattern: Optional[Mapping[str, Any]],
) -> bool:
    """Return whether v1 rejected a pattern the second side may refuse.

    v1's stderr ``first`` ends in its line for an invalid pattern, behind
    any hint lines, and the judge calls the pattern it rejects outside the
    set though ``re`` rejects it too: where ``re`` raises, only a named
    character or groups nested past the depth a parser reads put a pattern
    outside the set, which a second engine cannot tell from the error
    Python gives. The pattern of ``naming.pattern`` is refused in a line of
    ``second`` that names the field.
    """
    last = first[first.rfind(b'\n', 0, len(first) - 1) + 1 :]
    if (pattern is not None) and (_INVALID.match(last) is not None):
        return (pattern['error'] is not None) and bool(pattern['outside'])
    naming = settings['pattern']
    if (naming is None) or not last.startswith(_NAMING):
        return False
    named = b'naming.pattern' in second
    return named and (naming['error'] is not None) and bool(naming['outside'])


def outside(
    args: Sequence[str],
    files: Iterable[bytes],
    judge: Optional[Judge],
) -> list[str]:
    """Return why an input of a command lies outside the supported set.

    The inputs are those of D3: the settings files the command may read,
    the settings an ``init`` command is given, and the pattern of a
    ``match`` command. A side with no judge leaves every input unjudged.

    Args:
        args: The wiki arguments of the command.
        files: The bytes of each settings file.
        judge: The judge of the reference side, or ``None``.

    Returns:
        Each reason, once; none for inputs inside the set.

    """
    inputs = list(files)
    given = _given(args)
    if given is not None:
        inputs.append(given)
    reasons: dict[str, None] = {}
    for data in inputs:
        reasons.update(dict.fromkeys(_settings(data, judge)['outside']))
    pattern = _pattern(args, judge)
    if pattern is not None:
        reasons.update(
            dict.fromkeys(f'{_PATTERN}{reason}' for reason in pattern['outside']),
        )
    return list(reasons)


#: the classifier of each registry entry that has one, by the entry's id
CLASSIFIERS: Mapping[str, Callable[[Command, Optional[Judge]], bool]] = {
    'D1': library_text,
    'D2': usage,
    'D3': refusal,
    'D20': valued_order,
}


def explain(command: Command, judge: Optional[Judge]) -> Optional[str]:
    """Return the id of the registry entry that explains ``command``, if any.

    Args:
        command: A command whose two sides differ.
        judge: The judge of the reference side; ``None`` for a side that
            has none, which no classifier that needs one then excuses.

    """
    for id, classifier in CLASSIFIERS.items():
        if classifier(command, judge):
            return id
    return None


def apply(
    stage: Stage,
    runs: Sequence[Run],
    found: Sequence[Difference],
    *,
    judge: Optional[Judge],
) -> tuple[list[Difference], list[Excused]]:
    """Take the differences a registry entry explains out of ``found``.

    A classifier judges a command whole: every difference between a later
    run and the first run on that command is excused together, or none is.
    A difference before the first command, after the last, or in a rule a
    run breaks by itself is never excused, except the exit code of a
    refusal its entry allows.

    Args:
        stage: The stage the runs covered.
        runs: The runs; the first is the reference.
        found: Every difference of the stage.
        judge: The judge of the reference side, or ``None``.

    Returns:
        The differences no entry explains, and the commands one does.

    """
    position = {case.name: index for index, case in enumerate(stage.cases)}
    later = {run.name: run for run in runs[1:]}
    # gather what each later run's command differs in
    aspects: dict[tuple[str, str], set[str]] = {}
    for difference in found:
        paired = (difference.run in later) and (difference.aspect in _PAIRED)
        if paired and (difference.case in position):
            key = (difference.run, difference.case)
            aspects.setdefault(key, set()).add(difference.aspect)
    # ask the classifiers about each such command
    entries = {}
    for (run, case), differing in aspects.items():
        index = position[case]
        command = Command(
            args=stage.cases[index].args,
            first=runs[0].records[index],
            second=later[run].records[index],
            aspects=frozenset(differing),
        )
        entry = explain(command, judge)
        if entry is not None:
            entries[(run, case)] = entry
    # keep what no entry explains
    kept = []
    for difference in found:
        differing = aspects.get((difference.run, difference.case), set())
        covered = difference.aspect in _PAIRED
        # cover the exit code a refusal ends with, which its case may forbid
        if (difference.aspect == 'unexpected') and ('exit' in differing):
            covered = True
        if covered and ((difference.run, difference.case) in entries):
            continue
        kept.append(difference)
    excused = [
        Excused(stage.name, run, case, entry) for (run, case), entry in entries.items()
    ]
    return kept, excused


# ------ helper functions


def _pattern(args: Sequence[str], judge: Optional[Judge]) -> Optional[dict[str, Any]]:
    """Return the judge's answer for the pattern of a ``match`` command line.

    The pattern is the command's first positional argument, and
    ``--ignore-case`` compiles it with the flag ``i``.
    """
    if (judge is None) or (tuple(args[:1]) != ('match',)):
        return None
    flags = ''
    positionals: list[str] = []
    rest = list(args[1:])
    while rest:
        item = rest.pop(0)
        if item == '--':
            positionals.extend(rest)
            break
        if item in _VALUED:
            rest[:1] = []
        elif item.startswith('--'):
            if item == '--ignore-case':
                flags = 'i'
        elif item.startswith('-') and (item != '-'):
            # skip the value of -f: the rest of its cluster, or the next argument
            letters, valued, value = item[1:].partition('f')
            if valued and not value:
                rest[:1] = []
            if 'i' in letters:
                flags = 'i'
        else:
            positionals.append(item)
    if not positionals:
        return None
    return judge.ask(kind='regex', pattern=positionals[0], flags=flags)


def _settings(data: Optional[bytes], judge: Optional[Judge]) -> dict[str, Any]:
    """Return the judge's answer for the bytes of a settings file, if there is one."""
    if (judge is None) or (data is None):
        return {
            'error': None,
            'fields': [],
            'outside': [],
            'pattern': None,
        }
    return judge.ask(kind='settings', data=base64.b64encode(data).decode('ascii'))


def _given(args: Sequence[str]) -> Optional[bytes]:
    """Return the settings an ``init`` command line gives the new wiki, as a file's bytes.

    The option's value is the next argument or follows ``=``, and the last
    ``--settings`` of a command line counts.
    """
    if tuple(args[:1]) != ('init',):
        return None
    given = None
    rest = list(args[1:])
    while rest:
        item = rest.pop(0)
        if item == '--':
            break
        name, joined, value = item.partition('=')
        if name != _SETTINGS:
            continue
        if not joined:
            value = rest.pop(0) if rest else ''
        given = value.encode('utf-8', 'surrogateescape')
    return given


def _tails(first: bytes, second: bytes, prefix: bytes) -> Optional[tuple[bytes, bytes]]:
    """Return what each stream holds behind its last line that opens with ``prefix``.

    ``None`` unless the streams are equal up to the end of that prefix and
    each then ends with one line of text.
    """
    start = first.rfind(b'\n' + prefix) + 1
    if (start == 0) and not first.startswith(prefix):
        return None
    cut = start + len(prefix)
    if first[:cut] != second[:cut]:
        return None
    tails = (first[cut:], second[cut:])
    # hold each text to its line: a line behind it is no library's text
    if any((len(tail) < 2) or (tail.find(b'\n') != len(tail) - 1) for tail in tails):
        return None
    return tails[0][:-1], tails[1][:-1]


def _answered(head: Sequence[str], error: bytes, shown: bytes) -> bool:
    """Return whether a help or the version option comes before the option v1 refuses.

    The other side printed the version, one line, or the help page of the
    command the help option stands in.

    Args:
        head: The arguments before any ``--``.
        error: v1's stderr, a usage error.
        shown: What the other side printed on stdout.

    """
    usage = _USAGE.match(error) or _UNFRAMED.match(error)
    if usage is None:
        return False
    refused = _REFUSED_OPTION.match(usage['message'])
    if refused is None:
        return False
    option = (refused['unknown'] or refused['flag']).decode('utf-8', 'surrogateescape')
    # the argument that spells the refused option (`-2:` spells `-2`)
    spelled = [index for index, arg in enumerate(head) if _spells(arg, option)]
    # the version is the root's option: no command stands before it
    asked = [
        index
        for index, arg in enumerate(head)
        if _asks(arg) or ((arg == _VERSION) and not _commanded(head[:index]))
    ]
    if (not spelled) or (not asked) or (asked[0] > spelled[0]):
        return False
    if _commanded(head[: asked[0]]) != _commanded(head[: spelled[0]]):
        return False
    if head[asked[0]] == _VERSION:
        return _one_line(shown)
    return _paged(head[: asked[0]], shown)


def _extra(head: Sequence[str], page: bytes) -> bool:
    """Return whether a command is given more arguments than it takes before its help.

    The arguments it takes are those the usage line of v1's help page
    ``page`` names; one that takes any number takes no argument too many.
    The flags the page lists take no value, so they are no arguments; any
    other option might take the next argument as its value.
    """
    usage = _USAGE_LINE.match(page)
    if (usage is None) or (not head):
        return False
    if usage['command'] != head[0].encode('utf-8', 'surrogateescape'):
        return False
    asked = [index for index, arg in enumerate(head) if _asks(arg)]
    if not asked:
        return False
    flags = _flags(page)
    given = [arg for arg in head[1 : asked[0]] if arg not in flags]
    # a lone `-` is an argument, standing for a standard stream
    if any(arg.startswith('-') and (arg != '-') for arg in given):
        return False
    taken = usage['taken'].split()
    if any(name.endswith(b'...') for name in taken):
        return False
    return len(given) > len(taken)


def _lacking(head: Sequence[str], error: bytes, shown: bytes) -> bool:
    """Return whether a help option comes before the last argument, an option v1 gives no value.

    Args:
        head: The arguments before any ``--``.
        error: v1's stderr, a usage error.
        shown: What the other side printed on stdout.

    """
    usage = _USAGE.match(error) or _UNFRAMED.match(error)
    lacking = None if usage is None else _LACKING.match(usage['message'])
    if (lacking is None) or (not head):
        return False
    if head[-1] != lacking['option'].decode('utf-8', 'surrogateescape'):
        return False
    asked = [index for index, arg in enumerate(head[:-1]) if _asks(arg)]
    if (not asked) or (_commanded(head[: asked[0]]) != _commanded(head[:-1])):
        return False
    return _paged(head[: asked[0]], shown)


def _paged(before: Sequence[str], shown: bytes) -> bool:
    """Return whether ``shown`` is the help page of the command ``before`` names.

    The page holds a usage line at the start of one of its lines, in either
    layout, whose first word after the program is the first argument of
    ``before`` that is no option; where ``before`` holds none, the page is
    the root's, whose usage line names no command.

    Args:
        before: The arguments before the help option.
        shown: What the other side printed on stdout.

    """
    usage = _SHOWN_USAGE.search(shown)
    if usage is None:
        return False
    words = usage['rest'].split()
    command = next((arg for arg in before if not arg.startswith('-')), None)
    if command is None:
        return (not words) or words[0].startswith((b'[', b'<'))
    return words[:1] == [command.encode('utf-8', 'surrogateescape')]


def _extra_valued(head: Sequence[str], page: bytes) -> bool:
    """Return whether a command is given more arguments than it takes before its help, beside a valued option.

    As :func:`_extra`, but the arguments before the help option may hold
    the options v1's help page ``page`` lists with a value, each with its
    value in the next argument or after an ``=``, and hold one at least.
    """
    usage = _USAGE_LINE.match(page)
    if (usage is None) or (not head):
        return False
    if usage['command'] != head[0].encode('utf-8', 'surrogateescape'):
        return False
    asked = [index for index, arg in enumerate(head) if _asks(arg)]
    if not asked:
        return False
    flags = _flags(page)
    valued = _options(page) - flags
    given = []
    seen = False
    rest = iter(head[1 : asked[0]])
    for arg in rest:
        if arg in flags:
            continue
        if (arg in valued) or (arg.partition('=')[0] in valued):
            seen = True
            if arg in valued and next(rest, None) is None:
                return False
            continue
        # a lone `-` is an argument, standing for a standard stream
        if arg.startswith('-') and (arg != '-'):
            return False
        given.append(arg)
    taken = usage['taken'].split()
    if (not seen) or any(name.endswith(b'...') for name in taken):
        return False
    return len(given) > len(taken)


def _options(page: bytes) -> frozenset[str]:
    """Return the names of every option v1's help page ``page`` lists under its options."""
    options = page.partition(_OPTIONS)[2]
    names = [
        name
        for line in options.splitlines()
        if (entry := _ENTRY.match(line)) is not None
        for name in _NAME.findall(entry['names'])
    ]
    return frozenset(name.decode('utf-8', 'surrogateescape') for name in names)


def _separated(rest: Sequence[str], shown: bytes) -> bool:
    """Return whether v1 printed a help page or the version behind a first ``--``.

    Args:
        rest: The arguments behind the ``--``.
        shown: What v1 printed on stdout.

    """
    if list(rest[:1]) == [_VERSION]:
        return _one_line(shown)
    head = rest[: rest.index(_END)] if _END in rest else rest
    asked = any(_asks(arg) for arg in head)
    return asked and shown.startswith(b'Usage: ')


def _asks(arg: str) -> bool:
    """Return whether ``arg`` asks for a help page.

    A short cluster that holds ``h`` asks for it too: v1's parser reads the
    cluster one letter at a time, and a second engine's prints the page as
    it reaches the ``h``.
    """
    if arg in _HELP:
        return True
    short = arg.startswith('-') and not arg.startswith(_END)
    return short and ('h' in arg)


def _spells(arg: str, option: str) -> bool:
    """Return whether ``arg`` spells the option ``option`` v1 refuses.

    It does alone, with its value, as the first letter of a short argument
    v1 names alone, or as a letter of a short cluster behind the ``h`` that
    asks for help.
    """
    if (arg == option) or arg.startswith(f'{option}='):
        return True
    return _first_letter(arg, option) or _clustered(arg, option)


def _first_letter(arg: str, option: str) -> bool:
    """Return whether the short argument ``arg`` opens with the letter ``option``.

    v1 names a short argument it refuses by its first letter, ``-<letter>``.
    One that asks for help itself is a cluster, which :func:`_clustered`
    reads.
    """
    short = (len(option) == 2) and (option != _END) and not arg.startswith(_END)
    return short and arg.startswith(option) and not _asks(arg)


def _clustered(arg: str, option: str) -> bool:
    """Return whether the short cluster ``arg`` holds ``h`` before ``option``.

    v1 names a letter of a cluster it refuses as a short option, ``-<letter>``.
    """
    if (len(option) != 2) or (option == _END) or not _asks(arg):
        return False
    cut = arg.find(option[1], 1)
    return (cut > 0) and ('h' in arg[1:cut])


def _flags(page: bytes) -> frozenset[str]:
    """Return the names of the flags v1's help page ``page`` lists under its options."""
    options = page.partition(_OPTIONS)[2]
    names = [
        name
        for line in _FLAG_LINE.finditer(options)
        for name in _FLAG_NAMES.split(line['names'])
    ]
    return frozenset(name.decode('utf-8', 'surrogateescape') for name in names)


def _commanded(args: Sequence[str]) -> bool:
    """Return whether ``args`` hold a command, as an argument that is no option."""
    return any(not arg.startswith('-') for arg in args)


def _one_line(text: bytes) -> bool:
    """Return whether ``text`` is one line of text, as a version is."""
    return (len(text) > 1) and (text.find(b'\n') == len(text) - 1)
