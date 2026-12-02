"""Test the ``parity.formatmap`` module.

The walk is held to sources written here, one for each way a pattern text
reaches ``re``; the map's loader to the rows it refuses; and the committed
map to v1 at the oracle commit, through the command a sync runs.
"""

from __future__ import annotations

import dataclasses
import pathlib
from typing import Optional

import pytest

from parity import __main__ as cli, formatmap
from parity.formatmap import Home, Listing, Pattern

from .conftest import _needs_git

__all__ = [
    'test_walk_traces_each_pattern_text_to_where_the_source_spells_it',
    'test_walk_reads_a_pattern_from_the_module_named_re_alone',
    'test_walk_shows_a_name_it_cannot_read_as_a_template',
    'test_walk_follows_a_wrapper_to_the_calls_that_name_it',
    'test_map_that_breaks_a_rule_is_refused',
    'test_check_names_what_the_map_and_v1_do_not_share',
    'test_row_of_the_loader_names_where_the_loader_holds_its_text',
    'test_formatmap_command_holds_the_committed_map_to_v1',
]

# a module whose functions the map lists, one of them defined under a
# condition, with a pattern text for each way the walk traces one: a compiled
# name and a text name of the module, a text spelled at the call, one arm of a
# conditional, an f-string, and the value a function of the module returns
_FORMAT = r"""
import re

_ROW = re.compile(r'^\[\[(.+)\]\]$')
EXTENT = r'(?: .*\n)*'
_LIMIT = 'no pattern'


class _Memo:
    def close(self):
        return re.purge()


def match_row(line):
    return _ROW.match(line)


def read(text, key, wide):
    line = _key_line(key)
    tail = r'\s+$' if wide else ''
    found = re.search(rf'{line}(.*)\n{EXTENT}{tail}', text, re.M)
    return found or re.sub(pattern='^x', repl='', string=text, flags=re.S | re.MULTILINE)


def _key_line(key):
    spelled = re.escape(key)
    return rf'^{spelled}:{{2}}'


if hasattr(re, 'NOFLAG'):

    def _plain():
        return re.NOFLAG
"""
# a module that binds the name of a pattern in forms the walk does not read:
# an assignment that adds to it, and a loop
_BOUND = r"""
import re


def grow(text):
    pattern = r'^\d+'
    pattern += r'\s*$'
    return re.search(pattern, text)


def each(text):
    for pattern in (r'a+', r'b+'):
        if re.search(pattern, text):
            return True
    return False
"""
# a module with a wrapper that compiles what it is handed, a second one that
# hands its own parameters on to the first, and a call of the first
_WRAPPERS = """
import re


def quiet(pattern, /, *, flags=0):
    return re.compile(pattern, flags)


def strict(pattern, extra=re.A):
    return quiet(pattern, flags=extra)


_OWN = quiet('^own$', flags=re.M)
"""
# a module that names the wrappers by a dotted path: a method hands one a
# value no source states and binds the result to the name again, a second
# hands it its own parameter, a third states the flags by position, and a
# fourth names a parameter as the path opens
_DOTTED = """
import re

import wiki.util


class Wiki:
    def policy(self, policy):
        pattern = policy['pattern']
        pattern = wiki.util.re.quiet(pattern)
        return pattern

    def match(self, pattern, ignore):
        flags = re.I if ignore else 0
        return wiki.util.re.quiet(pattern, flags=flags)

    def both(self, text):
        return wiki.util.re.strict('^both$', re.S).search(text)

    def other(self, wiki):
        return wiki.util.re.quiet('the method of a value')
"""
# a module that does not import ``re`` and names the wrappers as it imports
# them: under another name, under their own and through their module
_IMPORTED = """
from wiki.util.re import quiet as hush, strict

from ..util import re as patterns

HEAD = hush('^head')


def find(args):
    found = strict('^strict$'), hush(*args)
    return found, patterns.quiet('^relative$', flags=0)


def use(text):
    return HEAD.fullmatch(text)
"""
# a module whose functions the map does not list: it knows ``re`` and one of
# its functions by other names, and holds a pattern only its caller has
_ENGINE = """
import re as regex
from re import compile as build


class Wiki:
    _MARK = build('^<{7}')

    def match(self, pattern, flags):
        compiled = regex.compile(pattern, flags)
        return compiled, regex.finditer('\\n', pattern), regex.findall('[\\ud800]', pattern)
"""
# a package whose own module is named ``re``, as v1's is
_PACKAGE = """
from . import re

QUIET = re.compile('a pattern of another module than the standard one')
"""
# a row that sends a second function to the home of the first
_OTHER = """
[function."wiki.core.format.other"]
rust = "wiki_format::index::match_row"
probe = "other"
"""
# one map that keeps every rule: a function under v1's name, one under
# another, a dropped one, a pattern row of each form, and a pattern a caller
# gives whole
_MAP = """
[function."wiki.core.format.match_row"]
rust = "wiki_format::index::match_row"
probe = "match_row"

[function."wiki.core.format.read"]
rust = "wiki_format::frontmatter::Frontmatter::read_field"
probe = "read"
note = "A method of the block."

[function."wiki.core.format._Memo"]
dropped = "The memo has no counterpart."

[[pattern]]
literal = '^x'
flags = "DOTALL|MULTILINE"
sites = ["wiki.core.format.read"]
rust = "wiki_format::patterns::LEADING_X"
probe = "LEADING_X"
operations = ["finditer"]

[[pattern]]
template = '^{spelled}:{{2}}'
sites = ["wiki.core.format._key_line"]
rust = "wiki_format::patterns::key_line"
probe = "key_line"
operations = ["match", "search"]
rewrite = ['{2}', '{2,2}']

[[pattern]]
literal = '"[\\ud800]"'
json = true
sites = ["wiki.core.wiki.Wiki.match"]
dropped = "No string holds half a pair."

[[pattern]]
literal = '(?: .*\\n)*'
sites = ["wiki.core.format.EXTENT", "wiki.core.format.read"]
rust = "wiki_format::patterns::EXTENT"
piece = true

[[pattern]]
template = '{pattern}'
sites = ["wiki.core.wiki.Wiki.match"]
rust = "wiki_pytext::re::pattern::Pattern::new"
probe = "verdict"
"""


