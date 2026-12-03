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
import re
import subprocess
import tomllib
from collections.abc import Iterator, Mapping, Sequence
from typing import Any, Optional, Union

from .oracle import Oracle

__all__ = []

#: the committed file that holds the format map
PATH = pathlib.Path(__file__).parent / 'format_map.toml'
#: the modules of v1 whose functions the map lists: the two the format crate
#: ports, and the judge of a zone file and the helpers of ``wiki.util`` that the
#: other crates port
MODULES = (
    'wiki.core.format',
    'wiki.core._tzif',
    'wiki.util.markdown',
    'wiki.util.str',
    'wiki.util.json',
    'wiki.util.re',
    'wiki.util.glob',
)
#: the crates a Rust path may open with, as Rust spells them
CRATES = ('wiki_yaml', 'wiki_pytext', 'wiki_format', 'wiki_core', 'wiki_cli')
#: the two forms of a pattern text: one v1 spells whole, and one it builds
#: around values it has only at run time
FORMS = ('literal', 'template')
#: the operations of ``re`` the probe of a second engine may answer a pattern
#: by, in the order the reference side answers them
OPERATIONS = ('search', 'match', 'fullmatch', 'finditer')

# the folder of v1's package in its repository
_PACKAGE = 'wiki'
# the two tables of the file, and the fields of their rows
_FUNCTION = 'function'
_PATTERN = 'pattern'
_HOME = ('rust', 'probe', 'dropped', 'note')
_TEXT = ('json', 'flags', 'sites', 'library', 'piece')
_OPERATIONS = 'operations'
_REWRITE = 'rewrite'
# a template that is one value a caller gives and nothing else
_PLACEHOLDER = re.compile(r'\{[^{}]+\}')
# the functions of ``re`` that take a pattern, each with the position of its
# flags among the positional arguments, and the one that returns the pattern
# compiled
_COMPILE = 'compile'
_SINKS = {
    _COMPILE: 1,
    'search': 2,
    'match': 2,
    'fullmatch': 2,
    'findall': 2,
    'finditer': 2,
    'split': 3,
    'sub': 4,
    'subn': 4,
}
# the operation of :data:`OPERATIONS` each sink, or each method of a compiled
# pattern, stands for: one that steps through every match stands for finditer
_OPERATION = {
    'search': 'search',
    'match': 'match',
    'fullmatch': 'fullmatch',
    'finditer': 'finditer',
    'findall': 'finditer',
    'split': 'finditer',
    'sub': 'finditer',
    'subn': 'finditer',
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
# the nodes that bind the names of a target without stating their values,
# and the ones that capture a name: an ``except`` and the patterns of a
# ``match``
_TARGETED = (ast.AugAssign, ast.For, ast.AsyncFor, ast.comprehension)
_CAPTURES = (ast.ExceptHandler, ast.MatchAs, ast.MatchStar, ast.MatchMapping)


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
            is bound to, and every function that spells it, names that
            name or hands it to a wrapper. Empty for a text of the
            loader.
        piece: Whether v1 hands the text to ``re`` only inside other
            texts, as a value an f-string holds.
        library: Where the loader v1 reads a block with holds the text,
            for a pattern of the loader's own; empty for a text of v1.

    """

    form: str
    text: str
    flags: str
    sites: tuple[str, ...]
    piece: bool = False
    library: str = ''


@dataclasses.dataclass(frozen=True)
class Listing:
    """What a walk of v1's sources lists.

    Attributes:
        functions: The functions and classes the modules of
            :data:`MODULES` define outside every function and class, by
            qualified name.
        patterns: The pattern texts of every module, each form of a text
            under each set of flags once.
        operations: The operations of :data:`OPERATIONS` v1 calls on each
            text it hands to ``re`` whole, by its form, its text and its
            flags, in the order of :data:`OPERATIONS`.

    """

    functions: tuple[str, ...]
    patterns: tuple[Pattern, ...]
    operations: Mapping[tuple[str, str, str], tuple[str, ...]]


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
        operations: The operations of :data:`OPERATIONS` v1 calls on a
            pattern, which the probe answers it by; empty for a function,
            for a pattern the probe does not answer for and for one a
            caller gives whole, which the probe answers as a function.
        rewrite: A piece of v1's text and the piece the engine's text
            holds in its place, which matches what v1's piece matches;
            empty where the engine's text is v1's.

    """

    rust: tuple[str, ...]
    probe: str
    dropped: str
    note: str
    operations: tuple[str, ...] = ()
    rewrite: tuple[str, ...] = ()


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
    template. So does a name the source binds in a form the walk does not
    read, beside the values it does read.

    A parameter of a top-level function that reaches a pattern argument
    makes the function a wrapper, and the walk follows the parameter on
    to what each call of the function states for it, in any module. A
    call is one the caller's module resolves by name: a function of the
    module, a name it imports, or a dotted path that opens with one.

    The operations of a text are those of the sinks it reaches. A text
    that is compiled takes the methods called on the compiled pattern:
    on the call itself, or on the name its scope binds the call to. A
    wrapper that returns the compiled pattern hands the same on to each
    call of it.

    Args:
        sources: The source of each module, by module name, from
            :func:`sources`.

    """
    functions: set[str] = set()
    found = _Found(sites={}, whole=set(), operations={}, wrappers={})
    walks = []
    for module in sorted(sources):
        tree = ast.parse(sources[module])
        if module in MODULES:
            functions.update(
                f'{module}.{node.name}'
                for node in _own(tree)
                if isinstance(node, _DEFS)
            )
        # a module that holds others is the package its relative imports start from
        package = module.rpartition('.')[0]
        if any(other.startswith(f'{module}.') for other in sources):
            package = module
        walks.append(_Walk(module, tree, found, package=package))
    # a wrapper changes what its calls give, in modules walked before it was
    # found too, so the modules are walked again until a round finds no other
    while True:
        known = sum(len(wrappers) for wrappers in found.wrappers.values())
        found.sites.clear()
        found.whole.clear()
        found.operations.clear()
        for item in walks:
            item.run()
        if sum(len(wrappers) for wrappers in found.wrappers.values()) == known:
            break
    patterns = tuple(
        Pattern(
            form=key[0],
            text=key[1],
            flags=key[2],
            sites=tuple(sorted(sites)),
            piece=key not in found.whole,
        )
        for key, sites in sorted(found.sites.items())
    )
    operations = {
        key: tuple(item for item in OPERATIONS if item in found.operations.get(key, ()))
        for key in sorted(found.whole)
    }
    return Listing(
        functions=tuple(sorted(functions)),
        patterns=patterns,
        operations=operations,
    )


def load(path: Optional[pathlib.Path] = None) -> Map:
    """Return the format map of the TOML file at ``path``.

    Raises:
        ValueError: If the file holds another key than the two tables, if
            a row is no table or holds an unknown field or one of the
            wrong shape, if a row names both a home and a reason to drop
            it or neither, if a Rust path does not open with a crate, if
            a dropped row or a piece names a probe, if a public function
            or a pattern that has a home and is no piece names none, if a
            function whose home has
            another name, more than one path or a path another function
            shares gives no note, if a pattern row states no text or two
            or names no site, if a row with a probe states no operations
            but one of a pattern a caller gives whole, if a row with no
            probe or of such a pattern states operations, or others than
            one or more of :data:`OPERATIONS`, each once, if
            a row states a rewrite and no probe, or one that is not two
            texts that differ, the first of them not empty, if
            two rows state one text under the same flags, if one probe
            name stands for two homes, or for two rows but those of a
            pattern a caller gives whole, or if a row names both sites and a
            place of the loader, or a template, a piece or a dropped home
            with the loader's place.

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
    # whether every row of a probe name so far is a pattern a user writes whole
    shares: dict[str, bool] = {}
    for number, row in enumerate(rows, start=1):
        where = f'{path.name}, {_PATTERN} {number}'
        home = _home(row, where, fields=(*_HOME, *FORMS, *_TEXT, _OPERATIONS, _REWRITE))
        pattern = _pattern(row, where)
        if pattern.piece and home.probe:
            raise ValueError(f'{where}: a piece names no probe.')
        if pattern.library and (
            (pattern.form != 'literal') or pattern.piece or bool(home.dropped)
        ):
            raise ValueError(
                f'{where}: a text of the loader is a literal with a home, and no piece.'
            )
        if (not home.dropped) and (not pattern.piece) and not home.probe:
            raise ValueError(f'{where}: a pattern with a home names a probe.')
        home = dataclasses.replace(
            home,
            operations=_operations(row, home, pattern, where),
            rewrite=_rewrite(row, home, where),
        )
        key = (pattern.form, pattern.text, pattern.flags)
        if key in stated:
            raise ValueError(f'{where}: another row states the same text and flags.')
        stated.add(key)
        if home.probe and (probes.setdefault(home.probe, home.rust) != home.rust):
            raise ValueError(
                f'{where}: the probe name {home.probe!r} stands for another home.'
            )
        # a name the probe puts one text to stands for one row; only the rows
        # of a pattern a user writes whole, which the probe answers as a
        # function, share one
        if home.probe:
            whole = _whole(pattern)
            if (home.probe in shares) and not (whole and shares[home.probe]):
                raise ValueError(
                    f'{where}: the probe name {home.probe!r} stands for another row.'
                )
            shares[home.probe] = whole
        patterns.append((pattern, home))
    return Map(functions=functions, patterns=tuple(patterns))


def check(listing: Listing, named: Map) -> list[str]:
    """Hold the format map to a listing of v1 and return what differs.

    Every function of the listing has a row and every row a function.
    Every pattern text has a row that states its form, its text and its
    flags, and every such row a text; the sites of the row are the sites
    of the text, and the row marks a piece when the text is one. A row
    for a text of the loader is held to the installed loader by the run of
    the probe, not here. A row that states operations states those v1
    calls on the text.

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
    rows = {
        (item.form, item.text, item.flags): (item, home)
        for item, home in named.patterns
        if not item.library
    }
    for key, item in listed.items():
        if key not in rows:
            detail = f'v1 has it at {list(item.sites)}, and the map has no row'
            findings.append(f'{_PATTERN} {_spell(item)}: {detail}')
            continue
        row, home = rows[key]
        if row.sites != item.sites:
            detail = f'its sites in v1 are {list(item.sites)}'
            findings.append(f'{_PATTERN} {_spell(item)}: {detail}')
        if row.piece != item.piece:
            detail = 'v1 hands it to re whole, and the row marks a piece'
            if item.piece:
                detail = 'v1 hands it to re only inside other texts, and the row marks no piece'
            findings.append(f'{_PATTERN} {_spell(item)}: {detail}')
        called = listing.operations.get(key, ())
        if home.operations and (home.operations != called):
            detail = f'the operations v1 calls on it are {list(called)}'
            findings.append(f'{_PATTERN} {_spell(item)}: {detail}')
    for key, (row, _) in rows.items():
        if key not in listed:
            detail = 'the map has a row, and v1 has no such text'
            findings.append(f'{_PATTERN} {_spell(row)}: {detail}')
    return findings


# ------ helper classes


@dataclasses.dataclass(frozen=True)
class _Parameter:
    """One parameter of a function, as a call of the function states it.

    Attributes:
        name: The name of the parameter.
        position: Its place among the positional arguments; ``None`` for a
            parameter a call states by name alone.

    """

    name: str
    position: Optional[int]


@dataclasses.dataclass(frozen=True)
class _Wrapper:
    """One way a top-level function hands a parameter on as a pattern.

    Attributes:
        pattern: The parameter that reaches a sink, or another wrapper.
        flags: The flags it is compiled under, as a row spells them, or
            the parameter that gives them.
        unstated: The flags of a call that states none for that
            parameter.
        compiles: Whether the function returns the compiled pattern.
        held: Whether an f-string holds the parameter where it reaches
            the sink.
        operations: The operations the function calls on the parameter.

    """

    pattern: _Parameter
    flags: Union[str, _Parameter]
    unstated: str
    compiles: bool
    held: bool
    operations: frozenset[str]


@dataclasses.dataclass
class _Found:
    """What the walks of the modules of one package find between them.

    Attributes:
        sites: The sites of each text, by its form, its text and its
            flags.
        whole: The texts that reach a sink by themselves.
        operations: The operations called on each text that reaches a
            sink by itself.
        wrappers: The wrappers of each top-level function that has one,
            by its module and its name.

    """

    sites: dict[tuple[str, str, str], set[str]]
    whole: set[tuple[str, str, str]]
    operations: dict[tuple[str, str, str], set[str]]
    wrappers: dict[tuple[str, str], list[_Wrapper]]


@dataclasses.dataclass
class _Scope:
    """One scope of names in a module: the module itself, a class or a function.

    Attributes:
        name: The qualified name below the module; empty for the module.
        node: The module, the class or the function.
        outer: The scope around it, if any.
        bound: Every value the scope binds each of its names to, by an
            assignment to the name alone or as the default of a
            parameter.
        taken: The names the scope takes as parameters.
        opaque: The names the scope binds in a form whose value the walk
            does not read: an assignment that adds to the name or
            unpacks into it, a loop, a ``with``, an ``except``, a
            ``match``, a definition, or a ``global`` or ``nonlocal``
            statement.
        imported: The dotted path of each name the scope imports.

    """

    name: str
    node: ast.AST
    outer: Optional[_Scope]
    bound: dict[str, list[ast.expr]] = dataclasses.field(default_factory=dict)
    taken: set[str] = dataclasses.field(default_factory=set)
    opaque: set[str] = dataclasses.field(default_factory=set)
    imported: dict[str, str] = dataclasses.field(default_factory=dict)

    def knows(self: _Scope, name: str) -> bool:
        """Return whether the scope binds ``name`` in any form."""
        return (
            (name in self.bound)
            or (name in self.taken)
            or (name in self.opaque)
            or (name in self.imported)
        )

    def states(self: _Scope, name: str) -> bool:
        """Return whether ``bound`` holds every value the scope gives ``name``."""
        return not (
            (name in self.taken) or (name in self.opaque) or (name in self.imported)
        )


@dataclasses.dataclass(frozen=True)
class _Use:
    """How a call uses the pattern it is handed.

    Attributes:
        flags: The flags the pattern is compiled under, as a row spells
            them.
        given: The top-level function whose parameter gives the flags,
            and that parameter, if one does.
        returned: The scope that returns the compiled pattern, if the
            call compiles the pattern and its scope returns the result.
        held: Whether an f-string holds the expression. A held
            expression the source does not trace is already in the
            template that holds it, and is no text by itself.
        operations: The operations called on the pattern.

    """

    flags: str
    given: Optional[tuple[_Scope, _Parameter]] = None
    returned: Optional[_Scope] = None
    held: bool = False
    operations: frozenset[str] = frozenset()


class _Walk:
    """The walk of one module for its pattern texts."""

    def __init__(
        self: _Walk,
        module: str,
        tree: ast.Module,
        found: _Found,
        *,
        package: str,
    ) -> None:
        """Initialize the walk of ``module``, which adds its texts to ``found``.

        Args:
            module: The name of the module.
            tree: Its source, parsed.
            found: What the walks of the package find between them.
            package: The package a relative import of the module starts
                from.

        """
        self.module = module
        self.tree = tree
        self.found = found
        self.package = package
        # the names the module knows ``re`` by, and its sinks imported by name
        self.modules: set[str] = set()
        self.sinks: dict[str, str] = {}
        for node in ast.walk(tree):
            if isinstance(node, ast.Import):
                for alias in node.names:
                    if alias.name == 're':
                        self.modules.add(alias.asname or alias.name)
            elif isinstance(node, ast.ImportFrom):
                if (node.module == 're') and (node.level == 0):
                    for alias in node.names:
                        if alias.name in _SINKS:
                            self.sinks[alias.asname or alias.name] = alias.name
        # the scopes of the module, the functions it defines outside every
        # other definition, and the texts each module-level name is bound to
        self.scopes: list[_Scope] = []
        self.functions: dict[str, list[_Scope]] = {}
        self.named: dict[str, set[tuple[str, str, str]]] = {}
        self._open(tree, name='', outer=None)
        # the methods of a compiled pattern called on each name, by the scope
        # that binds it, and on each call
        self.applied: dict[tuple[int, str], set[str]] = {}
        self.chained: dict[int, set[str]] = {}
        for scope in self.scopes:
            for node in _own(scope.node):
                if not isinstance(node, ast.Call):
                    continue
                func = node.func
                if (not isinstance(func, ast.Attribute)) or (
                    func.attr not in _OPERATION
                ):
                    continue
                operation = _OPERATION[func.attr]
                if isinstance(func.value, ast.Call):
                    self.chained.setdefault(id(func.value), set()).add(operation)
                elif isinstance(func.value, ast.Name):
                    knower = self._knower(func.value.id, scope)
                    if knower is not None:
                        key = (id(knower), func.value.id)
                        self.applied.setdefault(key, set()).add(operation)

    def run(self: _Walk) -> None:
        """Walk the module once, with the wrappers found so far."""
        self.named = {}
        # record the texts each sink and each wrapper is handed
        for scope in self.scopes:
            for node in _own(scope.node):
                if isinstance(node, ast.Call):
                    self._call(node, scope)
        # add the functions that name a module-level name a text is bound to
        for scope in self.scopes:
            if not scope.name:
                continue
            for node in _own(scope.node):
                if not isinstance(node, ast.Name):
                    continue
                if self._knower(node.id, scope) is self.scopes[0]:
                    for key in self.named.get(node.id, ()):
                        self.found.sites[key].add(f'{self.module}.{scope.name}')

    def _open(
        self: _Walk, node: ast.AST, *, name: str, outer: Optional[_Scope]
    ) -> None:
        """Open the scope of ``node`` and of every definition inside it."""
        scope = _Scope(name=name, node=node, outer=outer)
        self.scopes.append(scope)
        if isinstance(node, _FUNCTIONS):
            arguments = node.args
            every = [*arguments.posonlyargs, *arguments.args, *arguments.kwonlyargs]
            every += [item for item in (arguments.vararg, arguments.kwarg) if item]
            scope.taken = {item.arg for item in every}
            for taken, default in _defaults(node):
                scope.bound.setdefault(taken, []).append(default)
            if outer is self.scopes[0]:
                self.functions.setdefault(node.name, []).append(scope)
        for inner in _own(node):
            # collect what the scope binds its names to
            if isinstance(inner, ast.Assign):
                for target in inner.targets:
                    if isinstance(target, ast.Name):
                        scope.bound.setdefault(target.id, []).append(inner.value)
                    else:
                        scope.opaque.update(_names(target))
            elif isinstance(inner, (ast.AnnAssign, ast.NamedExpr)):
                if isinstance(inner.target, ast.Name) and (inner.value is not None):
                    scope.bound.setdefault(inner.target.id, []).append(inner.value)
            # mark the names it binds in a form whose value the walk does not read
            elif isinstance(inner, _TARGETED):
                scope.opaque.update(_names(inner.target))
            elif isinstance(inner, ast.withitem):
                if inner.optional_vars is not None:
                    scope.opaque.update(_names(inner.optional_vars))
            elif isinstance(inner, _CAPTURES):
                captured = (
                    inner.rest if isinstance(inner, ast.MatchMapping) else inner.name
                )
                if captured:
                    scope.opaque.add(captured)
            elif isinstance(inner, ast.Global):
                scope.opaque.update(inner.names)
                self.scopes[0].opaque.update(inner.names)
            elif isinstance(inner, ast.Nonlocal):
                around: Optional[_Scope] = scope
                while (around is not None) and (around is not self.scopes[0]):
                    around.opaque.update(inner.names)
                    around = around.outer
            # collect the dotted path of each name it imports
            elif isinstance(inner, ast.Import):
                for alias in inner.names:
                    root = alias.name.partition('.')[0]
                    scope.imported[alias.asname or root] = (
                        alias.name if alias.asname else root
                    )
            elif isinstance(inner, ast.ImportFrom):
                base = self._base(inner)
                for alias in inner.names:
                    scope.imported[alias.asname or alias.name] = f'{base}.{alias.name}'
            elif isinstance(inner, _DEFS):
                scope.opaque.add(inner.name)
                below = f'{name}.{inner.name}' if name else inner.name
                self._open(inner, name=below, outer=scope)

    def _base(self: _Walk, node: ast.ImportFrom) -> str:
        """Return the dotted path of the module ``node`` imports from."""
        if not node.level:
            return node.module or ''
        parts = self.package.split('.')
        parts = parts[: len(parts) - (node.level - 1)]
        if node.module:
            parts.append(node.module)
        return '.'.join(parts)

    def _call(self: _Walk, call: ast.Call, scope: _Scope) -> None:
        """Record the texts of ``call`` if it hands a pattern to ``re``.

        The call hands one over when it is a call of a sink, or of a
        wrapper found so far.
        """
        site = self._site(call, scope)
        sink = self._sink(call)
        if sink is not None:
            keywords = {keyword.arg: keyword.value for keyword in call.keywords}
            pattern = call.args[0] if call.args else keywords.get('pattern')
            if pattern is None:
                return
            position = _SINKS[sink]
            if len(call.args) > position:
                flags, given = self._stated(call.args[position], scope)
            else:
                flags, given = self._stated(keywords.get('flags'), scope)
            compiled = (sink == _COMPILE) and _returns(call, scope)
            if sink == _COMPILE:
                operations = self._applied(call, scope)
            else:
                operations = frozenset({_OPERATION[sink]})
            use = _Use(
                flags=flags,
                given=given,
                returned=scope if compiled else None,
                operations=operations,
            )
            self._expand(pattern, scope, use=use, site=site, seen=set())
            return
        callee = self._callee(call, scope)
        if callee is None:
            return
        for wrapper in tuple(self.found.wrappers.get(callee, ())):
            # read the flags the call states for the wrapper
            flags, given = wrapper.unstated, None
            if isinstance(wrapper.flags, str):
                flags = wrapper.flags
            else:
                stated = _argument(call, wrapper.flags)
                if stated is not None:
                    flags, given = self._stated(stated, scope)
            compiled = wrapper.compiles and _returns(call, scope)
            operations = wrapper.operations
            if wrapper.compiles:
                operations |= self._applied(call, scope)
            use = _Use(
                flags=flags,
                given=given,
                returned=scope if compiled else None,
                held=wrapper.held,
                operations=operations,
            )
            # follow the pattern the call states for it
            pattern = _argument(call, wrapper.pattern)
            if pattern is not None:
                self._expand(pattern, scope, use=use, site=site, seen=set())
            elif _spreads(call) and not wrapper.held:
                self._record('template', f'{{{ast.unparse(call)}}}', use, site)

    def _sink(self: _Walk, call: ast.Call) -> Optional[str]:
        """Return the sink ``call`` calls, if it calls one."""
        if isinstance(call.func, ast.Name):
            sink = self.sinks.get(call.func.id)
        else:
            sink = _member(call.func, self.modules)
        return sink if sink in _SINKS else None

    def _callee(
        self: _Walk, call: ast.Call, scope: _Scope
    ) -> Optional[tuple[str, str]]:
        """Return the module and the name of the function ``call`` names, if it names one.

        A bare name is a function the module defines outside every other
        definition, or one it imports by name. A dotted path opens with a
        name the module imports. A name that a scope between binds to
        anything else names no function, and neither does a call on a
        value, such as a method of an instance.
        """
        parts: list[str] = []
        func = call.func
        while isinstance(func, ast.Attribute):
            parts.append(func.attr)
            func = func.value
        if not isinstance(func, ast.Name):
            return None
        knower = self._knower(func.id, scope)
        if knower is None:
            return None
        if (not parts) and (knower is self.scopes[0]) and (func.id in self.functions):
            return (self.module, func.id) if func.id not in knower.bound else None
        if (func.id in knower.bound) or (func.id in knower.taken):
            return None
        if (func.id in knower.opaque) or (func.id not in knower.imported):
            return None
        path = '.'.join([knower.imported[func.id], *reversed(parts)])
        module, _, name = path.rpartition('.')
        return module, name

    def _applied(self: _Walk, call: ast.Call, scope: _Scope) -> frozenset[str]:
        """Return the operations called on the compiled pattern ``call`` gives.

        They are the methods called on the call itself, and on each name
        ``scope`` binds to the call.
        """
        operations = set(self.chained.get(id(call), ()))
        for name, values in scope.bound.items():
            if any(value is call for value in values):
                operations.update(self.applied.get((id(scope), name), ()))
        return frozenset(operations)

    def _compiles(self: _Walk, call: ast.Call, scope: _Scope) -> bool:
        """Return whether ``call`` gives a compiled pattern and no text."""
        if self._sink(call) == _COMPILE:
            return True
        callee = self._callee(call, scope)
        if callee is None:
            return False
        return any(wrapper.compiles for wrapper in self.found.wrappers.get(callee, ()))

    def _stated(
        self: _Walk,
        node: Optional[ast.expr],
        scope: _Scope,
    ) -> tuple[str, Optional[tuple[_Scope, _Parameter]]]:
        """Return the flags ``node`` states, and the parameter that gives them, if one does."""
        if node is None:
            return '', None
        flags = _flags(node, self.modules)
        if isinstance(node, ast.Name):
            return flags, self._taker(node.id, scope)
        return flags, None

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
        use: _Use,
        site: tuple[str, str],
        seen: set[tuple[int, bool]],
    ) -> None:
        """Record the texts ``node`` gives a pattern.

        Args:
            node: The expression.
            scope: The scope it stands in.
            use: How the call that is handed the pattern uses it.
            site: Where it stands, and the module-level name bound to it.
            seen: The expressions traced so far for this pattern, which a
                name bound to itself would trace forever.

        """
        if isinstance(node, ast.Constant) and isinstance(node.value, str):
            self._record('literal', node.value, use, site)
        elif isinstance(node, ast.Constant) and (node.value is None):
            return
        elif isinstance(node, ast.JoinedStr):
            self._record('template', _template(node), use, site)
            held = _Use(flags='', held=True)
            for value in node.values:
                if isinstance(value, ast.FormattedValue):
                    self._expand(value.value, scope, use=held, site=site, seen=seen)
        elif isinstance(node, ast.IfExp):
            for arm in (node.body, node.orelse):
                self._expand(arm, scope, use=use, site=site, seen=seen)
        elif (id(node), use.held) not in seen:
            seen.add((id(node), use.held))
            # a compiled pattern is no text: the call that compiled it has its own
            if isinstance(node, ast.Call) and self._compiles(node, scope):
                return
            values, whole = self._trace(node, scope)
            if not whole:
                if isinstance(node, ast.Name):
                    self._wrap(node.id, scope, use)
                if not use.held:
                    self._record('template', f'{{{ast.unparse(node)}}}', use, site)
            for value, origin, where in values:
                self._expand(value, origin, use=use, site=where, seen=seen)

    def _trace(
        self: _Walk,
        node: ast.expr,
        scope: _Scope,
    ) -> tuple[list[tuple[ast.expr, _Scope, tuple[str, str]]], bool]:
        """Return the values the source gives ``node``, and whether it gives them all.

        Each value comes with its scope and its site. The source gives
        every value of a name that the nearest scope to know it binds by
        assignments to the name alone, and of a call of a function the
        module defines outside every other definition. It gives none of
        any other expression.
        """
        top = self.scopes[0]
        if isinstance(node, ast.Name):
            knower = self._knower(node.id, scope)
            if knower is None:
                return [], False
            if knower.name:
                where = (f'{self.module}.{knower.name}', '')
            else:
                where = (f'{self.module}.{node.id}', node.id)
            values = [(value, knower, where) for value in knower.bound.get(node.id, ())]
            return values, knower.states(node.id)
        if isinstance(node, ast.Call) and isinstance(node.func, ast.Name):
            name = node.func.id
            defined = (self._knower(name, scope) is top) and (name not in top.bound)
            if defined and (name in self.functions):
                return [
                    (inner.value, called, (f'{self.module}.{called.name}', ''))
                    for called in self.functions[name]
                    for inner in _own(called.node)
                    if isinstance(inner, ast.Return) and (inner.value is not None)
                ], True
        return [], False

    def _knower(self: _Walk, name: str, scope: Optional[_Scope]) -> Optional[_Scope]:
        """Return the nearest scope that binds ``name`` in any form, if one does.

        A class is no scope for the functions inside it.
        """
        inside = False
        while scope is not None:
            hidden = inside and isinstance(scope.node, ast.ClassDef)
            if (not hidden) and scope.knows(name):
                return scope
            inside = True
            scope = scope.outer
        return None

    def _taker(
        self: _Walk, name: str, scope: _Scope
    ) -> Optional[tuple[_Scope, _Parameter]]:
        """Return the top-level function that takes ``name``, and the parameter.

        ``None`` unless the nearest scope to know the name takes it as a
        parameter a call states by position or by name, and is a function
        the module defines outside every other definition: a call names
        such a function, and no other.
        """
        knower = self._knower(name, scope)
        if (knower is None) or (name not in knower.taken):
            return None
        if (knower.outer is not self.scopes[0]) or not isinstance(
            knower.node, _FUNCTIONS
        ):
            return None
        arguments = knower.node.args
        ordered = [item.arg for item in (*arguments.posonlyargs, *arguments.args)]
        if name in ordered:
            return knower, _Parameter(name=name, position=ordered.index(name))
        if name in [item.arg for item in arguments.kwonlyargs]:
            return knower, _Parameter(name=name, position=None)
        return None

    def _wrap(self: _Walk, name: str, scope: _Scope, use: _Use) -> None:
        """Note the function that takes ``name`` as a wrapper, if a call names it."""
        taker = self._taker(name, scope)
        if taker is None:
            return
        function, parameter = taker
        flags: Union[str, _Parameter] = use.flags
        unstated = ''
        if (use.given is not None) and (use.given[0] is function):
            flags = use.given[1]
            default = dict(_defaults(function.node)).get(flags.name)
            unstated = _flags(default, self.modules) if default is not None else ''
        wrapper = _Wrapper(
            pattern=parameter,
            flags=flags,
            unstated=unstated,
            compiles=use.returned is function,
            held=use.held,
            operations=use.operations,
        )
        known = self.found.wrappers.setdefault((self.module, function.name), [])
        if wrapper not in known:
            known.append(wrapper)

    def _record(
        self: _Walk,
        form: str,
        text: str,
        use: _Use,
        site: tuple[str, str],
    ) -> None:
        """Record one text at ``site``."""
        if not text:
            return
        where, name = site
        key = (form, text, use.flags)
        self.found.sites.setdefault(key, set()).add(where)
        if not use.held:
            self.found.whole.add(key)
            self.found.operations.setdefault(key, set()).update(use.operations)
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


def _names(target: ast.expr) -> Iterator[str]:
    """Yield the names the assignment target ``target`` binds."""
    if isinstance(target, ast.Name):
        yield target.id
    elif isinstance(target, (ast.Tuple, ast.List)):
        for item in target.elts:
            yield from _names(item)
    elif isinstance(target, ast.Starred):
        yield from _names(target.value)


def _defaults(node: ast.AST) -> Iterator[tuple[str, ast.expr]]:
    """Yield each parameter of the function ``node`` that has a default, with it.

    A node that is no function has none.
    """
    if not isinstance(node, _FUNCTIONS):
        return
    arguments = node.args
    ordered = [*arguments.posonlyargs, *arguments.args]
    last = ordered[len(ordered) - len(arguments.defaults) :]
    yield from zip((item.arg for item in last), arguments.defaults)
    for item, default in zip(arguments.kwonlyargs, arguments.kw_defaults):
        if default is not None:
            yield item.arg, default


def _argument(call: ast.Call, parameter: _Parameter) -> Optional[ast.expr]:
    """Return what ``call`` states for ``parameter``, by position or by name."""
    position = parameter.position
    if (position is not None) and (len(call.args) > position):
        ahead = call.args[: position + 1]
        if not any(isinstance(item, ast.Starred) for item in ahead):
            return call.args[position]
    for keyword in call.keywords:
        if keyword.arg == parameter.name:
            return keyword.value
    return None


def _spreads(call: ast.Call) -> bool:
    """Return whether ``call`` states arguments the source does not list one by one."""
    starred = any(isinstance(item, ast.Starred) for item in call.args)
    return starred or any(keyword.arg is None for keyword in call.keywords)


def _returns(call: ast.Call, scope: _Scope) -> bool:
    """Return whether ``scope`` returns what ``call`` gives."""
    return any(
        isinstance(inner, ast.Return) and (inner.value is call)
        for inner in _own(scope.node)
    )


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


def _operations(
    row: dict[str, Any], home: Home, pattern: Pattern, where: str
) -> tuple[str, ...]:
    """Return the operations the pattern row ``row`` states v1 calls on its text.

    A row with a probe states them, but for a pattern a caller gives whole,
    which the probe answers as a function that says what it compares.

    Raises:
        ValueError: If a row with a probe states none, but for a pattern a
            caller gives whole, if a row with no probe or for such a
            pattern states some, or others than one or more of
            :data:`OPERATIONS`, each once.

    """
    whole = _whole(pattern)
    if _OPERATIONS not in row:
        if home.probe and not whole:
            raise ValueError(
                f'{where}: a row with a probe states the operations v1 calls on its text.'
            )
        return ()
    operations = row[_OPERATIONS]
    if not home.probe:
        raise ValueError(f'{where}: a row with no probe states no operations.')
    if whole:
        raise ValueError(
            f'{where}: a pattern a caller gives whole, which the probe answers'
            ' as a function, states no operations.'
        )
    if (
        (not isinstance(operations, list))
        or (not operations)
        or (len(set(operations)) != len(operations))
        or not set(operations) <= set(OPERATIONS)
    ):
        raise ValueError(
            f'{where}: operations must be one or more of {list(OPERATIONS)}, each'
            f' once, got {operations!r}.'
        )
    return tuple(operation for operation in OPERATIONS if operation in operations)


def _rewrite(row: dict[str, Any], home: Home, where: str) -> tuple[str, ...]:
    """Return the rewrite the pattern row ``row`` states, empty where it states none.

    Raises:
        ValueError: If the row states a rewrite and no probe, or one that
            is not two texts that differ, the first of them not empty.

    """
    if _REWRITE not in row:
        return ()
    rewrite = row[_REWRITE]
    if not home.probe:
        raise ValueError(f'{where}: a row with no probe states no rewrite.')
    if not (
        isinstance(rewrite, list)
        and (len(rewrite) == 2)
        and all(isinstance(piece, str) for piece in rewrite)
        and rewrite[0]
        and (rewrite[0] != rewrite[1])
    ):
        raise ValueError(
            f"{where}: rewrite must be a piece of v1's text and another in its"
            f' place, got {rewrite!r}.'
        )
    return tuple(rewrite)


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


def _whole(pattern: Pattern) -> bool:
    """Return whether ``pattern`` is a template of a pattern a caller gives whole.

    v1 holds no text of such a pattern, as of one a user writes: its
    template is one placeholder and nothing else.
    """
    return (pattern.form == 'template') and (
        _PLACEHOLDER.fullmatch(pattern.text) is not None
    )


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
    piece = row.get('piece', False)
    if not isinstance(flags, str):
        raise ValueError(f'{where}: flags must be a text, got {flags!r}.')
    if not isinstance(piece, bool):
        raise ValueError(f'{where}: piece must be a boolean, got {piece!r}.')
    if 'library' in row:
        library = row['library']
        if ('sites' in row) or (not isinstance(library, str)) or not library:
            raise ValueError(
                f'{where}: library must be a text, in place of sites, got {library!r}.'
            )
        return Pattern(
            form=form, text=text, flags=flags, sites=(), piece=piece, library=library
        )
    sites = row.get('sites')
    if (
        (not isinstance(sites, list))
        or (not sites)
        or not all(isinstance(site, str) and site for site in sites)
    ):
        raise ValueError(f'{where}: sites must be a list of names, got {sites!r}.')
    sites = tuple(sorted(sites))
    return Pattern(form=form, text=text, flags=flags, sites=sites, piece=piece)


def _spell(pattern: Pattern) -> str:
    """Return the text of ``pattern`` as a row states it, with what tells it apart.

    That is its form, its flags and whether it is a piece.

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
    if pattern.piece:
        stated += ', piece = true'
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
