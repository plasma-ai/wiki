"""Functions for the format map.

The format map gives two things of v1 a home in the second engine: every
function of the modules its format crate ports, and every pattern text v1
hands to ``re``, whichever module spells it. :func:`walk` lists both from
v1's sources, :func:`load` reads the map, and :func:`check` holds the map
to the listing. A function or a pattern that v1 gains therefore fails the
check until the map names its home.
"""

from __future__ import annotations

import ast
import dataclasses
import json
import pathlib
import subprocess
import tomllib
from collections.abc import Iterator, Mapping, Sequence
from typing import Any, Optional, Union

from .oracle import Oracle

__all__ = []

#: the committed file that holds the format map
PATH = pathlib.Path(__file__).parent / 'format_map.toml'
#: the modules of v1 whose functions the map lists: the ones the format
#: crate ports
MODULES = ('wiki.core.format', 'wiki.util.markdown')
#: the crates a Rust path may open with, as Rust spells them
CRATES = ('wiki_yaml', 'wiki_pytext', 'wiki_format', 'wiki_core', 'wiki_cli')
#: the two forms of a pattern text: one v1 spells whole, and one it builds
#: around values it has only at run time
FORMS = ('literal', 'template')

# the folder of v1's package in its repository
_PACKAGE = 'wiki'
# the two tables of the file, and the fields of their rows
_FUNCTION = 'function'
_PATTERN = 'pattern'
_HOME = ('rust', 'probe', 'dropped', 'note')
_TEXT = ('json', 'flags', 'sites')
# the functions of ``re`` that take a pattern, each with the position of its
# flags among the positional arguments
_SINKS = {
    'compile': 1,
    'search': 2,
    'match': 2,
    'fullmatch': 2,
    'findall': 2,
    'finditer': 2,
    'split': 3,
    'sub': 4,
    'subn': 4,
}
# the short names of the flags of ``re``, by the long name a row states
_FLAGS = {
    'A': 'ASCII',
    'I': 'IGNORECASE',
    'L': 'LOCALE',
    'M': 'MULTILINE',
    'S': 'DOTALL',
    'U': 'UNICODE',
    'X': 'VERBOSE',
}
# the letter a conversion of a formatted value is spelled with
_CONVERSIONS = {ord('s'): '!s', ord('r'): '!r', ord('a'): '!a'}
# the statements that define a function or a class, and the ones that open
# a scope of names
_DEFS = (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)
_FUNCTIONS = (ast.FunctionDef, ast.AsyncFunctionDef)


@dataclasses.dataclass(frozen=True)
class Pattern:
    """One pattern text of v1.

    Attributes:
        form: One of :data:`FORMS`. A template is the text of an f-string:
            a value v1 has only at run time stands in braces, as the
            expression that gives it, and a brace of the pattern itself
            is doubled.
        text: The text, as v1's interpreter reads it from the source.
        flags: The flags the text is compiled under, as their long names
            joined by ``|`` in sorted order; empty for none, and the
            expression in braces where v1 has them only at run time.
        sites: Where v1 names the text, sorted: the module-level name it
            is bound to, and every function that spells it or names that
            name.

    """

    form: str
    text: str
    flags: str
    sites: tuple[str, ...]


@dataclasses.dataclass(frozen=True)
class Listing:
    """What a walk of v1's sources lists.

    Attributes:
        functions: The functions and classes the modules of
            :data:`MODULES` define at their top level, by qualified name.
        patterns: The pattern texts of every module, each form of a text
            under each set of flags once.

    """

    functions: tuple[str, ...]
    patterns: tuple[Pattern, ...]


@dataclasses.dataclass(frozen=True)
class Home:
    """Where a row sends a function or a pattern of v1.

    Attributes:
        rust: The Rust paths that hold it, each by the module that
            defines it; more than one for a split, none for a dropped
            row.
        probe: The name the probe answers for it under; empty if the
            probe does not.
        dropped: Why the second engine has no counterpart; empty if it
            has one.
        note: Why the home is not a function or a static of v1's own
            name; empty if it is.

    """

    rust: tuple[str, ...]
    probe: str
    dropped: str
    note: str


@dataclasses.dataclass(frozen=True)
class Map:
    """The format map.

    Attributes:
        functions: The home of each function, by v1's qualified name.
        patterns: Each pattern text the map names, with its home.

    """

    functions: Mapping[str, Home]
    patterns: tuple[tuple[Pattern, Home], ...]


