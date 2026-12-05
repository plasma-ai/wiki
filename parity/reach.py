"""Functions for the definitions of the harness that a set of roots reaches.

What v1 did can be kept while the harness code that ran it and recorded it is
the same. :func:`reached` follows each name a definition of the harness uses,
from a set of roots through every module of the package, and :func:`digest`
keys on what it reached: a change to a reached definition moves the key, and a
change anywhere else in a module leaves it.

A definition reaches every definition of the package it names, the whole of a
module it runs as a program (it names the module's ``__file__``), and a file of
the harness's folder it spells the name of. A class counts whole, its methods
with it, and a definition names the class of every object it takes, in its
annotations. The statements of a module that bind no name count with every
definition of the module. Docstrings and comments are no part of a definition.
"""

from __future__ import annotations

import ast
import dataclasses
import hashlib
import pathlib
from collections.abc import Iterable, Iterator, Mapping
from typing import Optional, Union

__all__ = []

#: the folder of the harness's modules
FOLDER = pathlib.Path(__file__).resolve().parent

# the package the harness's modules import each other from
_PACKAGE = 'parity'
# the name a module of the package is run by as a program
_PROGRAM = '__file__'
# the item of a module's statements that bind no name
_BODY = '(body)'
# the statements that hold a docstring
_DOCUMENTED = (ast.Module, ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)
# the nodes that open a scope of a function's names, and the comprehensions,
# whose targets are their own
_FUNCTIONS = (ast.FunctionDef, ast.AsyncFunctionDef, ast.Lambda)
_COMPREHENSIONS = (ast.ListComp, ast.SetComp, ast.DictComp, ast.GeneratorExp)
# the nodes that capture a name: an `except` and two patterns of a `match`
_CAPTURES = (ast.ExceptHandler, ast.MatchAs, ast.MatchStar)


@dataclasses.dataclass(frozen=True)
class _Module:
    """One module of the harness, as its statements bind its names.

    Attributes:
        defs: The statements that bind each name, in the order of the source.
        body: The statements that bind no name, which run on its import.
        imports: The module of the package, and the name in it, that each
            imported name stands for; no name for a whole module.

    """

    defs: Mapping[str, tuple[ast.stmt, ...]]
    body: tuple[ast.stmt, ...]
    imports: Mapping[str, tuple[str, Optional[str]]]


def reached(
    roots: Iterable[str],
    *,
    beyond: Iterable[str] = (),
    folder: pathlib.Path = FOLDER,
) -> dict[str, str]:
    """Return what ``roots`` reach in the harness at ``folder``, each with its digest.

    Args:
        roots: Definitions, each as ``<module>.<name>``.
        beyond: What the walk neither takes nor follows: definitions, each
            as ``<module>.<name>``, and modules run as programs, each as
            ``<module>``.
        folder: The folder of the harness's modules.

    Returns:
        Each reached definition as ``<module>.<name>``, the statements of a
        module that bind no name as ``<module>.(body)``, and each file the
        definitions name by its file name, with a digest of its source.

    Raises:
        ValueError: If a root or an item of ``beyond`` names no definition
            or module of the harness.

    """
    modules = {
        path.stem: _parse(path.read_text(encoding='utf-8'))
        for path in sorted(folder.glob('*.py'))
    }
    stops = frozenset(beyond)
    for item in sorted(stops):
        module, _, name = item.partition('.')
        if (module not in modules) or (name and (name not in modules[module].defs)):
            raise ValueError(f'{item!r} names no definition or module of the harness.')
    pending: list[tuple[str, Optional[str]]] = []
    for root in roots:
        module, _, name = root.partition('.')
        if (module not in modules) or (name not in modules[module].defs):
            raise ValueError(f'The root {root!r} names no definition of the harness.')
        pending.append((module, name))
    result: dict[str, str] = {}
    while pending:
        module, name = pending.pop()
        # a whole module, run as a program
        if name is None:
            if module not in stops:
                pending.extend((module, each) for each in modules[module].defs)
                pending.append((module, _BODY))
            continue
        item = f'{module}.{name}'
        if (item in result) or (item in stops):
            continue
        held = modules[module]
        statements = held.body if name == _BODY else held.defs[name]
        source = '\0'.join(ast.dump(statement) for statement in statements)
        result[item] = hashlib.sha256(source.encode()).hexdigest()
        if name != _BODY:
            pending.append((module, _BODY))
        for statement in statements:
            pending.extend(_named(statement, module, modules))
            # a file of the folder the statement names by its file name
            spelled = [
                node.value
                for node in ast.walk(statement)
                if isinstance(node, ast.Constant) and isinstance(node.value, str)
            ]
            for text in spelled:
                if _is_file(folder, text):
                    data = (folder / text).read_bytes()
                    result[text] = hashlib.sha256(data).hexdigest()
    return result


