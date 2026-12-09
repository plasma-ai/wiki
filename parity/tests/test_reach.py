"""Test the ``parity.reach`` module.

The harness's own definitions key where a full gate runs the doctored checks
(``test_gate`` holds that digest to the harness); this module holds the rules
of the walk on a package of two small modules, where each case names what a
root reaches.
"""

from __future__ import annotations

import pathlib
from collections.abc import Sequence

import pytest

from parity import reach

__all__ = [
    'test_root_reaches_what_its_definitions_name',
    'test_walk_that_names_nothing_of_the_harness_is_refused',
    'test_form_the_walk_does_not_follow_is_refused',
]

# the module every case's root names things of: two values, two functions
# that each read one, a class whose method calls one, and a statement that
# binds no name
OTHER = """
\"\"\"The other module.\"\"\"

import os

VALUE = 1
SPARE = 2


def helper() -> int:
    \"\"\"Return the value.\"\"\"
    return VALUE


def unused() -> int:
    return SPARE


class Thing:
    def method(self) -> int:
        return helper()


os.environ.get('UNSET')
"""
# what reaching the helper reaches
_HELPER = {'b.helper', 'b.VALUE', 'b.(body)', 'b.os'}
# the module of the root, which binds no name it does not define
_ROOT = {'a.root', 'a.(body)'}


@pytest.mark.parametrize(
    argnames=('source', 'beyond', 'expected'),
    argvalues=[
        # a module's attribute, and no other definition of it
        ('from . import b\ndef root():\n    return b.helper()\n', (), _HELPER),
        ('from parity import b\ndef root():\n    return b.helper()\n', (), _HELPER),
        ('import parity.b as b\ndef root():\n    return b.helper()\n', (), _HELPER),
        ('from .b import helper\ndef root():\n    return helper()\n', (), _HELPER),
        # a class counts whole, by an annotation alone
        (
            'from .b import Thing\ndef root(thing: Thing):\n    return thing\n',
            (),
            {'b.Thing', *_HELPER},
        ),
        # an import in the function, and one in a statement of the module
        ('def root():\n    from . import b\n    return b.helper()\n', (), _HELPER),
        (
            'try:\n    from .b import helper\nexcept ImportError:\n    pass\n'
            'def root():\n    return helper()\n',
            (),
            _HELPER,
        ),
        (
            'from typing import TYPE_CHECKING\n'
            'if TYPE_CHECKING:\n    from .b import Thing\n'
            'def root(thing: Thing):\n    return thing\n',
            (),
            {'a.TYPE_CHECKING', 'b.Thing', *_HELPER},
        ),
        # a name of a module outside the package, by its import, once read
        ('import json\nimport os\ndef root():\n    return os.sep\n', (), {'a.os'}),
        ('import os\ndef root():\n    import os\n    return os.sep\n', (), set()),
        (
            'from typing import Literal\n'
            'def root(kind: Literal["x"]):\n    return kind\n',
            (),
            {'a.Literal'},
        ),
        # a name the function binds is its own, wherever the function reads it
        ('from . import b\ndef root(b):\n    return b.unused()\n', (), set()),
        (
            'from .b import helper\ndef root():\n    v = helper()\n    helper = 1\n',
            (),
            set(),
        ),
        (
            'from .b import helper\ndef root():\n    def helper():\n        pass\n',
            (),
            set(),
        ),
        (
            'from .b import helper\ndef root():\n'
            '    try:\n        pass\n    except Exception as helper:\n'
            '        return helper\n',
            (),
            set(),
        ),
        (
            'from .b import helper\ndef root():\n'
            '    match {}:\n        case {**helper}:\n            return helper\n',
            (),
            set(),
        ),
        (
            'from .b import helper\n'
            'def root():\n    return (lambda helper: helper)(1)\n',
            (),
            set(),
        ),
        # a name the function declares global is the module's
        (
            'from .b import helper\ndef root():\n'
            '    global helper\n    helper = helper\n    return helper()\n',
            (),
            _HELPER,
        ),
        # a comprehension's target is the comprehension's own
        (
            'from .b import helper\ndef root():\n'
            '    _ = [helper for helper in ()]\n    return helper()\n',
            (),
            _HELPER,
        ),
        # a value the module binds with an annotation
        ('VALUE: int = 1\ndef root():\n    return VALUE\n', (), {'a.VALUE'}),
        # a module the root runs as a program counts whole, unless it is beyond
        (
            'from . import b\nPROGRAM = b.__file__\ndef root():\n    return PROGRAM\n',
            (),
            {'a.PROGRAM', 'b.unused', 'b.SPARE', 'b.Thing', *_HELPER},
        ),
        (
            'from . import b\nPROGRAM = b.__file__\ndef root():\n    return PROGRAM\n',
            ('b',),
            {'a.PROGRAM'},
        ),
        # a definition beyond the walk, and what only it reaches
        ('from . import b\ndef root():\n    return b.helper()\n', ('b.helper',), set()),
        # a file of the folder, by its file name, and none of a folder below it
        ("def root():\n    return 'table.txt'\n", (), {'table.txt'}),
        ("def root():\n    return 'tables/table.txt'\n", (), set()),
    ],
    ids=[
        'module attribute',
        'module of the package',
        'module imported whole',
        'imported definition',
        'annotation',
        'import in the function',
        'import in a try',
        'import for the type checker',
        'outside name',
        'outside name the function imports',
        'literal annotation',
        'parameter shadows',
        'assignment shadows',
        'function shadows',
        'except shadows',
        'match shadows',
        'lambda shadows',
        'global declaration',
        'comprehension target',
        'annotated value',
        'program',
        'program beyond',
        'definition beyond',
        'file name',
        'file below a folder',
    ],
)
def test_root_reaches_what_its_definitions_name(
    tmp_path: pathlib.Path,
    source: str,
    beyond: Sequence[str],
    expected: set[str],
) -> None:
    """A root reaches what its definitions name, and nothing else."""
    (tmp_path / 'a.py').write_text(source, encoding='utf-8')
    (tmp_path / 'b.py').write_text(OTHER, encoding='utf-8')
    (tmp_path / 'table.txt').write_text('A table.\n', encoding='utf-8')
    (tmp_path / 'tables').mkdir()
    (tmp_path / 'tables' / 'table.txt').write_text('A table.\n', encoding='utf-8')
    found = reach.reached(['a.root'], beyond=beyond, folder=tmp_path)
    assert set(found) == {*_ROOT, *expected}