def sources(oracle: Oracle) -> dict[str, str]:
    """Return the source of every module of v1's package, by module name.

    The sources are read from git's objects at the oracle commit, so no
    file of a checkout answers for v1.

    Raises:
        RuntimeError: If git cannot list or read the package at the
            oracle commit.

    """
    listing = _git(
        ['ls-tree', '-r', '-z', '--name-only', oracle.commit, '--', _PACKAGE],
        cwd=oracle.repo,
    )
    result = {}
    for path in listing.decode('utf-8').split('\0'):
        if not path.endswith('.py'):
            continue
        parts = pathlib.PurePosixPath(path).with_suffix('').parts
        if parts[-1] == '__init__':
            parts = parts[:-1]
        text = _git(['show', f'{oracle.commit}:{path}'], cwd=oracle.repo)
        result['.'.join(parts)] = text.decode('utf-8')
    return result


def walk(sources: Mapping[str, str]) -> Listing:
    """List the functions and the pattern texts of v1 from its sources.

    A pattern text is a string that reaches the pattern argument of a
    function of ``re``. The walk follows the argument back through what
    the source states: a name to every value the enclosing function, or
    else the module, binds it to; a call of a function of the same module
    to every value it returns; a conditional to both arms; and the values
    an f-string holds to the same. Each string it meets on the way is one
    text, and an empty one is none. An argument, or a held value, that
    the source does not trace further stays in braces: such a text is a
    template.

    Args:
        sources: The source of each module, by module name, from
            :func:`sources`.

    """
    functions: list[str] = []
    found: dict[tuple[str, str, str], set[str]] = {}
    for module in sorted(sources):
        tree = ast.parse(sources[module])
        if module in MODULES:
            functions.extend(
                f'{module}.{node.name}' for node in tree.body if isinstance(node, _DEFS)
            )
        _Walk(module, tree, found).run()
    patterns = tuple(
        Pattern(form=form, text=text, flags=flags, sites=tuple(sorted(sites)))
        for (form, text, flags), sites in sorted(found.items())
    )
    return Listing(functions=tuple(sorted(functions)), patterns=patterns)


def load(path: Optional[pathlib.Path] = None) -> Map:
    """Return the format map of the TOML file at ``path``.

    Raises:
        ValueError: If the file holds another key than the two tables, if
            a row is no table or holds an unknown field or one of the
            wrong shape, if a row names both a home and a reason to drop
            it or neither, if a Rust path does not open with a crate, if
            a dropped row names a probe, if a public function or a
            pattern with a home names none, if a function whose home has
            another name, more than one path or a path another function
            shares gives no note, if a pattern row states no text or two
            or names no site, if two rows state one text under the same
            flags, or if one probe name stands for two homes.

    """
    path = path or PATH
    data = tomllib.loads(path.read_text(encoding='utf-8'))
    unknown = sorted(set(data) - {_FUNCTION, _PATTERN})
    if unknown:
        raise ValueError(f'{path.name} has the unknown key {unknown[0]!r}.')
    # read the function rows
    rows = data.get(_FUNCTION, {})
    if not isinstance(rows, dict):
        raise ValueError(f'{path.name}: {_FUNCTION} must be a table.')
    functions: dict[str, Home] = {}
    for name, row in rows.items():
        where = f'{path.name}, {_FUNCTION} {name}'
        home = _home(row, where, fields=_HOME)
        bare = name.rpartition('.')[2]
        if (not bare.startswith('_')) and (not home.dropped) and not home.probe:
            raise ValueError(f'{where}: a public function with a home names a probe.')
        functions[name] = home
    # a home under another name than v1's, a split and a merge each state why
    shared = [path for home in functions.values() for path in home.rust]
    for name, home in functions.items():
        own = name.rpartition('.')[2].lstrip('_')
        renamed = any(path.rpartition('::')[2] != own for path in home.rust)
        merged = any(shared.count(path) > 1 for path in home.rust)
        if (renamed or merged or (len(home.rust) > 1)) and not home.note:
            raise ValueError(
                f'{path.name}, {_FUNCTION} {name}: a home that is not one function'
                f' named {own!r}, or that another row shares, gives a note.'
            )
    # read the pattern rows
    rows = data.get(_PATTERN, [])
    if not isinstance(rows, list):
        raise ValueError(f'{path.name}: {_PATTERN} must be a list of tables.')
    patterns: list[tuple[Pattern, Home]] = []
    stated: set[tuple[str, str, str]] = set()
    probes: dict[str, tuple[str, ...]] = {}
    for number, row in enumerate(rows, start=1):
        where = f'{path.name}, {_PATTERN} {number}'
        home = _home(row, where, fields=(*_HOME, *FORMS, *_TEXT))
        pattern = _pattern(row, where)
        if (not home.dropped) and not home.probe:
            raise ValueError(f'{where}: a pattern with a home names a probe.')
        key = (pattern.form, pattern.text, pattern.flags)
        if key in stated:
            raise ValueError(f'{where}: another row states the same text and flags.')
        stated.add(key)
        if home.probe and (probes.setdefault(home.probe, home.rust) != home.rust):
            raise ValueError(
                f'{where}: the probe name {home.probe!r} stands for another home.'
            )
        patterns.append((pattern, home))
    return Map(functions=functions, patterns=tuple(patterns))


