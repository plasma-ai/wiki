"""The probe of a v1 side: v1's functions, and Python's own, one call at a time.

usage: <a v1 venv's python> parity_probe.py NAMES [--list | --library | --bind | --blocks]

``NAMES`` is a JSON file that maps each name a second engine's probe may
answer under to the function of v1 that stands behind it, as its module and
its name with a colon between them. The functions of :data:`OWN` stand
behind their names without it, each writer of a block :data:`CHECKED`
names stands behind a second name, with the check of v1 that a repair
breaks a block put to what it writes, and the repair stands behind the name
:data:`REPAIRED` gives it a second time, as v1's planners check and write
it. A function :data:`LOADED` names stands behind its name with the loader
v1 composes a block with in the place of the parameter that takes one,
one :data:`BYTED` names with the bytes of the list a request holds in the
place of the parameter that takes bytes, and one :data:`MATCHED` names as
whether the regex it writes matches a text a request adds.

With no option the script answers requests as a second engine's probe
does. Each line of stdin is one request: an object of ``name`` and ``args``,
which gives every parameter of the function its argument by name. Each line
of stdout is the answer to the request of the same line: ``returned`` with
the value, ``raised`` with the exception's type and text, ``unformed`` with
the reason a returned value has no JSON form, or ``invalid`` with the reason
the request is not one the function takes.

``--list`` prints one line for each name: the ``name``, the function behind
it as ``python``, and its ``parameters`` in order, with ``checks``, the name
of the writer, for a writer checked and for the repair as planned.
``--library`` prints one
line for each pattern of the loader v1 reads a block with: ``library``, where
the loader holds it, with its text as ``pattern`` and its ``flags`` as
letters. ``--bind`` reads calls as
the recorder leaves them, an object of ``name``, ``args`` and ``kwargs``,
and prints for each the request that makes it: ``args`` with every
parameter by name, the defaults among them, or ``invalid`` for a call the
function's signature does not take. ``--blocks`` reads one path per line,
as a JSON string, and prints the frontmatter block v1 cuts from the file
there: ``block`` with the text, or ``unread`` for a file that is no UTF-8
text.

An argument and a value have the JSON form of ``parity_values``, which the
recorder shares. The script runs inside a v1 side's interpreter, so it
imports nothing from ``parity``; it is run without ``-P``, so that its own
folder, which holds only the modules that interpreter loads, gives it that
form.
"""

from __future__ import annotations

import datetime as dt
import difflib
import functools
import importlib
import inspect
import io
import json
import logging
import os
import pathlib
import re
import shutil
import sys
import tempfile
import textwrap
import unicodedata
import warnings
from collections.abc import Callable, Mapping, Sequence
from typing import Any, Optional

import parity_values

__all__ = []

# the function that cuts the frontmatter block from the lines of a file
_EXTRACT = 'extract_frontmatter'
# the file the write of one file of a plan writes, at its wiki's root
_PAGE = 'page.md'
# the check that a repair breaks a block, and the block a new page's block is
# checked against: the empty one, of a page that has none
_CHECK = 'repair_breaks_frontmatter'
_EMPTY = '---\n---'
# what v1's planners put a repaired block to after the repair, in their order:
# the restamp, the check, the order and the strip of stray blank lines that a
# write makes, and the strict reader's findings; and what tells a block a
# planner repairs: the cut of a block from the lines of a page, and the two
# kinds of block a planner keeps as it is written
_PLANNED = (
    'restamp_updated',
    _CHECK,
    'order_frontmatter',
    'strip_blank_lines',
    'frontmatter_issues',
    _EXTRACT,
    'is_nonmapping_frontmatter',
    'is_unaddressable_frontmatter',
)
# the flag a pattern is compiled under for each letter a request may give
_FLAGS = {
    'i': re.IGNORECASE,
    'm': re.MULTILINE,
    's': re.DOTALL,
    'x': re.VERBOSE,
}


def nfc(text: str) -> str:
    """Return ``text`` in Normalization Form C."""
    return unicodedata.normalize('NFC', text)


def re_search(pattern: str, flags: str, text: str) -> Any:
    """Return the first match of ``pattern`` in ``text``, as ``re.search`` finds it.

    ``flags`` holds the letters of the flags the pattern is compiled under
    (``i``, ``m``, ``s``, ``x``), here and in every function below. A match
    is the list :func:`_match` writes, and no match is ``None``.
    """
    found = _compile(pattern, flags).search(text)
    return None if found is None else _match(found)


def re_match(pattern: str, flags: str, text: str) -> Any:
    """Return the match of ``pattern`` at the start of ``text``, as ``re.match`` finds it."""
    found = _compile(pattern, flags).match(text)
    return None if found is None else _match(found)


def re_fullmatch(pattern: str, flags: str, text: str) -> Any:
    """Return the match of ``pattern`` over all of ``text``, as ``re.fullmatch`` finds it."""
    found = _compile(pattern, flags).fullmatch(text)
    return None if found is None else _match(found)


def re_finditer(pattern: str, flags: str, text: str) -> list[Any]:
    """Return every match of ``pattern`` in ``text``, as ``re.finditer`` gives them."""
    return [_match(found) for found in _compile(pattern, flags).finditer(text)]


def re_findall(pattern: str, flags: str, text: str) -> list[Any]:
    """Return what ``re.findall`` lists for ``pattern`` in ``text``."""
    return _compile(pattern, flags).findall(text)


def re_split(pattern: str, flags: str, text: str) -> list[Any]:
    """Return the pieces ``re.split`` cuts ``text`` into at ``pattern``."""
    return _compile(pattern, flags).split(text)


def re_sub(pattern: str, flags: str, text: str, repl: str) -> str:
    """Return ``text`` with each match of ``pattern`` replaced by ``repl``, as ``re.sub`` does."""
    return _compile(pattern, flags).sub(repl, text)


def re_escape(text: str) -> str:
    """Return ``text`` with every special character escaped, as ``re.escape`` does."""
    return re.escape(text)


def pattern_spans(
    pattern: str, flags: str, text: str, operations: list[str]
) -> list[Any]:
    """Return what ``re`` finds in ``text`` with ``pattern`` by each of ``operations``, in order.

    ``search``, ``match`` and ``fullmatch`` each find a match or ``None``,
    and ``finditer`` finds the list of every match it gives. It stands
    behind every pattern of v1 a second engine answers for: the engine's
    own name for the pattern is the driver's to turn into the pattern's
    text, and the operations into those v1 calls on it. No other runs, as
    one v1 never calls can backtrack past any limit of time on a text v1
    puts the pattern to.

    Raises:
        ValueError: If an operation is not one of the four.

    """
    compiled = _compile(pattern, flags)
    found = []
    for operation in operations:
        if operation == 'finditer':
            found.append([_match(item) for item in compiled.finditer(text)])
        elif operation in ('search', 'match', 'fullmatch'):
            item = getattr(compiled, operation)(text)
            found.append(None if item is None else _match(item))
        else:
            raise ValueError(f'{operation!r} is no operation of a pattern.')
    return found


def regex_verdict(pattern: str, flags: str, texts: list[str]) -> list[Any]:
    """Return what v1 makes of a pattern a user wrote: its hint lines and its verdicts.

    The first item lists the lines ``wiki match`` prints for the pattern.
    The second lists, for each text, whether the pattern compiled under
    ``flags`` finds it, twice, and whether it matches all of it, as
    ``naming.pattern`` asks of a name. An engine answers the first of the
    two finds from the pattern alone and the second through the line filter
    ``match`` searches a line with, which must not change it: v1 has no
    filter, so both are what ``search`` finds. The list is ``None`` where
    ``re`` does not compile the pattern, whose words are the library's. A
    pattern nested past the interpreter's own stack raises the
    ``RecursionError`` of the compile.
    """
    # NOTE: v1's modules are a side's, and the harness's own interpreter
    #   collects this module for its doctests without them
    hints = importlib.import_module('wiki.cli.utils').pattern_hints(pattern)
    compiling = importlib.import_module('wiki.util.re')
    try:
        compiled = compiling.quiet_compile(pattern, flags=_bits(flags))
    except (re.error, OverflowError):
        return [hints, None]
    verdicts = []
    for text in texts:
        found = compiled.search(text) is not None
        verdicts.append([found, found, compiled.fullmatch(text) is not None])
    return [hints, verdicts]


def str_strip(text: str, chars: Optional[str]) -> str:
    """Return ``text`` stripped as ``str.strip`` strips it.

    ``chars`` holds the characters to strip, and ``None`` strips white space,
    here and in the two functions below.
    """
    return text.strip(chars)


def str_lstrip(text: str, chars: Optional[str]) -> str:
    """Return ``text`` stripped at its start as ``str.lstrip`` strips it."""
    return text.lstrip(chars)


def str_rstrip(text: str, chars: Optional[str]) -> str:
    """Return ``text`` stripped at its end as ``str.rstrip`` strips it."""
    return text.rstrip(chars)


def str_split(text: str) -> list[str]:
    """Return the words of ``text``, as ``str.split`` gives them with no separator."""
    return text.split()


def str_splitlines(text: str) -> list[str]:
    """Return the lines of ``text``, as ``str.splitlines`` gives them."""
    return text.splitlines()


def str_expandtabs(text: str, tabsize: int) -> str:
    """Return ``text`` with its tabs expanded, as ``str.expandtabs`` writes it."""
    return text.expandtabs(tabsize)


def str_lower(text: str) -> str:
    """Return ``text`` in lower case, as ``str.lower`` writes it."""
    return text.lower()


def str_casefold(text: str) -> str:
    """Return ``text`` folded, as ``str.casefold`` writes it."""
    return text.casefold()


