"""Functions for gitignore-style glob patterns."""

from __future__ import annotations

import re
from typing import Optional

__all__ = []

# the parts a whole-segment '**' becomes: a run of whole folders, possibly
# none, and, trailing, the rest of the path
_FOLDERS = '**/'
_REST = '/**'


class Glob:
    r"""A gitignore-style glob, matched against a path a segment at a time.

    The candidate is a root-relative POSIX path, split at each ``/``.
    :attr:`parts` lists what the glob matches, in order: ``'**/'`` for a
    run of whole folders, possibly none, which a ``**`` segment other
    than the last spans; ``'/**'`` for the rest of the path, which a
    trailing ``**`` spans; and the regex source of each other segment of
    the glob, which matches one segment of the path whole. A run's text
    is never empty and spans no segment that holds a newline.

    A glob with at most one run of folders matches by one regex of its
    parts, which has one run to place and so judges a path at once. One
    with more keeps the set of segments its next part can start at, so it
    judges each part once at each place, where a regex would backtrack
    through every way to place the runs.
    """

    #: what the glob matches, in order: ``'**/'``, ``'/**'``, or the regex
    #: source of one segment
    parts: tuple[str, ...]

    def __init__(self: Glob, parts: tuple[str, ...]) -> None:
        """Bind ``parts`` and compile the regex of each segment."""
        self.parts = parts
        # each segment's full match, and None for a run
        self._segments = [
            None if part in (_FOLDERS, _REST) else re.compile(part).fullmatch
            for part in parts
        ]
        # the regex of the parts, where it has at most one run of folders to
        # place: a '/' follows each segment but the last
        self._regex = None
        if parts.count(_FOLDERS) <= 1:
            source = ''
            for index, part in enumerate(parts):
                if (index > 0) and (parts[index - 1] not in (_FOLDERS, _REST)):
                    source += '/'
                source += {_FOLDERS: '(?:.+/)?', _REST: '.+'}.get(part, part)
            self._regex = re.compile(rf'\A{source}\Z')

    def match(self: Glob, candidate: str) -> bool:
        r"""Return whether the glob matches all of ``candidate``.

        >>> translate('a/**/b').match('a/x/y/b')
        True
        >>> translate('a/**/b/**/c').match('a/x\ny/b/c')
        False
        """
        if self._regex is not None:
            return self._regex.match(candidate) is not None
        return self._reach(candidate)

    def __repr__(self: Glob) -> str:
        """Return the glob's parts."""
        return f'Glob({self.parts!r})'

    def _reach(self: Glob, candidate: str) -> bool:
        """Return whether the glob matches all of ``candidate``, a segment at a time."""
        segments = candidate.split('/')
        count = len(segments)
        # a glob that ends in a segment matches only where that segment
        # matches the last of the path, which most paths fail at once
        last = self._segments[-1]
        if (last is not None) and (not last(segments[-1])):
            return False
        # the index of the segment the next part starts at, past the '/'
        # before it, or count once a part has reached the end of the path
        places = {0}
        for part, fullmatch in zip(self.parts, self._segments, strict=True):
            if fullmatch is not None:
                reached = {
                    start + 1
                    for start in places
                    if (start < count) and fullmatch(segments[start])
                }
            else:
                # '**/' can skip all folders or end at any slash; a trailing
                # '**' must take non-empty text through the last segment
                reached = places.copy() if part == _FOLDERS else set()
                stop = count - 1 if part == _FOLDERS else count
                # the first start since a newline reaches every end a later
                # one can; even two empty segments span a slash
                first = None
                for end in range(stop):
                    if '\n' in segments[end]:
                        first = None
                        continue
                    if (first is None) and (end in places):
                        first = end
                    if (first is not None) and ((end > first) or segments[first]):
                        reached.add(end + 1)
            if not reached:
                return False
            places = reached
        return count in places