def check(listing: Listing, named: Map) -> list[str]:
    """Hold the format map to a listing of v1 and return what differs.

    Every function of the listing has a row and every row a function.
    Every pattern text has a row that states its form, its text and its
    flags, and every such row a text; the sites of the row are the sites
    of the text.

    Args:
        listing: What v1's sources hold, from :func:`walk`.
        named: The map, from :func:`load`.

    Returns:
        One line for each difference, each saying what the map must
        state; empty when the map covers v1.

    """
    findings = []
    for name in listing.functions:
        if name not in named.functions:
            findings.append(f'{_FUNCTION} {name}: v1 has it, and the map has no row')
    for name in named.functions:
        if name not in listing.functions:
            findings.append(f'{_FUNCTION} {name}: the map has a row, and v1 has none')
    listed = {(item.form, item.text, item.flags): item for item in listing.patterns}
    rows = {(item.form, item.text, item.flags): item for item, _ in named.patterns}
    for key, item in listed.items():
        row = rows.get(key)
        if row is None:
            detail = f'v1 has it at {list(item.sites)}, and the map has no row'
            findings.append(f'{_PATTERN} {_spell(item)}: {detail}')
        elif row.sites != item.sites:
            detail = f'its sites in v1 are {list(item.sites)}'
            findings.append(f'{_PATTERN} {_spell(item)}: {detail}')
    for key, row in rows.items():
        if key not in listed:
            detail = 'the map has a row, and v1 has no such text'
            findings.append(f'{_PATTERN} {_spell(row)}: {detail}')
    return findings


# ------ helper classes


@dataclasses.dataclass
class _Scope:
    """One scope of names in a module: the module itself, a class or a function.

    Attributes:
        name: The qualified name below the module; empty for the module.
        node: The module, the class or the function.
        outer: The scope around it, if any.
        bound: Every value the scope binds each of its names to.
        taken: The names the scope takes as parameters.

    """

    name: str
    node: ast.AST
    outer: Optional[_Scope]
    bound: dict[str, list[ast.expr]]
    taken: set[str]