def test_walk_traces_each_pattern_text_to_where_the_source_spells_it() -> None:
    """Every string that reaches a pattern argument is one text, with its sites.

    A name leads to what its function, or else the module, binds it to; a
    call of a function of the module to what it returns; a conditional to
    both arms. A text bound to a module-level name lists the name and the
    functions that name it, any other the function that spells it. What
    the source does not trace stays in braces, and a brace of the pattern
    is doubled there. A text the module holds and hands to no pattern is
    none, and neither is an empty one. A text that reaches ``re`` only
    inside an f-string is a piece. A function is listed wherever the
    module defines it outside the others, under a condition too. A text
    handed to ``re`` whole is called by the operation of its sink, and a
    compiled one by the methods called on the name it is bound to; one
    that steps through every match, as ``sub`` does, is ``finditer``.
    """
    listing = formatmap.walk({'wiki.core.format': _FORMAT})
    assert listing.functions == (
        'wiki.core.format._Memo',
        'wiki.core.format._key_line',
        'wiki.core.format._plain',
        'wiki.core.format.match_row',
        'wiki.core.format.read',
    )
    pieces = {pattern.text for pattern in listing.patterns if pattern.piece}
    assert pieces == {r'(?: .*\n)*', r'\s+$', '^{spelled}:{{2}}'}
    patterns = {
        (pattern.form, pattern.text, pattern.flags): list(pattern.sites)
        for pattern in listing.patterns
    }
    assert patterns == {
        ('literal', r'^\[\[(.+)\]\]$', ''): [
            'wiki.core.format._ROW',
            'wiki.core.format.match_row',
        ],
        ('literal', r'(?: .*\n)*', ''): [
            'wiki.core.format.EXTENT',
            'wiki.core.format.read',
        ],
        ('literal', r'\s+$', ''): ['wiki.core.format.read'],
        ('literal', '^x', 'DOTALL|MULTILINE'): ['wiki.core.format.read'],
        ('template', r'{line}(.*)\n{EXTENT}{tail}', 'MULTILINE'): [
            'wiki.core.format.read'
        ],
        ('template', '^{spelled}:{{2}}', ''): ['wiki.core.format._key_line'],
    }
    assert listing.operations == {
        ('literal', r'^\[\[(.+)\]\]$', ''): ('match',),
        ('literal', '^x', 'DOTALL|MULTILINE'): ('finditer',),
        ('template', r'{line}(.*)\n{EXTENT}{tail}', 'MULTILINE'): ('search',),
    }


