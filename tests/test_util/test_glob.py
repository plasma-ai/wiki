"""Test the ``wiki.util.glob`` module."""

from __future__ import annotations

import subprocess
import sys

import pytest

from tests._helpers import _env
from wiki.util.glob import translate

__all__ = [
    'test_translate_matching',
    'test_translate_misses_a_long_candidate_at_once',
]

# a probe that matches a glob against a long candidate it misses
_MISSES = """
import sys

from wiki.util.glob import translate

pattern, candidate = sys.argv[1:]
sys.exit(translate(pattern).match(candidate))
"""


@pytest.mark.parametrize(
    argnames=('pattern', 'candidate', 'matches'),
    argvalues=[
        # a bare name floats to any depth; matching is full-match only
        ('*.tmp', 'x.tmp', True),
        ('*.tmp', 'a/b/x.tmp', True),
        ('*.tmp', 'a/x.tmpz', False),
        ('foo*', 'foo/bar', False),
        # a leading '/' anchors at the root; '/' in the body anchors too
        ('/scratch.md', 'scratch.md', True),
        ('/scratch.md', 'a/scratch.md', False),
        ('a/b', 'a/b', True),
        ('a/b', 'x/a/b', False),
        # one trailing '/' strips; the remainder floats like a bare name
        ('vendor/', 'vendor', True),
        ('vendor/', 'a/vendor', True),
        # whole-segment '**' forms
        ('**/build', 'build', True),
        ('**/build', 'a/b/build', True),
        ('a/**/b', 'a/b', True),
        ('a/**/b', 'a/x/y/b', True),
        ('vendor/**', 'vendor/x', True),
        ('vendor/**', 'vendor', False),
        # segment wildcards never cross '/'; embedded '**' collapses to '*'
        ('temp?', 'temp1', True),
        ('temp?', 'temp22', False),
        ('a**b', 'axxb', True),
        ('a**b', 'a/b', False),
        # fnmatch-style classes; an unmatched '[' is a literal '['
        ('[ab]*', 'alpha', True),
        ('[!a]*', 'alpha', False),
        ('[x', '[x', True),
        # a class never matches '/'; a reversed range matches nothing
        ('a[!b]c', 'axc', True),
        ('a[!b]c', 'a/c', False),
        ('a[.-0]c', 'a.c', True),
        ('a[.-0]c', 'a/c', False),
        ('[z-a]', 'q', False),
        ('[!z-a]', 'q', True),
        ('[a&&b]', '&', True),
        # a leading '^' in a class is a literal caret, never a negation
        ('[^a]', '^', True),
        ('[^a]', 'a', True),
        ('[^a]', 'b', False),
        # matching is case-sensitive
        ('Vendor', 'vendor', False),
        # a run of stars matches wherever its chunks fit, in order
        ('*a*b*c', 'xaybzc', True),
        ('*a*b*c', 'xcybza', False),
        ('*ab*ab', 'abab', True),
        ('*ab*ab', 'aab', False),
        ('a*?b*[cd]e', 'axbbde', True),
        ('a*?b*[cd]e', 'abde', False),
        ('*a*', 'x/a', True),
        ('*a*', 'xa/y', False),
        # a run of folders is never empty and never spans a newline
        ('a/**/b', 'a/x\ny/b', False),
        ('a/**/b', 'a/x/b\n/b', False),
        ('a/**', 'a/x\ny', False),
        ('**/b', '/b', False),
        ('**/b', '//b', True),
        ('*\n*/b', 'x\ny/b', True),
        ('**/a/**/b', 'a/x\ny/b', False),
        ('**/a/**/b', 'a/x/b\n/b', False),
        ('**/*/**/b', 'x/\n/y/b', True),
        ('**/a/**/b', 'a//b', False),
        ('**/a/**/b', 'a///b', True),
        ('**/a/**', 'x/a/b\nc', False),
        ('**/a/**/b', '/a/b', False),
        # runs of folders match wherever their segments fit, in order
        ('**/a/**/b/**/c', 'x/a/y/b/z/c', True),
        ('**/a/**/b/**/c', 'x/b/y/a/z/c', False),
        ('a/**/a/**/b', 'a/a/b', True),
        ('a/**/a/**/b', 'a/b', False),
        ('**/a/**/b/**', 'x/a/y/b/z/c', True),
        ('**/a/**/b/**', 'a/b/', False),
        ('**/a/**/b/**', 'a/b//', True),
        ('**/a/**/*/**', 'a/x/\n/y', True),
        ('**/a/**/b/**', 'a/b/one\ntwo', False),
    ],
    ids=[
        'floating-root',
        'floating-nested',
        'floating-full-match',
        'star-never-crosses-slash',
        'anchored-root-hit',
        'anchored-root-miss',
        'anchored-nested-hit',
        'anchored-nested-miss',
        'trailing-slash-root',
        'trailing-slash-floats',
        'leading-doublestar-root',
        'leading-doublestar-deep',
        'middle-doublestar-empty',
        'middle-doublestar-deep',
        'trailing-doublestar-inside',
        'trailing-doublestar-not-self',
        'question-hit',
        'question-miss',
        'embedded-doublestar-collapses',
        'embedded-doublestar-no-slash',
        'class',
        'negated-class',
        'unmatched-bracket-literal',
        'negated-class-hit',
        'negated-class-no-slash',
        'straddling-range-hit',
        'straddling-range-no-slash',
        'reversed-range-never-matches',
        'negated-reversed-range-matches-any',
        'set-operations-literal',
        'caret-class-holds-the-caret',
        'caret-class-holds-its-member',
        'caret-class-misses-another',
        'case-sensitive',
        'stars-in-order',
        'stars-out-of-order',
        'stars-overlapping-chunks',
        'stars-too-short',
        'stars-around-classes',
        'stars-around-classes-too-short',
        'stars-in-the-last-segment',
        'stars-never-cross-slash',
        'folders-never-span-a-newline',
        'folders-before-a-newline-segment',
        'rest-never-spans-a-newline',
        'folders-never-empty',
        'folders-of-an-empty-segment',
        'segment-holds-a-newline',
        'two-folder-runs-never-span-a-newline',
        'two-folder-runs-before-a-newline-segment',
        'folders-can-start-after-a-newline-segment',
        'one-empty-folder',
        'two-empty-folders',
        'folders-and-rest-never-span-a-newline',
        'two-folder-runs-never-empty',
        'folders-in-order',
        'folders-out-of-order',
        'folders-overlapping-segments',
        'folders-too-shallow',
        'folders-with-a-trailing-subtree',
        'empty-trailing-subtree',
        'slash-in-trailing-subtree',
        'rest-can-start-after-a-newline-segment',
        'newline-in-trailing-subtree',
    ],
)
def test_translate_matching(pattern: str, candidate: str, matches: bool) -> None:
    """The translated glob matches exactly the documented glob shapes.

    Behavior is asserted by probing root-relative candidate paths, so the
    table reads as the matching contract rather than pinning the parts
    (the doctests pin those).
    """
    assert translate(pattern).match(candidate) is matches


@pytest.mark.parametrize(
    argnames=('pattern', 'candidate'),
    argvalues=[
        ('*a' * 10 + '*b', 'a' * 60),
        ('**/a/' * 14 + 'b/c', 'a/' * 10_000 + 'c'),
    ],
    ids=['stars-in-a-segment', 'runs-of-folders'],
)
def test_translate_misses_a_long_candidate_at_once(
    pattern: str,
    candidate: str,
) -> None:
    """A glob of many stars or many runs of folders misses a long candidate at once.

    In the folder case the final segment matches, so the runs must be
    tried before the missing ``b`` rules the path out. A child process
    bounds the wait if a match backtracks or scans each suffix in turn.
    """
    result = subprocess.run(
        [sys.executable, '-c', _MISSES, pattern, candidate],
        capture_output=True,
        text=True,
        env=_env(),
        timeout=10,
    )
    assert result.returncode == 0, result.stderr