def str_isalpha(text: str) -> bool:
    """Return what ``str.isalpha`` answers for ``text``."""
    return text.isalpha()


def str_isalnum(text: str) -> bool:
    """Return what ``str.isalnum`` answers for ``text``."""
    return text.isalnum()


def str_isidentifier(text: str) -> bool:
    """Return what ``str.isidentifier`` answers for ``text``."""
    return text.isidentifier()


def str_isprintable(text: str) -> bool:
    """Return what ``str.isprintable`` answers for ``text``."""
    return text.isprintable()


def textwrap_dedent(text: str) -> str:
    """Return ``text`` without the margin its lines share, as ``textwrap.dedent`` does."""
    return textwrap.dedent(text)


def str_len(text: str) -> int:
    """Return the length of ``text``, as ``len`` counts it."""
    return len(text)


def str_slice(text: str, start: int, stop: int) -> str:
    """Return ``text[start:stop]``."""
    return text[start:stop]


def py_repr(text: str) -> str:
    """Return the ``repr`` of ``text``."""
    return repr(text)


def read_text(data: list[int]) -> str:
    """Return the text a read of the bytes ``data`` in text mode returns.

    The bytes are read as a file is read with ``encoding='utf-8'``: decoded,
    with each line end written as a newline. Bytes that do not decode raise
    the codec's ``UnicodeDecodeError``.
    """
    return io.TextIOWrapper(io.BytesIO(bytes(data)), encoding='utf-8').read()


def decode_replace(data: list[int]) -> str:
    """Return the bytes ``data`` decoded as UTF-8, with each bad sequence replaced."""
    return bytes(data).decode('utf-8', errors='replace')


def os_strerror(errno: int) -> str:
    """Return the platform's message for the error number ``errno``."""
    return os.strerror(errno)


def os_error(errno: int, filename: str) -> str:
    """Return the text of an ``OSError`` of ``errno`` for a call that names ``filename``."""
    return f'{OSError(errno, os.strerror(errno), filename)}'


def float_repr(value: str) -> str:
    """Return the ``repr`` of the float ``value`` spells as ``float.hex`` writes it.

    A float travels as that text, here and below, so that every double
    reaches the function exactly, its NaN, infinities and negative zero
    among them.
    """
    return repr(float.fromhex(value))


def float_format_1f(value: str) -> str:
    """Return the float ``value`` spells with one decimal, as ``.1f`` writes it."""
    return f'{float.fromhex(value):.1f}'


def json_repr(text: str) -> str:
    """Return the ``repr`` of the value ``json.loads`` reads from ``text``."""
    return repr(json.loads(text))


def json_dumps(
    text: str, indent: Optional[int], sort_keys: bool, ensure_ascii: bool
) -> str:
    """Return what ``json.dumps`` writes for the value ``json.loads`` reads from ``text``."""
    return json.dumps(
        json.loads(text), indent=indent, sort_keys=sort_keys, ensure_ascii=ensure_ascii
    )


def strftime(format: str, instant: int, zone: Optional[str]) -> Optional[str]:
    """Return the instant ``instant`` written in ``format`` in ``zone``, as v1 writes a stamp.

    ``instant`` is in seconds since the epoch, and ``zone`` is the key of a
    ``timestamp.timezone`` or ``None`` for UTC. The zone of a key is the one
    v1 gives it, which judges the zone file before ``zoneinfo`` reads it.
    ``None`` where v1 knows no zone of the key, or where the instant falls
    outside the years ``datetime`` holds, which the C library's ``gmtime``
    reports as an ``OSError`` once it overflows: v1 reads each as a failure.

    Raises:
        ValueError: If v1 finds that the zone file of the key cannot be
            used. The text is the reason alone, which v1's settings error
            holds between its parentheses.

    """
    tz = dt.UTC
    if zone is not None:
        tz = _zone(zone)
        if tz is None:
            return None
    try:
        moment = dt.datetime.fromtimestamp(instant, tz)
    except (ValueError, OverflowError, OSError):
        return None
    return moment.strftime(format)


def strptime(data_string: str, format: str) -> Optional[list[Any]]:
    """Return what ``datetime.strptime`` reads from ``data_string`` in ``format``.

    The value lists the year, the month, the day, the hour, the minute and
    the second; the offset from UTC in microseconds, or ``None`` for a naive
    datetime; and the text ``strftime`` writes the datetime in ``format``
    again, as v1's check that a format reads back its stamps does. ``None``
    where the text does not read: v1 reads the ``ValueError`` of a text and
    the ``re.error`` of a format that names a directive twice alike.
    """
    with warnings.catch_warnings():
        warnings.simplefilter('ignore', DeprecationWarning)
        try:
            moment = dt.datetime.strptime(data_string, format)
        except (ValueError, re.error):
            return None
    offset = moment.utcoffset()
    return [
        [
            moment.year,
            moment.month,
            moment.day,
            moment.hour,
            moment.minute,
            moment.second,
        ],
        None if offset is None else offset // dt.timedelta(microseconds=1),
        moment.strftime(format),
    ]


def strptime_pattern(format: str) -> str:
    """Return the pattern ``datetime.strptime`` reads a text in ``format`` by."""
    # NOTE: `_strptime` is the private module behind `strptime`, and its
    #   cache of the patterns of each directive is the one `strptime` reads
    timere = importlib.import_module('_strptime')._TimeRE_cache
    with warnings.catch_warnings():
        warnings.simplefilter('ignore', DeprecationWarning)
        return timere.pattern(format)


def unified_diff(a: list[str], b: list[str]) -> list[str]:
    """Return the lines of the unified diff of ``a`` and ``b``, as v1 writes one.

    v1 writes it with ``lineterm=''``, as lines with no end, and drops the
    two header lines; the function keeps them, so it is Python's whole.
    """
    return list(difflib.unified_diff(a, b, lineterm=''))


def os_path_normpath(path: str) -> str:
    """Return ``path`` as ``os.path.normpath`` writes it."""
    return os.path.normpath(path)


def os_path_relpath(path: str, start: str) -> str:
    """Return the path ``os.path.relpath`` gives from ``start`` to ``path``."""
    return os.path.relpath(path, start)


def os_path_realpath(tree: list[list[str]], path: str) -> list[str]:
    """Return what ``realpath`` and ``Path.resolve`` make of ``path`` below a tree.

    The tree is built in a folder of its own, which is removed once the path
    is resolved: each entry is a folder (``dir`` and its path), an empty file
    (``file`` and its path) or a link (``link``, its path and its target), in
    the order given, and a target that opens with ``/`` is read below the
    folder. ``path`` is read below the folder, and the resolved folder is
    written ``<root>`` in each answer, since it differs from one side to the
    other.
    """
    root = tempfile.mkdtemp()
    try:
        for kind, entry, *target in tree:
            built = f'{root}/{entry}'
            if kind == 'dir':
                os.mkdir(built)
            elif kind == 'file':
                pathlib.Path(built).write_bytes(b'')
            else:
                link = target[0]
                os.symlink(f'{root}{link}' if link.startswith('/') else link, built)
        real = os.path.realpath(root)
        joined = f'{root}/{path}'
        return [
            _rooted(os.path.realpath(joined), real),
            _rooted(str(pathlib.Path(joined).resolve()), real),
        ]
    finally:
        shutil.rmtree(root)


def pathlib_parse(path: str) -> list[Any]:
    """Return what ``pathlib`` makes of ``path``.

    The value lists its text, its parts, its name, stem and suffix, its
    parent, its parents and whether it is absolute. v1's ``pathlib.Path``
    parses a text as ``PurePosixPath`` does.
    """
    parsed = pathlib.PurePosixPath(path)
    return [
        str(parsed),
        list(parsed.parts),
        parsed.name,
        parsed.stem,
        parsed.suffix,
        str(parsed.parent),
        [str(parent) for parent in parsed.parents],
        parsed.is_absolute(),
    ]


def pathlib_joinpath(path: str, other: str) -> str:
    """Return the text of ``other`` read from ``path`` with ``/``."""
    return str(pathlib.PurePosixPath(path) / other)


def pathlib_relative_to(path: str, other: str) -> list[Any]:
    """Return whether ``path`` is relative to ``other``, and ``path`` read from it.

    The second is ``None`` where ``relative_to`` raises a ``ValueError``.
    """
    parsed = pathlib.PurePosixPath(path)
    try:
        relative: Optional[str] = str(parsed.relative_to(other))
    except ValueError:
        relative = None
    return [parsed.is_relative_to(other), relative]


def pathlib_with_name(path: str, name: str) -> Optional[str]:
    """Return ``path`` with its name replaced by ``name``, or ``None`` where it raises."""
    try:
        return str(pathlib.PurePosixPath(path).with_name(name))
    except ValueError:
        return None


def pathlib_with_suffix(path: str, suffix: str) -> Optional[str]:
    """Return ``path`` with its suffix replaced by ``suffix``, or ``None`` where it raises."""
    try:
        return str(pathlib.PurePosixPath(path).with_suffix(suffix))
    except ValueError:
        return None


def yaml_events(text: str) -> list[list[Any]]:
    """Return the events the C parser v1 loads with reads from ``text``.

    Each event is a list of its class's name, its start and end marks, and
    what the class carries, in the order of its attributes: a mark is its
    index, line and column. Where the parser fails, the last item is the
    error instead: its class's name and its fields, a mark as an event's.
    The parser decodes each text of an event as it makes the event, so a
    tag whose escapes spell no UTF-8 ends the list with the
    ``UnicodeDecodeError``, as its bytes, start and end.
    """
    # NOTE: PyYAML is a package of v1's sides, and the harness's own
    #   interpreter collects this module for its doctests without it
    yaml = importlib.import_module('yaml')
    events: list[list[Any]] = []
    try:
        for event in yaml.parse(text, Loader=yaml.CSafeLoader):
            events.append(_event(event))
    except yaml.reader.ReaderError as e:
        events.append([type(e).__name__, e.reason, e.position, e.character])
    except yaml.MarkedYAMLError as e:
        marks = (_mark(e.problem_mark), _mark(e.context_mark))
        events.append([type(e).__name__, e.problem, marks[0], e.context, marks[1]])
    except UnicodeDecodeError as e:
        events.append([type(e).__name__, list(e.object), e.start, e.end])
    except MemoryError as e:
        events.append([type(e).__name__])
    return events