def test_walk_reads_a_pattern_from_the_module_named_re_alone() -> None:
    """A sink is a function of the standard ``re``, under any name a module gives it.

    The module's functions are not listed, since the map lists those of
    the format modules alone, and its pattern texts are: the map lists
    those of every module. A pattern and flags the function is handed
    stay in braces. A text is what the interpreter reads from the source,
    so a line break and half a surrogate pair are themselves. The
    package's own module of that name is no sink.
    """
    listing = formatmap.walk({'wiki.core.wiki': _ENGINE, 'wiki.util': _PACKAGE})
    assert listing.functions == ()
    assert listing.patterns == (
        Pattern('literal', '\n', '', ('wiki.core.wiki.Wiki.match',)),
        Pattern('literal', '[\ud800]', '', ('wiki.core.wiki.Wiki.match',)),
        Pattern('literal', '^<{7}', '', ('wiki.core.wiki.Wiki',)),
        Pattern('template', '{pattern}', '{flags}', ('wiki.core.wiki.Wiki.match',)),
    )


def test_walk_shows_a_name_it_cannot_read_as_a_template() -> None:
    """A name bound in a form the walk does not read is a template of the name.

    The walk reads an assignment to the name alone, so the first part of
    a pattern that grows is a text. What the name holds after ``+=``, or
    as the target of a loop, is not the source's to state: the name
    stays in braces at each function, which is a finding until the map
    or the walk answers it.
    """
    listing = formatmap.walk({'wiki.core.wiki': _BOUND})
    assert listing.patterns == (
        Pattern('literal', r'^\d+', '', ('wiki.core.wiki.grow',)),
        Pattern(
            'template', '{pattern}', '', ('wiki.core.wiki.each', 'wiki.core.wiki.grow')
        ),
    )


def test_walk_follows_a_wrapper_to_the_calls_that_name_it() -> None:
    """A text handed to a wrapper is listed at the call, under the flags it states.

    A top-level function that hands a parameter to ``re`` is a wrapper,
    and so is one that hands a parameter on to a wrapper. The parameter
    stays a template at the wrapper. Each call that names the wrapper
    adds what it states for the parameter: in the wrapper's own module,
    by a dotted path, by an imported name and through an imported
    module, whether or not the caller imports ``re``. The flags are the
    ones the call states, or the wrapper's default. What a wrapper
    returns is a compiled pattern, so a name bound to it again gives no
    text. A method that takes a pattern stays a template at the method,
    a call that spreads its arguments is a template of the call, and a
    path that opens with a parameter names no wrapper. A method called on
    what a wrapper returns, on the call or on the name bound to it, is an
    operation called on each text the call states.
    """
    listing = formatmap.walk(
        {
            'wiki.util.re': _WRAPPERS,
            'wiki.core.wiki': _DOTTED,
            'wiki.cli.utils': _IMPORTED,
        }
    )
    patterns = {
        (pattern.form, pattern.text, pattern.flags): list(pattern.sites)
        for pattern in listing.patterns
    }
    assert patterns == {
        # the wrappers, and the method that hands its parameter to one
        ('template', '{pattern}', '{flags}'): [
            'wiki.core.wiki.Wiki.match',
            'wiki.util.re.quiet',
        ],
        ('template', '{pattern}', '{extra}'): ['wiki.util.re.strict'],
        # the calls in the wrapper's module and by a dotted path
        ('literal', '^own$', 'MULTILINE'): ['wiki.util.re._OWN'],
        ('template', "{policy['pattern']}", ''): ['wiki.core.wiki.Wiki.policy'],
        ('literal', '^both$', 'DOTALL'): ['wiki.core.wiki.Wiki.both'],
        # the calls by an imported name and through an imported module
        ('literal', '^head', ''): ['wiki.cli.utils.HEAD', 'wiki.cli.utils.use'],
        ('literal', '^strict$', 'ASCII'): ['wiki.cli.utils.find'],
        ('literal', '^relative$', ''): ['wiki.cli.utils.find'],
        ('template', '{hush(*args)}', ''): ['wiki.cli.utils.find'],
    }
    assert not any(pattern.piece for pattern in listing.patterns)
    called = {
        key: operations for key, operations in listing.operations.items() if operations
    }
    assert called == {
        ('literal', '^both$', 'DOTALL'): ('search',),
        ('literal', '^head', ''): ('fullmatch',),
    }