def translate(pattern: str, /) -> Glob:
    r"""Translate a gitignore-style glob into a :class:`Glob`.

    The candidate is a root-relative POSIX path. One trailing ``/`` is
    stripped first (gitignore paste-friendliness); a leading ``/`` is
    stripped and anchors the pattern at the root; a remainder containing
    ``/`` is anchored, while a bare name floats -- it matches its single
    segment at any depth (so ``vendor/`` floats like ``vendor``, git's
    rule). A whole segment of ``**`` spans directories (leading
    ``**/x`` and middle ``a/**/b`` optionally, trailing ``a/**``
    matching everything strictly inside ``a``, never ``a`` itself);
    within any other segment ``*``, ``?``, and ``[...]`` never match
    ``/`` (a reversed range, ``[z-a]``, matches nothing -- git's rule),
    and an embedded ``**`` (``a**b``) collapses to ``*``. Translation is
    total -- any input yields a valid glob; validation is the caller's
    job.

    >>> translate('*.tmp')
    Glob(('**/', '[^/]*\\.tmp'))
    >>> translate('/scratch.md')
    Glob(('scratch\\.md',))
    >>> translate('vendor/')
    Glob(('**/', 'vendor'))
    >>> translate('a/b')
    Glob(('a', 'b'))
    >>> translate('**/build')
    Glob(('**/', 'build'))
    >>> translate('a/**/b')
    Glob(('a', '**/', 'b'))
    >>> translate('vendor/**')
    Glob(('vendor', '/**'))
    >>> translate('a**b')
    Glob(('**/', 'a[^/]*b'))
    >>> translate('**/**/x').parts == translate('**/x').parts
    True
    >>> translate('file?.[ch]')
    Glob(('**/', 'file[^/]\\.[ch]'))
    >>> translate('[!a]/[]x]')
    Glob(('(?!/)[^a]', '[]x]'))
    >>> translate('[z-a]')
    Glob(('**/', '(?!)'))
    """
    # strip one trailing '/' (the file/dir distinction buys nothing
    # under the subtree rule, so a pasted gitignore line just works)
    if pattern.endswith('/'):
        pattern = pattern[:-1]
    # anchoring (git's rule): a leading '/' is stripped and anchors the
    # pattern at the root; otherwise a pattern containing '/' is
    # anchored and a bare name floats to any depth
    if pattern.startswith('/'):
        pattern = pattern[1:]
        floating = False
    else:
        floating = '/' not in pattern
    # walk the segments: a whole-segment '**' becomes a run of folders
    # attached to what follows (or everything strictly inside the prefix
    # when trailing), so it never leaks into a same-segment wildcard
    parts = [_FOLDERS] if floating else []
    segments = pattern.split('/')
    # collapse a run of '**' segments to one: consecutive directory runs
    # describe the same language
    segments = [
        segment
        for index, segment in enumerate(segments)
        if segment != '**' or index == 0 or segments[index - 1] != '**'
    ]
    for index, segment in enumerate(segments):
        if segment == '**':
            parts.append(_REST if index == len(segments) - 1 else _FOLDERS)
        else:
            parts.append(_translate_segment(segment))
    return Glob(tuple(parts))


def literal(pattern: str, /) -> Optional[tuple[str, bool]]:
    """Return a wildcard-free pattern's text and whether it floats.

    A pattern holding no ``*``, ``?``, or ``[`` translates
    (:func:`translate`) to its own escaped text, so it matches by string
    equality and a caller can key a lookup on it instead of running the
    glob: an anchored pattern matches the candidate equal to its text,
    and a floating one the candidate whose last segment is its text, at
    the root or below a non-empty parent path that holds no newline (a
    run of folders is never empty and never spans one). The text
    is the pattern without its one trailing ``/`` and its leading ``/``.
    Returns ``None`` for a pattern holding a wildcard.

    >>> literal('/scratch.md')
    ('scratch.md', False)
    >>> literal('a/b/')
    ('a/b', False)
    >>> literal('vendor/')
    ('vendor', True)
    >>> literal('*.tmp') is None
    True
    """
    if any(char in pattern for char in '*?['):
        return None
    # strip the trailing and leading '/' and settle anchoring as translate does
    if pattern.endswith('/'):
        pattern = pattern[:-1]
    if pattern.startswith('/'):
        return pattern[1:], False
    return pattern, '/' not in pattern


# ------ helper functions