def yaml_resolve(value: str) -> str:
    """Return the tag the loader v1 reads with gives ``value`` where its text states none.

    It is what ``Resolver.resolve`` gives a scalar node whose tag may be
    left out, as v1 asks it before it loads a value to write.
    """
    # NOTE: PyYAML is a package of v1's sides, and the harness's own
    #   interpreter collects this module for its doctests without it
    yaml = importlib.import_module('yaml')
    return yaml.resolver.Resolver().resolve(yaml.ScalarNode, value, (True, False))


def yaml_constructs(value: str) -> Optional[str]:
    """Return the name of the class of what the safe constructor raises on ``value``.

    The value is resolved as :func:`yaml_resolve` resolves it, and the
    constructor builds an object from a scalar node of that tag. ``None``
    where it builds one.
    """
    yaml = importlib.import_module('yaml')
    node = yaml.ScalarNode(yaml_resolve(value), value)
    try:
        yaml.constructor.SafeConstructor().construct_object(node, deep=True)
    except Exception as e:
        return type(e).__name__
    return None


def exclusion_verdict(patterns: list[str], paths: list[str]) -> list[Optional[str]]:
    """Return the pattern v1 names as excluding each path of ``paths``, or ``None``.

    ``patterns`` are a wiki's ``exclude.patterns`` in their order, and each
    path is relative to the wiki's root, as v1's walk spells it. v1's
    lookups and its test of a path and its ancestors run on the patterns as
    v1 compiles them, each with the regex ``translate`` writes, and with no
    check of their form, which the settings check makes before.

    Raises:
        ValueError: If a path is not one a walk spells: v1 would read
            another.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    translate = importlib.import_module('wiki.util.glob').translate
    wiki = engine.Wiki(pathlib.Path('/'))
    with warnings.catch_warnings():
        warnings.simplefilter('ignore', FutureWarning)
        compiled = [(pattern, re.compile(translate(pattern))) for pattern in patterns]
    # NOTE: the policy is a cached property, which the instance holds under
    #   its name once read; holding it there skips the settings it reads
    wiki.__dict__['_exclude_policy'] = compiled
    verdicts = []
    for path in paths:
        joined = wiki._root / path
        if wiki._relpath(joined) != path:
            raise ValueError(f'{path!r} is no path a walk spells.')
        verdicts.append(wiki._excluded_by(joined))
    return verdicts


def notice(kind: str, fields: dict[str, Any]) -> tuple[str, dict[str, Any], str]:
    """Return the line, the row and the level v1 gives a notice of ``kind``.

    The event of v1's class for the kind is made with the fields, as its
    emitter makes it. The line is the event's description, the row the note
    ``lint --json`` writes for it, and the level the name of the level v1
    logs it at: the default of the kind's hook, or the event's own where the
    kind has no hook, as the resolver's notice has none.

    Raises:
        ValueError: If ``kind`` names no kind of v1's.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    utils = importlib.import_module('wiki.cli.utils')
    commands = importlib.import_module('wiki.cli.cmd.wiki')
    classes = [*engine._NOTICE_HOOKS, utils.ResolverNoticeEvent]
    # NOTE: an event's name is its class's, so an event made with no fields
    #   names the kind
    named: dict[str, Any] = {}
    for cls in classes:
        named[cls.__new__(cls).name.removesuffix('_EVENT').lower()] = cls
    if kind not in named:
        raise ValueError(f'{kind!r} names no kind of notice.')
    event = named[kind](**fields)
    hook = engine._NOTICE_HOOKS.get(named[kind])
    if hook is None:
        level = event.logging_level
    else:
        parameters = inspect.signature(getattr(engine.Wiki, hook)).parameters
        level = parameters['logging_level'].default
    row = commands._lint_document([], [event])['notes'][0]
    return event.description, row, logging.getLevelName(level)


def settings(data: list[int]) -> list[Any]:
    """Return what v1's check makes of the settings file of the bytes ``data``.

    The bytes are written as the settings file of a wiki of its own, which
    is removed once v1 has read it. v1 checks every block, as a command
    that reads policy does before anything else (``_validate_settings``),
    and then says its warnings (``_warn_settings``). The value lists each
    warning as its key and its reason, and then each policy as v1 holds
    it: the naming policy's rules, allowed and denied characters, pattern
    text, least and greatest lengths, flag and reserved names, each set
    sorted; the timestamp policy's format and the key of its zone, ``None``
    for UTC; the map policy's desc limit, indent and ellipsis; the titles
    and lint flags; the exclude patterns as written; and each link folder
    as written with the folder it names, ``<root>`` for the wiki's
    resolved root.

    Raises:
        ValueError: If v1's check fails the file.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    root = tempfile.mkdtemp()
    try:
        wiki = _settled(engine, root, data)
        warnings: list[Any] = []

        def warn(**fields: Any) -> None:
            warnings.append([fields['key'], fields['reason']])

        wiki.on_settings_warning = warn
        wiki._validate_settings()
        wiki._warn_settings()
        naming = wiki._naming_policy
        stamps = wiki._timestamp_policy
        shown = wiki._map_policy
        pattern = naming['pattern']
        naming_held = [
            naming['validate'],
            sorted(naming['allow']),
            sorted(naming['deny']),
            None if pattern is None else pattern.pattern,
            naming['min_length'],
            naming['max_length'],
            naming['leading_digits'],
            sorted(naming['reserved']),
        ]
        stamps_held = [stamps['format'], getattr(stamps['zone'], 'key', None)]
        shown_held = [shown['desc_limit'], shown['indent'], shown['ellipsis']]
        excluded = [text for text, _compiled in wiki._exclude_policy]
        real = f'{wiki._root}'
        linked = [
            [folder, _rooted(f'{joined}', real)]
            for folder, joined in wiki._links_policy
        ]
        return [
            warnings,
            naming_held,
            stamps_held,
            shown_held,
            wiki._titles_required,
            wiki._lint_strict,
            excluded,
            linked,
        ]
    finally:
        shutil.rmtree(root)


def name_violation(data: list[int], names: list[str]) -> list[Optional[str]]:
    """Return the rule each name of ``names`` breaks under the settings file of the bytes ``data``.

    The bytes are written as the settings file of a wiki of its own, which
    is removed once v1 has judged the names. A valid name is ``None``, as
    v1's ``_name_violation`` answers it.

    Raises:
        ValueError: If v1's check fails the naming block.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    root = tempfile.mkdtemp()
    try:
        wiki = _settled(engine, root, data)
        return [wiki._name_violation(name) for name in names]
    finally:
        shutil.rmtree(root)


def walk(root: str, scope: str) -> list[Any]:
    """Return v1's walk of the wiki at ``root`` from its folder ``scope``, and its fence.

    The value lists each folder ``_walk`` reaches, in its order, as its
    path, whether it holds its index, its folders and its files, as
    ``_find_entries`` lists them; then each entry of those folders that
    v1's ``_is_excluded_dir`` or ``_is_excluded_file`` takes out, as its
    path, its cause and the pattern that names it, or ``None``; then the
    paths ``_gitignore_fence`` holds, in the order of their bytes; then the
    kind of each notice v1 emits, in its order. A cause is the first test
    of v1's that holds: ``index``, ``dot``, ``link``, ``pattern`` or
    ``gitignore``. A path is relative to the root, as v1's walk spells it,
    and one that is no UTF-8 is the list of its bytes.

    Raises:
        ValueError: If a test of v1's takes an entry out that no cause
            names: the causes would not be v1's.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    wiki, notices = _noticed(engine, root)
    folders = []
    excluded = []
    for folder, pages in wiki._walk(wiki._root / scope):
        children, _ = wiki._find_entries(folder)
        listed = [
            _spelled(wiki._relpath(folder)),
            (folder / engine.WIKI_INDEX).is_file(),
            [_spelled(wiki._relpath(child)) for child in children],
            [_spelled(wiki._relpath(page)) for page in pages],
        ]
        folders.append(listed)
        for path in sorted(folder.iterdir()):
            cause = _cause(engine, wiki, path)
            if cause is not None:
                excluded.append([_spelled(wiki._relpath(path)), *cause])
    fence = sorted(wiki._gitignore_fence, key=os.fsencode)
    return [folders, excluded, [_spelled(path) for path in fence], notices]


def page_text(data: list[int]) -> list[Any]:
    """Return the text v1 reads of a page whose file holds the bytes ``data``, and whether they hold a carriage return.

    The bytes are written as a page below a wiki's root of its own, which
    is removed once v1 has read it with ``_current_text`` and
    ``_has_crlf``.

    Raises:
        PageDecodeError: If the bytes are no UTF-8, with v1's text.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    root = tempfile.mkdtemp()
    try:
        (pathlib.Path(root) / 'page.md').write_bytes(bytes(data))
        wiki = engine.Wiki(root)
        page = wiki._root / 'page.md'
        return [wiki._current_text(page), wiki._has_crlf(page)]
    finally:
        shutil.rmtree(root)