@pytest.mark.parametrize(
    argnames=('old', 'new', 'message'),
    argvalues=[
        # the file and its tables
        ('[[pattern]]', '[[scanner]]', 'unknown key'),
        (_MAP, 'function = 1\n', 'be a table'),
        (_MAP, 'pattern = 1\n', 'a list of tables'),
        # the home of a row
        ('probe = "match_row"', 'scanner = true', 'unknown field'),
        ('probe = "match_row"', 'probe = ""', 'probe must be a text'),
        (
            'dropped = "The memo',
            'rust = "wiki_format::memo"\ndropped = "The memo',
            'names a home',
        ),
        ('rust = "wiki_format::index::match_row"\n', '', 'names a home'),
        ('"wiki_format::index::match_row"', '"format::index::match_row"', 'opens with'),
        (
            '"wiki_format::index::match_row"',
            '"wiki_format::index.match_row"',
            'opens with',
        ),
        ('"wiki_format::index::match_row"', '1', 'a path or a list of paths'),
        (
            'dropped = "The memo',
            'probe = "_Memo"\ndropped = "The memo',
            'names no probe',
        ),
        # the functions
        ('probe = "match_row"\n', '', 'a public function with a home'),
        ('note = "A method of the block."\n', '', 'gives a note'),
        (
            '"wiki_format::index::match_row"',
            '["wiki_format::a::match_row", "wiki_format::b::match_row"]',
            'gives a note',
        ),
        (
            "[[pattern]]\nliteral = '^x'",
            f"{_OTHER}\n[[pattern]]\nliteral = '^x'",
            'gives a note',
        ),
        # the pattern texts
        ("literal = '^x'\n", '', 'states one of'),
        ("literal = '^x'", "literal = '^x'\ntemplate = '^x'", 'states one of'),
        ("literal = '^x'", 'literal = 1', 'must be a text'),
        ("literal = '^x'", "literal = ''", 'states no text'),
        ('json = true', 'json = "yes"', 'json a boolean'),
        ("""literal = '"[\\ud800]"'""", "literal = '[x]'", 'states no text'),
        ('flags = "DOTALL|MULTILINE"', 'flags = 24', 'flags must be a text'),
        ('sites = ["wiki.core.format.read"]', 'sites = []', 'a list of names'),
        (
            'sites = ["wiki.core.format.read"]',
            'sites = "wiki.core.format.read"',
            'a list of names',
        ),
        ('probe = "LEADING_X"\n', '', 'a pattern with a home'),
        ('piece = true', 'piece = true\nprobe = "EXTENT"', 'a piece names no probe'),
        ('piece = true', 'piece = "yes"', 'piece must be a boolean'),
        (
            'piece = true',
            'piece = true\noperations = ["match"]',
            'states no operations',
        ),
        ('operations = ["finditer"]\n', '', 'states the operations v1 calls'),
        (
            'probe = "verdict"',
            'probe = "verdict"\noperations = ["search"]',
            'gives whole, which the probe answers as a function, states no operations',
        ),
        ('["match", "search"]', '[]', 'operations must be one or more'),
        ('["match", "search"]', '["match", "scan"]', 'operations must be one or more'),
        ('["match", "search"]', '["match", "match"]', 'operations must be one or more'),
        ('["match", "search"]', '"match"', 'operations must be one or more'),
        ('piece = true', "piece = true\nrewrite = ['x', 'y']", 'states no rewrite'),
        ("['{2}', '{2,2}']", "['{2}', '{2}']", 'rewrite must be'),
        ("['{2}', '{2,2}']", "['', 'x']", 'rewrite must be'),
        ("['{2}', '{2,2}']", "'{2}'", 'rewrite must be'),
        (
            "template = '^{spelled}:{{2}}'",
            'literal = \'^x\'\nflags = "DOTALL|MULTILINE"',
            'the same text',
        ),
        ('probe = "key_line"', 'probe = "LEADING_X"', 'stands for another home'),
        (
            'operations = ["finditer"]\n',
            'operations = ["finditer"]\n\n[[pattern]]\nliteral = \'^y\'\n'
            'sites = ["wiki.core.format.read"]\n'
            'rust = "wiki_format::patterns::LEADING_X"\nprobe = "LEADING_X"\n'
            'operations = ["match"]\n',
            'stands for another row',
        ),
    ],
    ids=[
        'key',
        'functions',
        'patterns',
        'field',
        'empty',
        'both',
        'neither',
        'crate',
        'path',
        'shape',
        'dropped probe',
        'no probe',
        'renamed',
        'split',
        'merged',
        'no text',
        'two texts',
        'no string',
        'empty text',
        'marker',
        'no json',
        'flags',
        'no site',
        'one site',
        'unprobed',
        'probed piece',
        'no piece',
        'unprobed operations',
        'unstated operations',
        'whole operations',
        'no operation',
        'unknown operation',
        'operation twice',
        'operation alone',
        'unprobed rewrite',
        'rewrite unchanged',
        'rewrite of nothing',
        'rewrite alone',
        'twice',
        'shared probe',
        'shared name',
    ],
)
def test_map_that_breaks_a_rule_is_refused(
    tmp_path: pathlib.Path,
    old: str,
    new: str,
    message: str,
) -> None:
    """A row is read only when it says where one thing of v1 lives, or why nowhere.

    A row with a home and a reason to have none says neither, and so does
    one with no home at all. A home under another name than v1's, in two
    places, or shared with another function is a decision, so its row
    says why. A public function and a pattern are what the differential
    runs, so each names its probe; a piece is run inside other patterns
    alone, so it names none. A pattern the probe answers for states the
    operations of ``re`` v1 calls on it, but one a caller gives whole, which
    the probe answers as a function, and a
    rewrite of a piece of its text is a pair of texts that differ. A pattern
    row states one text, where v1 names it, and no text twice. A map that
    keeps the rules comes back row by row, with a text marked as JSON
    decoded.
    """
    path = tmp_path / 'format_map.toml'
    assert old in _MAP
    path.write_text(_MAP.replace(old, new), encoding='utf-8')
    with pytest.raises(ValueError, match=message):
        formatmap.load(path)
    path.write_text(_MAP, encoding='utf-8')
    held = formatmap.load(path)
    assert held.functions == {
        'wiki.core.format.match_row': Home(
            rust=('wiki_format::index::match_row',),
            probe='match_row',
            dropped='',
            note='',
        ),
        'wiki.core.format.read': Home(
            rust=('wiki_format::frontmatter::Frontmatter::read_field',),
            probe='read',
            dropped='',
            note='A method of the block.',
        ),
        'wiki.core.format._Memo': Home(
            rust=(),
            probe='',
            dropped='The memo has no counterpart.',
            note='',
        ),
    }
    texts = [
        (pattern.form, pattern.text, pattern.flags) for pattern, _ in held.patterns
    ]
    assert texts == [
        ('literal', '^x', 'DOTALL|MULTILINE'),
        ('template', '^{spelled}:{{2}}', ''),
        ('literal', '[\ud800]', ''),
        ('literal', r'(?: .*\n)*', ''),
        ('template', '{pattern}', ''),
    ]
    assert [pattern.piece for pattern, _ in held.patterns] == [
        False,
        False,
        False,
        True,
        False,
    ]
    assert [home.operations for _, home in held.patterns] == [
        ('finditer',),
        ('search', 'match'),
        (),
        (),
        (),
    ]
    assert [home.rewrite for _, home in held.patterns] == [
        (),
        ('{2}', '{2,2}'),
        (),
        (),
        (),
    ]