class _Walk:
    """The walk of one module for its pattern texts."""

    def __init__(
        self: _Walk,
        module: str,
        tree: ast.Module,
        found: dict[tuple[str, str, str], set[str]],
    ) -> None:
        """Initialize the walk of ``module``, which adds its texts to ``found``."""
        self.module = module
        self.tree = tree
        self.found = found
        # the names the module knows ``re`` by, and its sinks imported by name
        self.modules: set[str] = set()
        self.sinks: dict[str, str] = {}
        # the scopes of the module, the functions it defines at its top
        # level, and the texts each module-level name is bound to
        self.scopes: list[_Scope] = []
        self.functions: dict[str, _Scope] = {}
        self.named: dict[str, set[tuple[str, str, str]]] = {}

    def run(self: _Walk) -> None:
        """Walk the module."""
        for node in ast.walk(self.tree):
            if isinstance(node, ast.Import):
                for alias in node.names:
                    if alias.name == 're':
                        self.modules.add(alias.asname or alias.name)
            elif isinstance(node, ast.ImportFrom):
                if (node.module == 're') and (node.level == 0):
                    for alias in node.names:
                        if alias.name in _SINKS:
                            self.sinks[alias.asname or alias.name] = alias.name
        if not (self.modules or self.sinks):
            return
        self._open(self.tree, name='', outer=None)
        # record the texts each sink is handed
        for scope in self.scopes:
            for node in _own(scope.node):
                if isinstance(node, ast.Call):
                    self._sink(node, scope)
        # add the functions that name a module-level name a text is bound to
        for scope in self.scopes:
            if not scope.name:
                continue
            for node in _own(scope.node):
                if not isinstance(node, ast.Name):
                    continue
                if self._binder(node.id, scope) is self.scopes[0]:
                    for key in self.named.get(node.id, ()):
                        self.found[key].add(f'{self.module}.{scope.name}')

    def _open(
        self: _Walk, node: ast.AST, *, name: str, outer: Optional[_Scope]
    ) -> None:
        """Open the scope of ``node`` and of every definition inside it."""
        scope = _Scope(name=name, node=node, outer=outer, bound={}, taken=set())
        self.scopes.append(scope)
        if isinstance(node, _FUNCTIONS):
            arguments = node.args
            every = [*arguments.posonlyargs, *arguments.args, *arguments.kwonlyargs]
            every += [item for item in (arguments.vararg, arguments.kwarg) if item]
            scope.taken = {item.arg for item in every}
            if outer is self.scopes[0]:
                self.functions[node.name] = scope
        for inner in _own(node):
            # collect what the scope binds its names to
            if isinstance(inner, ast.Assign):
                for target in inner.targets:
                    if isinstance(target, ast.Name):
                        scope.bound.setdefault(target.id, []).append(inner.value)
            elif isinstance(inner, (ast.AnnAssign, ast.NamedExpr)):
                if isinstance(inner.target, ast.Name) and (inner.value is not None):
                    scope.bound.setdefault(inner.target.id, []).append(inner.value)
            elif isinstance(inner, _DEFS):
                below = f'{name}.{inner.name}' if name else inner.name
                self._open(inner, name=below, outer=scope)

    def _sink(self: _Walk, call: ast.Call, scope: _Scope) -> None:
        """Record the texts of ``call`` if it hands a pattern to ``re``."""
        if isinstance(call.func, ast.Name):
            sink = self.sinks.get(call.func.id)
        else:
            sink = _member(call.func, self.modules)
        if sink not in _SINKS:
            return
        keywords = {keyword.arg: keyword.value for keyword in call.keywords}
        pattern = call.args[0] if call.args else keywords.get('pattern')
        if pattern is None:
            return
        position = _SINKS[sink]
        if len(call.args) > position:
            flags = _flags(call.args[position], self.modules)
        elif 'flags' in keywords:
            flags = _flags(keywords['flags'], self.modules)
        else:
            flags = ''
        site = self._site(call, scope)
        self._expand(pattern, scope, flags=flags, site=site, seen=set())

    def _site(self: _Walk, call: ast.Call, scope: _Scope) -> tuple[str, str]:
        """Return where ``call`` stands, and the module-level name bound to it, if any."""
        if scope.name:
            return f'{self.module}.{scope.name}', ''
        for name, values in scope.bound.items():
            if any(value is call for value in values):
                return f'{self.module}.{name}', name
        return self.module, ''

    def _expand(
        self: _Walk,
        node: ast.expr,
        scope: _Scope,
        *,
        flags: str,
        site: tuple[str, str],
        seen: set[int],
        held: bool = False,
    ) -> None:
        """Record the texts ``node`` gives a pattern.

        Args:
            node: The expression.
            scope: The scope it stands in.
            flags: The flags it is compiled under.
            site: Where it stands, and the module-level name bound to it.
            seen: The expressions traced so far for this pattern, which a
                name bound to itself would trace forever.
            held: Whether an f-string holds it. A held expression the
                source does not trace is already in the template that
                holds it, and is no text by itself.

        """
        if isinstance(node, ast.Constant) and isinstance(node.value, str):
            self._record('literal', node.value, flags, site)
        elif isinstance(node, ast.JoinedStr):
            self._record('template', _template(node), flags, site)
            for value in node.values:
                if isinstance(value, ast.FormattedValue):
                    self._expand(
                        value.value, scope, flags='', site=site, seen=seen, held=True
                    )
        elif isinstance(node, ast.IfExp):
            for arm in (node.body, node.orelse):
                self._expand(arm, scope, flags=flags, site=site, seen=seen, held=held)
        elif id(node) not in seen:
            seen.add(id(node))
            traced = self._trace(node, scope)
            if traced is None:
                if not held:
                    self._record('template', f'{{{ast.unparse(node)}}}', flags, site)
                return
            for value, origin, where in traced:
                self._expand(
                    value, origin, flags=flags, site=where, seen=seen, held=held
                )

    def _trace(
        self: _Walk,
        node: ast.expr,
        scope: _Scope,
    ) -> Optional[list[tuple[ast.expr, _Scope, tuple[str, str]]]]:
        """Return the values the source gives ``node``, each with its scope and site.

        ``None`` for an expression that is neither a name some scope binds
        to a value nor a call of a function of the module.
        """
        if isinstance(node, ast.Name):
            binder = self._binder(node.id, scope)
            if binder is None:
                return None
            if binder.name:
                where = (f'{self.module}.{binder.name}', '')
            else:
                where = (f'{self.module}.{node.id}', node.id)
            return [(value, binder, where) for value in binder.bound[node.id]]
        if isinstance(node, ast.Call) and isinstance(node.func, ast.Name):
            called = self.functions.get(node.func.id)
            if (called is None) or (self._binder(node.func.id, scope) is not None):
                return None
            where = (f'{self.module}.{called.name}', '')
            return [
                (inner.value, called, where)
                for inner in _own(called.node)
                if isinstance(inner, ast.Return) and (inner.value is not None)
            ]
        return None

    def _binder(self: _Walk, name: str, scope: Optional[_Scope]) -> Optional[_Scope]:
        """Return the nearest scope that binds ``name`` to a value, if one does.

        A parameter of that name ends the search: its value is the
        caller's. A class is no scope for the functions inside it.
        """
        inside = False
        while scope is not None:
            hidden = inside and isinstance(scope.node, ast.ClassDef)
            if not hidden:
                if name in scope.taken:
                    return None
                if name in scope.bound:
                    return scope
            inside = True
            scope = scope.outer
        return None

    def _record(
        self: _Walk,
        form: str,
        text: str,
        flags: str,
        site: tuple[str, str],
    ) -> None:
        """Record one text at ``site``."""
        if not text:
            return
        where, name = site
        key = (form, text, flags)
        self.found.setdefault(key, set()).add(where)
        if name:
            self.named.setdefault(name, set()).add(key)