def digest(
    roots: Iterable[str],
    *,
    beyond: Iterable[str] = (),
    folder: pathlib.Path = FOLDER,
) -> str:
    """Return a digest of what ``roots`` reach in the harness at ``folder``.

    Raises:
        ValueError: If a root or an item of ``beyond`` names no definition
            or module of the harness.

    """
    result = hashlib.sha256()
    for item, held in sorted(reached(roots, beyond=beyond, folder=folder).items()):
        result.update(f'{held}\t{item}\0'.encode())
    return result.hexdigest()


# ------ helper functions


def _parse(text: str) -> _Module:
    """Return the module whose source is ``text``, with no docstring."""
    tree = ast.parse(text)
    for node in ast.walk(tree):
        if isinstance(node, _DOCUMENTED) and node.body and _is_docstring(node.body[0]):
            node.body = node.body[1:]
    defs: dict[str, list[ast.stmt]] = {}
    body = []
    imports: dict[str, tuple[str, Optional[str]]] = {}
    for statement in tree.body:
        if isinstance(statement, (ast.Import, ast.ImportFrom)):
            imports.update(_imported(statement))
            continue
        names = _bound(statement)
        for name in names:
            defs.setdefault(name, []).append(statement)
        if not names:
            body.append(statement)
    return _Module(
        defs={name: tuple(statements) for name, statements in defs.items()},
        body=tuple(body),
        imports=imports,
    )


def _imported(
    statement: Union[ast.Import, ast.ImportFrom],
) -> dict[str, tuple[str, Optional[str]]]:
    """Return what each name an import binds stands for, of the package's modules."""
    result: dict[str, tuple[str, Optional[str]]] = {}
    if isinstance(statement, ast.Import):
        for alias in statement.names:
            package, _, module = alias.name.partition('.')
            if (package == _PACKAGE) and module and alias.asname:
                result[alias.asname] = (module, None)
        return result
    # an import from the package itself, or from one of its modules
    named = statement.module or ''
    within = (statement.level == 1) or (named.split('.')[0] == _PACKAGE)
    if not within:
        return result
    module = named
    if statement.level == 0:
        module = module.removeprefix(_PACKAGE).removeprefix('.')
    for alias in statement.names:
        local = alias.asname or alias.name
        if module:
            result[local] = (module, alias.name)
        else:
            result[local] = (alias.name, None)
    return result