def floor(root: str, scope: str) -> list[Any]:
    """Return what v1's walk and reads find of the wiki at ``root`` from its folder ``scope``.

    The value lists how many folders ``_find_dirs`` reaches, how many files
    ``_search_files`` lists, how many of those ``_read_text`` reads and
    ``parse_page`` splits a frontmatter block from, and how many it cannot
    read, then the kind of each notice v1 emits, in its order.
    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    pages = importlib.import_module('wiki.core.format')
    wiki = engine.Wiki(root)
    notices: list[str] = []

    def unavailable(**fields: Any) -> None:
        notices.append('git_fence_unavailable')

    wiki.on_git_fence_unavailable = unavailable
    folder = wiki._root / scope
    folders = wiki._find_dirs(folder)
    files = wiki._search_files(folder)
    blocks = 0
    unread = 0
    for path in files:
        try:
            text = wiki._read_text(path)
        except (UnicodeDecodeError, OSError):
            unread += 1
            continue
        frontmatter, _ = pages.parse_page(text)
        blocks += bool(frontmatter)
    return [len(folders), len(files), blocks, unread, notices]


def resolve_path(root: str, name: str) -> list[Any]:
    """Return the file v1's ``_resolve_path`` resolves ``name`` to below the wiki at ``root``.

    The value lists the file, relative to the root, as v1's ``_relpath``
    spells it, and the kind of each notice v1 emits, in its order: a miss
    walks the tree, which may ask git for its fence. A path that is no UTF-8
    is the list of its bytes.

    Raises:
        FileNotFoundError: If no entry answers to the name, with v1's text.
        ValueError: If the name resolves outside the root, with v1's text.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    wiki, notices = _noticed(engine, root)
    path = wiki._resolve_path(name)
    return [_spelled(wiki._relpath(path)), notices]


def resolve_folder(root: str, name: str) -> list[Any]:
    """Return the folder v1's ``_resolve_folder`` resolves the scope ``name`` to below the wiki at ``root``.

    The value lists the folder, relative to the root, as v1's ``_relpath``
    spells it; the text of the error ``_refuse_enclosing_wiki`` raises for
    it, or ``None``, as ``update`` and ``lint`` refuse a scope next; and the
    kind of each notice v1 emits, in its order. A path that is no UTF-8 is
    the list of its bytes.

    Raises:
        FileNotFoundError: If no folder answers to the scope, with v1's text.
        ValueError: If the scope resolves outside the root or into a folder
            the walk takes out, with v1's text.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    wiki, notices = _noticed(engine, root)
    folder = wiki._resolve_folder(name)
    try:
        wiki._refuse_enclosing_wiki(folder)
    except ValueError as error:
        refusal = f'{error}'
    else:
        refusal = None
    return [_spelled(wiki._relpath(folder)), refusal, notices]


def path_to_name(root: str, path: str) -> list[Any]:
    """Return v1's name of the entry ``path`` below the wiki at ``root``, its link target and whether it links by its stem.

    ``path`` is spelled as a walk spells it, empty for the root. The value
    lists what ``_path_to_name``, ``_link_target`` and ``_links_by_stem``
    give for the entry; the root, which no row links, has the last two as
    ``None``.

    Raises:
        PageDecodeError: If the root's index is no UTF-8, with v1's text.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    wiki = engine.Wiki(root)
    entry = wiki._root / path
    if entry == wiki._root:
        return [wiki._path_to_name(entry), None, None]
    return [
        wiki._path_to_name(entry),
        wiki._link_target(entry),
        wiki._links_by_stem(entry),
    ]


def target_page(root: str, target: str) -> Optional[str]:
    """Return the page v1's ``_target_page`` finds for the link target ``target`` below the wiki at ``root``, or ``None``.

    The page is written with ``<root>`` in place of the root, where the
    path opens with it.
    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    wiki = engine.Wiki(root)
    page = wiki._target_page(target)
    if page is None:
        return None
    return _rooted(f'{page}', f'{wiki._root}')


def link_folders(root: str) -> list[Any]:
    """Return what v1 makes of the link folders of the wiki at ``root``.

    The value lists the text of the error ``_refuse_aliased_link_folders``
    raises for a folder an alias leads back into the wiki, or ``None``, and
    each entry ``_warn_missing_link_folders`` notes as absent from this
    machine, as written, in its order.

    Raises:
        ValueError: If the links block fails its check, with v1's text.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    wiki = engine.Wiki(root)
    # read the policy first, so its own error is raised, never caught as the
    # refusal of an alias
    wiki._links_policy  # noqa: B018
    try:
        wiki._refuse_aliased_link_folders()
    except ValueError as error:
        refusal = f'{error}'
    else:
        refusal = None
    missing: list[str] = []

    def noted(*, folder: str, **fields: Any) -> None:
        missing.append(folder)

    wiki.on_link_folder_missing = noted
    wiki._warn_missing_link_folders()
    return [refusal, missing]


def external_target(root: str, target: str) -> list[Any]:
    """Return what v1 makes of the link target ``target`` below the wiki at ``root``, joined onto the root as ``lint`` joins it.

    The value lists the folder ``_external_folder`` finds for it, spelled
    from the root, or ``None``; for a target outside the root that no
    folder holds, the entry ``_outside_entry`` names; the spelling
    ``_external_spelling`` gives; for a target under a folder on this
    machine, the index ``_external_index_target`` names; each ``None``
    where v1 has none; and the kind of each notice v1 emits, a wiki it
    judges among them, in its order.

    Raises:
        ValueError: If the links block fails its check, or a wiki the
            target needs has settings that fail, with v1's text.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    wiki, notices = _funneled(engine, root)
    joined = pathlib.Path(os.path.normpath(wiki._root / target))
    folder = wiki._external_folder(joined)
    entry = None
    if (folder is None) and not wiki._inside_root(joined):
        entry = wiki._outside_entry(joined)
    spelling = wiki._external_spelling(joined)
    index = None
    if (folder is not None) and os.path.isdir(folder):
        index = wiki._external_index_target(joined)
    held = None if folder is None else os.path.relpath(folder, wiki._root)
    return [held, entry, spelling, index, notices]


def skip_cause(root: str, target: str) -> list[Any]:
    """Return why v1's walk of the wiki at ``root`` takes out the target ``target`` of an index row.

    The value lists the cause, as v1 asks in turn ``_is_symlink_skipped``
    (``link``), ``_target_excluded_by`` (``pattern``) and
    ``_target_gitignored`` (``gitignore``), or ``None``; the pattern of the
    second, or ``None``; and the kind of each notice v1 emits, in its order.
    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    wiki, notices = _funneled(engine, root)
    if wiki._is_symlink_skipped(target):
        return ['link', None, notices]
    if pattern := wiki._target_excluded_by(target):
        return ['pattern', pattern, notices]
    if wiki._target_gitignored(target):
        return ['gitignore', None, notices]
    return [None, None, notices]


def canonical_link_target(root: str, path: str, target: str) -> list[Any]:
    """Return the target from the root v1 gives the link target ``target`` below the wiki at ``root``.

    The value lists ``_root_relative_form`` of the target read from the
    root, where it lands inside it, else ``None``; ``_canonical_link_target``
    of it read from the folder of the page ``path``, spelled as a walk
    spells it; and the kind of each notice v1 emits, in its order.
    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    wiki, notices = _funneled(engine, root)
    joined = pathlib.Path(os.path.normpath(wiki._root / target))
    form = None
    if wiki._inside_root(joined):
        form = wiki._root_relative_form(joined)
    canonical = wiki._canonical_link_target(wiki._root / path, target)
    return [form, canonical, notices]


def plan_page(
    text: str,
    path: str,
    instant: int,
    format: str,
    zone: Optional[str],
    *,
    titles_required: bool,
) -> Optional[list[Any]]:
    """Return v1's plan of the page ``path`` whose text is ``text``, stamped at ``instant``.

    The page is an empty file at ``path`` below a wiki's root of its own,
    which is removed once v1 has planned it, so v1's ``_path_to_name``
    finds it a file. The wiki's timestamp policy is ``format`` in ``zone``,
    the key of a ``timestamp.timezone`` or ``None`` for UTC, and its titles
    policy ``titles_required``, each given to the wiki as its settings would
    give it. ``WIKI_FREEZE_TIME`` pins ``instant``, in seconds since the
    epoch, while v1's ``_utc_now`` writes the stamp. The value lists the
    stamp, the text v1's ``_plan_page`` plans from ``text`` under it, each
    notice as its kind and its line, and what an index reads of the planned
    block: its category and its desc as a write leaves the block, and its
    desc as it stands, each as ``['returned', value]`` or, where v1 raises
    ``IndexError``, ``['raised', type, text]``. ``None`` where v1 knows no
    zone of the key.

    Raises:
        ValueError: If v1 finds that the zone file of the key cannot be
            used, with the reason alone, as ``strftime`` raises it.
        IndexError: If v1's plan meets a field whose first line holds no
            colon.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    pages = importlib.import_module('wiki.core.format')
    pinned = importlib.import_module('wiki.constants').WIKI_FREEZE_TIME
    tz = dt.UTC
    if zone is not None:
        tz = _zone(zone)
        if tz is None:
            return None
    root = tempfile.mkdtemp()
    held = os.environ.get(pinned)
    try:
        page = pathlib.Path(root, path)
        page.parent.mkdir(parents=True, exist_ok=True)
        page.write_bytes(b'')
        wiki = engine.Wiki(root)
        # NOTE: both policies are cached properties, so the wiki reads these
        #   values where it would read its settings
        wiki.__dict__['_timestamp_policy'] = {'format': format, 'zone': tz}
        wiki.__dict__['_titles_required'] = titles_required
        moment = dt.datetime.fromtimestamp(instant, dt.UTC)
        os.environ[pinned] = moment.strftime('%Y-%m-%dT%H:%M:%SZ')
        now = wiki._utc_now()
        content, events = wiki._plan_page(wiki._root / path, now, text=text)
        block, _ = pages.parse_page(content)
        written = functools.partial(engine._as_written, block, now)
        fields = [
            _field(lambda: pages.read_frontmatter_category(written())),
            _field(lambda: pages.read_frontmatter_desc(written())),
            _field(lambda: pages.read_frontmatter_desc(block)),
        ]
        notices = [
            [event.name.removesuffix('_EVENT').lower(), event.description]
            for event in events
        ]
        return [now, content, notices, fields]
    finally:
        if held is None:
            os.environ.pop(pinned, None)
        else:
            os.environ[pinned] = held
        shutil.rmtree(root)