# ------ helper functions


def _own(node: ast.AST) -> Iterator[ast.AST]:
    """Yield the nodes below ``node`` that no definition inside it holds.

    A definition inside it is yielded, and what it holds is not.
    """
    pending = list(ast.iter_child_nodes(node))
    while pending:
        inner = pending.pop()
        yield inner
        if not isinstance(inner, _DEFS):
            pending.extend(ast.iter_child_nodes(inner))


def _flags(node: ast.expr, modules: set[str]) -> str:
    """Return the flags ``node`` states, as a row of the map spells them."""
    if isinstance(node, ast.Constant) and (node.value == 0):
        return ''
    names = []
    pending = [node]
    while pending:
        inner = pending.pop()
        if isinstance(inner, ast.BinOp) and isinstance(inner.op, ast.BitOr):
            pending.extend((inner.left, inner.right))
            continue
        name = _member(inner, modules)
        if (name is None) or not name.isupper():
            return f'{{{ast.unparse(node)}}}'
        names.append(_FLAGS.get(name, name))
    return '|'.join(sorted(set(names)))


def _member(node: ast.expr, modules: set[str]) -> Optional[str]:
    """Return the name ``node`` reads from one of ``modules``, if it reads one."""
    if isinstance(node, ast.Attribute) and isinstance(node.value, ast.Name):
        if node.value.id in modules:
            return node.attr
    return None


def _template(node: ast.JoinedStr) -> str:
    """Return the text of the f-string ``node``, each held value in braces."""
    parts = []
    for value in node.values:
        if isinstance(value, ast.Constant):
            parts.append(f'{value.value}'.replace('{', '{{').replace('}', '}}'))
        elif isinstance(value, ast.FormattedValue):
            conversion = _CONVERSIONS.get(value.conversion, '')
            layout = ''
            if isinstance(value.format_spec, ast.JoinedStr):
                layout = f':{_template(value.format_spec)}'
            parts.append(f'{{{ast.unparse(value.value)}{conversion}{layout}}}')
    return ''.join(parts)


