"""Functions for the narration table: v1's writes to stdout, each product or narration.

From the 2.0 switch a second engine writes only a command's product on
stdout, and its narration on stderr. The narration table,
``narration.toml``, marks every call site of v1 that writes to stdout as one
or the other, so the switch changes one route and the comparison can map
v1's own streams to the ones 2.0 owes. :func:`walk` lists the call sites
from v1's sources, :func:`load` reads the table, and :func:`check` holds the
table to the listing for the ported commands.
"""

from __future__ import annotations

import ast
import dataclasses
import pathlib
import tomllib
from collections.abc import Iterable, Mapping, Sequence
from typing import Any, Optional

__all__ = []

#: the committed file that holds the narration table
PATH = pathlib.Path(__file__).parent / 'narration.toml'
#: what a write to stdout is: a command's product, or narration
ROUTES = ('product', 'narration')

# the key of the file's rows, the fields every row holds, and the field a row
# may leave out, which defaults to the first call
_SITE = 'site'
_FIELDS = ('function', 'text', 'command', 'route')
_OCCURRENCE = 'occurrence'
# the functions that write their text to stdout unless `err` is true, the
# function that prints to stdout unless given a file, the stream itself and
# its methods that write
_ECHOES = ('echo', 'secho')
_PRINT = 'print'
_STDOUT = 'sys.stdout'
_WRITES = ('write', 'writelines')
# the decorator that registers a command, and the option class whose
# `callback` runs when the option is given
_COMMAND = 'command'
_OPTION = 'Option'
# the statements that define a function or a class: each is a scope of its own
_DEFS = (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)


@dataclasses.dataclass(frozen=True, order=True)
class Site:
    """One call in v1's sources that writes to stdout.

    Attributes:
        function: The qualified name of the function that holds the call:
            the module, and each function or class it is nested in.
        text: What the call writes, as the source of its positional
            arguments, which ``ast.unparse`` spells.
        occurrence: Which call of that text in that function it is, in
            source order, from 1.
        command: The command the call writes for: the one its function, or
            a function it is nested in, registers, or the root option that
            runs it as a callback. Empty for a call of no command.

    """

    function: str
    text: str
    occurrence: int
    command: str


@dataclasses.dataclass(frozen=True)
class Row:
    """One row of the narration table.

    Attributes:
        site: The call site the row names.
        route: One of :data:`ROUTES`.

    """

    site: Site
    route: str


def walk(sources: Mapping[str, str]) -> list[Site]:
    """List the call sites that write to stdout from v1's sources.

    A call writes to stdout when it is an ``echo`` or a ``secho`` (of
    ``typer``, of ``click``, or by its bare name) that is not given
    ``err=True``, a ``print`` given no ``file`` but ``sys.stdout``, or a
    method of ``sys.stdout`` or its buffer.

    Args:
        sources: The source of every module of v1's package, by module name,
            as :func:`parity.formatmap.sources` reads them.

    Returns:
        The call sites, sorted.

    """
    found: list[tuple[int, int, str, str, str]] = []
    for module, text in sources.items():
        _scan(ast.parse(text), module, '', found)
    counts: dict[tuple[str, str], int] = {}
    result = []
    # number the calls of one text in one function in source order
    for _, _, function, text, command in sorted(found):
        key = (function, text)
        counts[key] = counts.get(key, 0) + 1
        result.append(Site(function, text, counts[key], command))
    return sorted(result)


def load(path: Optional[pathlib.Path] = None) -> list[Row]:
    """Return the rows of the table file at ``path``, in its order.

    Raises:
        ValueError: If the file holds another key than ``site``, a row that
            is no table, lacks a field or holds one outside ``function``,
            ``text``, ``command``, ``route`` and ``occurrence``, a field of
            the wrong shape, a route outside :data:`ROUTES`, or one call
            site twice.

    """
    path = path or PATH
    data = tomllib.loads(path.read_text(encoding='utf-8'))
    unknown = sorted(set(data) - {_SITE})
    if unknown:
        raise ValueError(f'{path.name} has the unknown key {unknown[0]!r}.')
    rows = data.get(_SITE, [])
    if not isinstance(rows, list):
        raise ValueError(f'{path.name}: {_SITE} must be a list of tables.')
    result = []
    for index, row in enumerate(rows, start=1):
        result.append(_row(row, f'{path.name}: row {index}'))
    sites = [row.site for row in result]
    twice = [site for site in sites if sites.count(site) > 1]
    if twice:
        raise ValueError(f'{path.name} names {_named(twice[0])} twice.')
    return result


