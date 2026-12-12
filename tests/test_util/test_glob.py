"""Test the ``wiki.util.glob`` module."""

from __future__ import annotations

import re
import subprocess
import sys

import pytest

from wiki.util.glob import translate

__all__ = [
    'test_translate_matching',
    'test_translate_matches_a_run_of_stars_in_linear_time',
]

# a probe that matches a segment of many stars against a long name it misses
_STARS = """
import re

from wiki.util.glob import translate

assert re.match(translate('*a' * 10 + '*b'), 'a' * 60) is None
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
    ],
)
def test_translate_matching(pattern: str, candidate: str, matches: bool) -> None:
    """The compiled translation matches exactly the documented glob shapes.

    ``translate`` returns anchored regex source; behavior is asserted by
    compiling and probing root-relative candidate paths, so the table
    reads as the matching contract rather than pinning regex bytes (the
    doctests pin those).
    """
    assert bool(re.match(translate(pattern), candidate)) is matches


def test_translate_matches_a_run_of_stars_in_linear_time() -> None:
    """A segment of many stars misses a long name at once.

    Each star but the last matches up to its chunk's first place, in a
    group no later failure re-enters, so ``*a`` ten times and then ``*b``
    fails against sixty ``a`` at once, rather than backtracking through
    every way to split the name, as it would for an exclude pattern on
    every page the walk judges. The probe runs in a child process, so a
    regression fails the test at its timeout rather than stalling the
    suite.
    """
    result = subprocess.run(
        [sys.executable, '-c', _STARS],
        capture_output=True,
        text=True,
        timeout=10,
    )
    assert result.returncode == 0, result.stderr