def _home(row: Any, where: str, *, fields: Sequence[str]) -> Home:
    """Return the home the row ``row`` states.

    Raises:
        ValueError: If the row breaks a rule of a home that :func:`load`
            names.

    """
    if not isinstance(row, dict):
        raise ValueError(f'{where}: must be a table, got {row!r}.')
    unknown = sorted(set(row) - set(fields))
    if unknown:
        raise ValueError(f'{where}: has the unknown field {unknown[0]!r}.')
    rust = _paths(row.get('rust', []), where)
    texts = {}
    for field in ('probe', 'dropped', 'note'):
        value = row.get(field, '')
        if (not isinstance(value, str)) or ((field in row) and not value):
            raise ValueError(f'{where}: {field} must be a text, got {value!r}.')
        texts[field] = value
    if bool(rust) == bool(texts['dropped']):
        raise ValueError(f'{where}: names a home, or a reason it is dropped for.')
    if texts['dropped'] and texts['probe']:
        raise ValueError(f'{where}: a dropped row names no probe.')
    return Home(rust=rust, **texts)


def _paths(value: Union[str, list[Any]], where: str) -> tuple[str, ...]:
    """Return the Rust paths the field ``rust`` states.

    Raises:
        ValueError: If the field is neither a path nor a list of paths,
            or if a path does not open with a crate.

    """
    paths = [value] if isinstance(value, str) else value
    if (not isinstance(paths, list)) or not all(
        isinstance(path, str) for path in paths
    ):
        raise ValueError(f'{where}: rust must be a path or a list of paths.')
    for path in paths:
        parts = path.split('::')
        if (parts[0] not in CRATES) or not all(part.isidentifier() for part in parts):
            raise ValueError(
                f'{where}: a Rust path opens with one of {list(CRATES)}, got {path!r}.'
            )
    return tuple(paths)


def _pattern(row: dict[str, Any], where: str) -> Pattern:
    """Return the pattern text the row ``row`` states.

    Raises:
        ValueError: If the row breaks a rule of a text that :func:`load`
            names.

    """
    stated = [form for form in FORMS if form in row]
    if len(stated) != 1:
        raise ValueError(f'{where}: states one of {list(FORMS)}.')
    form = stated[0]
    text = row[form]
    encoded = row.get('json', False)
    if (not isinstance(text, str)) or not isinstance(encoded, bool):
        raise ValueError(f'{where}: {form} must be a text, and json a boolean.')
    if encoded:
        try:
            text = json.loads(text)
        except ValueError:
            text = None
    if (not isinstance(text, str)) or not text:
        raise ValueError(f'{where}: {form} states no text.')
    flags = row.get('flags', '')
    sites = row.get('sites')
    if not isinstance(flags, str):
        raise ValueError(f'{where}: flags must be a text, got {flags!r}.')
    if (
        (not isinstance(sites, list))
        or (not sites)
        or not all(isinstance(site, str) and site for site in sites)
    ):
        raise ValueError(f'{where}: sites must be a list of names, got {sites!r}.')
    return Pattern(form=form, text=text, flags=flags, sites=tuple(sorted(sites)))


def _spell(pattern: Pattern) -> str:
    """Return the form, the text and the flags of ``pattern`` as a row states them.

    A text that TOML holds between single quotes is spelled so, since no
    character of it is escaped there. Any other is spelled as JSON, which
    a row marks with ``json = true``.
    """
    text = pattern.text
    marked = ''
    if not (text.isascii() and text.isprintable() and _quoted(text)):
        text = json.dumps(text)
        marked = ', json = true'
    stated = f'{pattern.form} = {_quoted(text) or json.dumps(text)}{marked}'
    if pattern.flags:
        stated += f', flags = "{pattern.flags}"'
    return stated


def _quoted(text: str) -> str:
    """Return ``text`` between the single quotes of TOML, or nothing if they cannot hold it."""
    if "'" not in text:
        return f"'{text}'"
    if ("'''" not in text) and not text.endswith("'"):
        return f"'''{text}'''"
    return ''


def _git(cmd: Sequence[str], *, cwd: pathlib.Path) -> bytes:
    """Run a git command and return its stdout.

    Raises:
        RuntimeError: If git fails.

    """
    result = subprocess.run(['git', '-C', f'{cwd}', *cmd], capture_output=True)
    if result.returncode != 0:
        error = result.stderr.decode('utf-8', 'replace').strip()
        raise RuntimeError(f'git failed (exit {result.returncode}): {error!r}')
    return result.stdout