def plan(root: str, scope: str, instant: int) -> list[Any]:
    """Return v1's plan of the wiki at ``root`` from its folder ``scope``, stamped at ``instant``.

    The wiki's settings are checked first, as ``update`` checks them before
    it plans. ``WIKI_FREEZE_TIME`` pins ``instant``, in seconds since the
    epoch, while v1's ``_utc_now`` writes the stamp under the wiki's own
    timestamp policy. The value lists the stamp; each file of the overlay
    ``_plan`` returns, in its order, as its path, as ``_relpath`` spells
    it, and its planned text, or ``None`` where that is the text read; each
    notice of the plan as its kind and its line; and the kind of each notice
    v1 emits as it walks and plans, in its order.

    Raises:
        ValueError: If v1's check of the settings fails, with v1's text.
        PageDecodeError: If a file the plan reads is no UTF-8, with v1's
            text.
        IndexError: If v1's plan meets a field whose first line holds no
            colon.
        OSError: If a folder the walk reaches, or a file the plan reads,
            cannot be read, with v1's text.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    pinned = importlib.import_module('wiki.constants').WIKI_FREEZE_TIME
    wiki, notices = _funneled(engine, root)
    wiki._validate_settings()
    held = os.environ.get(pinned)
    try:
        moment = dt.datetime.fromtimestamp(instant, dt.UTC)
        os.environ[pinned] = moment.strftime('%Y-%m-%dT%H:%M:%SZ')
        now = wiki._utc_now()
    finally:
        if held is None:
            os.environ.pop(pinned, None)
        else:
            os.environ[pinned] = held
    overlay, baseline, events = wiki._plan(wiki._root / scope, now=now)
    files = [
        [wiki._relpath(path), None if content == baseline[path] else content]
        for path, content in overlay.items()
    ]
    planned = [
        [event.name.removesuffix('_EVENT').lower(), event.description]
        for event in events
    ]
    return [now, files, planned, notices]


def conflict_marker_lines(text: str) -> list[int]:
    """Return the lines of ``text`` v1's ``_conflict_marker_lines`` finds a merge conflict marker on."""
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    return engine._conflict_marker_lines(text)


def merge_hint_lines(text: str) -> list[int]:
    """Return the lines of ``text`` v1's ``_merge_hint_lines`` finds a hint on."""
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    return engine._merge_hint_lines(text)


def conflicted(text: str) -> bool:
    """Return whether v1's ``_refuse_conflicted`` refuses a plan whose one page holds ``text``.

    The page is named below a wiki's root of its own, which is removed once
    v1 has judged it; v1 reads nothing of it from the disk.
    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    root = tempfile.mkdtemp()
    try:
        wiki = engine.Wiki(root)
        try:
            wiki._refuse_conflicted({wiki._root / 'page.md': text})
        except ValueError:
            return True
        return False
    finally:
        shutil.rmtree(root)


def updated_stamp(text: Optional[str]) -> Optional[str]:
    """Return the ``updated`` stamp v1's ``_updated_stamp`` reads of ``text``.

    Raises:
        IndexError: If v1's read of the field meets a key line with no
            colon.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    return engine._updated_stamp(text)


def stamp_instant(stamp: str, format: str, zone: Optional[str]) -> Optional[list[Any]]:
    """Return the moment v1's ``_stamp_instant`` reads of ``stamp`` under the policy of ``format`` in ``zone``.

    ``zone`` is the key of a ``timestamp.timezone``, or ``None`` for UTC.
    The value lists the year, the month, the day, the hour, the minute and
    the second; the offset from UTC in microseconds; the instant in
    microseconds since the epoch; and whether the moment's zone is the
    policy's, which Python compares by its date and time of day. ``None``
    where the stamp does not read, or where v1 knows no zone of the key.

    Raises:
        ValueError: If v1 finds that the zone file of the key cannot be
            used, with the reason alone, as ``strftime`` raises it.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    tz = dt.UTC
    if zone is not None:
        tz = _zone(zone)
        if tz is None:
            return None
    moment = engine._stamp_instant(stamp, {'format': format, 'zone': tz})
    if moment is None:
        return None
    micro = dt.timedelta(microseconds=1)
    fields = [
        moment.year,
        moment.month,
        moment.day,
        moment.hour,
        moment.minute,
        moment.second,
    ]
    since = moment - dt.datetime(1970, 1, 1, tzinfo=dt.UTC)
    return [fields, moment.utcoffset() // micro, since // micro, moment.tzinfo is tz]


def settle_stamps(
    base: str,
    ours: str,
    theirs: str,
    format: str,
    zone: Optional[str],
) -> Optional[list[str]]:
    """Return the two sides of a merge as v1's ``_settle_stamps`` restamps them under the policy of ``format`` in ``zone``.

    The texts are the common ancestor's, the current branch's and the other
    branch's, and ``zone`` is the key of a ``timestamp.timezone``, or
    ``None`` for UTC, as v1's settings would give the wiki. ``None`` where
    v1 knows no zone of the key.

    Raises:
        ValueError: If v1 finds that the zone file of the key cannot be
            used, with the reason alone, as ``strftime`` raises it.
        IndexError: If v1 meets a key line with no colon.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    tz = dt.UTC
    if zone is not None:
        tz = _zone(zone)
        if tz is None:
            return None
    root = tempfile.mkdtemp()
    try:
        wiki = engine.Wiki(root)
        # NOTE: the policy is a cached property, so the wiki reads this value
        #   where it would read its settings
        wiki.__dict__['_timestamp_policy'] = {'format': format, 'zone': tz}
        return list(wiki._settle_stamps(base, ours, theirs))
    finally:
        shutil.rmtree(root)


def last_write_stamped(
    stamp: str,
    seconds: int,
    nanoseconds: int,
    format: str,
    zone: Optional[str],
) -> Optional[bool]:
    """Return whether v1's check of a file edited since its stamp counts the file's last write as the write that stamped it.

    The file is a scratch file whose time of last write is set to
    ``seconds`` and ``nanoseconds`` since the epoch, and whose ``updated``
    stamp, on both sides of the check, is ``stamp``. The judgement is the
    one of ``_edited_since_stamp`` once it has HEAD's text, line for line:
    the file's ``st_mtime`` read in the zone of the policy of ``format`` in
    ``zone`` writes the stamp, or falls within ``_STAMP_GRACE`` after the
    moment ``_stamp_instant`` reads of it. ``zone`` is the key of a
    ``timestamp.timezone``, or ``None`` for UTC. ``None`` where v1 knows no
    zone of the key, or where the time, or the stamp's moment with the
    grace after it, falls outside the years ``datetime`` holds: v1 raises
    there.

    Raises:
        ValueError: If v1 finds that the zone file of the key cannot be
            used, with the reason alone, as ``strftime`` raises it.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    tz = dt.UTC
    if zone is not None:
        tz = _zone(zone)
        if tz is None:
            return None
    policy = {'format': format, 'zone': tz}
    root = tempfile.mkdtemp()
    try:
        path = pathlib.Path(root, 'page.md')
        path.write_bytes(b'')
        written = seconds * 1_000_000_000 + nanoseconds
        os.utime(path, ns=(written, written))
        mtime = path.stat().st_mtime
        try:
            modified = dt.datetime.fromtimestamp(mtime, policy['zone'])
            if modified.strftime(policy['format']) == stamp:
                return True
            start = engine._stamp_instant(stamp, policy)
            grace = engine._STAMP_GRACE
            return (start is not None) and (start <= modified < start + grace)
        except (ValueError, OverflowError, OSError):
            return None
    finally:
        shutil.rmtree(root)


def apply_plan(
    baseline: Optional[str],
    planned: str,
    disk: Optional[str],
    now: str,
) -> list[Any]:
    """Return what v1's ``_apply_plan`` makes of one file whose plan read ``baseline`` and planned ``planned``.

    The file is ``page.md`` at the root of a wiki of its own, which is
    removed once v1 has written it. When the writer comes to it the file
    holds ``disk``, as its bytes in UTF-8, carriage returns and all, or is
    not there where ``disk`` is ``None``; ``baseline`` is ``None`` for a
    file the plan found not there. ``now`` is the stamp of the write. The
    value lists the text the file then holds, or ``None`` where there is no
    file; whether v1 wrote it; each notice v1 emits as its kind and its
    line; the permission bits of the file, or ``None``; and how many names
    its folder holds beside it, a temporary file a write left among them.

    Raises:
        IndexError: If v1's restamp meets a field whose first line holds no
            colon.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    root = tempfile.mkdtemp()
    try:
        wiki = engine.Wiki(root)
        notices: list[list[str]] = []

        def noticed(event: Any, **fields: Any) -> Any:
            kind = event.name.removesuffix('_EVENT').lower()
            notices.append([kind, event.description])
            return event

        wiki.on_notice = noticed
        path = wiki._root / _PAGE
        if disk is not None:
            path.write_bytes(disk.encode())
        written = wiki._apply_plan({path: planned}, {path: baseline}, now)
        held = None
        mode = None
        if path.exists():
            held = path.read_bytes().decode()
            mode = path.stat().st_mode & 0o777
        beside = sum(1 for entry in path.parent.iterdir() if entry.name != _PAGE)
        return [held, bool(written), notices, mode, beside]
    finally:
        shutil.rmtree(root)


