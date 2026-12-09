"""Functions for the definitions of the harness that a set of roots reaches.

A check of the harness need not run again while the harness code it ran is
the same: a full gate runs the doctored checks on every corpus only once the
code they run moves (:func:`parity.gate.reached`). :func:`reached` follows
each name a definition of the harness uses, from a set of roots through every
module of the package, and :func:`digest` keys on what it reached: a change
to a reached definition moves the key, and a change anywhere else in a module
leaves it.

A definition reaches every definition of the package it names, the whole of a
module it runs as a program (it names the module's ``__file__``), and a file of
the harness's folder it spells the name of. A class counts whole, its methods
with it, and a definition names the class of every object it takes, in its
annotations. A name of a module outside the package counts by the import that
binds it. The statements of a module that bind no name count with every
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
# the module whose imports change how every statement of a module runs
_FUTURE = '__future__'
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
        outside: The imports that bind each name of a module outside the
            package, as source.

    """

    defs: Mapping[str, tuple[ast.stmt, ...]]
    body: tuple[ast.stmt, ...]
    imports: Mapping[str, tuple[str, Optional[str]]]
    outside: Mapping[str, tuple[str, ...]]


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
        module that bind no name as ``<module>.(body)``, each name of a
        module outside the package as ``<module>.<name>``, and each file the
        definitions name by its file name, with a digest of its source.

    Raises:
        ValueError: If a root or an item of ``beyond`` names no definition
            or module of the harness, or if a module imports one of the
            package in a form the walk does not follow, or a reached
            annotation holds a string.

    """
    # parse every module of the folder
    modules = {
        path.stem: _parse(path.read_text(encoding='utf-8'))
        for path in sorted(folder.glob('*.py'))
    }
    # refuse a stop that names nothing
    stops = frozenset(beyond)
    for item in sorted(stops):
        module, _, name = item.partition('.')
        if (module not in modules) or (name and (name not in modules[module].defs)):
            raise ValueError(f'{item!r} names no definition or module of the harness.')
    # seed the walk with the roots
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
        # a name of a module outside the package, by the imports that bind it
        if (name != _BODY) and (name not in held.defs):
            source = '\0'.join(held.outside[name])
            result[item] = hashlib.sha256(source.encode()).hexdigest()
            continue
        statements = held.body if name == _BODY else held.defs[name]
        source = '\0'.join(ast.unparse(statement) for statement in statements)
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
            or module of the harness, or if a module imports one of the
            package in a form the walk does not follow, or a reached
            annotation holds a string.

    """
    result = hashlib.sha256()
    for item, held in sorted(reached(roots, beyond=beyond, folder=folder).items()):
        result.update(f'{held}\t{item}\0'.encode())
    return result.hexdigest()


# ------ helper functions


def _parse(text: str) -> _Module:
    """Return the module whose source is ``text``, with no docstring.

    Raises:
        ValueError: If the module imports one of the package in a form the
            walk does not follow.

    """
    tree = ast.parse(text)
    for node in ast.walk(tree):
        if isinstance(node, _DOCUMENTED) and node.body and _is_docstring(node.body[0]):
            node.body = node.body[1:]
    defs: dict[str, list[ast.stmt]] = {}
    body = []
    imports: dict[str, tuple[str, Optional[str]]] = {}
    outside: dict[str, list[str]] = {}
    for statement in tree.body:
        future = isinstance(statement, ast.ImportFrom) and (statement.module == _FUTURE)
        if isinstance(statement, (ast.Import, ast.ImportFrom)) and not future:
            imports.update(_imported(statement))
            for name, source in _outside(statement):
                outside.setdefault(name, []).append(source)
            continue
        # an import nested in a statement that runs on the module's import
        for node in _nested(statement):
            imports.update(_imported(node))
        names = _bound(statement)
        for name in names:
            defs.setdefault(name, []).append(statement)
        if not names:
            body.append(statement)
    return _Module(
        defs={name: tuple(statements) for name, statements in defs.items()},
        body=tuple(body),
        imports=imports,
        outside={name: tuple(sources) for name, sources in outside.items()},
    )


def _nested(statement: ast.stmt) -> Iterator[Union[ast.Import, ast.ImportFrom]]:
    """Yield each import in ``statement`` that runs where ``statement`` runs."""
    pending: list[ast.AST] = [statement]
    while pending:
        node = pending.pop()
        if isinstance(node, (ast.Import, ast.ImportFrom)):
            yield node
            continue
        # a function or a class inside runs its imports apart from it
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
            continue
        pending.extend(ast.iter_child_nodes(node))