def test_check_names_what_the_map_and_v1_do_not_share(tmp_path: pathlib.Path) -> None:
    """A difference between the map and v1 is reported from the side that holds it.

    The map of this module covers a listing with its three functions and
    its five texts. A function and a text that v1 gains have no row, a
    function and a text that v1 loses leave a row behind, a text that a
    second function comes to name has a row with the wrong sites, one that
    v1 comes to call another way has a row with the wrong operations, and
    a piece that v1 comes to run by itself has a row that still marks it.
    Each line spells what the map must state, a text as a row would.
    """
    path = tmp_path / 'format_map.toml'
    path.write_text(_MAP, encoding='utf-8')
    held = formatmap.load(path)
    functions = tuple(held.functions)
    patterns = tuple(pattern for pattern, _ in held.patterns)
    operations = {
        (pattern.form, pattern.text, pattern.flags): home.operations
        for pattern, home in held.patterns
    }
    assert formatmap.check(Listing(functions, patterns, operations), held) == []
    # v1 as it stands after a change: one function and one text more, one
    # function and one text fewer, a second site and a second operation of a
    # text that stays, and a piece handed to ``re`` whole
    gained = Pattern('literal', "it's\n", 'MULTILINE', ('wiki.core.format.new',))
    moved = Pattern('literal', '^x', 'DOTALL|MULTILINE', ('wiki.a', 'wiki.b'))
    listing = Listing(
        functions=('wiki.core.format.new', *functions[1:]),
        patterns=(
            gained,
            moved,
            patterns[2],
            dataclasses.replace(patterns[3], piece=False),
            patterns[4],
        ),
        operations={
            **operations,
            ('literal', '^x', 'DOTALL|MULTILINE'): ('search', 'finditer'),
        },
    )
    assert formatmap.check(listing, held) == [
        'function wiki.core.format.new: v1 has it, and the map has no row',
        'function wiki.core.format.match_row: the map has a row, and v1 has none',
        "pattern literal = '''\"it's\\n\"''', json = true, flags = \"MULTILINE\":"
        " v1 has it at ['wiki.core.format.new'], and the map has no row",
        'pattern literal = \'^x\', flags = "DOTALL|MULTILINE":'
        " its sites in v1 are ['wiki.a', 'wiki.b']",
        'pattern literal = \'^x\', flags = "DOTALL|MULTILINE":'
        " the operations v1 calls on it are ['search', 'finditer']",
        "pattern literal = '(?: .*\\n)*':"
        ' v1 hands it to re whole, and the row marks a piece',
        "pattern template = '^{spelled}:{{2}}':"
        ' the map has a row, and v1 has no such text',
    ]