@pytest.mark.parametrize(
    argnames=('roots', 'beyond'),
    argvalues=[
        (['a.missing'], ()),
        (['c.root'], ()),
        (['a.root'], ('b.missing',)),
        (['a.root'], ('c',)),
    ],
    ids=['missing root', 'missing module', 'missing stop', 'missing stop module'],
)
def test_walk_that_names_nothing_of_the_harness_is_refused(
    tmp_path: pathlib.Path,
    roots: list[str],
    beyond: Sequence[str],
) -> None:
    """A root or an item beyond the walk that names nothing is refused, not skipped."""
    (tmp_path / 'a.py').write_text('def root():\n    pass\n', encoding='utf-8')
    (tmp_path / 'b.py').write_text(OTHER, encoding='utf-8')
    with pytest.raises(ValueError, match='names no definition'):
        reach.reached(roots, beyond=beyond, folder=tmp_path)


@pytest.mark.parametrize(
    argnames=('source', 'message'),
    argvalues=[
        ('from .b import *\ndef root():\n    pass\n', 'every name'),
        ('import parity.b\ndef root():\n    pass\n', 'binds the package'),
        ('def root():\n    import parity.b\n', 'binds the package'),
        ("def root(thing: 'Thing'):\n    pass\n", 'holds a string'),
        ('from .sub import helper\ndef root():\n    helper()\n', 'does not read'),
        ('from .sub.helper import work\ndef root():\n    work()\n', 'does not read'),
        ('from . import shared\ndef root():\n    shared()\n', 'does not read'),
        ('def root():\n    from .sub import helper\n    helper()\n', 'does not read'),
    ],
    ids=[
        'star import',
        'unaliased import',
        'unaliased import in the function',
        'string annotation',
        'import from a subpackage',
        'import from a module of a subpackage',
        'import of a name of the package',
        'import from a subpackage in the function',
    ],
)
def test_form_the_walk_does_not_follow_is_refused(
    tmp_path: pathlib.Path,
    source: str,
    message: str,
) -> None:
    """An import or an annotation the walk cannot follow is refused, not skipped."""
    (tmp_path / 'a.py').write_text(source, encoding='utf-8')
    (tmp_path / 'b.py').write_text(OTHER, encoding='utf-8')
    with pytest.raises(ValueError, match=message):
        reach.reached(['a.root'], beyond=(), folder=tmp_path)