def lint_file(
    text: str,
    path: str,
    planned: str,
    refusal: Optional[str],
    format: str,
    *,
    titles_required: bool,
) -> list[Any]:
    """Return the issues and the notes of v1's checks of one file, as the rows ``lint --json`` writes.

    ``text`` is written as the file at ``path`` below a wiki's root of its
    own, which is removed once the file is checked, and read back as
    ``lint`` reads it. The file is an index where its name is ``_index.md``
    and a page otherwise. ``planned`` is the text ``update`` would write to
    it, ``refusal`` the reason the planner keeps its block as written, or
    ``None``, and the wiki's timestamp format is ``format`` and its titles
    policy ``titles_required``, each given to the wiki as its settings
    would give it. v1's helpers run in the order ``lint`` runs them on a
    file: ``_lint_regions``, ``_diff``, ``_lint_unrepairable`` where the
    file holds a block, the six checks of the block, ``_lint_link_desc`` on
    each row of an index but its parent's, ``_lint_wrap_mangles`` and
    ``_lint_content_controls``. The value lists the issues and then the
    notes, each as ``_lint_document`` writes its row.

    Raises:
        IndexError: If a check meets a field whose first line holds no
            colon.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    pages = importlib.import_module('wiki.core.format')
    markdown = importlib.import_module('wiki.util.markdown')
    commands = importlib.import_module('wiki.cli.cmd.wiki')
    root = tempfile.mkdtemp()
    try:
        written = pathlib.Path(root, path)
        written.parent.mkdir(parents=True, exist_ok=True)
        written.write_bytes(text.encode('utf-8'))
        wiki = engine.Wiki(root)
        # NOTE: both policies are cached properties, so the wiki reads these
        #   values where it would read its settings
        wiki.__dict__['_timestamp_policy'] = {'format': format, 'zone': dt.UTC}
        wiki.__dict__['_titles_required'] = titles_required
        events: list[Any] = []

        def noticed(event: Any, **fields: Any) -> Any:
            events.append(event)
            return event

        wiki.on_notice = noticed
        # read the file and its masks as lint does
        file = wiki._root / path
        read = wiki._read_text(file)
        masked = markdown.mask_code(read)
        # check the regions and the diff
        suppressed, issues = wiki._lint_regions(file, masked)
        diff = wiki._diff(file, {file: planned}, current=read)
        if diff:
            issues.append(diff)
        # check the block: lint checks an index's fields whatever it holds,
        # and a page's only where it holds a block
        index = file.name == engine.WIKI_INDEX
        if index:
            frontmatter, links, _ = pages.parse_index(
                text=read,
                delimiter=wiki.index_delimiter,
            )
        else:
            frontmatter, _ = pages.parse_page(read)
            links = []
        if frontmatter:
            malformed = {} if refusal is None else {file: refusal}
            issues.extend(wiki._lint_unrepairable(file, malformed))
        if index or frontmatter:
            issues.extend(wiki._lint_desc(file, frontmatter))
            issues.extend(wiki._lint_title(file, frontmatter))
            issues.extend(wiki._lint_timestamps(file, frontmatter))
            issues.extend(wiki._lint_frontmatter_yaml(file, frontmatter))
            issues.extend(wiki._lint_field_controls(file, frontmatter))
            issues.extend(wiki._lint_field_types(file, frontmatter))
        # check the rows, the wrap and the content
        for target, label, link_desc in links:
            if label == '..':
                continue
            issues.extend(wiki._lint_link_desc(file, target, label, link_desc))
        wrapped = wiki._lint_wrap_mangles(file, read, masked, suppressed, frontmatter)
        issues.extend(wrapped)
        wiki._lint_content_controls(file, read, frontmatter, suppressed)
        document = commands._lint_document(issues, events)
        return [document['issues'], document['notes']]
    finally:
        shutil.rmtree(root)


def lint_stale_links(
    root: str,
    path: str,
    content: Optional[str],
    *,
    strict: bool,
) -> list[Any]:
    """Return the issues and the notes of v1's checks of the wikilinks of the file ``path`` below the wiki at ``root``, as the rows ``lint --json`` writes.

    ``content`` is the prose ``_lint_stale_links`` scans, or ``None`` for
    the file's own, as ``lint`` reads it: the body of a page, or the text
    below an index's delimiter. ``strict`` is given to the wiki as its
    ``lint.strict`` would give it. The wiki's exclude and links blocks are
    read first, as ``lint``'s check of the settings reads them. The value
    lists the issues and then the notes, each as ``_lint_document`` writes
    its row.

    Raises:
        ValueError: If a block of the settings fails its check, or a wiki
            a link's verdict needs has settings that fail, with v1's text.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    pages = importlib.import_module('wiki.core.format')
    commands = importlib.import_module('wiki.cli.cmd.wiki')
    wiki = engine.Wiki(root)
    wiki._exclude_policy  # noqa: B018
    wiki._links_policy  # noqa: B018
    # NOTE: the policy is a cached property, so the wiki reads this value
    #   where it would read its settings
    wiki.__dict__['_lint_strict'] = strict
    events: list[Any] = []

    def noticed(event: Any, **fields: Any) -> Any:
        events.append(event)
        return event

    wiki.on_notice = noticed
    file = wiki._root / path
    if content is None:
        text = wiki._read_text(file)
        if file.name == engine.WIKI_INDEX:
            _, _, content = pages.parse_index(text=text, delimiter=wiki.index_delimiter)
        else:
            _, content = pages.parse_page(text)
    issues = wiki._lint_stale_links(file, content)
    document = commands._lint_document(issues, events)
    return [document['issues'], document['notes']]


#: Python's own behavior, under the names a second engine's probe answers
OWN: Mapping[str, Callable[..., Any]] = {
    'nfc': nfc,
    're_search': re_search,
    're_match': re_match,
    're_fullmatch': re_fullmatch,
    're_finditer': re_finditer,
    're_findall': re_findall,
    're_split': re_split,
    're_sub': re_sub,
    're_escape': re_escape,
    'pattern_spans': pattern_spans,
    'regex_verdict': regex_verdict,
    'str_strip': str_strip,
    'str_lstrip': str_lstrip,
    'str_rstrip': str_rstrip,
    'str_split': str_split,
    'str_splitlines': str_splitlines,
    'str_expandtabs': str_expandtabs,
    'str_lower': str_lower,
    'str_casefold': str_casefold,
    'str_isalpha': str_isalpha,
    'str_isalnum': str_isalnum,
    'str_isidentifier': str_isidentifier,
    'str_isprintable': str_isprintable,
    'textwrap_dedent': textwrap_dedent,
    'str_len': str_len,
    'str_slice': str_slice,
    'py_repr': py_repr,
    'read_text': read_text,
    'decode_replace': decode_replace,
    'os_strerror': os_strerror,
    'os_error': os_error,
    'float_repr': float_repr,
    'float_format_1f': float_format_1f,
    'json_repr': json_repr,
    'json_dumps': json_dumps,
    'strftime': strftime,
    'strptime': strptime,
    'strptime_pattern': strptime_pattern,
    'unified_diff': unified_diff,
    'os_path_normpath': os_path_normpath,
    'os_path_relpath': os_path_relpath,
    'os_path_realpath': os_path_realpath,
    'pathlib_parse': pathlib_parse,
    'pathlib_joinpath': pathlib_joinpath,
    'pathlib_relative_to': pathlib_relative_to,
    'pathlib_with_name': pathlib_with_name,
    'pathlib_with_suffix': pathlib_with_suffix,
    'yaml_events': yaml_events,
    'yaml_resolve': yaml_resolve,
    'yaml_constructs': yaml_constructs,
    'exclusion_verdict': exclusion_verdict,
    'notice': notice,
    'settings': settings,
    'name_violation': name_violation,
    'walk': walk,
    'page_text': page_text,
    'floor': floor,
    'resolve_path': resolve_path,
    'resolve_folder': resolve_folder,
    'path_to_name': path_to_name,
    'target_page': target_page,
    'link_folders': link_folders,
    'external_target': external_target,
    'skip_cause': skip_cause,
    'canonical_link_target': canonical_link_target,
    'plan_page': plan_page,
    'plan': plan,
    'conflict_marker_lines': conflict_marker_lines,
    'merge_hint_lines': merge_hint_lines,
    'conflicted': conflicted,
    'updated_stamp': updated_stamp,
    'stamp_instant': stamp_instant,
    'settle_stamps': settle_stamps,
    'last_write_stamped': last_write_stamped,
    'apply_plan': apply_plan,
    'lint_file': lint_file,
    'lint_stale_links': lint_stale_links,
}


#: v1's functions that take the loader a block is composed with, each with
#: the parameter that takes it: a call is given the loader v1's reader of a
#: block chooses, so a request states the other arguments alone
LOADED: Mapping[str, str] = {'_nested_too_deep': 'loader'}

#: v1's functions that take bytes, each with the parameter that takes them: a
#: request states the bytes as a list of integers, which JSON holds, and a call
#: is given the bytes
BYTED: Mapping[str, str] = {'refusal': 'data'}

#: v1's functions that return the text of a regex, each with the parameter a
#: request adds: a call answers whether the regex matches the text that
#: parameter gives from its start, as v1 matches a path with it (``re.match``)
MATCHED: Mapping[str, str] = {'translate': 'path'}