# a row for a pattern of the loader v1 reads a block with
_LOADED = """
[[pattern]]
literal = '^(?:<<)$'
library = "yaml.resolver.Resolver.yaml_implicit_resolvers[tag:yaml.org,2002:merge]"
rust = "wiki_format::patterns::IMPLICIT_MERGE"
probe = "IMPLICIT_MERGE"
operations = ["match"]
"""


@pytest.mark.parametrize(
    argnames=('old', 'new', 'message'),
    argvalues=[
        (None, None, ''),
        ('library = ', 'sites = ["wiki.a"]\nlibrary = ', 'in place of sites'),
        (
            'library = "yaml.resolver.Resolver.yaml_implicit_resolvers[tag:yaml.org,2002:merge]"',
            'library = 1',
            'library must be a text',
        ),
        ("literal = '^(?:<<)$'", "template = '^(?:<<)$'", 'is a literal'),
        ('probe = "IMPLICIT_MERGE"', 'piece = true', 'is a literal'),
        (
            'rust = "wiki_format::patterns::IMPLICIT_MERGE"\nprobe = "IMPLICIT_MERGE"',
            'dropped = "No engine runs it."',
            'is a literal',
        ),
    ],
    ids=['kept', 'sites', 'not text', 'template', 'piece', 'dropped'],
)
def test_row_of_the_loader_names_where_the_loader_holds_its_text(
    tmp_path: pathlib.Path,
    old: Optional[str],
    new: Optional[str],
    message: str,
) -> None:
    """A pattern of the loader v1 reads with has no site in v1, so its row names the loader's.

    The row names where the installed loader holds the text in place of
    sites, and it is a literal with a home and no piece. The check of v1
    passes it by: the run of the probe holds it to the installed loader.
    """
    path = tmp_path / 'format_map.toml'
    text = _MAP + _LOADED
    if old is not None:
        assert old in text
        path.write_text(text.replace(old, new or ''), encoding='utf-8')
        with pytest.raises(ValueError, match=message):
            formatmap.load(path)
        return
    path.write_text(text, encoding='utf-8')
    held = formatmap.load(path)
    loaded = held.patterns[-1][0]
    assert loaded.sites == ()
    assert loaded.library.endswith('[tag:yaml.org,2002:merge]')
    listing = Listing(
        tuple(held.functions),
        tuple(pattern for pattern, _ in held.patterns if not pattern.library),
        {
            (pattern.form, pattern.text, pattern.flags): home.operations
            for pattern, home in held.patterns
            if not pattern.library
        },
    )
    assert formatmap.check(listing, held) == []