def _translate_segment(segment: str, /) -> str:
    """Translate one path segment's fnmatch-style wildcards to regex source.

    ``*`` and ``?`` match within the segment (never ``/``), ``[...]`` is
    an fnmatch-style class that likewise never matches ``/`` (``!``
    first negates, ``]`` first is literal, an unmatched ``[`` is a
    literal ``[``, a reversed range matches nothing), an embedded ``**``
    collapses to ``*``, and everything else is escaped literally.
    Adapted from the stdlib `fnmatch
    <https://github.com/python/cpython/blob/main/Lib/fnmatch.py>`_
    translator, which also matches each star but the last in an atomic
    group, so a run of stars matches in time linear in the name.
    """
    # collapse an embedded '**' run to '*' ('**' only spans whole segments)
    segment = re.sub(r'\*{2,}', '*', segment)
    # the source of the text before the first star, then of the text after
    # each star
    pieces = ['']
    result = ''
    index = 0
    while index < len(segment):
        char = segment[index]
        if char == '*':
            pieces[-1] = result
            pieces.append('')
            result = ''
            index += 1
        elif char == '?':
            result += '[^/]'
            index += 1
        elif char == '[':
            # scan for the closing ']', honoring the fnmatch quirks: a
            # leading '!' negates, a ']' directly after it is literal
            end = index + 1
            if (end < len(segment)) and (segment[end] == '!'):
                end += 1
            if (end < len(segment)) and (segment[end] == ']'):
                end += 1
            while (end < len(segment)) and (segment[end] != ']'):
                end += 1
            if end >= len(segment):
                # unmatched '[' is a literal '['
                result += r'\['
                index += 1
            else:
                stuff = segment[index + 1 : end]
                if '-' not in stuff:
                    stuff = stuff.replace('\\', r'\\')
                    spans_sep = False
                else:
                    # split the contents on range separators (a '-' first,
                    # or first after '!', is literal), then merge reversed
                    # ranges away -- invalid regex; git matches nothing
                    chunks = []
                    sep = index + 3 if segment[index + 1] == '!' else index + 2
                    start = index + 1
                    while True:
                        sep = segment.find('-', sep, end)
                        if sep < 0:
                            break
                        chunks.append(segment[start:sep])
                        start = sep + 1
                        sep = sep + 3
                    chunk = segment[start:end]
                    if chunk:
                        chunks.append(chunk)
                    else:
                        chunks[-1] += '-'
                    for k in range(len(chunks) - 1, 0, -1):
                        if chunks[k - 1][-1] > chunks[k][0]:
                            chunks[k - 1] = chunks[k - 1][:-1] + chunks[k][1:]
                            del chunks[k]
                    # a surviving range straddling '/' would cross segments
                    spans_sep = any(
                        chunks[k - 1][-1] < '/' < chunks[k][0]
                        for k in range(1, len(chunks))
                    )
                    # escape backslashes and hyphens (range-forming ones
                    # excepted) against regex set difference ('--')
                    stuff = '-'.join(
                        chunk.replace('\\', r'\\').replace('-', r'\-')
                        for chunk in chunks
                    )
                if not stuff:
                    # a reversed range merges to nothing: match nothing
                    result += '(?!)'
                elif stuff == '!':
                    # a negated nothing: any single non-separator character
                    result += '[^/]'
                else:
                    # escape reserved regex set operations ('&&', '~~', '||')
                    stuff = re.sub(r'([&~|])', r'\\\1', stuff)
                    if stuff.startswith('!'):
                        stuff = '^' + stuff[1:]
                    elif stuff.startswith(('^', '[')):
                        stuff = '\\' + stuff
                    # a class never matches '/' (git's rule): a negated set
                    # would otherwise admit it, as would a straddling range
                    if stuff.startswith('^') or spans_sep:
                        result += f'(?!/)[{stuff}]'
                    else:
                        result += f'[{stuff}]'
                index = end + 1
        else:
            result += re.escape(char)
            index += 1
    pieces[-1] = result
    # every character matcher takes one character, so a star between two
    # pieces matches up to the piece's first place, in an atomic group no
    # later failure re-enters: leaving the rest of the name widest, the first
    # place matches wherever any does, and a run of stars never backtracks
    # through every way to split the name; the last star takes the rest
    if len(pieces) == 1:
        return pieces[0]
    head, *middle, tail = pieces
    stars = ''.join(f'(?>[^/]*?{piece})' for piece in middle)
    return f'{head}{stars}[^/]*{tail}'