def check(
    sites: Iterable[Site],
    rows: Sequence[Row],
    *,
    commands: Iterable[str],
) -> list[str]:
    """Hold the table to v1's call sites, and return each finding.

    Every call site of a ported command needs a row, and so does one of no
    command, which a ported command may reach through a helper. Every row
    needs the call site it names, of the command it names. A row of a
    command that is not ported yet is held to its site too.

    Args:
        sites: The call sites, from :func:`walk`.
        rows: The rows, from :func:`load`.
        commands: The commands the ported entries name.

    """
    held = {(site.function, site.text, site.occurrence): site for site in sites}
    findings = []
    for row in rows:
        named = row.site
        site = held.get((named.function, named.text, named.occurrence))
        if site is None:
            findings.append(f'{_named(named)}: no such write of v1 to stdout')
        elif site.command != named.command:
            written = f'writes for {site.command!r}, not {named.command!r}'
            findings.append(f'{_named(named)}: {written}')
    listed = {(row.site.function, row.site.text, row.site.occurrence) for row in rows}
    ported = set(commands)
    for key, site in sorted(held.items()):
        owed = (site.command in ported) or not site.command
        if owed and (key not in listed):
            findings.append(f'{_named(site)}: no row')
    return findings


# ------ helper functions


def _scan(
    node: ast.AST,
    function: str,
    command: str,
    found: list[tuple[int, int, str, str, str]],
) -> None:
    """Add the writes to stdout in the scope ``node`` and in every scope inside it.

    Args:
        node: A module, a function or a class.
        function: Its qualified name.
        command: The command its calls write for.
        found: Each write, as the line and the column it starts at, its
            function, its text and its command.

    """
    callbacks = _callbacks(node)
    pending = list(ast.iter_child_nodes(node))
    while pending:
        child = pending.pop()
        if isinstance(child, _DEFS):
            owner = _registered(child) or callbacks.get(child.name) or command
            _scan(child, f'{function}.{child.name}', owner, found)
            continue
        if isinstance(child, ast.Call) and _to_stdout(child):
            text = ', '.join(ast.unparse(arg) for arg in child.args)
            found.append((child.lineno, child.col_offset, function, text, command))
        pending.extend(ast.iter_child_nodes(child))


def _registered(node: ast.AST) -> str:
    """Return the command a decorator of ``node`` registers it as, or nothing."""
    for decorator in getattr(node, 'decorator_list', ()):
        if not (isinstance(decorator, ast.Call) and _name(decorator.func) == _COMMAND):
            continue
        for arg in decorator.args:
            if isinstance(arg, ast.Constant) and isinstance(arg.value, str):
                return arg.value
    return ''


def _callbacks(node: ast.AST) -> dict[str, str]:
    """Return the root option each function of ``node`` is the callback of, by name.

    An option names its function by ``callback``, and the option's long
    name stands for its command.
    """
    result = {}
    for call in ast.walk(node):
        if not (isinstance(call, ast.Call) and _name(call.func) == _OPTION):
            continue
        given = [item.value for item in call.keywords if item.arg == 'callback']
        flags = [
            arg.value
            for arg in call.args
            if isinstance(arg, ast.Constant) and f'{arg.value}'.startswith('--')
        ]
        if given and isinstance(given[0], ast.Name) and flags:
            result[given[0].id] = flags[0]
    return result


def _to_stdout(call: ast.Call) -> bool:
    """Return whether ``call`` writes to stdout."""
    name = _name(call.func)
    keywords = {item.arg: item.value for item in call.keywords}
    if name in _ECHOES:
        err = keywords.get('err')
        return not (isinstance(err, ast.Constant) and (err.value is True))
    if isinstance(call.func, ast.Name) and (name == _PRINT):
        given = keywords.get('file')
        return (given is None) or (ast.unparse(given) == _STDOUT)
    if isinstance(call.func, ast.Attribute) and (name in _WRITES):
        owner = ast.unparse(call.func.value)
        return owner in (_STDOUT, f'{_STDOUT}.buffer')
    return False


def _name(node: ast.expr) -> str:
    """Return the name a call's function is spelled with: its last part."""
    if isinstance(node, ast.Attribute):
        return node.attr
    if isinstance(node, ast.Name):
        return node.id
    return ''


def _row(row: Any, where: str) -> Row:
    """Return one row of the table file, refused where it breaks a rule."""
    if not isinstance(row, dict):
        raise ValueError(f'{where} is no table.')
    unknown = sorted(set(row) - {*_FIELDS, _OCCURRENCE})
    if unknown:
        raise ValueError(f'{where} has the unknown field {unknown[0]!r}.')
    missing = [name for name in _FIELDS if name not in row]
    if missing:
        raise ValueError(f'{where} has no {missing[0]}.')
    if not all(isinstance(row[name], str) for name in _FIELDS):
        fields = ', '.join(_FIELDS)
        raise ValueError(f'{where}: {fields} must be strings.')
    occurrence = row.get(_OCCURRENCE, 1)
    if (type(occurrence) is not int) or (occurrence < 1):
        raise ValueError(f'{where}: {_OCCURRENCE} must be a whole number from 1.')
    route = row['route']
    if route not in ROUTES:
        raise ValueError(f'{where} has the route {route!r}.')
    site = Site(row['function'], row['text'], occurrence, row['command'])
    return Row(site=site, route=route)


def _named(site: Site) -> str:
    """Return a call site as a finding names it."""
    nth = f' (the call numbered {site.occurrence})' if site.occurrence > 1 else ''
    return f'{site.function}: {site.text}{nth}'