#: v1's writers of a block, each by the second name that stands for it with
#: the check of what it writes: a call answers a list of the block written and
#: whether it breaks the block the writer was given, its ``frontmatter``
CHECKED: Mapping[str, str] = {
    'build_frontmatter_checked': 'build_frontmatter',
    'strip_blank_lines_checked': 'strip_blank_lines',
    'repair_frontmatter_checked': 'repair_frontmatter',
    'order_frontmatter_checked': 'order_frontmatter',
    'seed_frontmatter_title_checked': 'seed_frontmatter_title',
    'restamp_updated_checked': 'restamp_updated',
    'restamp_checked': 'restamp',
    '_fill_stamp_checked': '_fill_stamp',
}

#: v1's repair of a block, by the name that stands for it as v1's planners
#: check and write it: a call answers a list of the block repaired, whether
#: ``repair_breaks_frontmatter`` holds of the block given and the block
#: repaired and restamped with the call's ``now``, the findings of the strict reader on the block given and on the
#: block a write makes of the repaired one, restamped, ordered and rid of
#: stray blank lines, and whether a planner repairs the block given: a block
#: that is not empty, the whole block v1 cuts from its lines, neither valid
#: YAML that is no mapping nor a mapping no writer can address
REPAIRED: Mapping[str, str] = {'repaired': 'repair_frontmatter'}


def main(argv: Sequence[str]) -> int:
    """Answer one line of stdout for each line of stdin, or list the names."""
    functions = _functions(pathlib.Path(argv[0]))
    mode = argv[1] if len(argv) > 1 else ''
    if mode == '--list':
        for name, function in functions.items():
            listed = {
                'name': name,
                'python': f'{function.__module__}.{function.__qualname__}',
                'parameters': list(_signature(function).parameters),
            }
            checks = CHECKED.get(name) or REPAIRED.get(name)
            if checks:
                listed['checks'] = checks
            print(_text(listed))
        return 0
    if mode == '--library':
        for library, compiled in _library():
            flags = _letters(compiled.flags)
            held = {'library': library, 'pattern': compiled.pattern, 'flags': flags}
            print(_text(held))
        return 0
    answer = {'': _answer, '--bind': _bind, '--blocks': _block}[mode]
    # a harness lays a crash or a hang to the first request with no answer, so
    # no answer may wait in the buffer while the next request runs
    for line in sys.stdin.buffer:
        print(_text(answer(functions, json.loads(line))), flush=True)
    return 0


# ------ helper functions


def _compile(pattern: str, flags: str) -> re.Pattern[str]:
    """Compile ``pattern`` under the flag letters ``flags``, with no warning.

    ``re.compile`` warns of a set it may read otherwise one day, on stderr,
    which is no part of an answer.
    """
    with warnings.catch_warnings():
        warnings.simplefilter('ignore', FutureWarning)
        return re.compile(pattern, _bits(flags))


def _bits(flags: str) -> int:
    """Return the flags of ``re`` the letters ``flags`` name."""
    bits = 0
    for letter in flags:
        bits |= _FLAGS[letter]
    return bits


def _letters(bits: int) -> str:
    """Return the letters of the flags of ``re`` that ``bits`` holds, in the order of :data:`_FLAGS`."""
    return ''.join(letter for letter, flag in _FLAGS.items() if bits & flag)


def _library() -> list[tuple[str, re.Pattern[str]]]:
    """Return each pattern of the loader v1 reads a block with, by where it holds it.

    They are the patterns of the resolver, one for each tag it resolves an
    untagged scalar to, the pattern by which the constructor reads the parts
    of a timestamp, and the class of the characters the reader refuses. A
    tag the resolver holds two patterns for is listed twice.
    """
    yaml = importlib.import_module('yaml')
    found: list[tuple[str, re.Pattern[str]]] = []
    for resolvers in yaml.resolver.Resolver.yaml_implicit_resolvers.values():
        for tag, compiled in resolvers:
            item = (f'yaml.resolver.Resolver.yaml_implicit_resolvers[{tag}]', compiled)
            if item not in found:
                found.append(item)
    timestamp = yaml.constructor.SafeConstructor.timestamp_regexp
    found.append(('yaml.constructor.SafeConstructor.timestamp_regexp', timestamp))
    found.append(('yaml.reader.Reader.NON_PRINTABLE', yaml.reader.Reader.NON_PRINTABLE))
    return found


def _match(found: re.Match[str]) -> list[Any]:
    """Return a match as JSON data: its spans, then its named groups.

    The first item lists the span of each group by its number, the whole
    match first: a pair of positions, each a count of code points, or
    ``None`` for a group that took no part. The second lists each named
    group in the order of the pattern, as its name and its span.
    """
    spans = [
        None if found.span(group) == (-1, -1) else list(found.span(group))
        for group in range(found.re.groups + 1)
    ]
    names = sorted(found.re.groupindex.items(), key=lambda item: item[1])
    return [spans, [[name, spans[group]] for name, group in names]]


def _zone(key: str) -> Optional[dt.tzinfo]:
    """Return the zone v1 gives the key ``key`` of a ``timestamp.timezone``, or ``None`` where it knows none.

    The zone is the one v1's settings load: v1 judges the zone file of the
    key and reads it with ``zoneinfo`` only where the file can be used.

    Raises:
        ValueError: If v1 finds that the zone file cannot be used. The text
            is the reason alone, cut from between the parentheses of v1's
            settings error; any other error of v1's is raised as it is.

    """
    # NOTE: v1 is a package of v1's sides, and the harness's own interpreter
    #   collects this module for its doctests without it
    engine = importlib.import_module('wiki.core.wiki')
    settings = importlib.import_module('wiki.constants').WIKI_SETTINGS
    try:
        return engine._timestamp_zone(key)
    except ValueError as e:
        text = f'{e}'
    if text == f'Unknown timestamp.timezone {key!r} in {settings}.':
        return None
    opening = f'timestamp.timezone {key!r} names a zone file that cannot be used ('
    closing = f') in {settings}.'
    if text.startswith(opening) and text.endswith(closing):
        raise ValueError(text[len(opening) : -len(closing)])
    raise ValueError(text)


def _functions(path: pathlib.Path) -> dict[str, Callable[..., Any]]:
    """Return the function behind each name: Python's own, then v1's, then v1's writers checked.

    A function of :data:`LOADED` is given its loader, one of :data:`BYTED`
    its bytes, and one of :data:`MATCHED` answers whether the regex it
    writes matches, where the file gives the function. A writer of
    :data:`CHECKED` is checked where the file gives it and the check, and
    the repair of :data:`REPAIRED` is planned where the file gives it and
    every function of :data:`_PLANNED`.

    Raises:
        ValueError: If the file at ``path`` gives a name of :data:`OWN`, of
            :data:`CHECKED` or of :data:`REPAIRED`.

    """
    functions = dict(OWN)
    for name, target in json.loads(path.read_text(encoding='utf-8')).items():
        if name in OWN:
            raise ValueError(f"{name!r} is a name of Python's own behavior.")
        if (name in CHECKED) or (name in REPAIRED):
            raise ValueError(f'{name!r} is the name of a writer checked.')
        module, _, attribute = target.partition(':')
        functions[name] = getattr(importlib.import_module(module), attribute)
    for name, parameter in LOADED.items():
        if name in functions:
            functions[name] = _loaded(functions[name], parameter)
    for name, parameter in BYTED.items():
        if name in functions:
            functions[name] = _byted(functions[name], parameter)
    for name, parameter in MATCHED.items():
        if name in functions:
            functions[name] = _matched(functions[name], parameter)
    for name, writer in CHECKED.items():
        if (writer in functions) and (_CHECK in functions):
            functions[name] = _checked(functions[writer], functions[_CHECK])
    for name, repair in REPAIRED.items():
        if all(part in functions for part in (repair, *_PLANNED)):
            parts = [functions[part] for part in _PLANNED]
            functions[name] = _planned(functions[repair], *parts)
    return functions


def _loaded(function: Callable[..., Any], parameter: str) -> Callable[..., Any]:
    """Return ``function`` with the loader v1 composes a block with as its ``parameter``.

    The loader is PyYAML's C loader where the package has one and its pure
    loader where it has none, as v1's reader of a block chooses it. The
    function returned has the other parameters of ``function``.
    """
    # NOTE: PyYAML is a package of v1's sides, and the harness's own
    #   interpreter collects this module for its doctests without it
    yaml = importlib.import_module('yaml')
    loader = getattr(yaml, 'CSafeLoader', yaml.SafeLoader)
    signature = _signature(function)
    others = [
        stated for name, stated in signature.parameters.items() if name != parameter
    ]
    stated = signature.replace(parameters=others)

    @functools.wraps(function)
    def loaded(*args: Any, **kwargs: Any) -> Any:
        bound = stated.bind(*args, **kwargs)
        return function(**bound.arguments, **{parameter: loader})

    # NOTE: the signature set here is the one `inspect` reads, ahead of the
    #   wrapped function's
    loaded.__signature__ = stated  # type: ignore[attr-defined]
    return loaded


def _byted(function: Callable[..., Any], parameter: str) -> Callable[..., Any]:
    """Return ``function`` given the bytes of the list of integers its ``parameter`` is stated as.

    The function returned has the parameters of ``function``.
    """
    signature = _signature(function)

    @functools.wraps(function)
    def byted(*args: Any, **kwargs: Any) -> Any:
        bound = signature.bind(*args, **kwargs)
        stated = bytes(bound.arguments[parameter])
        return function(**{**bound.arguments, parameter: stated})

    return byted