def _bound(statement: ast.stmt) -> list[str]:
    """Return the module-level names ``statement`` binds."""
    if isinstance(statement, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
        return [statement.name]
    targets: list[ast.expr] = []
    if isinstance(statement, ast.Assign):
        targets = list(statement.targets)
    elif isinstance(statement, (ast.AnnAssign, ast.AugAssign)):
        targets = [statement.target]
    return [
        node.id
        for target in targets
        for node in ast.walk(target)
        if isinstance(node, ast.Name)
    ]


def _named(
    statement: ast.stmt,
    module: str,
    modules: Mapping[str, _Module],
) -> Iterator[tuple[str, Optional[str]]]:
    """Yield what ``statement`` of ``module`` names: a definition, or a whole module.

    A name a function binds, a builtin or a name of no module of the package
    names nothing, and a module the statement reads an attribute of names
    only that attribute.
    """
    imports = dict(modules[module].imports)
    # an import inside a function binds its names there
    for node in ast.walk(statement):
        if isinstance(node, (ast.Import, ast.ImportFrom)):
            imports.update(_imported(node))
    attributes = {
        id(node.value): node.attr
        for node in ast.walk(statement)
        if isinstance(node, ast.Attribute) and isinstance(node.value, ast.Name)
    }
    for node in _free(statement, frozenset()):
        found = _resolved(node.id, module, imports, modules)
        if found is None:
            continue
        other, member = found
        attribute = attributes.get(id(node))
        if (member is not None) or (attribute is None) or (attribute == _PROGRAM):
            yield found
            continue
        found = _member(other, attribute, modules)
        if found is not None:
            yield found


def _free(node: ast.AST, bound: frozenset[str]) -> Iterator[ast.Name]:
    """Yield each name ``node`` reads that no function around it binds."""
    if isinstance(node, ast.Name):
        if isinstance(node.ctx, ast.Load) and (node.id not in bound):
            yield node
        return
    if isinstance(node, _FUNCTIONS):
        # the decorators, the defaults and the annotations run outside it
        outside: list[ast.AST] = [node.args]
        if not isinstance(node, ast.Lambda):
            outside.extend(node.decorator_list)
            if node.returns is not None:
                outside.append(node.returns)
        for child in outside:
            yield from _free(child, bound)
        inner = bound | _locals(node)
        body = node.body if isinstance(node.body, list) else [node.body]
        for child in body:
            yield from _free(child, inner)
        return
    if isinstance(node, _COMPREHENSIONS):
        targets = {
            name.id
            for generator in node.generators
            for name in ast.walk(generator.target)
            if isinstance(name, ast.Name)
        }
        bound = bound | targets
    for child in ast.iter_child_nodes(node):
        yield from _free(child, bound)


def _locals(
    node: Union[ast.FunctionDef, ast.AsyncFunctionDef, ast.Lambda],
) -> frozenset[str]:
    """Return the names the function ``node`` binds in its own scope."""
    given = node.args
    names = {item.arg for item in (*given.posonlyargs, *given.args, *given.kwonlyargs)}
    names.update(item.arg for item in (given.vararg, given.kwarg) if item is not None)
    if isinstance(node, ast.Lambda):
        return frozenset(names)
    declared = set()
    pending: list[ast.AST] = list(node.body)
    while pending:
        child = pending.pop()
        # a function, a class or a comprehension inside has a scope of its own
        if isinstance(child, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
            names.add(child.name)
            continue
        if isinstance(child, (ast.Lambda, *_COMPREHENSIONS)):
            continue
        if isinstance(child, ast.Name) and not isinstance(child.ctx, ast.Load):
            names.add(child.id)
        elif isinstance(child, _CAPTURES) and (child.name is not None):
            names.add(child.name)
        elif isinstance(child, ast.MatchMapping) and child.rest:
            names.add(child.rest)
        elif isinstance(child, ast.Global):
            declared.update(child.names)
        pending.extend(ast.iter_child_nodes(child))
    return frozenset(names - declared)


def _resolved(
    name: str,
    module: str,
    imports: Mapping[str, tuple[str, Optional[str]]],
    modules: Mapping[str, _Module],
) -> Optional[tuple[str, Optional[str]]]:
    """Return the definition or the whole module ``name`` stands for in ``module``."""
    if name in modules[module].defs:
        return (module, name)
    if (name not in imports) or (imports[name][0] not in modules):
        return None
    other, member = imports[name]
    if member is None:
        return (other, None)
    return _member(other, member, modules)


def _member(
    module: str,
    name: str,
    modules: Mapping[str, _Module],
) -> Optional[tuple[str, Optional[str]]]:
    """Return the definition ``name`` stands for in ``module``, through its imports."""
    return _resolved(name, module, modules[module].imports, modules)


def _is_docstring(statement: ast.stmt) -> bool:
    """Return whether ``statement`` is a docstring."""
    if not isinstance(statement, ast.Expr):
        return False
    value = statement.value
    return isinstance(value, ast.Constant) and isinstance(value.value, str)


def _is_file(folder: pathlib.Path, name: str) -> bool:
    """Return whether ``name`` is the file name of a file of ``folder``."""
    if (not name) or ('/' in name) or (name in ('.', '..')) or ('\0' in name):
        return False
    return (folder / name).is_file()