def _imported(
    statement: Union[ast.Import, ast.ImportFrom],
) -> dict[str, tuple[str, Optional[str]]]:
    """Return what each name an import binds stands for, of the package's modules.

    The walk follows a module of the package by the name an import binds to
    it, so an import that binds the package itself, or every name of a
    module, is refused.

    Raises:
        ValueError: If ``statement`` imports the package in a form the walk
            does not follow.

    """
    result: dict[str, tuple[str, Optional[str]]] = {}
    if isinstance(statement, ast.Import):
        for alias in statement.names:
            package, _, module = alias.name.partition('.')
            if package != _PACKAGE:
                continue
            if not (module and alias.asname):
                raise ValueError(
                    f'The import {ast.unparse(statement)!r} binds the package of'
                    ' the harness, which the walk does not follow.'
                )
            result[alias.asname] = (module, None)
        return result
    # an import from the package itself, or from one of its modules
    named = statement.module or ''
    package, *_ = named.split('.')
    within = (statement.level == 1) or (package == _PACKAGE)
    if not within:
        return result
    if any(alias.name == '*' for alias in statement.names):
        raise ValueError(
            f'The import {ast.unparse(statement)!r} binds every name of a module'
            ' of the harness, which the walk does not follow.'
        )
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


def _outside(statement: Union[ast.Import, ast.ImportFrom]) -> Iterator[tuple[str, str]]:
    """Yield each name ``statement`` binds to a module outside the package.

    Each name comes with the source of an import that binds it alone.
    """
    if isinstance(statement, ast.Import):
        for alias in statement.names:
            package, _, _ = alias.name.partition('.')
            if package != _PACKAGE:
                local = alias.asname or package
                yield local, ast.unparse(ast.Import(names=[alias]))
        return
    package, *_ = (statement.module or '').split('.')
    if (statement.level != 0) or (package == _PACKAGE):
        return
    for alias in statement.names:
        single = ast.ImportFrom(module=statement.module, names=[alias], level=0)
        yield alias.asname or alias.name, ast.unparse(single)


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
    """Yield what ``statement`` of ``module`` names: a definition, module or import.

    An import is a name ``module`` binds to a module outside the package. A
    name a function binds or a builtin names nothing, and a module the
    statement reads an attribute of names only that attribute.

    Raises:
        ValueError: If ``statement`` imports the package in a form the walk
            does not follow, or an annotation of it holds a string.

    """
    held = modules[module]
    imports = dict(held.imports)
    # an import inside a function binds its names there
    inner = set()
    for node in ast.walk(statement):
        if isinstance(node, (ast.Import, ast.ImportFrom)):
            imports.update(_imported(node))
            for alias in node.names:
                local, _, _ = alias.name.partition('.')
                inner.add(alias.asname or local)
    # a quoted annotation names what the walk cannot read
    for node in ast.walk(statement):
        annotation = None
        if isinstance(node, (ast.arg, ast.AnnAssign)):
            annotation = node.annotation
        elif isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
            annotation = node.returns
        if (annotation is not None) and _is_quoted(annotation):
            raise ValueError(
                f'The annotation {ast.unparse(annotation)!r} holds a string, which'
                ' the walk does not follow.'
            )
    attributes = {
        id(node.value): node.attr
        for node in ast.walk(statement)
        if isinstance(node, ast.Attribute) and isinstance(node.value, ast.Name)
    }
    for node in _free(statement, frozenset()):
        found = _resolved(node.id, module, imports, modules)
        if found is None:
            if (node.id in held.outside) and (node.id not in inner):
                yield (module, node.id)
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
    """Return the definition or the whole module ``name`` stands for in ``module``.

    Raises:
        ValueError: If ``name`` is imported from the package as a module the
            walk has not read: one of a subpackage, or a name of the
            package itself, which a relative import reads as a module.

    """
    if name in modules[module].defs:
        return (module, name)
    if name not in imports:
        return None
    other, member = imports[name]
    if other not in modules:
        raise ValueError(
            f'The name {name!r} of {module} is imported from {other!r}, a part of'
            ' the harness the walk does not read.'
        )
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


def _is_quoted(annotation: ast.AST) -> bool:
    """Return whether ``annotation`` holds a string outside a ``Literal[...]``."""
    if isinstance(annotation, ast.Constant):
        return isinstance(annotation.value, str)
    if isinstance(annotation, ast.Subscript):
        value = annotation.value
        if isinstance(value, ast.Name) and (value.id == 'Literal'):
            return False
        if isinstance(value, ast.Attribute) and (value.attr == 'Literal'):
            return False
    return any(_is_quoted(child) for child in ast.iter_child_nodes(annotation))


def _is_file(folder: pathlib.Path, name: str) -> bool:
    """Return whether ``name`` is the file name of a file of ``folder``."""
    if (not name) or ('/' in name) or (name in ('.', '..')) or ('\0' in name):
        return False
    return (folder / name).is_file()