def _matched(function: Callable[..., str], parameter: str) -> Callable[..., bool]:
    """Return whether the regex ``function`` writes matches the text of ``parameter``.

    The function returned has the parameters of ``function`` and then
    ``parameter``, and answers whether ``re.match`` finds the regex at the
    start of that text.
    """
    signature = _signature(function)
    added = inspect.Parameter(parameter, inspect.Parameter.POSITIONAL_OR_KEYWORD)
    stated = signature.replace(parameters=[*signature.parameters.values(), added])

    @functools.wraps(function)
    def matched(*args: Any, **kwargs: Any) -> bool:
        bound = stated.bind(*args, **kwargs)
        given = dict(bound.arguments)
        text = given.pop(parameter)
        inner = inspect.BoundArguments(signature, given)  # type: ignore[arg-type]
        regex = function(*inner.args, **inner.kwargs)
        with warnings.catch_warnings():
            warnings.simplefilter('ignore', FutureWarning)
            return re.match(regex, text) is not None

    # NOTE: `inspect` reads the signature set here ahead of the wrapped one
    matched.__signature__ = stated  # type: ignore[attr-defined]
    return matched


def _checked(
    writer: Callable[..., str], check: Callable[[str, str], bool]
) -> Callable[..., list[Any]]:
    """Return ``writer`` with ``check`` put to the block it writes and the block it was given.

    The block given is the ``frontmatter`` of the call, or the empty block
    for a writer of a new page's block, which is given none. The function
    returned has the parameters of ``writer``.
    """
    signature = _signature(writer)

    @functools.wraps(writer)
    def checked(*args: Any, **kwargs: Any) -> list[Any]:
        bound = signature.bind(*args, **kwargs)
        written = writer(*args, **kwargs)
        before = bound.arguments.get('frontmatter', _EMPTY)
        return [written, check(before, written)]

    checked.__qualname__ = f'{writer.__qualname__}+{check.__qualname__}'
    return checked


def _planned(
    repair: Callable[..., str],
    restamp: Callable[[str, str], str],
    check: Callable[[str, str], bool],
    order: Callable[[str], str],
    strip: Callable[[str], str],
    issues: Callable[[str], list[Any]],
    extract: Callable[[list[str]], tuple[str, int]],
    nonmapping: Callable[[str], bool],
    unaddressable: Callable[[str], bool],
) -> Callable[..., list[Any]]:
    """Return ``repair`` as v1's planners check and write what it repairs.

    The block repaired is restamped with the call's ``now`` and ``check`` is
    put to it and the block given, as a planner checks a repair; a write
    restamps the block repaired, orders it and strips its stray blank lines.
    A planner repairs a block that is not empty, that ``extract`` cuts whole
    from its own lines and that is neither ``nonmapping`` nor
    ``unaddressable``. The function
    returned has the parameters of ``repair``, and answers the list
    :data:`REPAIRED` states.
    """
    signature = _signature(repair)

    @functools.wraps(repair)
    def planned(*args: Any, **kwargs: Any) -> list[Any]:
        bound = signature.bind(*args, **kwargs)
        before, now = bound.arguments['frontmatter'], bound.arguments['now']
        after = repair(*args, **kwargs)
        restamped = restamp(after, now)
        breaks = check(before, restamped)
        written = strip(order(restamped))
        cut, _ = extract(before.split('\n'))
        kept = nonmapping(before) or unaddressable(before)
        repaired = bool(before) and (cut == before) and not kept
        return [after, breaks, issues(before), issues(written), repaired]

    parts = (repair, restamp, check, order, strip, issues)
    planned.__qualname__ = '+'.join(part.__qualname__ for part in parts)
    return planned


def _answer(
    functions: Mapping[str, Callable[..., Any]], request: Any
) -> dict[str, Any]:
    """Return what the function a request names does with its arguments."""
    try:
        function, given = functions[request['name']], request['args']
        signature = _signature(function)
        if set(given) != set(signature.parameters):
            raise TypeError(
                f'the arguments are {sorted(given)}, and the parameters'
                f' {sorted(signature.parameters)}'
            )
        # NOTE: in the order of the parameters, which is how the arguments
        #   fall into the positional and the named ones
        rebuilt = {
            name: parity_values.rebuild(given[name]) for name in signature.parameters
        }
        bound = inspect.BoundArguments(signature, rebuilt)  # type: ignore[arg-type]
    except (KeyError, TypeError) as e:
        return {'invalid': f'{type(e).__name__}: {e}'}
    try:
        return parity_values.returned(function(*bound.args, **bound.kwargs))
    except Exception as e:
        return parity_values.raised(e)


def _bind(functions: Mapping[str, Callable[..., Any]], call: Any) -> dict[str, Any]:
    """Return the request that makes a recorded call, every parameter by name."""
    try:
        signature = _signature(functions[call['name']])
        args = parity_values.rebuild(call['args'])
        kwargs = parity_values.rebuild(call['kwargs'])
        bound = signature.bind(*args, **kwargs)
        bound.apply_defaults()
        return {
            'args': {
                name: parity_values.plain(value)
                for name, value in bound.arguments.items()
            }
        }
    except (KeyError, TypeError) as e:
        return {'invalid': f'{type(e).__name__}: {e}'}


def _block(functions: Mapping[str, Callable[..., Any]], path: Any) -> dict[str, Any]:
    """Return the frontmatter block v1 cuts from the file at ``path``.

    The file is read and split as the engine reads and splits a page.
    """
    try:
        text = pathlib.Path(path).read_text(encoding='utf-8')
    except UnicodeDecodeError as e:
        return {'unread': f'{e}'}
    block, _ = functions[_EXTRACT](text.split('\n'))
    return {'block': block}


def _event(event: Any) -> list[Any]:
    """Return an event of the C parser as :func:`yaml_events` lists it."""
    name = type(event).__name__
    listed = [name, _mark(event.start_mark), _mark(event.end_mark)]
    if name == 'DocumentStartEvent':
        version = list(event.version) if event.version else None
        tags = [list(pair) for pair in event.tags.items()] if event.tags else None
        listed.extend([event.explicit, version, tags])
    elif name == 'DocumentEndEvent':
        listed.append(event.explicit)
    elif name == 'AliasEvent':
        listed.append(event.anchor)
    elif name == 'ScalarEvent':
        implicit = list(event.implicit)
        listed.extend([event.anchor, event.tag, implicit, event.style, event.value])
    elif name in ('SequenceStartEvent', 'MappingStartEvent'):
        listed.extend([event.anchor, event.tag, event.implicit, event.flow_style])
    return listed


def _mark(mark: Any) -> Any:
    """Return a mark of the C parser as its index, line and column."""
    return None if mark is None else [mark.index, mark.line, mark.column]


def _settled(engine: Any, root: str, data: list[int]) -> Any:
    """Return v1's engine on the folder ``root``, its settings file the bytes ``data``."""
    folder = pathlib.Path(root) / '.wiki'
    folder.mkdir()
    (folder / 'settings.json').write_bytes(bytes(data))
    return engine.Wiki(root)


def _cause(engine: Any, wiki: Any, path: pathlib.Path) -> Optional[list[Any]]:
    """Return why v1's walk takes out the entry ``path``, with the pattern that names it, or ``None`` where it keeps it or never judges it."""
    if path.is_dir():
        taken = wiki._is_excluded_dir(path)
    elif path.is_file():
        taken = wiki._is_excluded_file(path)
    else:
        return None
    if not taken:
        return None
    if path.is_file() and (path.name == engine.WIKI_INDEX):
        return ['index', None]
    if path.name.startswith('.'):
        return ['dot', None]
    if path.is_symlink():
        return ['link', None]
    pattern = wiki._excluded_by(path)
    if pattern is not None:
        return ['pattern', pattern]
    if wiki._is_gitignored(path):
        return ['gitignore', None]
    raise ValueError(f'v1 takes out {path!r}, and no cause names why.')


def _noticed(engine: Any, root: str) -> tuple[Any, list[str]]:
    """Return v1's wiki at ``root``, and the list the kind of each fence notice it emits is added to."""
    wiki = engine.Wiki(root)
    notices: list[str] = []

    def unavailable(**fields: Any) -> None:
        notices.append('git_fence_unavailable')

    wiki.on_git_fence_unavailable = unavailable
    return wiki, notices


def _funneled(engine: Any, root: str) -> tuple[Any, list[str]]:
    """Return v1's wiki at ``root``, and the list the kind of each notice it emits is added to.

    The notices are read from the wiki's funnel, which a wiki it judges for
    a link's target takes as its own.
    """
    wiki = engine.Wiki(root)
    notices: list[str] = []

    def noticed(event: Any, **fields: Any) -> Any:
        notices.append(event.name.removesuffix('_EVENT').lower())
        return event

    wiki.on_notice = noticed
    return wiki, notices


def _field(read: Callable[[], Any]) -> list[Any]:
    """Return what ``read`` returns as ``['returned', value]``, or the ``IndexError`` it raises as ``['raised', type, text]``."""
    try:
        return ['returned', read()]
    except IndexError as error:
        return ['raised', type(error).__name__, f'{error}']


def _rooted(resolved: str, real: str) -> str:
    """Return ``resolved`` with ``<root>`` in place of the folder ``real`` where it opens with it."""
    if (resolved == real) or resolved.startswith(f'{real}/'):
        return f'<root>{resolved[len(real) :]}'
    return resolved


def _spelled(path: str) -> Any:
    """Return a path as an answer spells it: its text, or the list of its bytes where it is no UTF-8."""
    try:
        path.encode('utf-8')
    except UnicodeEncodeError:
        return list(os.fsencode(path))
    return path


@functools.cache
def _signature(function: Callable[..., Any]) -> inspect.Signature:
    """Return the signature of ``function``, read once."""
    return inspect.signature(function)


def _text(data: Any) -> str:
    """Return JSON data as the one text two equal values share."""
    return json.dumps(data, sort_keys=True)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