@_needs_git
@pytest.mark.parametrize(
    argnames=('broken', 'code', 'message'),
    argvalues=[
        (None, 0, 'format_map.toml: covers the'),
        ('row', 1, 'function wiki.core.format.quote: v1 has it'),
        ('rule', 2, 'names a home'),
    ],
    ids=['committed', 'row', 'rule'],
)
def test_formatmap_command_holds_the_committed_map_to_v1(
    tmp_path: pathlib.Path,
    capsys: pytest.CaptureFixture[str],
    monkeypatch: pytest.MonkeyPatch,
    broken: str,
    code: int,
    message: str,
) -> None:
    """The committed map covers v1 at the oracle commit, and the command says so.

    The command walks v1's sources as git holds them at the oracle commit
    and holds the committed map to them: it exits 0. A map that lacks the
    row of one function is exit 1 with the finding printed, which is what
    a sync meets when v1 gains a function. A map that breaks a rule cannot
    be held to anything, so the command refuses it with exit 2.
    """
    text = formatmap.PATH.read_text(encoding='utf-8')
    row = (
        '[function."wiki.core.format.quote"]\n'
        'rust = "wiki_format::frontmatter::scalar::quote"\n'
        'probe = "quote"\n'
    )
    assert row in text
    changes = {'row': '', 'rule': row.replace('probe', 'dropped')}
    if broken is not None:
        changed = tmp_path / formatmap.PATH.name
        changed.write_text(text.replace(row, changes[broken]), encoding='utf-8')
        monkeypatch.setattr(formatmap, 'PATH', changed)
    # the command as a sync runs it
    if code == 2:
        with pytest.raises(SystemExit) as refused:
            cli.main(['formatmap'])
        assert refused.value.code == 2
    else:
        assert cli.main(['formatmap']) == code
    printed = capsys.readouterr()
    assert message in (printed.err if code == 2 else printed.out)
