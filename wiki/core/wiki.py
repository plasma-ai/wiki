"""Implements ``Wiki`` class."""

from __future__ import annotations

import datetime as dt
import difflib
import errno
import functools
import hashlib
import http.client
import itertools
import json
import logging
import operator
import os
import pathlib
import re
import stat
import subprocess
import typing
import unicodedata
import urllib.request
import zoneinfo
import zoneinfo._common
import zoneinfo._tzpath
from collections.abc import Iterable, Iterator
from typing import Any, Literal, Optional, Union

import wiki.exceptions
import wiki.util
from wiki.constants import (
    OFFLINE_MODE,
    WIKI_CACHE,
    WIKI_CONFIG_DIR,
    WIKI_DIR,
    WIKI_FREEZE_TIME,
    WIKI_INDEX,
    WIKI_SETTINGS,
)
from wiki.exceptions import (
    PageDecodeError,
    _IndexLinkError,
    _NotRegularFileError,
    _PluginChecksumError,
    _SymlinkError,
)
from wiki.typing import Link, PathLike
from wiki.util.filesystem import LinkIdentity
from wiki.util.git import GitInputs
from wiki.util.str import diagnostic

from . import _obsidian, _search, _tzif, format
from ._obsidian import (
    _APP_DEFAULTS,
    _BUNDLED_PLUGIN_ASSETS,
    _BUNDLED_PLUGIN_DIR,
    _BUNDLED_PLUGINS,
    _OBSIDIAN_PLUGIN_DIGESTS,
    _OBSIDIAN_PLUGINS,
    _TEMPLATE_DIR,
)
from .event import Event

__all__ = ['Wiki']

# bounds the plugin-asset fetch in _download; ample for the kilobyte-scale
# release assets, small enough that a dead network fails the run fast
_TIMEOUT_SECONDS = 10

# how long after its stamp a file's last write still counts as the write that
# stamped it: a run takes one stamp as it starts, and its writes land after
_STAMP_GRACE = dt.timedelta(seconds=60)

# the one form WIKI_FREEZE_TIME takes: an RFC 3339 date-time with a capital T
# and Z, no leap second, and at most the microseconds of the clock it replaces
_PINNED_INSTANT = re.compile(
    r'[0-9]{4}-[0-9]{2}-[0-9]{2}'
    r'T(?:[01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](?:\.[0-9]{1,6})?'
    r'(?:Z|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9])'
)

# the UTC years a WIKI_FREEZE_TIME instant may fall in: a zone shifts an
# instant by under a day, so every rendering stays within the years 1000 to
# 9999, where the calendar holds it and %Y is four digits on every platform
_PINNED_YEARS = (1001, 9998)

# the timestamp.format directives: each renders a fixed-width number, the
# offset or a percent sign, alike on every platform
_STAMP_DIRECTIVES = ('%Y', '%m', '%d', '%H', '%M', '%S', '%z', '%%')

# the longest timestamp.format, in characters: far above any real format, and
# far below the size at which a regex engine with a smaller limit than
# Python's refuses the pattern built to read a stamp back, so every reader of
# the wiki takes it (documented, so a change here is a breaking change)
_STAMP_FORMAT_MAX = 1_024

# what opens on a digit: a parser takes two digits straight after %z for the
# offset's seconds wherever the rest still parses, so none of these follows it
_STAMP_DIGITS = ('%Y', '%m', '%d', '%H', '%M', '%S', *'0123456789')

# the instants an authored timestamp.format must read back -- a misread
# regroups digits, which %m and %d allow only on nonzero ones: so the month,
# day, minute and second hold two nonzero digits in every zone, and the
# hours sit twelve apart, so one of the two opens on a nonzero digit
_STAMP_PROBES = (
    dt.datetime(2023, 11, 25, 22, 14, 56, tzinfo=dt.UTC),
    dt.datetime(2023, 12, 13, 10, 12, 34, tzinfo=dt.UTC),
)

# soft ceiling for a folded frontmatter desc: past it lint notes the page,
# since every map row and parent index link reproduces the whole desc
_DESC_NOTE_CHARS = 500

# how much of a wrong settings value an error prints before cutting it: one
# standard terminal width, so the value alone never wraps the error
_VALUE_CHARS = 80

# closing words shared by the index merge driver's repair hints, which it
# plants above the first conflict marker (_assets/git/merge_index.sh)
_MERGE_HINT_TAIL = 'delete this line when resolving -->'

# the marker line _conflict_marker_lines scans for, shape documented there
_CONFLICT_MARKER = re.compile(r'^(<{7,}|>{7,})( |$)')

# the path lint asks git about to learn whether the wiki's pages are mapped
# to the merge driver: a page name in the wiki root, which need not exist
_PAGE_PROBE = 'page.md'

# a folder's indexed entries, sorted: the child folders the walk descends
# into and the files it indexes, each judged once against the exclusions
_Listing = tuple[list[pathlib.Path], list[pathlib.Path]]

# one step of a walk: a non-excluded folder with the non-excluded files it holds
_WalkStep = tuple[pathlib.Path, list[pathlib.Path]]

# the symlinks each repository's index holds below a folder that holds a .git,
# by the folder, each link by its device and inode; or the line git failed with
_IndexLinks = dict[pathlib.Path, Union[frozenset[tuple[int, int]], str]]

# the remedy a refused link on a path that names the wiki ends with, {target}
# where the link leads: a clone's committed link leads where the clone chose,
# and the user's own is passed by the wiki's real path, or by a working folder
# entered by it, which holds no link; the target is the clone's text, so its
# repr shows a line end or an escape sequence in it as text
_REAL_PATH_REMEDY = (
    'This link leads to {target!r}; if you made it, name the wiki by its real'
    ' path, or enter its folder with `cd -P`'
)
# the remedy a refused link below the wiki's root ends with
_SHARE_REMEDY = 'Share a folder through a symlink git does not track'

# the malformed-frontmatter reasons the planners keep a page as written for:
# a body that is valid YAML but not a key: value mapping (a bare sentence, a
# list), a mapping whose keys open off column 0 (a flow or indented mapping),
# and a block whose byte-level repair would leave it invalid
_NONMAPPING = 'not a key: value mapping'
_UNADDRESSABLE = 'keys are not column-0 key: value lines'
_UNREPAIRABLE = 'its repair would break the YAML'

# the relative_link finding's body, emitted for a prefixed in-root target and
# for an outside miss the page's folder resolves, so both spell it identically
_RELATIVE_LINK_TEXT = "points inside the wiki through './' or '../'"

# the remedy for a backslash a double-quoted scalar reads as an escape
_ESCAPE_ADVICE = (
    'a backslash starts an escape inside double quotes, so write LaTeX in'
    ' single quotes or a block scalar, or double each backslash'
)

# the remedy lint appends to an invalid_yaml finding, per
# cause (see format.frontmatter_issues)
_YAML_ADVICE = {
    'parse': 'a strict reader drops the whole block, so quote or rewrite the value',
    'escape': _ESCAPE_ADVICE,
    'nonmapping': 'no strict reader finds key: value pairs in it',
    'nonscalar_key': 'the wiki reads the block by its line grammar alone',
    'duplicate_key': (
        'a strict reader rejects the block or keeps the last copy, the wiki'
        ' reads the first'
    ),
}

# the frontmatter fields whose value is text the generated surfaces copy: the
# H1 and the parent's row
_TEXT_FIELDS = ('name', 'title', 'desc', 'category')

# str.is* predicates a policy may require (applied to the name minus allow chars)
_NAMING_PREDICATES = {
    'ascii': str.isascii,
    'alpha': str.isalpha,
    'alphanum': str.isalnum,
    'identifier': str.isidentifier,
}
# field defaults a preset or settings.json naming block is overlaid onto
_NAMING_DEFAULTS = {
    'validate': [],
    'allow': '',
    'deny': '',
    'pattern': None,
    'min_length': None,
    'max_length': None,
    'leading_digits': True,
    'reserved': [],
}


class Wiki:
    """Base class for structured wikis.

    Provides ``init``, ``update_config``, ``read``, ``search``,
    ``match``, ``update``, ``new``, ``lint``, ``map``, and
    ``canonicalize_index`` operations
    for a folder-based wiki with ``_index.md`` files.

    Instances are one-shot: policy (settings, naming, timestamps) and
    the root display name are cached per instance, so a long-lived host
    constructs a fresh ``Wiki`` per operation rather than holding one
    across mutations of the wiki.

    Each operation a host calls from outside a run is one run of the
    format functions (:func:`~wiki.core.format.run_scoped`): the
    frontmatter blocks it composes and the values it judges for quoting
    are memoized for the run and freed when it returns or raises, so a
    host that runs many operations on one instance, or in one process,
    holds one run's working set at a time and no memo between
    operations.
    """

    path_sep: str = '/'
    index_delimiter: str = '***'
    category_order: Optional[list[str]] = None
    #: the keys ``.wiki/settings.json`` may hold: each block with the keys
    #: read inside it; a key outside the table draws a settings warning, so
    #: a subclass that reads a key of its own lists it here
    settings_keys: dict[str, tuple[str, ...]] = {
        'naming': tuple(_NAMING_DEFAULTS),
        'timestamp': ('timezone', 'format'),
        'map': ('desc_limit', 'indent', 'ellipsis'),
        'titles': ('required',),
        'lint': ('strict',),
        'exclude': ('patterns',),
        'links': ('external',),
    }

    def __init__(self: Wiki, path: PathLike) -> None:
        """Initialize the wiki manager.

        Args:
            path: Path to the wiki root directory.

        """
        # keep the path the resolver selected for the check of its symlinks
        self._named_root = pathlib.Path(path).expanduser().absolute()
        self._root = self._named_root.resolve()
        #: diagnostics the host's resolver recorded before handing the
        #: instance out -- typed notes a machine consumer (``lint --json``)
        #: folds into its report beside the engine's own
        self.resolver_notices: list[Event] = []
        # the verdict on each folder the link scan has climbed through: the
        # wiki rooted there, or None for a plain folder, judged once per instance
        self._link_wikis: dict[pathlib.Path, Optional[Wiki]] = {}
        # whether an enclosing operation has said the settings warnings and
        # settled the marker, so the operation it runs inside repeats neither
        self._settings_warned = False
        # whether an enclosing operation has refused an index the walk of the
        # root refuses, so the operation it runs inside walks for none
        self._unwalkable_refused = False
        # the root's walk that refusal took, for the counts refresh of the
        # operation it runs inside; None when the walk failed
        self._unwalkable_walk: Optional[list[_WalkStep]] = None
        # the notices of a walk taken before the run may say them, held for
        # it to say later; None says each as it comes
        self._held_notices: Optional[list[Event]] = None

    @functools.cached_property
    def _root_name(self: Wiki) -> str:
        """Return the root display name from frontmatter.

        Falls back to the root folder name if the root index does not
        exist yet. Caching is safe because every flow reads this only
        once the root index holds its final name: init primes the cache
        from the root index it holds in memory before its walk and plan
        read it, and an update run's plan reads disk before apply
        rewrites it -- were a read to land before the root index exists,
        the cache would silently pin the folder-name fallback.
        """
        root_index = self._root / WIKI_INDEX
        if root_index.exists():
            text = self._read_text(root_index)
        else:
            return self._root.name
        return self._root_name_in(text)

    def _root_name_in(self: Wiki, text: str) -> str:
        """Return the root display name the root index text ``text`` gives."""
        frontmatter, _, _ = format.parse_index(text, delimiter=self.index_delimiter)
        if result := format.read_frontmatter_name(frontmatter):
            return result
        return self._root.name

    @functools.cached_property
    def _settings(self: Wiki) -> dict:
        """Return the per-wiki settings overlay from ``.wiki/settings.json``.

        Returns an empty dict when the file is absent. Raises ``ValueError``
        on a file that cannot be read, text that is not strict JSON (see
        :func:`wiki.util.json.strict_loads`) or a non-object top level,
        since the file is user-editable input that should fail loudly
        rather than be ignored.
        """
        return self._read_settings() or {}

    def _read_settings(self: Wiki) -> Optional[dict]:
        """Read the settings from disk, returning None for an absent file."""
        path = self._root / WIKI_SETTINGS
        # NOTE: only a path that holds nothing is an absent file -- one the
        #   filesystem cannot reach (a symlink loop, an unsearchable folder)
        #   is unreadable, never read as all defaults
        try:
            text = wiki.util.fs.read_regular(path, encoding='utf-8')
        except FileNotFoundError:
            return None
        except _NotRegularFileError as e:
            raise _unreadable_settings_error('not a regular file') from e
        except OSError as e:
            raise _unreadable_settings_error(e.strerror) from e
        except UnicodeDecodeError as e:
            raise _malformed_json_error(WIKI_SETTINGS, e) from e
        if text.startswith('\ufeff'):
            raise _unreadable_settings_error(
                'it starts with a byte-order mark; remove the mark'
            )
        # parse the text as strict JSON
        try:
            result = wiki.util.json.strict_loads(text)
        except ValueError as e:
            raise _malformed_json_error(WIKI_SETTINGS, e) from e
        if not isinstance(result, dict):
            raise ValueError(f'{WIKI_SETTINGS} must be a JSON object.')
        return result

    def _refuse_changed_settings(self: Wiki) -> None:
        """Refuse to write a plan under settings another writer has changed."""
        # A restore's {} and init's explicit naming defaults agree. Compare
        # JSON with sorted keys so key order is immaterial and a boolean
        # and a number such as 1 stay distinct.
        current = self._read_settings()
        defaults = {'naming': _NAMING_DEFAULTS}
        if (current is None) or (
            json.dumps(defaults | current, sort_keys=True)
            != json.dumps(defaults | self._settings, sort_keys=True)
        ):
            raise ValueError(
                f'{WIKI_SETTINGS} changed during the run. Rerun the command.'
            )

    @functools.cached_property
    def _naming_policy(self: Wiki) -> dict:
        """Return the effective naming policy from ``settings.json``.

        Overlays the per-wiki ``naming`` block from ``settings.json`` onto the
        field defaults, validates the fields, and folds in the structural
        characters and names that are always denied -- the on-disk grammar
        would otherwise break.
        """
        # overlay the settings.json naming block onto the field defaults
        override = self._settings.get('naming', {})
        if not isinstance(override, dict):
            raise ValueError(
                f'The naming block must be a JSON object in {WIKI_SETTINGS}.'
            )
        policy = {**_NAMING_DEFAULTS, **override}
        # validate predicate names (settings.json is user input -> fail loudly)
        validate = policy['validate']
        if not isinstance(validate, list):
            raise ValueError(
                f'naming.validate must be a list of predicate names, got'
                f' {_as_json(validate)} in {WIKI_SETTINGS}.'
            )
        for predicate in validate:
            if not isinstance(predicate, str):
                raise ValueError(
                    f'naming.validate entry must be a string, got'
                    f' {_as_json(predicate)} in {WIKI_SETTINGS}.'
                )
            if predicate not in _NAMING_PREDICATES:
                options = ', '.join(_NAMING_PREDICATES)
                raise ValueError(
                    f'Unknown naming predicate {predicate!r} (must be one of'
                    f' {options}) in {WIKI_SETTINGS}.'
                )
        # min_length defaults to 1; an explicit value must be a positive int
        # (bool subclasses int, so check the exact type)
        min_length = policy['min_length']
        if min_length is None:
            min_length = 1
        elif (type(min_length) is not int) or (min_length < 1):
            raise ValueError(
                f'naming.min_length must be an int >= 1 or null, got'
                f' {_as_json(min_length)} in {WIKI_SETTINGS}.'
            )
        # max_length is null (no cap) or a positive int
        max_length = policy['max_length']
        if max_length is not None:
            if (type(max_length) is not int) or (max_length < 1):
                raise ValueError(
                    f'naming.max_length must be an int >= 1 or null, got'
                    f' {_as_json(max_length)} in {WIKI_SETTINGS}.'
                )
            # a minimum above the maximum admits no name at all
            if min_length > max_length:
                raise ValueError(
                    f'naming.min_length ({min_length}) must not exceed'
                    f' naming.max_length ({max_length}) in {WIKI_SETTINGS}.'
                )
        # deny/allow are strings of characters; reserved is a list of names
        for leaf in ('deny', 'allow'):
            if not isinstance(policy[leaf], str):
                raise ValueError(
                    f'naming.{leaf} must be a string of characters, got'
                    f' {_as_json(policy[leaf])} in {WIKI_SETTINGS}.'
                )
        reserved = policy['reserved']
        if not isinstance(reserved, list):
            raise ValueError(
                f'naming.reserved must be a list of strings, got'
                f' {_as_json(reserved)} in {WIKI_SETTINGS}.'
            )
        for entry in reserved:
            if not isinstance(entry, str):
                raise ValueError(
                    f'naming.reserved entry must be a string, got'
                    f' {_as_json(entry)} in {WIKI_SETTINGS}.'
                )
        leading_digits = policy['leading_digits']
        if not isinstance(leading_digits, bool):
            raise ValueError(
                f'naming.leading_digits must be a boolean, got'
                f' {_as_json(leading_digits)} in {WIKI_SETTINGS}.'
            )
        # always deny the path separator, index delimiter, and link/markdown grammar
        deny = set(policy['deny'])
        deny.add(self.path_sep)  # would split a name into folders
        deny.update(self.index_delimiter)  # the *** generated/user-content delimiter
        deny.add('\\')  # escape character + Windows path separator
        deny.update('[]|')  # wikilink [[target|label]] + category [cat] name
        deny.add('#')  # markdown heading marker / link anchor
        # always reserve the per-folder index stem; the .wiki tool directory
        # needs no entry -- leading-dot names are rejected wholesale
        reserved = set(reserved)
        reserved.add(pathlib.Path(WIKI_INDEX).stem)  # the per-folder index stem
        # compile the optional full-match pattern
        pattern = policy['pattern']
        if pattern is not None:
            if not isinstance(pattern, str):
                raise ValueError(
                    f'naming.pattern must be a string or null, got'
                    f' {_as_json(pattern)} in {WIKI_SETTINGS}.'
                )
            # the parser refuses a repeat count past its limit and a nesting
            # past the interpreter's stack with errors of their own
            try:
                pattern = wiki.util.re.quiet_compile(pattern)
            except (re.error, OverflowError, RecursionError) as e:
                raise ValueError(
                    f'naming.pattern in {WIKI_SETTINGS} is not a valid regex: {diagnostic(str(e))}'
                ) from e
        return {
            'validate': validate,
            'allow': set(policy['allow']),
            'deny': deny,
            'pattern': pattern,
            'min_length': min_length,
            'max_length': max_length,
            'leading_digits': leading_digits,
            'reserved': reserved,
        }

    @functools.cached_property
    def _timestamp_policy(self: Wiki) -> dict:
        """Return the effective timestamp policy from ``settings.json``.

        Validates the per-wiki ``timestamp`` block (``timezone`` / ``format``) so
        a bad value fails loudly with a file+key message rather than leaking a raw
        exception from :meth:`_utc_now` (settings.json is user input). A
        format holds only the directives that render alike on every
        platform, puts no digit straight after ``%z``, and reads back the
        stamp it writes: the verdict comes from fixed instants, never from
        the clock.
        """
        # overlay the settings.json timestamp block onto the defaults
        override = self._settings.get('timestamp', {})
        if not isinstance(override, dict):
            raise ValueError(
                f'The timestamp block must be a JSON object in {WIKI_SETTINGS}.'
            )
        # format is a strftime string of the directives _STAMP_DIRECTIVES
        # lists; timezone is an IANA name or null (UTC)
        # -- the default format's literal 'Z' asserts UTC, so a configured
        # zone swaps it for %z to keep the rendered offset honest, while an
        # authored format always passes through untouched (author's choice)
        if 'format' in override:
            format = override['format']
        elif override.get('timezone'):
            format = '%Y-%m-%dT%H:%M:%S%z'
        else:
            format = '%Y-%m-%dT%H:%M:%SZ'
        if not isinstance(format, str):
            raise ValueError(
                f'timestamp.format must be a string, got'
                f' {_as_json(format)} in {WIKI_SETTINGS}.'
            )
        if len(format) > _STAMP_FORMAT_MAX:
            raise ValueError(
                f'timestamp.format must be {_STAMP_FORMAT_MAX} characters or fewer,'
                f' got {_as_json(format)} in {WIKI_SETTINGS}.'
            )
        # a blank or multi-line value would corrupt the YAML frontmatter -- reject
        # an empty/whitespace format and literal line breaks, the only ways
        # the rendered value splits or empties
        breakers = ('\n', '\r')
        if not format.strip() or any(token in format for token in breakers):
            raise ValueError(
                f'timestamp.format must render a single non-empty line, got'
                f' {_as_json(format)} in {WIKI_SETTINGS}.'
            )
        # a NUL cuts the format short where strftime takes a C string, and a
        # stamp that holds one never reads back from frontmatter
        if '\0' in format:
            raise ValueError(
                f'timestamp.format must not hold a NUL character, got'
                f' {_as_json(format)} in {WIKI_SETTINGS}.'
            )
        # every % opens a listed directive, so a % that ends the format opens none
        for directive in re.findall(r'%.?', format, re.DOTALL):
            if directive not in _STAMP_DIRECTIVES:
                options = ', '.join(_STAMP_DIRECTIVES)
                raise ValueError(
                    f'Unsupported timestamp.format directive {directive!r} (must'
                    f' be one of {options}), got {_as_json(format)} in'
                    f' {WIKI_SETTINGS}.'
                )
        # no digit straight after %z: the rule holds for every stamp, where
        # the read-back below samples two
        tokens = re.findall(r'%.|[^%]', format, re.DOTALL)
        for directive, follower in itertools.pairwise(tokens):
            if (directive == '%z') and (follower in _STAMP_DIGITS):
                raise ValueError(
                    f'timestamp.format must not follow %z with a digit'
                    f' ({directive + follower!r} does), got {_as_json(format)}'
                    f' in {WIKI_SETTINGS}.'
                )
        timezone = override.get('timezone')
        if (timezone is not None) and not isinstance(timezone, str):
            raise ValueError(
                f'timestamp.timezone must be a string or null, got'
                f' {_as_json(timezone)} in {WIKI_SETTINGS}.'
            )
        if timezone:
            timezone = _timestamp_zone(timezone)
        else:
            timezone = dt.UTC
        # an authored format reads back the stamp it writes, or lint fails
        # every stamp the wiki holds; the defaults read back in every zone,
        # and skip a parse whose first call costs milliseconds
        if 'format' in override:
            for probe in _STAMP_PROBES:
                stamp = probe.astimezone(timezone).strftime(format)
                # a directive named twice is a pattern strptime cannot compile
                try:
                    reread = dt.datetime.strptime(stamp, format).strftime(format)
                except (ValueError, re.error):
                    reread = None
                if reread != stamp:
                    raise ValueError(
                        f'timestamp.format must read back the stamp it writes'
                        f' ({stamp!r} does not), got {_as_json(format)} in'
                        f' {WIKI_SETTINGS}.'
                    )
        return {'format': format, 'zone': timezone}

    @functools.cached_property
    def _map_policy(self: Wiki) -> dict:
        """Return the effective map presentation policy from ``settings.json``.

        Validates the per-wiki ``map`` block (``desc_limit`` / ``indent`` /
        ``ellipsis``) so a bad value fails loudly with a file+key message
        rather than leaking a raw exception from deep inside the map render
        (settings.json is user input).
        """
        # overlay the settings.json map block onto the defaults
        override = self._settings.get('map', {})
        if not isinstance(override, dict):
            raise ValueError(f'The map block must be a JSON object in {WIKI_SETTINGS}.')
        # desc_limit bounds each rendered description; -1 (or null/unset) disables it
        desc_limit = override.get('desc_limit')
        if desc_limit is None:
            desc_limit = -1
        if (type(desc_limit) is not int) or (desc_limit < -1):
            raise ValueError(
                f'map.desc_limit must be an int >= -1 or null, got'
                f' {_as_json(desc_limit)} in {WIKI_SETTINGS}.'
            )
        # indent is the per-level unit; ellipsis marks a truncated desc
        indent = override.get('indent', '  ')
        if not isinstance(indent, str):
            raise ValueError(
                f'map.indent must be a string, got'
                f' {_as_json(indent)} in {WIKI_SETTINGS}.'
            )
        ellipsis = override.get('ellipsis', '...')
        if not isinstance(ellipsis, str):
            raise ValueError(
                f'map.ellipsis must be a string, got'
                f' {_as_json(ellipsis)} in {WIKI_SETTINGS}.'
            )
        return {'desc_limit': desc_limit, 'indent': indent, 'ellipsis': ellipsis}

    @functools.cached_property
    def _titles_required(self: Wiki) -> bool:
        """Return the effective ``titles.required`` flag from ``settings.json``.

        When true, every index and page must carry an authored ``title:``:
        update seeds a ``title: null`` placeholder on files missing the
        field (instead of removing null titles as the transient unset
        idiom), and lint fails each placeholder until a value is authored.
        """
        # overlay the settings.json titles block onto the default
        override = self._settings.get('titles', {})
        if not isinstance(override, dict):
            raise ValueError(
                f'The titles block must be a JSON object in {WIKI_SETTINGS}.'
            )
        required = override.get('required', False)
        if not isinstance(required, bool):
            raise ValueError(
                f'titles.required must be a boolean, got'
                f' {_as_json(required)} in {WIKI_SETTINGS}.'
            )
        return required

    @functools.cached_property
    def _lint_strict(self: Wiki) -> bool:
        """Return the effective ``lint.strict`` flag from ``settings.json``.

        When true, lint reports each stale link in user content as a hard
        issue rather than a soft note, so a wiki can gate on prose links
        that reach nothing.
        """
        # overlay the settings.json lint block onto the default
        override = self._settings.get('lint', {})
        if not isinstance(override, dict):
            raise ValueError(
                f'The lint block must be a JSON object in {WIKI_SETTINGS}.'
            )
        strict = override.get('strict', False)
        if not isinstance(strict, bool):
            raise ValueError(
                f'lint.strict must be a boolean, got'
                f' {_as_json(strict)} in {WIKI_SETTINGS}.'
            )
        return strict

    @functools.cached_property
    def _exclude_policy(self: Wiki) -> list[tuple[str, wiki.util.glob.Glob]]:
        """Return the compiled ``exclude.patterns`` from ``settings.json``.

        Validates the per-wiki ``exclude`` block (``patterns`` -- a list
        of gitignore-style globs, see :func:`wiki.util.glob.translate`
        for the grammar) so a bad value fails loudly with a file+key
        message rather than leaking a raw exception from deep inside a
        walk (settings.json is user input). Each entry pairs the pattern
        as written with its compiled glob, so a match can name its
        cause.
        """
        # overlay the settings.json exclude block onto the default
        override = self._settings.get('exclude', {})
        if not isinstance(override, dict):
            raise ValueError(
                f'The exclude block must be a JSON object in {WIKI_SETTINGS}.'
            )
        patterns = override.get('patterns', [])
        if not isinstance(patterns, list):
            raise ValueError(
                f'exclude.patterns must be a list of glob strings, got'
                f' {_as_json(patterns)} in {WIKI_SETTINGS}.'
            )
        # compile each pattern, keeping its text as written so a match
        # names its cause; the segment checks mirror the grammar the
        # translation implements (one trailing '/' stripped, a leading
        # '/' legal -- it anchors the pattern at the root)
        result = []
        for pattern in patterns:
            if not isinstance(pattern, str):
                raise ValueError(
                    f'exclude.patterns entry must be a string, got'
                    f' {_as_json(pattern)} in {WIKI_SETTINGS}.'
                )
            stripped = pattern[:-1] if pattern.endswith('/') else pattern
            body = stripped[1:] if stripped.startswith('/') else stripped
            segments = body.split('/')
            if not stripped.strip():
                reason = 'empty or whitespace-only pattern'
            elif pattern.startswith('!'):
                reason = "negation ('!') is not supported"
            elif '\\' in pattern:
                reason = "use '/' as the separator (no '\\')"
            elif '[^' in pattern:
                reason = "'[^' does not negate a class (use '[!...]')"
            elif '' in segments:
                reason = "empty segment ('//')"
            elif ('.' in segments) or ('..' in segments):
                reason = "'.' and '..' segments are not allowed"
            else:
                reason = None
            if reason is not None:
                raise ValueError(
                    f'Invalid exclude.patterns pattern {pattern!r}: {reason}'
                    f' in {WIKI_SETTINGS}.'
                )
            result.append((pattern, wiki.util.glob.translate(pattern)))
        return result

    @functools.cached_property
    def _exclude_lookup(
        self: Wiki,
    ) -> tuple[dict[str, int], dict[str, int], list[tuple[int, wiki.util.glob.Glob]]]:
        """Return the ``exclude.patterns`` policy keyed for matching.

        Splits :attr:`_exclude_policy` three ways, each entry carrying
        its position in the list so a match can still name the first
        pattern in list order: the anchored wildcard-free patterns by
        their text, the floating ones (bare names) by their name -- see
        :func:`wiki.util.glob.literal` -- and the patterns holding a
        wildcard with their compiled glob, in list order. A text listed
        twice keeps its first position.
        """
        anchored: dict[str, int] = {}
        floating: dict[str, int] = {}
        wildcards = []
        for position, (pattern, compiled) in enumerate(self._exclude_policy):
            literal = wiki.util.glob.literal(pattern)
            if literal is None:
                wildcards.append((position, compiled))
                continue
            text, floats = literal
            if floats:
                floating.setdefault(text, position)
            else:
                anchored.setdefault(text, position)
        return anchored, floating, wildcards

    @functools.cached_property
    def _links_policy(self: Wiki) -> list[tuple[str, pathlib.Path]]:
        """Return the ``links.external`` folders from ``settings.json``.

        Validates the per-wiki ``links`` block (``external`` -- a list
        of folder paths relative to the wiki root, each climbing out of
        it with leading ``..`` segments) so a bad value fails loudly
        with a file+key message rather than leaking a raw exception
        from inside the link scan (settings.json is user input). Each
        entry pairs the path as written with its folder joined onto the
        root lexically -- never resolved, the containment every link
        probe uses -- so a link means what its text says and a note can
        name its cause; entries naming one folder collapse to the first
        spelling.
        """
        # overlay the settings.json links block onto the default
        override = self._settings.get('links', {})
        if not isinstance(override, dict):
            raise ValueError(
                f'The links block must be a JSON object in {WIKI_SETTINGS}.'
            )
        external = override.get('external', [])
        if not isinstance(external, list):
            raise ValueError(
                f'links.external must be a list of folder paths, got'
                f' {_as_json(external)} in {WIKI_SETTINGS}.'
            )
        # contain each folder lexically, keeping its text as written so a
        # note names its cause; the segment grammar mirrors exclude.patterns,
        # except that leading '..' segments are the point (a folder inside the
        # root needs no allowlist)
        result = []
        for folder in external:
            if not isinstance(folder, str):
                raise ValueError(
                    f'links.external entry must be a string, got'
                    f' {_as_json(folder)} in {WIKI_SETTINGS}.'
                )
            stripped = folder[:-1] if folder.endswith('/') else folder
            segments = stripped.split('/')
            climb = 0
            while (climb < len(segments)) and (segments[climb] == '..'):
                climb += 1
            joined = pathlib.Path(os.path.normpath(self._root / stripped))
            if not stripped.strip():
                reason = 'empty or whitespace-only path'
            elif stripped.startswith(('/', '~')):
                reason = (
                    "absolute and '~' paths are not allowed"
                    ' (use a path relative to the wiki root)'
                )
            elif '\\' in folder:
                reason = "use '/' as the separator (no '\\')"
            elif any(char in folder for char in '#|[]\0'):
                reason = (
                    "contains '#', '|', '[', ']', or a NUL character, which no"
                    ' wikilink target can carry'
                )
            elif '' in segments:
                reason = "empty segment ('//')"
            elif '.' in segments:
                reason = "'.' segments are not allowed"
            elif '..' in segments[climb:]:
                reason = "'..' segments are allowed only at the start"
            elif joined.parent == joined:
                reason = 'names the whole filesystem'
            elif joined.is_relative_to(self._root):
                reason = 'inside the wiki root (in-wiki links need no allowlist)'
            else:
                reason = None
            if reason is not None:
                raise _link_folder_error(folder, reason)
            # one folder, one entry: a repeated spelling adds nothing
            if any(joined == seen for _folder, seen in result):
                continue
            result.append((folder, joined))
        return result

    def _validate_settings(self: Wiki) -> None:
        """Validate every ``settings.json`` block, in the documented order.

        An operation that reads policy runs this first -- before it
        resolves a scope, walks, emits a notice, or writes -- so a
        malformed block fails each of them alike, whichever blocks it goes
        on to use. ``read``, ``update_config``, and the merge driver's
        entry points never run it: each reads only the blocks it uses, so
        a page stays readable, the repair runnable, and a merge settled on
        a wiki with a malformed block elsewhere. No check here reads a
        path in or around the wiki (see
        :meth:`_refuse_aliased_link_folders`). One leaves the settings
        text: a named ``timestamp.timezone`` is looked up in the
        interpreter's zone database, so that verdict can differ by machine.
        """
        self._naming_policy  # noqa: B018
        self._timestamp_policy  # noqa: B018
        self._map_policy  # noqa: B018
        self._titles_required  # noqa: B018
        self._lint_strict  # noqa: B018
        self._exclude_policy  # noqa: B018
        self._links_policy  # noqa: B018

    def _warn_settings(self: Wiki) -> None:
        """Warn of each setting the file holds that does nothing as written.

        The warnings follow the keys in file order, and each operation
        says them once: the sweep ``new`` runs inside repeats none. Only
        ``init``, ``update``, ``new`` and ``lint`` call this, each ahead of
        its other notices: a warning from the settings loader would reach
        every reader, the merge driver's engines and a linked wiki's among
        them.
        """
        if self._settings_warned:
            return
        # collect each warning as (dotted key, reason)
        warnings = []
        for key, block in self._settings.items():
            if key not in self.settings_keys:
                warnings.append((key, f'unknown key {key!r} (ignored)'))
                continue
            # a subclass's own key may hold any value
            if not isinstance(block, dict):
                continue
            for leaf, value in block.items():
                dotted = f'{key}.{leaf}'
                if leaf not in self.settings_keys[key]:
                    warnings.append((dotted, f'unknown key {dotted!r} (ignored)'))
                # a pattern is matched as written, so a space at either end
                # keeps it off the name it was typed beside
                elif dotted == 'exclude.patterns':
                    for pattern in value:
                        if pattern != pattern.strip(' '):
                            reason = (
                                f'{dotted} entry {pattern!r} starts or ends with a'
                                ' space (the space is part of the pattern)'
                            )
                            warnings.append((dotted, reason))
                # the flag narrows the identifier rule and no other
                elif (dotted == 'naming.leading_digits') and (value is False):
                    if 'identifier' not in self._naming_policy['validate']:
                        reason = (
                            f"{dotted} is false without 'identifier' in"
                            ' naming.validate (it has no effect)'
                        )
                        warnings.append((dotted, reason))
        for key, reason in warnings:
            self.on_settings_warning(path=WIKI_SETTINGS, key=key, reason=reason)

    def _refuse_aliased_link_folders(self: Wiki) -> None:
        """Refuse a ``links.external`` folder a symlink leads back into the wiki.

        The one settings check that follows a path in the checkout, so it
        stays out of :meth:`_validate_settings`: a symlink differs from
        one checkout to the next.
        """
        for folder, joined in self._links_policy:
            if pathlib.Path(os.path.realpath(joined)).is_relative_to(self._root):
                reason = 'resolves inside the wiki root through an alias'
                raise _link_folder_error(folder, reason)

    @functools.cached_property
    def _gitignore_matches(self: Wiki) -> Optional[frozenset[str]]:
        """Return the root-relative POSIX paths the repo's ignore rules match.

        The one batch probe behind the fence (:attr:`_gitignore_fence`)
        and the ignored-wiki test (:attr:`_gitignored_wiki`), so a run
        asks git once for both: the root reads as ``.``. ``None`` where
        no fence applies (see :meth:`_check_ignore`).
        """
        matched = self._check_ignore(self._fence_candidates())
        if matched is None:
            return None
        return frozenset(matched)

    def _fence_candidates(self: Wiki) -> list[str]:
        """Return the root-relative POSIX paths the fence's batch probe covers.

        The root and its index (together probing the fence-disable case)
        and every non-dot entry below it: dot paths and symlinked folders
        are excluded either way.
        """
        candidates = ['.', WIKI_INDEX]
        for dirpath, dirnames, filenames in os.walk(self._root):
            dirnames[:] = [d for d in dirnames if not d.startswith('.')]
            prefix = self._relpath(pathlib.Path(dirpath))
            if prefix:
                prefix += '/'
            for name in (*dirnames, *filenames):
                if name.startswith('.'):
                    continue
                candidates.append(prefix + name)
        return candidates

    @property
    def _gitignored_wiki(self: Wiki) -> bool:
        """Return ``True`` if the repo's ignore rules match the root and its index.

        The index must read ignored too, since at a repository's top
        level git reads ``.`` as ignored under any ``*`` line, whatever
        re-includes follow it.
        """
        matched = self._gitignore_matches
        return (matched is not None) and ({'.', WIKI_INDEX} <= matched)

    @functools.cached_property
    def _gitignore_fence(self: Wiki) -> frozenset[str]:
        """Return the root-relative POSIX paths the repo's gitignore fences.

        The enclosing git repository's ignore rules are an exclusion
        source beside ``exclude.patterns``: what the repo fences out of
        version control is not wiki content, so indexing must not adopt
        it -- a script's stray output beside tracked pages would
        otherwise gain frontmatter, a minted ``_index.md``, and a parent
        link row from the very update run for a red lint. Matching is
        pattern-pure (``--no-index``), so a fenced file that was
        force-tracked reads as fenced all the same and the fence and the
        tool agree about what is content. Empty -- no fencing -- outside
        a git repository, when git is unavailable (narrated, inside a
        repository), and when the root and its index are both ignored (a
        deliberately unindexed wiki inside a repo must keep working).
        """
        matched = self._gitignore_matches
        # a fenced root would fence the whole wiki out of itself: leave a
        # deliberately ignored wiki unfenced instead
        if (matched is None) or self._gitignored_wiki:
            return frozenset()
        return frozenset(matched - {'.'})

    def _check_ignore(self: Wiki, candidates: list[str]) -> Optional[set[str]]:
        """Batch-probe ``candidates`` against the repo's gitignore fences.

        One ``git check-ignore`` call: ``--no-index`` keeps the match
        pattern-pure (the default consults the index, so a force-tracked
        junk file would read as unfenced exactly where the repair
        matters), ``-z`` framing survives any filename, and the
        user-global ``core.excludesFile`` is pinned out so the fence is
        the repository's own -- committed ``.gitignore`` files plus
        ``.git/info/exclude`` -- and reads the same on every clone (a
        personal global pattern would otherwise fence content on one
        machine only, churning rows against every other). Returns the
        matched subset, or ``None`` when no fence applies (outside a
        repository, or git unavailable -- the latter narrated where a
        repository encloses the root, since indexing then adopts what
        that repository fences). Each candidate is probed as ``./<path>``,
        which git reads literally -- a bare name opening on ``:`` reads as
        pathspec magic -- and the prefix git echoes back is dropped. An
        ignore file the probe reads that is a FIFO is refused first
        (:meth:`_refuse_irregular_ignores`).
        """
        # an ignore file the probe reads that is a FIFO would hold it until a
        # writer came
        self._refuse_irregular_ignores(candidates, personal=False)
        payload = b''.join(os.fsencode(f'./{entry}') + b'\0' for entry in candidates)
        cmd = [
            '--no-optional-locks',
            '-c',
            f'core.excludesFile={os.devnull}',
            'check-ignore',
            '-z',
            '--stdin',
            '--no-index',
        ]
        result = wiki.util.git._git(cmd, cwd=self._root, input=payload, raw=True)
        # 0 = some matched, 1 = none matched; anything else (128 outside a
        # repo) means no fence applies here
        if (result is None) or (result.returncode not in (0, 1)):
            # a repository on disk the probe cannot read is a broken fence,
            # not an unfenced tree: indexing is about to adopt files that
            # repository keeps untracked, so say so rather than degrade mute
            if self._in_repository():
                if self._held_notices is None:
                    self.on_git_fence_unavailable()
                else:
                    self._held_notices.append(GitFenceUnavailableEvent())
            return None
        return {
            os.fsdecode(entry).removeprefix('./')
            for entry in result.stdout.split(b'\0')
            if entry
        }

    def _probe_gitignore_fence(self: Wiki, relative: str) -> bool:
        """Return ``True`` if the repo's gitignore fences folder ``relative``.

        The direct probe for a folder that may not exist yet -- the
        cached fence set (:attr:`_gitignore_fence`) enumerates existing
        paths only -- with the same exemptions: no repository, no git,
        and an ignored root and root index all read as unfenced. It
        probes the index the folder would carry: git has no inode to
        read a missing folder as one, so a pattern naming folders only
        (``scratch/``, ``!*/``) never applies to the bare path, but a
        leading directory of a probed path always reads as a folder. A
        repository ignoring the index itself fences the folder too,
        since that index could never be committed.
        """
        index = f'{relative}/{WIKI_INDEX}'
        matched = self._check_ignore(['.', WIKI_INDEX, index])
        if (matched is None) or ({'.', WIKI_INDEX} <= matched):
            return False
        return index in matched

    def _in_repository(self: Wiki) -> bool:
        """Return ``True`` if a git repository encloses the wiki root.

        The search stops where git's own discovery stops, below the
        nearest ``GIT_CEILING_DIRECTORIES`` entry above the root, so a
        repository a caller's ceiling hides from the wiki's git calls
        reads as none here too.
        """
        return _encloses_repository(self._root)

    @functools.cached_property
    def _settings_in_git(self: Wiki) -> bool:
        """Return ``True`` if git holds a settings file the working tree lacks.

        Read only once ``.wiki/settings.json`` is known to be missing, and
        cached, so a wiki with its file pays nothing and one run asks git
        once. The question is whether HEAD's tree or the index names the
        path, never what ``git status`` shows: an entry a sparse checkout
        leaves out, or one marked skip-worktree or assume-unchanged, is
        held like any other, as is one a merge left unmerged. ``False``
        outside a repository and when git gives no answer.
        """
        if not self._in_repository():
            return False
        # git runs in a folder that exists: the root, or the nearest
        # ancestor of a root the working tree lacks too
        folder = self._root
        while not folder.is_dir():
            folder = folder.parent
        relative = (self._root / WIKI_SETTINGS).relative_to(folder).as_posix()
        # the listing is the index with HEAD's tree laid over it, so one
        # read names a path either holds, at any merge stage, and opens no
        # blob (a partial clone would fetch one it lacks); the path goes as
        # a literal ./<path>, so no character of a folder's name reads as
        # pathspec magic or as a glob that matches a sibling
        cmd = [
            '--no-optional-locks',
            '--literal-pathspecs',
            'ls-files',
            '-z',
            '--with-tree=HEAD',
            '--',
            f'./{relative}',
        ]
        result = wiki.util.git._git(cmd, cwd=folder, raw=True)
        # a repository without a commit has no tree to lay over the index,
        # and git refuses the listing: the index answers alone
        if (result is not None) and (result.returncode != 0):
            cmd.remove('--with-tree=HEAD')
            result = wiki.util.git._git(cmd, cwd=folder, raw=True)
        if (result is None) or (result.returncode != 0):
            return False
        return bool(result.stdout)

    def _warn_untrackable_rows(self: Wiki, walk: Iterable[_WalkStep]) -> None:
        """Note indexed paths the caller's full ignore stack excludes.

        The fence reads the repository's own rules alone, so indexing is
        identical on every clone -- but the author's personal ignores
        (``core.excludesFile``) still decide what their ``git add``
        accepts. A file only they ignore is indexed here, gets a
        generated row, and the row ships while the file cannot: every
        other clone then reds on a broken link the author's lint never
        shows. The note names the excluding source so the divergence is
        visible where it is created; the fence itself stays pinned, so
        what gets indexed never varies by machine. The caller gates on
        the enclosing repository (no repository, no divergence to warn
        about) and hands in the scope's walk. An ignore file the probes
        read that is a FIFO is refused first
        (:meth:`_refuse_irregular_ignores`).
        """
        # the paths this wiki writes or links: each folder's index, plus
        # every page indexed under it
        candidates = []
        for indexed, pages in walk:
            index_path = indexed / WIKI_INDEX
            candidates.append(self._relpath(index_path))
            for page in pages:
                candidates.append(self._relpath(page))
        if not candidates:
            return
        # an ignore file the probes read that is a FIFO would hold them until
        # a writer came; they read the personal one too
        self._refuse_irregular_ignores(candidates)
        # each path is probed as ./<path>, as the fence probes, so a leading
        # ':' never reads as pathspec magic
        payload = b''.join(os.fsencode(f'./{entry}') + b'\0' for entry in candidates)
        # the index-aware probe scans the whole index once per path, so a
        # pattern-pure pass first narrows the payload to the paths some
        # pattern on disk ignores, which git echoes back in the payload's
        # framing; no hit, no note
        cmd = ['--no-optional-locks', 'check-ignore', '-z', '--stdin', '--no-index']
        result = wiki.util.git._git(cmd, cwd=self._root, input=payload, raw=True)
        if (result is None) or (result.returncode != 0):
            return
        payload = result.stdout
        # index-aware and unpinned: the question is whether THIS machine's
        # git would refuse the file, so a tracked file reads as safe and
        # the personal global counts; a path's glob characters still match
        # tracked names here, and git refuses a batch that holds a path
        # inside a submodule, which draws no note
        cmd = ['--no-optional-locks', 'check-ignore', '-z', '-v', '--stdin']
        result = wiki.util.git._git(cmd, cwd=self._root, input=payload, raw=True)
        if (result is None) or (result.returncode not in (0, 1)):
            return
        # -v -z frames each hit as source, line, pattern, pathname
        fields = [os.fsdecode(entry) for entry in result.stdout.split(b'\0') if entry]
        for source, line, pattern, path in zip(*[iter(fields)] * 4, strict=False):
            # -v also reports a path whose last match is a negation, which
            # re-includes it: git tracks that file
            if pattern.startswith('!'):
                continue
            self.on_path_untrackable(
                path=path.removeprefix('./'),
                source=source,
                line=int(line),
                pattern=pattern,
            )

    def _edited_since_stamp(
        self: Wiki,
        folder: pathlib.Path,
        baseline: dict[pathlib.Path, Optional[str]],
    ) -> list[pathlib.Path]:
        """Return the planned files edited since their ``updated:`` stamp.

        Git is the reference: a tracked file whose working-tree bytes
        differ from HEAD while its ``updated:`` still reads as HEAD's
        changed after it was stamped -- an edit no run stamped. A stamp
        names a period at the policy's resolution (a second, or a day
        under a date format), and a write within HEAD's stamp period
        leaves that stamp on new bytes, so a file last modified within
        the period, or within the stamp grace (``_STAMP_GRACE``) after
        the stamp (a run takes its stamp as it starts, and its writes
        land after), counts as stamped: only a later modification is an
        edit. A file whose bytes hold a carriage return is an edit
        whenever it was modified, since no tool write leaves one, and the
        run rewrites it for its line ends anyway. Only the plan's files
        are judged, so a path the walk skips (excluded, gitignored,
        under a dot folder) never is, nor is a file HEAD does not hold or
        one with no ``updated:`` on either side. Outside a repository, or
        before its first commit, nothing is; a fresh clone matches HEAD,
        so nothing is there either.
        """
        if not self._in_repository():
            return []
        # one status read names the scope's tracked files that differ from
        # HEAD, staged or not, reading the index without the optional lock
        # its stat refresh takes, which would fail a concurrent git add or
        # commit -- a working-tree diff takes that lock even with optional
        # locks off
        # the scope goes as ./<path>, which git reads literally
        scope = f'./{self._relpath(folder)}'
        cmd = [
            '--no-optional-locks',
            'status',
            '--porcelain',
            '-z',
            '--no-renames',
            '--untracked-files=no',
            '--',
            scope,
        ]
        result = wiki.util.git._git(cmd, cwd=self._root, raw=True)
        if (result is None) or (result.returncode != 0):
            return []
        entries = [entry[3:] for entry in result.stdout.split(b'\0') if entry]
        if not entries:
            return []
        # porcelain names each path from the repository's top level, and the
        # scope keeps every one under the root, so dropping the root's own
        # prefix by its component count names it root-relative whatever case
        # or composition git spells the prefix in
        cmd = ['rev-parse', '--show-prefix']
        prefix = self._git_read(cmd)
        if prefix is None:
            return []
        depth = len(pathlib.PurePosixPath(prefix).parts)
        # the batch read below is line-framed, so a name carrying a newline
        # is left unjudged; a name git spells precomposed (macOS's
        # core.precomposeUnicode) where the walk read it decomposed matches
        # by its NFC form
        candidates: dict[pathlib.Path, str] = {}
        composed = None
        for entry in entries:
            if b'\n' in entry:
                continue
            name = '/'.join(os.fsdecode(entry).split('/')[depth:])
            path = self._root / name
            if path not in baseline:
                if composed is None:
                    composed = {
                        unicodedata.normalize('NFC', self._relpath(planned)): planned
                        for planned in baseline
                    }
                path = composed.get(unicodedata.normalize('NFC', name))
            if (path is not None) and (baseline[path] is not None):
                candidates[path] = name
        if not candidates:
            return []
        heads = self._head_texts(list(candidates.values()))
        policy = self._timestamp_policy
        result = []
        for path, name in candidates.items():
            text = baseline[path]
            head = heads.get(name)
            # git lists a change of line endings or file mode alone, which is
            # no edit: the plan reads text with its newlines normalized, so
            # HEAD's copy is read alike before the two compare
            if head is None:
                continue
            normalized = head.replace('\r\n', '\n').replace('\r', '\n')
            if normalized == text:
                continue
            stamp = _updated_stamp(text)
            if (stamp is None) or (stamp != _updated_stamp(head)):
                continue
            # a file vanishing under the probe (a concurrent delete) is the
            # writer's to skip, as it skips any file changed since the plan
            try:
                mtime = path.stat().st_mtime
            except OSError:
                continue
            # no tool write leaves a carriage return, so a file holding one
            # was edited whenever it was modified, and this run rewrites it
            # for its line ends anyway: the write stamps it, once
            if self._has_crlf(path):
                result.append(path)
                continue
            # a file last modified within its stamp's period, or within the
            # grace after the stamp, is the write that stamped it
            modified = dt.datetime.fromtimestamp(mtime, policy['zone'])
            if modified.strftime(policy['format']) == stamp:
                continue
            start = _stamp_instant(stamp, policy)
            if (start is not None) and (start <= modified < start + _STAMP_GRACE):
                continue
            result.append(path)
        return result

    def _head_texts(self: Wiki, names: list[str]) -> dict[str, str]:
        """Return HEAD's text of each of ``names`` that HEAD holds.

        One ``git cat-file --batch`` call reads them all, each a path
        relative to the root as git spells it; a path HEAD does not hold
        is left out. Bytes that are not UTF-8 read as replacement
        characters, which leaves an ASCII stamp readable.
        """
        payload = b''.join(os.fsencode(f'HEAD:./{name}\n') for name in names)
        cmd = ['cat-file', '--batch']
        result = wiki.util.git._git(cmd, cwd=self._root, input=payload, raw=True)
        if (result is None) or (result.returncode != 0):
            return {}
        output = result.stdout
        texts = {}
        offset = 0
        for name in names:
            # a found object answers '<oid> <type> <size>', then its bytes and
            # a newline; any other answer ('<name> missing') carries no bytes
            end = output.index(b'\n', offset)
            parts = output[offset:end].split(b' ')
            offset = end + 1
            if (len(parts) == 3) and parts[2].isdigit():
                size = int(parts[2])
                if parts[1] == b'blob':
                    data = output[offset : offset + size]
                    texts[name] = data.decode('utf-8', errors='replace')
                offset += size + 1
        return texts

    def _git_read(self: Wiki, cmd: list[str]) -> Optional[str]:
        """Run a read-only git command at the root; ``None`` on any failure.

        The probe shares the fence's environment discipline: the
        variables that redirect git (``GIT_DIR`` and the like) are
        dropped, so the answering repository is the one enclosing the
        root -- unless the caller's ``GIT_CEILING_DIRECTORIES`` hides
        it, and the read returns ``None``.
        """
        return wiki.util.git._git(cmd, cwd=self._root, check=False)

    def _warn_merge_wiring(self: Wiki) -> None:
        """Note a ``merge=wiki`` index mapping with no configured driver, or no page mapping.

        ``wiki init``/``wiki config`` wire two halves: the
        ``.gitattributes`` map (committed, it travels with the
        repository) and the ``merge.wiki.driver`` config (local, per
        clone). A fresh clone carries the map alone, and git then falls
        back to a plain text merge of ``_index.md`` files and pages --
        silently, at the clone's first merge -- so lint notes the gap
        while it is one ``wiki config`` away from wired.

        The map has two lines of its own, one for index files and one
        for the wiki's pages, and a wiki may hold the first alone (the
        wiki root's file skipped for its uncommitted changes, a map
        written by hand): its pages then merge as plain text. One
        ``check-attr`` call answers for both, the root index and a page
        name in the root (``_PAGE_PROBE``). A wiki with no mapping at
        all is unwired by choice, and one the repository ignores merges
        nothing, so neither draws a note. The repository's own rules
        decide what is ignored, as for the fence, so the note reads the
        same on every clone. An attributes file git would read for the
        root that is a FIFO is refused first
        (:class:`wiki.util.git.GitInputs`).
        """
        # an attributes file git reads for the root that is a FIFO would hold
        # check-attr until a writer came
        self._git_inputs.refuse('attributes')
        cmd = [
            '--no-optional-locks',
            'check-attr',
            'merge',
            '--',
            WIKI_INDEX,
            _PAGE_PROBE,
        ]
        attributes = self._git_read(cmd)
        if attributes is None:
            return
        # git answers one '<path>: merge: <value>' line per path
        lines = attributes.splitlines()
        if f'{WIKI_INDEX}: merge: wiki' not in lines:
            return
        if not self._git_read(['config', '--get', 'merge.wiki.driver']):
            self.on_merge_driver_unconfigured()
        # the ignored-wiki test runs the fence's batch probe, which lint's walk
        # then reuses, so only a wiki whose walk weighs no entry pays a git call
        if (f'{_PAGE_PROBE}: merge: wiki' not in lines) and not self._gitignored_wiki:
            self.on_page_merge_unmapped()

    def _warn_missing_link_folders(self: Wiki) -> None:
        """Note each ``links.external`` entry that names no folder on disk.

        A sibling checkout the settings name may be absent on a clone,
        or an entry may name a file: the links into it are neither live
        nor stale, so lint names the entry once (soft) and the link scan
        passes over targets under it rather than noting every one.
        """
        for folder, joined in self._links_policy:
            if not os.path.isdir(joined):
                self.on_link_folder_missing(folder=folder)

    def _name_violation(self: Wiki, name: str) -> Optional[str]:
        """Return the naming rule ``name`` breaks, or ``None`` if it is valid.

        Names the failing rule for a caller's error message, so a rejection
        says which policy the name tripped rather than a bare "invalid". The
        policy fields are :attr:`_naming_policy`; :meth:`validate_name` is the
        boolean gate over this. Override in subclasses for naming rules a data
        policy cannot express -- every internal name check delegates here, so
        this is the effective extension point.
        """
        # alias naming policy
        policy = self._naming_policy
        # reject empty, over-long, non-printable, and hidden (leading-dot) names
        min_length = policy['min_length']
        max_length = policy['max_length']
        if len(name) < min_length:
            return f'shorter than {min_length} character(s)'
        if (max_length is not None) and (len(name) > max_length):
            return f'longer than {max_length} character(s)'
        if not name.isprintable() or name.startswith('.'):
            return 'non-printable or a leading-dot name'
        # reject reserved structural names and any denied character
        if name in policy['reserved']:
            return 'a reserved name'
        if any(char in policy['deny'] for char in name):
            return 'contains a denied character'
        # apply the str.is* predicates to the name minus any allowed characters
        probe = ''.join(char for char in name if char not in policy['allow'])
        for predicate in policy['validate']:
            if (predicate == 'identifier') and policy['leading_digits']:
                valid = f'_{probe}'.isidentifier()
            else:
                valid = _NAMING_PREDICATES[predicate](probe)
            if not valid:
                return f"fails the '{predicate}' rule"
        # apply the optional full-match regex
        if (policy['pattern'] is not None) and not policy['pattern'].fullmatch(name):
            return 'does not match the required pattern'
        return None

    def validate_name(self: Wiki, name: str) -> bool:
        """Return ``True`` if ``name`` satisfies the wiki's naming policy.

        The policy is the field defaults overlaid by the per-wiki ``naming`` block
        in ``.wiki/settings.json``; see :attr:`_naming_policy`. The path separator,
        index delimiter, link/markdown grammar characters, and the reserved
        ``_index`` name are always rejected; the ``.wiki`` tool directory needs
        no reservation, since leading-dot names are rejected wholesale.

        Args:
            name: Name to validate (page stem or folder name).

        Returns:
            ``True`` if the name is valid.

        """
        return self._name_violation(name) is None

    @format.run_scoped
    def canonicalize_index(self: Wiki, text: str) -> str:
        """Bring an ``_index.md``'s H1 and link rows to the form update writes.

        The index merge driver resolves the region above the ``***``
        delimiter without the engine: the H1 rides the current branch's
        layout, and each row only the other side carries is appended below
        the current branch's rows. This rewrites the H1 from the text's own
        frontmatter -- the authored ``title``, else the ``name`` -- and
        moves every row to its :meth:`_sort_links` place, rendered as
        ``update`` renders it, so a clean merge's H1 and row order match
        what update writes. An H1 or a row order already in form keeps
        its bytes, a text with no delimiter comes back unchanged, and the
        frontmatter and the content below the delimiter never change. A
        text with two rows for one target also comes back unchanged: the
        rows are one entry, and only ``update``, which reads the
        filesystem, can choose between them.

        Args:
            text: Raw index content.

        Returns:
            The index content with its H1 and rows in form.

        """
        lines = text.split('\n')
        frontmatter, start = format.extract_frontmatter(lines)
        # find the first delimiter after the frontmatter, where the region
        # format.parse_index reads ends
        end = None
        for i in range(start, len(lines)):
            if lines[i].rstrip() == self.index_delimiter:
                end = i
                break
        if end is None:
            return text
        # find the first link row above it; the H1 sits before that
        first = end
        for i in range(start, end):
            if format.match_link_row(lines[i]) is not None:
                first = i
                break
        # rewrite the H1 from the title, else the name, as update resolves it
        title = format.read_frontmatter_title(frontmatter)
        heading = title or format.read_frontmatter_name(frontmatter)
        if heading:
            for i in range(start, first):
                if re.match(r'^#\s', lines[i]):
                    if lines[i].rstrip() != f'# {heading}':
                        lines[i] = f'# {heading}'
                    break
        # sort the parsed rows; a changed order renders each row and a blank
        # line after it, as format.render_index does
        _, links, _ = format.parse_index(text, delimiter=self.index_delimiter)
        # rows that share a target are one entry, which only update can
        # choose a row for from the filesystem: leave the text as it is
        targets = [unicodedata.normalize('NFC', target) for target, _, _ in links]
        if len(set(targets)) != len(targets):
            return text
        ordered = self._sort_links(links)
        if ordered != links:
            rows = []
            for target, label, desc in ordered:
                rows.append(format.format_link(target, label, desc))
                rows.append('')
            lines[first:end] = rows
        return '\n'.join(lines)

    def _settle_stamps(
        self: Wiki,
        base_text: str,
        ours_text: str,
        theirs_text: str,
    ) -> tuple[str, str]:
        """Restamp both sides of a wiki file's merge with the stamps it keeps.

        Each side takes the settled stamps: ``updated`` the later of the
        two sides' stamps, and ``created``, when the base has none and the
        sides' stamps are churn, the earlier. The merge driver writes them
        before the merge runs: the index merge resolves each regenerated
        stamp to the current branch's, and a page's text merge then finds
        the stamp lines equal on both sides, so one that differed in them
        alone comes out clean. Stamps compare as instants under the
        timestamp policy, and a stamp either side spells in a form the
        policy does not parse leaves both sides' as they are.

        Args:
            base_text: The common ancestor's content.
            ours_text: The current branch's content.
            theirs_text: The other branch's content.

        Returns:
            The current and the other branch's content, each restamped.

        """
        policy = self._timestamp_policy
        base_block, _ = format.extract_frontmatter(base_text.split('\n'))
        ours_block, _ = format.extract_frontmatter(ours_text.split('\n'))
        theirs_block, _ = format.extract_frontmatter(theirs_text.split('\n'))
        # updated takes the later stamp; created, churn over a base without
        # one, the earlier
        keys = {'updated': operator.gt}
        if not format.read_frontmatter_field(base_block, 'created'):
            keys['created'] = operator.lt
        ours_settled, theirs_settled = ours_block, theirs_block
        for key, wins in keys.items():
            ours_stamp = format.read_frontmatter_field(ours_block, key)
            theirs_stamp = format.read_frontmatter_field(theirs_block, key)
            if (ours_stamp is None) or (theirs_stamp is None):
                continue
            ours_instant = _stamp_instant(ours_stamp, policy)
            theirs_instant = _stamp_instant(theirs_stamp, policy)
            if (ours_instant is None) or (theirs_instant is None):
                continue
            # the winning stamp lands on the other side; a tie keeps ours'
            if wins(theirs_instant, ours_instant):
                ours_settled = format.restamp(ours_settled, key, theirs_stamp)
            elif theirs_stamp != ours_stamp:
                theirs_settled = format.restamp(theirs_settled, key, ours_stamp)
        ours_text = ours_settled + ours_text[len(ours_block) :]
        theirs_text = theirs_settled + theirs_text[len(theirs_block) :]
        return ours_text, theirs_text

    @format.run_scoped
    def init(
        self: Wiki,
        name: Optional[str] = None,
        *,
        settings: Optional[dict] = None,
    ) -> None:
        """Initialize wiki with root ``_index.md``.

        Creates the wiki root directory and scaffolds the
        root index. Updates all index files after scaffolding.
        The tree is checked before the first write. If another writer
        claims a new file after that check, the run refuses to replace
        it and leaves earlier writes in place.

        Args:
            name: Display name for the root ``_index.md``.
                Defaults to the wiki root folder name.
            settings: Initial ``.wiki/settings.json`` contents.
                When omitted, the default naming policy is seeded
                so the configurable knobs are discoverable. Ignored
                when the file already exists -- re-init never
                overwrites a wiki's settings.

        """
        # validate OFFLINE_MODE before any filesystem mutation; a bad value must
        # fail fast rather than strand a half-built wiki the re-init guard skips
        _is_offline()
        # TODO: remove back-compat in future version
        self._refuse_legacy_layout()
        # a settings file git still holds is never swept past on defaults
        self._refuse_lost_settings()
        # resolve the settings seed and prime the _settings cache with it, so
        # the accesses below (_name_violation, _utc_now) read this wiki's real
        # policy rather than caching {} from the not-yet-written file
        settings_path = self._root / WIKI_SETTINGS
        seed = None
        # Only a link that stays broken may give way to the seed.
        settings_link = wiki.util.fs.broken_link(settings_path)
        # NOTE: only a path that holds nothing is an absent file -- one the
        #   filesystem cannot reach is unreadable, never seeded over
        try:
            os.stat(settings_path)
        except FileNotFoundError:
            seed = settings if settings is not None else {'naming': _NAMING_DEFAULTS}
            # NOTE: the priming assignment shadows the _settings
            #   cached_property -- the instance attribute takes precedence
            #   over the descriptor, so the seed becomes the cached value
            self._settings = seed
        except OSError as e:
            raise _unreadable_settings_error(e.strerror) from e
        # validate the seeded policies BEFORE any filesystem write: a rejected
        # seed must fail cleanly rather than strand a wiki whose settings.json
        # every later command (and re-init, which never overwrites it) rejects
        self._validate_settings()
        self._refuse_aliased_link_folders()
        name = name or self._root.name
        violation = self._name_violation(name)
        if violation is not None:
            raise ValueError(f'Invalid wiki name {name!r}: {violation}')
        # an ignore file the fence's probe reads that is a FIFO would hold it
        # until a writer came: refuse it before the first write, rather than
        # at the sweep's probe
        self._refuse_irregular_ignores(self._fence_candidates(), personal=False)
        # alias current timestamp
        now = self._utc_now()
        # the root index a new wiki gets, held in memory until the writes
        root_index = self._root / WIKI_INDEX
        root_text = None
        root_link = wiki.util.fs.broken_link(root_index)
        if not root_index.exists():
            frontmatter = format.build_frontmatter(
                name=name,
                created=now,
                updated=now,
            )
            root_text = format.render_index(
                heading=name,
                frontmatter=frontmatter,
                links=[],
                user_content='',
                delimiter=self.index_delimiter,
            )
            # NOTE: the priming assignment shadows the _root_name
            #   cached_property, as the settings seed's does, so the walk
            #   and the plan name the root as the index not yet written does
            self._root_name = self._root_name_in(root_text)
        # walk and plan the tree before the first write, so a tree the sweep
        # refuses leaves the tree as it was; a root not made yet holds no tree
        plan = None
        # hold the notice of a fence the walk cannot draw for the settings
        # warnings, which lead
        held = self._held_notices = []
        try:
            if self._root.is_dir():
                walk = self._walk(self._root)
                # an index that is a folder passes the walk, but the plan reads
                # the index of every folder walked, so it is refused here in
                # the walk's words
                for folder, _ in walk:
                    index = folder / WIKI_INDEX
                    if index.is_dir():
                        raise self._not_regular_error(index)
                # the plan reads the root index from memory
                plan = self._plan(self._root, now=now, walk=walk, root_text=root_text)
                # a re-init sweeps an existing tree like update, so it refuses
                # over merge conflict markers rather than bake one conflict
                # side into the rewrite
                self._refuse_conflicted(plan[1])
        finally:
            self._held_notices = None
        # a root index or settings file made while the run read the tree is
        # the user's, never written over: the plan holds the scaffold as the
        # root index, so the concurrent-edit check cannot see one
        probes = (
            (root_text, root_link, root_index),
            (seed, settings_link, settings_path),
        )
        for pending, link, path in probes:
            if (pending is not None) and not wiki.util.fs.can_seed(path, link):
                shown = path.relative_to(self._root)
                raise ValueError(f'Cannot initialize: {shown} was made during init.')
        if seed is None:
            self._refuse_changed_settings()

        def write_seed(
            path: pathlib.Path, text: str, link: Optional[LinkIdentity]
        ) -> None:
            """Preserve an entry made after the preflight too."""
            try:
                wiki.util.fs.write_new(path, text, link=link)
            except FileExistsError:
                shown = path.relative_to(self._root)
                message = f'Cannot initialize: {shown} was made during init.'
                raise ValueError(message) from None

        # initialize wiki root
        self._root.mkdir(parents=True, exist_ok=True)
        # seed .wiki/settings.json -- the declared-root marker
        if seed is not None:
            settings_path.parent.mkdir(parents=True, exist_ok=True)
            content = json.dumps(seed, indent=2)
            write_seed(settings_path, content + '\n', settings_link)
        # the settings file stands now, so its warnings name a file on disk
        self._warn_settings()
        for event in held:
            self._dispatch_notice(event)
        # seed .wiki/obsidian from stock template
        _obsidian.seed_template(self._root)
        # create root index
        if root_text is not None:
            self._refuse_changed_settings()
            write_seed(root_index, root_text, root_link)
        # update all indexes (reuse this run's timestamp); a root this run made
        # is planned now, with nothing in it to refuse
        if plan is None:
            plan = self._plan(self._root, now=now)
        overlay, baseline, _ = plan
        self._apply_plan(overlay, baseline, now)
        # materialize the self-ignoring counts cache
        self._load_counts()

    @format.run_scoped
    def update_config(self: Wiki) -> list[str]:
        """Install ``.wiki/obsidian/`` into ``.obsidian/``.

        Copies each staged plugin's settings under
        ``.wiki/obsidian/plugins/`` into ``.obsidian/plugins/``,
        downloads pinned plugin code from its upstream release, and
        copies the bundled Wiki Root Links plugin from the package and
        enables it. Each top-level ``.json`` file (like
        ``community-plugins.json``) is created from source when absent,
        else merged: arrays are union-merged and dicts deep-merged with
        source winning. Seeds the ``app.json`` keys the vault has no
        value for -- Obsidian's new-link format, set to vault-absolute
        paths so the links its autocomplete writes are the prefix-free
        form lint reads -- and leaves a value the vault already carries
        alone. Other installed plugins are left untouched. A missing
        ``.wiki/obsidian/`` is seeded from the stock template first, so
        an adopted tree gets the full setup. A dot-named entry of the
        staged config, such as an AppleDouble file, is passed over, and a
        file the run makes takes the mode a new file gets in its folder
        (:func:`_obsidian.copy_folder`). Also guarantees the
        declared-root marker: a missing ``.wiki/settings.json`` is
        restored as ``{}`` with a notice, unless git still holds it
        (:meth:`_refuse_lost_settings`).

        ``wiki init`` and ``wiki config`` run :meth:`_check_vault` first,
        which checks every folder this method makes and every file it
        writes, so a step added here gets its check there in the same
        change.

        Returns:
            List of warning messages (e.g. when a plugin download
            fails because there is no network connection).

        """
        # validate OFFLINE_MODE before any filesystem mutation
        offline = _is_offline()
        # initialize warnings
        warnings = []
        # restore the declared-root marker before touching anything else;
        # a restoration is informational, so it rides the notice channel
        # rather than the returned warnings (which mean setup is unfinished)
        settings_link = wiki.util.fs.broken_link(self._root / WIKI_SETTINGS)
        for event in self._ensure_settings(settings_link):
            self._dispatch_notice(event)
        # seed a missing .wiki/obsidian from the stock template, so an
        # adopted tree (or one whose .wiki/ was lost) gets the full setup
        _obsidian.seed_template(self._root)
        config_dir = self._root / WIKI_DIR / 'obsidian'
        # prepare the .obsidian/ vault directory
        obsidian_dir = self._root / '.obsidian'
        obsidian_dir.mkdir(exist_ok=True)
        # install plugin settings, then download pinned plugin code
        plugins_dir = config_dir / 'plugins'
        if plugins_dir.is_dir():
            for source in sorted(plugins_dir.iterdir()):
                # a dot-named entry, such as an AppleDouble file, is no plugin
                if source.name.startswith('.') or (not source.is_dir()):
                    continue
                # copy curated settings into the vault; a file that is not
                # regular is named as a page read names one
                target = obsidian_dir / 'plugins' / source.name
                try:
                    _obsidian.copy_folder(source, target)
                except _NotRegularFileError as e:
                    raise self._not_regular_error(e.path) from None
                # download pinned plugin code from its release, unless offline
                release_url = _OBSIDIAN_PLUGINS.get(source.name)
                if release_url and offline:
                    warnings.append(
                        f'Skipped {source.name} download (OFFLINE_MODE).'
                        ' Re-run `wiki config` online to finish setup.'
                    )
                elif release_url:
                    # fetch all assets to temp paths first, then move them into
                    # place only after every fetch succeeds, so a mid-fetch
                    # failure never leaves a skewed main.js/manifest.json pair
                    digests = _OBSIDIAN_PLUGIN_DIGESTS[source.name]
                    # each temp file's name goes into made before the file is
                    # created, so an interrupt at any step finds it to discard
                    made: list[pathlib.Path] = []
                    staged = []
                    try:
                        for asset in digests:
                            url = release_url.format(asset=asset)
                            dest = target / asset
                            fd, mode = wiki.util.fs.create_temp(dest, made)
                            os.close(fd)
                            tmp = made[-1]
                            staged.append((tmp, dest, mode))
                            self._download(url, tmp)
                            # verify the pinned digest before anything installs:
                            # release assets are mutable upstream, so a swapped
                            # artifact is refused here, never written to the
                            # vault (the check sits above _download overrides)
                            digest = hashlib.sha256(tmp.read_bytes()).hexdigest()
                            if digest != digests[asset]:
                                raise _PluginChecksumError(
                                    f'{asset} digest {digest[:16]}... does not'
                                    f' match the pinned release'
                                )
                    except _PluginChecksumError as e:
                        # discard everything: a failed digest is a refusal,
                        # not a retryable network hiccup
                        for tmp in made:
                            tmp.unlink(missing_ok=True)
                        warnings.append(
                            f'Refused {source.name}: {e}. The published asset'
                            ' changed since it was pinned -- verify upstream'
                            ' before re-pinning.'
                        )
                    except (OSError, http.client.HTTPException) as e:
                        # discard the partial download, leaving existing files
                        for tmp in made:
                            tmp.unlink(missing_ok=True)
                        warnings.append(
                            f'Could not download {source.name} ({e}).'
                            ' Re-run `wiki config` to finish setup.'
                        )
                    except BaseException:
                        # a Ctrl-C (or any other interrupt) mid-fetch must not
                        # strand random-named temps in the plugin directory
                        for tmp in made:
                            tmp.unlink(missing_ok=True)
                        raise
                    else:
                        # each asset keeps its mode, or takes a new file's, as
                        # write_atomic gives it; an interrupt between the
                        # swaps discards the temps not yet in place
                        try:
                            for tmp, dest, mode in staged:
                                wiki.util.fs.replace_temp(tmp, dest, mode, made)
                        except BaseException:
                            for tmp in made:
                                tmp.unlink(missing_ok=True)
                            raise
        # copy each bundled plugin from the package into the vault: shipped
        # beside the modules, so no staged tree, download, or network is needed
        for plugin_id in _BUNDLED_PLUGINS:
            target = obsidian_dir / 'plugins' / plugin_id
            target.mkdir(parents=True, exist_ok=True)
            # copy the plugin's files by name (a stray file beside them in the
            # package folder -- an OS sidecar, an editor backup -- never ships),
            # atomically, so a crash mid-copy never leaves Obsidian a torn file
            for asset in _BUNDLED_PLUGIN_ASSETS:
                bundled = _BUNDLED_PLUGIN_DIR.joinpath(plugin_id, asset)
                text = bundled.read_text(encoding='utf-8')
                wiki.util.fs.write_atomic(target / asset, text)
        # create or merge each top-level json file, every one read and merged
        # before any is written (atomically, so a crash mid-write never leaves
        # a torn file the next merge rejects); the check has refused each
        # symlink git tracks, so the install follows every link
        for target, text in self._plan_vault(config_dir, None).items():
            wiki.util.fs.write_atomic(target, text)
        return warnings

    def _check_links(
        self: Wiki,
        named: Iterable[pathlib.Path],
        *,
        writes: Literal['settings', 'cache', 'index'],
        listed: _IndexLinks,
    ) -> None:
        """Check the symlinks a writing command reaches its writes through, writing nothing.

        A command that writes in the wiki runs this check before its first
        write: a clone's committed link at the wiki's folder, at ``.wiki``
        or at ``.wiki/cache`` would have it write pages, indexes, settings
        or caches wherever the link leads, outside the repository. Each
        part of each path in ``named``, the paths the command names the
        wiki by, absolute, is checked where it is a symlink, and so is
        each path below the root the command writes in or through:
        ``.wiki``, where ``writes`` is ``'settings'``; ``.wiki/cache``
        too, where it is ``'cache'``; and the search index's files there
        where it is ``'index'``: the index, its write-ahead log's two files,
        and the rollback journal SQLite opens at setup. A file the command
        writes whole, such as the settings file, replaces a link and is
        not checked. A symlink git tracks is refused, and so is one below
        a ``.git`` where git cannot tell (:func:`_link_tracking`); one git
        does not track is the user's own, and the command follows it
        except at the individual files of the search index. The
        refusal of a link on a path that names the wiki says where the link
        leads and, for a link the user made, to name the wiki by its real
        path, which holds no link: a repository above the wiki, such as a
        home folder kept as one, may track a link the user made, while a
        clone's committed link leads where the clone chose. A path on the
        way to the wiki, and where its link leads, are names a clone may
        choose, so the refusal shows each as its ``repr``: a line end or an
        escape sequence in one prints as text. ``listed`` keeps each
        repository's links for the run.

        Raises:
            ValueError: If such a path is a symlink git tracks, or cannot
                tell of.
            OSError: If a path cannot be followed, such as a missing
                folder before ``..``.

        """
        # each symlink on a path the command names the wiki by, from the top
        for path in named:
            _refuse_wiki_link(path, listed)
        # the paths below the root the command writes in or through
        if writes == 'settings':
            written = [self._root / WIKI_DIR]
        elif writes == 'cache':
            written = [self._root / WIKI_CACHE]
        else:
            written = [
                self._root / WIKI_CACHE / f'{_search._CACHE_NAME}{suffix}'
                for suffix in ('', '-wal', '-shm', '-journal')
            ]
        for path in written:
            try:
                _refuse_wiki_link(path, listed, root=self._root)
            except NotADirectoryError as e:
                # a file in place of .wiki blocks the settings read first
                if not (self._root / WIKI_DIR).is_dir():
                    raise _unreadable_settings_error(e.strerror) from e
                raise

    def _check_vault(self: Wiki, listed: _IndexLinks) -> None:
        """Check what the install of the staged config writes, writing nothing.

        ``wiki init`` and ``wiki config`` check before their first write,
        so an install (:meth:`update_config`) that would stop part way is
        refused with the tree as it was: each folder the install makes
        must be absent or a folder, each file it writes must be no folder,
        and each vault file it merges must read and merge
        (:meth:`_plan_vault`). Each file of a staged plugin it copies must
        be a regular file it can read. A bundled asset or one a pinned
        plugin's download writes must be no folder, in the vault or staged.
        A dot-named entry of the staged config, which the install
        passes over, is passed over here too. Where no staged config
        stands, the stock template the install seeds is read in its place.
        No folder the install writes in, and no file or folder it reads,
        may be a symlink git tracks (:func:`_link_tracking`), ``.wiki``
        among them: a clone's committed link would have the install write
        a file outside the wiki, such as a tool's settings, or copy one
        into the vault, such as a private key, and a link that stays in
        the wiki can lead to a file git does not track, such as one in
        ``.git``. A link git does not track is the user's own, such as an
        ``.obsidian`` folder shared between vaults, and the install
        follows it. A link in a repository where git cannot tell is
        refused too. A file the install writes that is a symlink is
        replaced, never followed. ``listed`` keeps each repository's
        links for the run, which :meth:`_check_links` shares.

        Raises:
            ValueError: If ``OFFLINE_MODE`` holds an invalid value, a path
                the install makes is of the wrong kind or a symlink git
                tracks, or cannot tell of, where it writes in a folder or
                reads a file, a staged plugin's file cannot be read, or a
                staged or vault file is malformed JSON.
            TypeError: If a staged value and the vault's cannot merge.

        """
        offline = _is_offline()
        config_dir = self._root / WIKI_DIR / 'obsidian'
        plugins_dir = self._root / '.obsidian' / 'plugins'
        # the folders the install makes, then the files it writes in each
        # plugin's folder, in the order it makes them
        _refuse_link(self._root, self._root / WIKI_DIR, listed)
        _refuse_wrong_kind(self._root, config_dir, folder=True, listed=listed)
        source = config_dir if config_dir.exists() else _TEMPLATE_DIR
        _refuse_wrong_kind(self._root, plugins_dir.parent, folder=True, listed=listed)
        _refuse_wrong_kind(self._root, plugins_dir, folder=True, listed=listed)
        # a staged folder the run may not search holds no plugins folder it
        # can reach; the listing in _plan_vault, run last, refuses it
        staged = source / 'plugins'
        folders = {source: plugins_dir.parent, staged: plugins_dir}
        _refuse_plugin_link(self._root, staged, listed)
        if os.path.isdir(staged):
            for plugin in sorted(staged.iterdir()):
                # a dot-named entry, such as an AppleDouble file, is no plugin
                if plugin.name.startswith('.'):
                    continue
                # a file is no plugin
                _refuse_plugin_link(self._root, plugin, listed)
                if not plugin.is_dir():
                    continue
                target = plugins_dir / plugin.name
                _refuse_wrong_kinds(self._root, plugin, target, listed, folders)
                # the code a run online downloads beside the plugin's copy,
                # where the copy makes a folder of a staged one (or a link
                # to one) as it stands
                if (plugin.name in _OBSIDIAN_PLUGINS) and not offline:
                    for asset in _OBSIDIAN_PLUGIN_DIGESTS[plugin.name]:
                        _refuse_wrong_kind(
                            self._root, target / asset, folder=False, listed=listed
                        )
                        if (plugin / asset).is_dir():
                            shown = str((plugin / asset).relative_to(self._root))
                            raise _vault_install_error(shown, 'is a folder')
        targets = set(folders.values())
        for plugin_id in _BUNDLED_PLUGINS:
            target = plugins_dir / plugin_id
            targets.add(target)
            _refuse_wrong_kind(self._root, target, folder=True, listed=listed)
            for asset in _BUNDLED_PLUGIN_ASSETS:
                _refuse_wrong_kind(
                    self._root, target / asset, folder=False, listed=listed
                )
                # the staged copy runs first and would create a folder
                # where the bundled file goes
                path = staged / plugin_id / asset
                if os.path.isdir(path):
                    shown = str(path.relative_to(self._root))
                    raise _vault_install_error(shown, 'is a folder')
        # a copy must not add unchecked entries to another plugin's source
        written = set()
        for path in targets:
            if path.is_dir():
                found = path.stat()
                written.add((found.st_dev, found.st_ino))
        for path in folders:
            if path.is_relative_to(self._root) and os.path.isdir(path):
                found = path.stat()
                if (found.st_dev, found.st_ino) in written:
                    shown = str(path.relative_to(self._root))
                    raise _vault_install_error(
                        shown, 'is also a folder the install writes in'
                    )
        # the top-level json files the install reads and merges
        self._plan_vault(source, listed)

    def _plan_vault(
        self: Wiki,
        config_dir: pathlib.Path,
        listed: Optional[_IndexLinks],
    ) -> dict[pathlib.Path, str]:
        """Return the text of each top-level ``.obsidian/`` file the install writes.

        Each top-level ``.json`` file of the staged config ``config_dir``
        is created from source when the vault has none, else merged into
        the vault's (:func:`_obsidian.merge_settings`); the bundled plugins
        are then enabled, and the ``app.json`` keys the vault has no value
        for seeded. A later step reads the text an earlier one plans, so
        every file is read and merged before the install writes one, and a
        file that does not read or merge is refused with the vault as it
        stood. A file it reads that is a symlink git tracks, or cannot tell
        of, is refused before the read (:func:`_refuse_link`); ``listed``
        is the check's listings, and ``None`` for the install, which
        follows every link.

        Raises:
            ValueError: If a staged or vault file is malformed JSON, or a
                symlink git tracks or cannot tell of.
            TypeError: If a staged value and the vault's cannot merge.

        """
        obsidian_dir = self._root / '.obsidian'
        texts: dict[pathlib.Path, str] = {}
        # the targets whose planned text is a staged file's as it stands
        staged: set[pathlib.Path] = set()
        # a staged folder the run may not list is refused, never taken for
        # one with no files; one that is absent, or a file, holds none
        try:
            entries = sorted(config_dir.iterdir())
        except (FileNotFoundError, NotADirectoryError):
            entries = []
        for source in entries:
            # a dot-named file, such as the ._<name> AppleDouble file macOS
            # keeps on an exFAT or SMB volume, is no part of the config
            if source.name.startswith('.'):
                continue
            # only the top-level json files are the config
            if not source.name.endswith('.json'):
                continue
            target = obsidian_dir / source.name
            # a staged file that is not UTF-8 is named, as a vault file is;
            # one that is not regular, such as a FIFO, is refused before the
            # read, which would wait for a writer, and so is a symlink git
            # tracks, whose target the install would copy into the vault
            _refuse_link(self._root, source, listed)
            try:
                text = self._read_file(source, encoding='utf-8')
            except UnicodeDecodeError as e:
                name = f'{WIKI_DIR}/obsidian/{source.name}'
                raise _malformed_json_error(name, e) from e
            # a dangling link can reach an asset once the install writes it
            _refuse_link(self._root, target, listed)
            # create from source when the target is absent
            if not target.exists():
                texts[target] = text
                staged.add(target)
                continue
            # load source and target for merge; both are user-editable, so
            # name the file on bad JSON instead of a bare, undiagnosable error,
            # one nested past the bound or holding a lone surrogate included
            try:
                source_data = wiki.util.json.bounded_loads(text)
            except json.JSONDecodeError as e:
                name = f'{WIKI_DIR}/obsidian/{source.name}'
                raise _malformed_json_error(name, e) from e
            target_data = _read_vault_json(target, texts, staged=staged)
            # merge per the install policy (arrays union, dicts deep)
            merged = _obsidian.merge_settings(
                target_data=target_data,
                source_data=source_data,
                name=source.name,
            )
            texts[target] = json.dumps(merged, indent=2) + '\n'
        # enable the bundled plugins in a separate step: the merge above runs
        # only for staged files, and the staged community-plugins.json lists
        # only the pinned downloads
        target = obsidian_dir / 'community-plugins.json'
        _refuse_link(self._root, target, listed)
        exists = (target in texts) or target.exists()
        target_data = _read_vault_json(target, texts, staged=staged) if exists else []
        merged = _obsidian.merge_settings(
            target_data=target_data,
            source_data=list(_BUNDLED_PLUGINS),
            name=target.name,
        )
        texts[target] = json.dumps(merged, indent=2) + '\n'
        # seed the app.json keys the vault has no value for, in a separate
        # step: the staged merge lets the staged side win on every run, and a
        # default must yield to the choice a user has made
        target = obsidian_dir / 'app.json'
        _refuse_link(self._root, target, listed)
        exists = (target in texts) or target.exists()
        target_data = _read_vault_json(target, texts, staged=staged) if exists else {}
        # a file holding no object has no keys to keep; the merge names it
        chosen = target_data.keys() if isinstance(target_data, dict) else ()
        missing = {
            key: value for key, value in _APP_DEFAULTS.items() if key not in chosen
        }
        if missing:
            merged = _obsidian.merge_settings(
                target_data=target_data,
                source_data=missing,
                name=target.name,
            )
            texts[target] = json.dumps(merged, indent=2) + '\n'
        return texts

    @functools.cached_property
    def _git_inputs(self: Wiki) -> GitInputs:
        """Return the files git reads the root's attributes and ignore rules from."""
        return GitInputs(self._root)

    def _refuse_irregular_ignores(
        self: Wiki,
        candidates: Iterable[str],
        *,
        personal: bool = True,
    ) -> None:
        """Refuse an ignore file a ``git check-ignore`` of ``candidates`` reads.

        git reads the ``.gitignore`` from the repository's top level down
        to the folder of each probed path, the repository's
        ``info/exclude`` and, unless ``personal`` is false for a probe
        that pins it out, the user's global file; its read of one that
        is a FIFO waits for a writer, so the probe would hang
        (:class:`wiki.util.git.GitInputs`).
        """
        parents = (candidate.rpartition('/')[0] for candidate in candidates)
        folders = [self._root / name for name in _enclosing_folders(parents)]
        self._git_inputs.refuse('ignores', folders=folders, personal=personal)

    def _refuse_irregular_status_inputs(self: Wiki, folder: pathlib.Path) -> None:
        """Refuse a file ``git status`` reads for ``folder``'s scope that is a FIFO.

        git reads the ``.gitattributes`` from the repository's top level
        down to the folder of each tracked file of the scope it looks
        into, the repository's ``info/attributes``, ``info/exclude`` and
        the user's global files of both kinds, and its read of one that
        is a FIFO waits for a writer, so the read of the edits would
        hang (:class:`wiki.util.git.GitInputs`).
        The tracked files come from the index, which ``git ls-files``
        reads without a look at any attributes, so a folder the walk
        takes out -- excluded, gitignored or a dot folder -- is judged
        too, as is each folder between the scope and a tracked file.
        Outside a repository nothing is judged.
        """
        if not self._in_repository():
            return
        # the scope goes as ./<path>, as the status read takes it
        scope = f'./{self._relpath(folder)}'
        cmd = ['--no-optional-locks', 'ls-files', '-z', '--', scope]
        result = wiki.util.git._git(cmd, cwd=self._root, raw=True)
        # the folders from the root down to the scope, then those holding the
        # scope's tracked files
        names = [self._relpath(folder)]
        if (result is not None) and (result.returncode == 0):
            for entry in result.stdout.split(b'\0'):
                if entry:
                    names.append(os.fsdecode(entry).rpartition('/')[0])
        folders = [self._root / name for name in _enclosing_folders(names)]
        self._git_inputs.refuse('attributes', folders=folders)
        self._git_inputs.refuse('ignores')

    def _refuse_enclosing_wiki(self: Wiki, folder: pathlib.Path) -> None:
        """Refuse a scope strictly inside a nested declared wiki.

        The plan derives every ``name:`` against ``self._root``, so a scope
        below a foreign ``.wiki/settings.json`` would rewrite the nested
        wiki's paths against the outer root; the descendant scan in
        :meth:`update`/:meth:`lint` catches an enclosed marker, but the
        scope's own ancestors are outside that walk, so check them here.
        """
        # an unscoped run has no ancestors inside the wiki to check; walking
        # folder.parents would never hit the break and probe above the root
        if folder == self._root:
            return
        for ancestor in folder.parents:
            if ancestor == self._root:
                break
            if (ancestor / WIKI_SETTINGS).is_file():
                raise ValueError(
                    f'Path is inside the wiki at: {diagnostic(ancestor)};'
                    f' nested wikis are not supported.'
                )

    @format.run_scoped
    def update(
        self: Wiki,
        name: Optional[str] = None,
        *,
        check: bool = False,
    ) -> list[str]:
        """Update wiki files.

        Walks the filesystem, refreshing category labels from child
        frontmatter and preserving existing descriptions. Adds
        frontmatter to pages that lack it (seeding ``title:`` from an
        authored H1, so adoption preserves the heading, while a page
        with no H1 gains the path-joined heading in its body, never a
        seeded title), announcing each adoption; a page whose
        frontmatter never closes (no closing ``---``) is left untouched
        and warned about rather than rewritten, and an existing index
        with no (closed) frontmatter -- an emptied or truncated file --
        is likewise skipped with a notice rather than rebuilt from
        scratch.

        An authored ``title:`` (on an index or a page) wins the file's
        H1 and is kept directly under ``name:``; a blank or lowercase
        ``null`` value unsets it -- the line is removed. Under
        ``titles.required`` (``.wiki/settings.json``) a missing title is
        instead seeded as a ``title: null`` placeholder, kept for lint
        to fail until a value is authored.

        Broken links (targets in the existing index that no longer
        resolve to an indexed entry) are pruned, each removal
        announced per link -- the filesystem is the source of truth,
        so a deleted target takes its row with it (git carries the
        history). A pruned link whose target still exists on disk as
        a symlinked file is additionally warned about as a symlink
        skip -- symlinked files are excluded from the walk. One whose
        target still exists on disk under an ``exclude.patterns``
        glob (``.wiki/settings.json``) is likewise warned about as an
        exclusion skip naming the pattern, and one the enclosing git
        repository's ignore rules fence is warned about as a
        gitignore skip -- excluded paths are not indexed. A file
        whose only drift is CRLF line endings is rewritten,
        normalizing it to LF. Every notice is emitted
        individually -- output modes (the CLI's condensed default)
        are the caller's concern.

        A file edited since its ``updated:`` stamp is restamped as a
        tool write would be: inside a git repository, a tracked file
        that differs from HEAD while its stamp still reads as HEAD's
        changed after it was stamped (:meth:`_edited_since_stamp`). A
        clean checkout, or a wiki outside git, restamps nothing.

        Emits a notice for each new link added with a placeholder
        ``...`` description and when a deleted ``.wiki/cache/`` is
        recreated, and a warning for each index-side link description
        overwritten because it diverged from its page's frontmatter
        ``desc`` (the source of truth -- the page is the place to
        edit). A missing ``.wiki/settings.json`` -- the declared-root
        marker -- is restored as ``{}`` (all defaults; policy is never
        invented) with a notice; a dry run leaves it untouched,
        neither restoring nor reporting it (the CLI's resolver
        names it instead). A missing one git still holds is never
        restored: the write and the dry run refuse alike
        (:meth:`_refuse_lost_settings`). A setting the file holds to no
        effect is warned about ahead of every other notice
        (:meth:`_warn_settings`).

        Args:
            name: Restrict scope to named subtree (relative
                path). ``None`` means the entire wiki.
            check: Report the files that would change without writing
                them (a dry run).

        Returns:
            List of relative paths of updated files (or, when ``check``
            is set, the files that *would* be updated).

        Raises:
            ValueError: If the scope encloses a nested declared wiki (a
                directory carrying its own ``.wiki/settings.json``) --
                sweeping across it would absorb that wiki, so the write
                and the dry run refuse alike, naming the nested root.
            ValueError: If a scope file carries merge conflict markers
                outside a well-formed ``no-lint`` region -- the plan
                would read the markers as authored content and bake
                them into the rewrite, so the write and the dry run
                refuse alike, naming every marked file.
            ValueError: If ``.wiki/settings.json`` is missing while git
                still holds it -- the sweep would run on defaults, so
                the write and the dry run refuse alike.
            ValueError: If an attributes or ignore file that ``git``
                reads for the scope is a FIFO
                (:meth:`_refuse_irregular_ignores`,
                :meth:`_refuse_irregular_status_inputs`).
            ValueError: If an index in the scope is not a plain file of
                its own -- neither a file nor a folder, a broken link, the
                same file as a file the walk keeps, or a symlink to any
                other file -- so the write and the dry run refuse alike,
                naming it, before any write; a write of one folder refuses
                such an index anywhere in the wiki (:meth:`_walk_root`).

        Note:
            A scoped update (``name`` set) does not refresh the parent
            index label for a category change at the scope root, since
            the parent folder is outside the scope.

        """
        # check every settings block before anything else, then say what
        # the file holds to no effect
        settings_link = wiki.util.fs.broken_link(self._root / WIKI_SETTINGS)
        self._validate_settings()
        self._warn_settings()
        # resolve the scope first, so a bad entry fails before the write
        # sweeps below mutate anything
        if name:
            folder = self._resolve_folder(name)
        else:
            folder = self._root
        # a scope inside a nested declared wiki would sweep it against the
        # outer root -- refuse before any mutation (the descendant scan below
        # covers an enclosed marker; this covers an enclosing one)
        self._refuse_enclosing_wiki(folder)
        # TODO: remove back-compat in future version
        self._refuse_legacy_layout()
        # a settings file git still holds is never swept past on defaults
        self._refuse_lost_settings()
        # one walk of the scope: the untrackable-row note, the nested-root
        # scan, and the plan read the same folders and pages; nothing the run
        # itself does between the walk and the plan touches the walked tree
        # (_ensure_settings writes under .wiki/, a dot path the walk never
        # lists, and creates only a missing root, re-walked below), and the
        # plan re-judges each walked folder and page it reads
        walk = self._walk(folder)
        # the sweep is where a row for an untrackable path gets minted, so
        # the divergence is named as it happens, not only at the next lint;
        # no repository, no divergence to warn about
        if self._in_repository():
            self._warn_untrackable_rows(walk)
        # refuse to sweep across a nested declared wiki: absorbing it would
        # rewrite its name: paths against the wrong root, and a dry run
        # would preview that same absorption, so both refuse alike
        for nested, _ in walk:
            if (nested != self._root) and (nested / WIKI_SETTINGS).is_file():
                raise _encloses_wiki_error(nested)
        # a file git status reads for the scope that is a FIFO would hold the
        # read of the edits until a writer came
        self._refuse_irregular_status_inputs(folder)
        # the root's walk the counts refresh takes, when the run has made one
        counts_walk = None
        # a dry run reports without mutating, so the marker guarantee
        # applies only to a writing run
        if not check:
            # refuse, before the writes, an index the counts refresh would
            # refuse after them, and hand that refresh the walk
            if folder != self._root:
                # the sweep `new` runs inside takes the walk `new` took
                if self._unwalkable_refused:
                    counts_walk = self._unwalkable_walk
                else:
                    counts_walk = self._walk_root()
            # The sweep inside new must not restore over a link that lost
            # its target after the pre-flight.
            if not self._settings_warned:
                for event in self._ensure_settings(settings_link):
                    self._dispatch_notice(event)
            self._refuse_changed_settings()
            # a root the marker restore just created walked as absent: walk it now
            if not walk:
                walk = self._walk(folder)
        # compute corrected content for the scope (single timestamp)
        now = self._utc_now()
        overlay, baseline, notices = self._plan(folder, now=now, walk=walk)
        # refuse to write over merge conflict markers: the write and the
        # dry run refuse alike, naming every marked file
        self._refuse_conflicted(baseline)
        # restamp a file edited since its stamp, as a tool write would: the
        # overlay carries each file's original stamp, so the plan alone
        # leaves a hand edit's stamp behind it; a block the plan reports as
        # malformed is left as the plan left it, since a stamp written into
        # it can leave a block the next run repairs and writes again
        malformed = {
            event.path
            for event in notices
            if isinstance(event, FrontmatterMalformedEvent)
        }
        for path in self._edited_since_stamp(folder, baseline):
            if str(path.relative_to(self._root)) in malformed:
                continue
            content = overlay[path]
            block, _ = format.extract_frontmatter(content.split('\n'))
            overlay[path] = format.restamp_updated(block, now) + content[len(block) :]
            notices.append(RestampEvent(path=str(path.relative_to(self._root))))
        # report every broken/new link (pruned or added during the run)
        # individually and statelessly; the CLI condenses by default
        for event in notices:
            self._dispatch_notice(event)
        # dry run: report which files would change without writing (a CRLF
        # file reads equal but would be rewritten, so probe its bytes too);
        # _current_text answers a file vanishing under the probe (a concurrent
        # delete) as absent, reporting it as pending rather than raising
        if check:
            return [
                str(path.relative_to(self._root))
                for path, content in overlay.items()
                if (content != self._current_text(path)) or self._has_crlf(path)
            ]
        result = self._apply_plan(overlay, baseline, now)
        # refresh the counts cache, announcing a recreated .wiki/cache/ rather
        # than restoring a deleted directory silently; the counts cover the
        # whole wiki, which an unscoped run's walk or a scoped write's
        # refusal has listed
        recreated = not (self._root / WIKI_CACHE).exists()
        if folder == self._root:
            counts_walk = walk
        self._load_counts(walk=counts_walk)
        # a refresh that found the root replaced since the walk recreated
        # nothing, so the notice keys on a root that still stands
        if recreated and not os.path.islink(self._root) and os.path.isdir(self._root):
            self.on_cache_restore(path=WIKI_CACHE)
        return result

    @format.run_scoped
    def new(
        self: Wiki,
        name: str,
        *,
        desc: str,
        content: str,
    ) -> str:
        """Create an indexed folder with an authored desc and content.

        The generator for deliberate index creation -- the mechanical
        step of an adoption ceremony -- and it refuses to emit without
        its authored inputs: descriptions and content are judgment,
        never auto-stubbed, so a missing one is a loud refusal here
        rather than a placeholder for a later lint to nag about.
        Creates the folder when missing (an existing folder of raw
        files is the expected shape), writes its ``_index.md`` carrying
        ``desc`` and ``content``, and runs a scoped update on the
        parent folder so the folder's own rows and the parent's new row
        -- desc propagated -- wire in the same pass. The sweep covers
        the parent's whole subtree -- the entire wiki for a top-level
        folder -- so pending maintenance in that scope (adoptions,
        prunes) lands in the same run; the sweep's own refusals are
        pre-flighted before the write against the scope as walked, so
        a refusal strands a half-written adoption only when a
        concurrent writer lands its cause -- a conflict-marked page, a
        nested declared wiki -- after that walk.

        Args:
            name: Folder to create and index (relative path below the
                wiki root); its parent must already exist and be
                indexed, since every level carries its own authored
                index.
            desc: Authored frontmatter description (a multi-line value
                writes as a block scalar).
            content: Authored content for the section below ``***``.

        Returns:
            Root-relative path of the created index file.

        Raises:
            ValueError: If ``desc`` or ``content`` is blank or the
                ``...`` placeholder, or the target is the wiki root,
                outside it, missing its indexed parent, reached through a
                symlinked segment, excluded from indexing (a pattern or
                the repo's gitignore fence), already a file or an
                indexed folder, or named blank, with white space at an
                end, or against the naming policy, or an index from the
                root down to its parent is neither a regular file nor a
                folder, or one down to the target is a broken link.
            ValueError: If the wiring sweep would refuse -- merge
                conflict markers in the authored input or the parent
                scope, an index in the wiki that is not a plain file of
                its own, a nested declared wiki within it, a missing
                ``.wiki/settings.json`` git still holds, or an attributes
                or ignore file its ``git`` calls read that is not a
                regular file -- each checked before the write, with
                nothing created.

        """
        # check every settings block before anything else, then say what
        # the file holds to no effect
        settings_link = wiki.util.fs.broken_link(self._root / WIKI_SETTINGS)
        self._validate_settings()
        self._warn_settings()
        # the authored inputs are the point: refuse placeholders outright,
        # never stub them
        desc = desc.strip()
        content = content.strip()
        if (not desc) or (desc == '...'):
            raise ValueError(
                'A desc is required (descriptions are authored, never stubbed).'
            )
        if (not content) or (content == '...'):
            raise ValueError(
                'Content is required (the section below *** is authored,'
                ' never stubbed).'
            )
        # contain the target to the root lexically (user input)
        literal = pathlib.Path(name)
        joined = os.path.normpath(self._root / literal)
        folder = pathlib.Path(joined)
        if folder == self._root:
            raise ValueError('The root index belongs to `wiki init`.')
        if not folder.is_relative_to(self._root):
            raise self._outside_root(name)
        # bring the part of the target that exists to its on-disk casing, so
        # the checks below, the pre-flight and the sweep judge one spelling
        existing = folder
        while not existing.is_dir():
            existing = existing.parent
        folder = self._true_case(existing) / folder.relative_to(existing)
        self._refuse_enclosing_wiki(folder)
        # refuse names the policy rejects and paths indexing cannot reach --
        # an index written there would be junk no later walk sees or repairs;
        # white space at an end of a name is lost wherever the name is typed
        # (read refuses a blank one), so it is refused before any policy
        for part in folder.relative_to(self._root).parts:
            if not part.strip():
                violation = 'a blank name'
            elif part.strip() != part:
                violation = 'opens or ends with white space'
            else:
                violation = self._name_violation(part)
            if violation is not None:
                raise ValueError(f'Invalid folder name {part!r}: {violation}')
        # a symlinked segment is excluded from every walk and may point outside
        # the root, so writing through one would land an invisible index -- or
        # an out-of-root file the lexical containment above cannot see
        current = self._root
        for part in folder.relative_to(self._root).parts:
            current = current / part
            if current.is_symlink():
                crossed = current.relative_to(self._root).as_posix()
                raise ValueError(
                    f'Path crosses a symlink at: {crossed!r};'
                    ' symlinked directories are not indexed.'
                )
        if pattern := self._excluded_by(folder):
            raise ValueError(
                f'Folder is excluded from indexing (exclude.patterns {pattern!r}).'
            )
        # probe the fence directly: the cached fence set enumerates existing
        # paths only, and the target may not exist yet
        relative = folder.relative_to(self._root).as_posix()
        if self._probe_gitignore_fence(relative):
            raise ValueError(
                'Folder is gitignored, or its _index.md is;'
                ' gitignored paths are not indexed.'
            )
        if folder.is_file():
            raise ValueError(f'A file already stands at: {name!r}')
        # each level carries its own authored index, so the parent must
        # exist -- creating it here would mint placeholder ancestors.
        # Check the typed parent too where normpath can hide a missing
        # folder before '..'
        missing = None
        if not folder.parent.is_dir():
            missing = folder.parent.relative_to(self._root)
        elif ('..' in literal.parts) and not (self._root / literal.parent).is_dir():
            missing = literal.parent
        if missing is not None:
            raise ValueError(
                f'Parent folder does not exist: {missing.as_posix()!r};'
                f' create it first (each level carries its own index).'
            )
        # an unindexed non-root parent is refused the same way: the scoped
        # sweep below would mint its index as a placeholder and never
        # replans above its scope, so the chain would dangle from the root
        if (folder.parent != self._root) and not (folder.parent / WIKI_INDEX).is_file():
            parent_name = folder.parent.relative_to(self._root).as_posix()
            raise ValueError(
                f'Parent folder is not indexed: {parent_name!r};'
                f' run `wiki new` on it first (each level carries its'
                f' own authored index).'
            )
        # refuse, before the write, an index from the root to the parent that
        # is neither a file nor a folder (a FIFO), or one to the target that is
        # a link we cannot follow -- the sweep would refuse it after writing
        levels = folder.relative_to(self._root).parts
        for end in range(len(levels) + 1):
            index = self._root.joinpath(*levels[:end], WIKI_INDEX)
            try:
                status = os.stat(index)
            except OSError as e:
                if reason := _index_link_reason(index, e):
                    shown = self._relpath(index)
                    raise _unreadable_index_error(shown, reason) from e
                continue
            mode = status.st_mode
            if (end < len(levels)) and not (stat.S_ISREG(mode) or stat.S_ISDIR(mode)):
                raise self._not_regular_error(index)
        # any entry at the index's name counts as one, a dangling link too
        index_path = folder / WIKI_INDEX
        index_exists = (
            f'Index already exists: {diagnostic(index_path.relative_to(self._root))}'
            f' (edit it; the generator never overwrites).'
        )
        if os.path.lexists(index_path):
            raise ValueError(index_exists)
        # render the index up front: authored input whose marker-shaped
        # lines would refuse the sweep is caught at the boundary, before
        # anything lands on disk
        now = self._utc_now()
        display = self._path_to_name(folder)
        frontmatter = format.build_frontmatter(
            name=display,
            created=now,
            updated=now,
            desc=desc,
        )
        text = format.render_index(
            heading=display,
            frontmatter=frontmatter,
            links=[],
            user_content=content,
            delimiter=self.index_delimiter,
        )
        if _conflict_marker_lines(text):
            raise ValueError(
                'Merge conflict markers in the authored input; resolve them and rerun.'
            )
        # pre-flight the wiring sweep's refusals against the parent scope (a
        # discarded dry plan): a refusal after the write would strand a
        # half-adoption whose retry dead-ends on the never-overwrites guard
        parent = folder.parent
        scope = None
        if parent != self._root:
            scope = parent.relative_to(self._root).as_posix()
        # TODO: remove back-compat in future version
        self._refuse_legacy_layout()
        # a settings file git still holds is never swept past on defaults
        self._refuse_lost_settings()
        # one walk of the parent scope for the nested-root scan and the dry
        # plan; nothing between them touches the walked tree
        walk = self._walk(parent)
        for nested, _ in walk:
            if (nested != self._root) and (nested / WIKI_SETTINGS).is_file():
                raise _encloses_wiki_error(nested)
        self._refuse_irregular_status_inputs(parent)
        # the sweep of a folder below the root refuses an index beside its
        # scope only as it refreshes the counts, after the write; the walk
        # serves that refresh
        root_walk = None
        if parent != self._root:
            root_walk = self._walk_root()
        _, baseline, _ = self._plan(parent, now=now, walk=walk)
        self._refuse_conflicted(baseline)
        # free the pre-flight's walk and baseline before the sweep below walks and
        # plans the scope again, so one plan of the scope sits in memory at a
        # time; the root's walk, which holds paths alone, stays for the refresh
        del walk, baseline
        # Settle the marker before the index: a competing save can exclude
        # the very folder the index would adopt.
        for event in self._ensure_settings(settings_link):
            self._dispatch_notice(event)
        self._refuse_changed_settings()
        # write the index, links left to the sweep below, with a step that
        # fails on a name taken since the check above, by another run or an
        # editor, so that index is never replaced
        made = not folder.exists()
        folder.mkdir(exist_ok=True)
        try:
            wiki.util.fs.write_new(index_path, text)
        except FileExistsError:
            raise ValueError(index_exists) from None
        # the root's walk lists a folder that stood; one made here joins it
        if made and (root_walk is not None):
            root_walk.append((folder, []))
        # the scoped sweep adds the folder's own rows and the parent's new
        # row, propagating the desc, so the adoption lands converged; the
        # settings warnings are out already, and so is the refusal of an
        # index the walk refuses
        self._settings_warned = True
        self._unwalkable_refused = True
        self._unwalkable_walk = root_walk
        try:
            self.update(name=scope)
        finally:
            self._settings_warned = False
            self._unwalkable_refused = False
            self._unwalkable_walk = None
        return str(index_path.relative_to(self._root))

    @format.run_scoped
    def lint(
        self: Wiki,
        name: Optional[str] = None,
    ) -> list[Issue]:
        """Check wiki health.

        Reports two kinds of issue:

        - **Out of date:** any file ``update`` would rewrite, shown as
          a unified diff of the change it would make -- a byte
          comparison against the plan (:meth:`_plan`), so lint flags
          what ``update`` changes but the restamp of a file edited by
          hand since its last commit (:meth:`_edited_since_stamp`),
          which lint does not judge. (A file with merge conflict
          markers is reported only as such, with its diff
          suppressed.) A bare page (no frontmatter) is additionally
          named as one, so the pending adoption is legible without
          reading its diff.
        - **Needs attention:** problems ``update`` cannot fix --
          invalid names, merge conflict markers (``update`` refuses
          the sweep until they are resolved), unclosed page
          frontmatter, emptied or truncated indexes, nested wiki roots
          (``update`` refuses to sweep across a directory declaring
          its own ``.wiki/settings.json``), likely formatter
          damage (escaped wikilinks, or a thematic break standing
          where ``***`` belongs), hand-wrap mangles (a hyphen dangle,
          or a list marker mid-sentence or directly under a
          paragraph), missing trailing periods, unparseable
          ``created:``/``updated:`` stamps (the fields are
          tool-owned, so a parseable value is never judged), a control
          character in a double-quoted ``name``, ``title``, ``desc``, or
          ``category`` (a backslash escape decoded where LaTeX was
          typed), a ``name``, ``title``, ``desc``, or ``category`` whose
          value is a YAML mapping or list, broken
          index links (targets that no longer exist; ``update`` prunes
          these, so the row is also part of the file's pending diff --
          a target still on disk as a symlinked file is named as such,
          symlinked files are not indexed, a target still on disk
          under an ``exclude.patterns`` glob is named with its
          pattern, and one the enclosing repo's gitignore fences is
          named as gitignored), directory links in user content (a
          wikilink target naming a folder rather than the folder's
          ``_index`` page -- in this wiki, or in another wiki a
          ``links.external`` folder admits, judged by that wiki's own
          settings -- flagged with the ``/_index`` form as the fix),
          relative links inside the wiki (a ``./`` or ``../`` target
          that lands inside the wiki -- every target is read from the
          wiki root; flagged with the prefix-free form as the fix, as is
          a prefixed target that misses under a ``links.external`` folder
          while naming something in the wiki from the page's folder),
          absolute links inside the wiki (an absolute path to an in-wiki
          target; flagged with the prefix-free form as the fix),
          outside links under no allowlisted folder (a ``./`` or
          ``../`` target that lands outside every ``links.external``
          folder, whatever is on disk; flagged with the entry to add), a
          missing or unfilled ``title:`` under ``titles.required``, and
          stale links in user content under ``lint.strict`` (otherwise
          soft notes, below).

        Every line begins with the relevant path; an out-of-date file's
        diff follows its ``Requires update`` header, indented.

        A ``<!-- start: no-lint -->`` ... ``<!-- end: no-lint -->`` region
        suppresses the positional rules (conflict markers, escaped
        wikilinks, wrap mangles, stale, outside, directory, relative, and
        absolute links, control characters in content) for the lines it
        wraps; file-level checks ignore regions, and a nested or dangling
        region marker is itself a hard issue.

        Placeholder and oversized descriptions, empty content sections,
        stale links in user content (index bodies and pages -- the
        generated link block's broken-link check is the hard surface; a
        target outside the root resolves only under a folder
        ``links.external`` allowlists), a ``links.external`` entry
        naming no folder on this machine (noted once per run; links into
        it go unchecked), CRLF line endings (which the next
        ``update`` normalizes), and control characters in authored
        content (a page's body bar its H1, an index's text below the
        delimiter; a tab and a line break are text) are soft notes (stderr)
        and do not count as issues; ``lint.strict`` makes the stale links
        issues. A setting the file holds to no effect is a soft note too,
        ahead of the others (:meth:`_warn_settings`).

        Args:
            name: Restrict scope to named subtree (relative
                path). ``None`` means the entire wiki.

        Returns:
            List of issues -- each an :class:`Issue`, a ``str`` subclass
            reading as its prose line while carrying its machine
            ``kind`` and per-kind payload ``fields``.

        """
        # check every settings block before anything else, say what the
        # file holds to no effect, then check the one links.external rule
        # that follows a path on disk
        self._validate_settings()
        self._warn_settings()
        self._refuse_aliased_link_folders()
        # resolve folder
        if name:
            folder = self._resolve_folder(name)
        else:
            folder = self._root
        # a scope inside a nested declared wiki would preview the wrong plan
        # (names against the outer root) -- refuse before planning, as update
        # does (the enclosed-marker case is reported per-folder below)
        self._refuse_enclosing_wiki(folder)
        # TODO: remove back-compat in future version
        self._refuse_legacy_layout()
        # a settings file git still holds is never swept past on defaults
        self._refuse_lost_settings()
        # a merge=wiki attributes map without its config half, or without
        # its page line, means git text-merges silently: note each gap
        # (soft) before a merge pays for it
        self._warn_merge_wiring()
        # inside a repository the untrackable-row note walks the scope and the
        # plan reads that walk (nothing between the walk and the plan touches
        # the walked tree); outside one there is no note, and the plan
        # walks for itself
        walk = None
        if self._in_repository():
            walk = self._walk(folder)
            self._warn_untrackable_rows(walk)
        # a links.external entry naming no folder on this machine is one note
        # per run, not one per link
        self._warn_missing_link_folders()
        # compute what update would write (the source of truth for drift); the
        # blocks the planners keep as written come back as notices, keyed here
        # by path like the overlay, so lint names the refusals update applies
        now = self._utc_now()
        overlay, _, notices = self._plan(folder, now=now, walk=walk)
        malformed = {
            self._root / event.path: event.reason
            for event in notices
            if isinstance(event, FrontmatterMalformedEvent)
        }
        # walk all directories
        result = []
        folders = self._find_dirs(folder)
        for folder in folders:
            folder_relpath = folder.relative_to(self._root)
            # a nested declared root marks a foreign wiki: update refuses to
            # sweep across it, so name the marker as the root cause
            if (folder != self._root) and (folder / WIKI_SETTINGS).is_file():
                result.append(
                    Issue(
                        f'{folder_relpath}/: Nested wiki root (declared by'
                        f' {WIKI_SETTINGS}); update refuses to sweep across it',
                        kind='nested_wiki_root',
                        path=str(folder_relpath),
                    )
                )
            # check folder name
            if folder != self._root:
                violation = self._name_violation(folder.name)
                if violation is not None:
                    result.append(
                        Issue(
                            f'{folder_relpath}/: Invalid folder name: {violation}',
                            kind='invalid_folder_name',
                            path=str(folder_relpath),
                            reason=violation,
                        )
                    )
            # flag a folder that shadows a same-named page: read <name> returns the
            # folder index, hiding <name>.md (resolution is directory-first); a
            # folder vanishing between the walk and this listing (a concurrent
            # delete) lints as absent from the walk
            try:
                children = sorted(folder.iterdir())
            except FileNotFoundError:
                continue
            for child in children:
                if child.is_dir() and not self._is_excluded_dir(child):
                    page = child.with_name(child.name + '.md')
                    if page.is_file():
                        page_relpath = page.relative_to(self._root)
                        result.append(
                            Issue(
                                f'{page_relpath}: Shadowed by folder {child.name}/',
                                kind='shadowed_page',
                                path=str(page_relpath),
                                folder=child.name,
                            )
                        )
            # check the index; read-then-catch rather than an exists probe: an
            # index vanishing between probe and read (a concurrent delete)
            # must lint as missing, not raise
            index_path = folder / WIKI_INDEX
            try:
                text = self._read_text(index_path)
            except FileNotFoundError:
                text = None
            if text is None:
                # update would create it; pages below are still linted
                result.append(
                    Issue(
                        f'{folder_relpath}/: Missing index',
                        kind='missing_index',
                        path=str(folder_relpath),
                    )
                )
                pages = self._find_pages(folder)
            else:
                index_relpath = index_path.relative_to(self._root)
                # mask code once per file; the region parse and the
                # escaped-wikilink scan below share it
                masked = wiki.util.markdown.mask_code(text)
                # CRLF endings read clean through universal newlines; note
                # the pending normalization rather than failing the file
                if self._has_crlf(index_path):
                    self.on_crlf_notice(path=str(index_relpath))
                # list the folder once the index is in hand: the
                # delimiter probe, the broken-link check, and the page
                # walk below read one listing, each entry judged once;
                # a folder vanishing between the walk and this listing
                # (a concurrent delete) has no children left to check
                try:
                    listing = self._find_entries(folder)
                except FileNotFoundError:
                    listing = ([], [])
                _, pages = listing
                # region directives: no-lint suppresses the positional rules
                # below, and a malformed pairing is itself a hard issue
                suppressed, region_issues = self._lint_regions(index_path, masked)
                result.extend(region_issues)
                # conflict markers take precedence over the generated diff
                markers = _conflict_marker_lines(text)
                if any(n not in suppressed for n in markers):
                    result.append(
                        Issue(
                            f'{index_relpath}: Merge conflict markers',
                            kind='conflict_markers',
                            path=str(index_relpath),
                        )
                    )
                else:
                    # the resolution's other half: a hint the driver planted
                    # for the hand-resolution, kept after the markers went
                    hints = _merge_hint_lines(text)
                    if any(n not in suppressed for n in hints):
                        result.append(
                            Issue(
                                f'{index_relpath}: Leftover merge repair hint;'
                                ' delete the hint comment line',
                                kind='merge_hint',
                                path=str(index_relpath),
                            )
                        )
                    # out of date: show what update would change
                    diff = self._diff(index_path, overlay, current=text)
                    if diff:
                        result.append(diff)
                    # a missing *** delimiter collapses the link block into user
                    # content; the diff already flags the rewrite -- name the marker
                    # (and, for a thematic break in its place, the likely formatter)
                    if self._index_missing_marker(folder, text=text, listing=listing):
                        if self._index_mangled_marker(folder):
                            result.append(
                                Issue(
                                    f'{index_relpath}: Index missing ***'
                                    ' delimiter with a thematic break in its'
                                    ' place: likely formatter damage (keep'
                                    ' generic markdown formatters off the'
                                    ' wiki; see README)',
                                    kind='missing_delimiter',
                                    path=str(index_relpath),
                                )
                            )
                        else:
                            result.append(
                                Issue(
                                    f'{index_relpath}: Index missing *** delimiter',
                                    kind='missing_delimiter',
                                    path=str(index_relpath),
                                )
                            )
                    # an escaped wikilink is the other formatter signature
                    escaped = format.escaped_wikilink_lines(masked)
                    if any(n not in suppressed for n in escaped):
                        result.append(
                            Issue(
                                f'{index_relpath}: Escaped wikilinks: likely'
                                ' formatter damage (keep generic markdown'
                                ' formatters off the wiki; see README)',
                                kind='escaped_wikilinks',
                                path=str(index_relpath),
                            )
                        )
                    # human-only checks on current content
                    frontmatter, links, user_content = format.parse_index(
                        text,
                        delimiter=self.index_delimiter,
                    )
                    # an index with no closed frontmatter is emptied or
                    # truncated; update keeps it as-is (see _plan_index), so
                    # surface the recovery paths as a hard issue
                    if not frontmatter:
                        result.append(
                            Issue(
                                f'{index_relpath}: Empty or truncated index (no'
                                ' frontmatter); restore it from git or delete'
                                ' it to rebuild',
                                kind='truncated_index',
                                path=str(index_relpath),
                            )
                        )
                    else:
                        result.extend(self._lint_unrepairable(index_path, malformed))
                    result.extend(self._lint_desc(index_path, frontmatter))
                    result.extend(self._lint_title(index_path, frontmatter))
                    result.extend(self._lint_timestamps(index_path, frontmatter))
                    result.extend(self._lint_frontmatter_yaml(index_path, frontmatter))
                    result.extend(self._lint_field_controls(index_path, frontmatter))
                    result.extend(self._lint_field_types(index_path, frontmatter))
                    # the root display name has no enclosing dir to validate it
                    if folder == self._root:
                        root_name = format.read_frontmatter_name(frontmatter)
                        violation = None
                        if root_name:
                            violation = self._name_violation(root_name)
                        if violation is not None:
                            result.append(
                                Issue(
                                    f'{index_relpath}: Invalid wiki name'
                                    f' {root_name!r}: {violation}',
                                    kind='invalid_wiki_name',
                                    path=str(index_relpath),
                                    name=root_name,
                                    reason=violation,
                                )
                            )
                    # broken links (targets gone; update prunes them) + descriptions
                    # -- matched by normalized identity, as _merge_links matches
                    expected_targets = {
                        unicodedata.normalize('NFC', target)
                        for target, _ in self._build_expected_links(
                            folder,
                            listing=listing,
                        )
                    }
                    for target, label, link_desc in links:
                        if label == '..':
                            continue
                        # broken link: target no longer on the filesystem (a
                        # target still on disk as a symlinked or pattern-
                        # excluded file is not missing, so name the exclusion
                        # as the cause)
                        if unicodedata.normalize('NFC', target) not in expected_targets:
                            if self._is_symlink_skipped(target):
                                result.append(
                                    Issue(
                                        f'{index_relpath}: Link'
                                        f' [[{target}|{label}]] targets a'
                                        ' symlink; symlinked files are not'
                                        ' indexed',
                                        kind='symlink_link_target',
                                        path=str(index_relpath),
                                        target=target,
                                        label=label,
                                    )
                                )
                            elif pattern := self._target_excluded_by(target):
                                result.append(
                                    Issue(
                                        f'{index_relpath}: Link'
                                        f' [[{target}|{label}]] targets an'
                                        ' excluded path; excluded paths are'
                                        ' not indexed (exclude.patterns:'
                                        f' {pattern!r})',
                                        kind='excluded_link_target',
                                        path=str(index_relpath),
                                        target=target,
                                        label=label,
                                        pattern=pattern,
                                    )
                                )
                            elif self._target_gitignored(target):
                                result.append(
                                    Issue(
                                        f'{index_relpath}: Link'
                                        f' [[{target}|{label}]] targets a'
                                        ' gitignored path; gitignored paths'
                                        ' are not indexed',
                                        kind='gitignored_link_target',
                                        path=str(index_relpath),
                                        target=target,
                                        label=label,
                                    )
                                )
                            else:
                                result.append(
                                    Issue(
                                        f'{index_relpath}: Broken link'
                                        f' [[{target}|{label}]]',
                                        kind='broken_link',
                                        path=str(index_relpath),
                                        target=target,
                                        label=label,
                                    )
                                )
                            continue
                        # the period check applies only to an authored description:
                        # when the child supplies a real desc, update propagates it,
                        # so any drift (period included) is the diff's concern --
                        # resolved like update (_target_page), so a raw file's row
                        # stays authored despite a same-named sidecar page
                        child_page = self._target_page(target)
                        child_text = None
                        if child_page is not None:
                            child_text = self._current_text(
                                path=child_page,
                                overlay=overlay,
                            )
                        child_desc = None
                        if child_text is not None:
                            child_frontmatter, _ = format.parse_page(child_text)
                            child_desc = format.read_frontmatter_desc(child_frontmatter)
                        if not (child_desc and (child_desc != '...')):
                            result.extend(
                                self._lint_link_desc(
                                    path=index_path,
                                    target=target,
                                    label=label,
                                    link_desc=link_desc,
                                )
                            )
                    # hand-wrap artifacts in the link rows, user content,
                    # and raw desc lines are hard issues
                    result.extend(
                        self._lint_wrap_mangles(
                            path=index_path,
                            text=text,
                            masked=masked,
                            suppressed=suppressed,
                            frontmatter=frontmatter,
                        )
                    )
                    # stale links in user content and empty content are soft
                    # notes; directory links in user content are hard issues
                    result.extend(self._lint_stale_links(index_path, user_content))
                    if not user_content.strip():
                        self.on_content_empty(path=str(index_relpath))
                    # a control character in the authored text is a soft note
                    self._lint_content_controls(
                        path=index_path,
                        text=text,
                        frontmatter=frontmatter,
                        suppressed=suppressed,
                    )
            # check pages (always, even when the index is missing)
            for page in pages:
                page_relpath = page.relative_to(self._root)
                # report an invalid name for every file, including
                # non-markdown -- validate what the wikilink would carry
                # (stem or full name per _links_by_stem)
                if self._links_by_stem(page):
                    violation = self._name_violation(page.stem)
                else:
                    violation = self._name_violation(page.name)
                if violation is not None:
                    result.append(
                        Issue(
                            f'{page_relpath}: Invalid page name: {violation}',
                            kind='invalid_page_name',
                            path=str(page_relpath),
                            reason=violation,
                        )
                    )
                # only markdown pages carry frontmatter/content to lint further
                if page.suffix != '.md':
                    continue
                # a page vanishing between the walk and the read (a concurrent
                # delete) lints as absent from the walk; the next run flags
                # the stale index row it leaves behind
                try:
                    text = self._read_text(page)
                except FileNotFoundError:
                    continue
                # mask code once per file; the region parse and the
                # escaped-wikilink scan below share it
                masked = wiki.util.markdown.mask_code(text)
                # CRLF endings read clean through universal newlines; note
                # the pending normalization rather than failing the file
                if self._has_crlf(page):
                    self.on_crlf_notice(path=str(page_relpath))
                # region directives: no-lint suppresses the positional rules
                # below, and a malformed pairing is itself a hard issue
                suppressed, region_issues = self._lint_regions(page, masked)
                result.extend(region_issues)
                # conflict markers take precedence over the generated diff
                markers = _conflict_marker_lines(text)
                if any(n not in suppressed for n in markers):
                    result.append(
                        Issue(
                            f'{page_relpath}: Merge conflict markers',
                            kind='conflict_markers',
                            path=str(page_relpath),
                        )
                    )
                    continue
                # out of date: show what update would change
                diff = self._diff(page, overlay, current=text)
                if diff:
                    result.append(diff)
                # an escaped wikilink is the signature of formatter damage
                # (update never repairs page prose, so this is a human fix)
                escaped = format.escaped_wikilink_lines(masked)
                if any(n not in suppressed for n in escaped):
                    result.append(
                        Issue(
                            f'{page_relpath}: Escaped wikilinks: likely'
                            ' formatter damage (keep generic markdown'
                            ' formatters off the wiki; see README)',
                            kind='escaped_wikilinks',
                            path=str(page_relpath),
                        )
                    )
                # human-only checks on current content
                frontmatter, content = format.parse_page(text)
                # unclosed frontmatter is left untouched by update (see
                # _plan_page), so surface it as a hard issue; any other
                # frontmatterless page is bare -- name the pending adoption
                first_line = text.split('\n', 1)[0].lstrip('\ufeff')
                if not frontmatter and (first_line.strip() == '---'):
                    result.append(
                        Issue(
                            f'{page_relpath}: Malformed frontmatter (no closing ---)',
                            kind='malformed_frontmatter',
                            path=str(page_relpath),
                        )
                    )
                elif frontmatter:
                    result.extend(self._lint_unrepairable(page, malformed))
                elif not frontmatter:
                    result.append(
                        Issue(
                            f'{page_relpath}: Bare page (no frontmatter);'
                            ' update will adopt it',
                            kind='bare_page',
                            path=str(page_relpath),
                        )
                    )
                if frontmatter:
                    result.extend(self._lint_desc(page, frontmatter))
                    result.extend(self._lint_title(page, frontmatter))
                    result.extend(self._lint_timestamps(page, frontmatter))
                    result.extend(self._lint_frontmatter_yaml(page, frontmatter))
                    result.extend(self._lint_field_controls(page, frontmatter))
                    result.extend(self._lint_field_types(page, frontmatter))
                # hand-wrap artifacts in the content and raw desc lines
                # are hard issues
                result.extend(
                    self._lint_wrap_mangles(page, text, masked, suppressed, frontmatter)
                )
                # stale links in page content are soft notes; directory
                # links in page content are hard issues
                result.extend(self._lint_stale_links(page, content))
                # a control character in the authored body is a soft note
                self._lint_content_controls(page, text, frontmatter, suppressed)
        return result

    @format.run_scoped
    def read(
        self: Wiki,
        name: str,
        *,
        start: Optional[int] = None,
        stop: Optional[int] = None,
        on: str = 'lines',
    ) -> str:
        """Return content for a named wiki entry.

        Resolves relative paths: tries as directory (``_index.md``), then as
        file, then with ``.md`` extension. When ``start``/``stop`` are given,
        slices the content section by ``on`` (``lines``/``words``/``chars``);
        for markdown files the frontmatter is always preserved.

        Args:
            name: Relative path (e.g. ``core/design``).
            start: Start index (0-indexed) for the slice, in units of ``on``.
            stop: Stop index (exclusive) for the slice.
            on: Slice unit -- ``lines``, ``words``, or ``chars``.

        Returns:
            File content string.

        Raises:
            FileNotFoundError: If the resolved path does not exist.

        """
        # resolve path
        path = self._resolve_path(name)
        # read file content
        content = self._read_text(path)
        # slice content on lines/words/chars
        if (start is not None) or (stop is not None):
            content = self._slice(content, path, start, stop, on)
        return content

    @format.run_scoped
    def search(
        self: Wiki,
        query: str,
        *,
        name: Optional[str] = None,
        limit: Optional[int] = None,
        tag: Optional[str] = None,
        prefix: bool = False,
        raw: bool = False,
    ) -> list[tuple[str, str, float]]:
        """Return ranked full-text matches from an incremental FTS5 index.

        The derived index lives under ``.wiki/cache`` and refreshes changed,
        added, and removed Markdown pages before each query. Title,
        frontmatter desc, headings, and frontmatter tags receive more BM25
        weight than body prose. Index pages are never returned -- their link
        blocks duplicate child names and descs. The score is ordinal:
        comparable within a single result set, never across queries or wikis.

        Args:
            query: Search terms, or an FTS5 expression when ``raw`` is set.
            name: Restrict scope to a named subtree. ``None`` means the whole
                wiki.
            limit: Maximum number of matching pages. ``None`` means
                :data:`~wiki.constants.DEFAULT_SEARCH_LIMIT`.
            tag: Require this frontmatter tag token. ``None`` means no tag
                filter.
            prefix: Treat the final safe-query term as a prefix.
            raw: Pass ``query`` through as FTS5 syntax.

        Returns:
            ``(relative_path, snippet, score)`` tuples ordered by relevance,
            then by path among equal scores.

        """
        # check every settings block before anything else
        self._validate_settings()
        # resolve folder
        if name:
            folder = self._resolve_folder(name)
        else:
            folder = self._root
        # index pages are navigation scaffolding whose link blocks duplicate
        # child names and descs, so they stay out of the ranked corpus
        files = [
            path for path in self._search_files(self._root) if path.name != WIKI_INDEX
        ]
        # the refresh narrates a failed page read through the seam below;
        # tombstone semantics live in the refresh, so the hook fires only
        # when a read is attempted and fails, never over a standing tombstone
        return _search.search(
            root=self._root,
            files=files,
            query=query,
            folder=folder,
            limit=limit,
            tag=tag,
            prefix=prefix,
            raw=raw,
            on_unreadable=lambda relpath: self.on_read_skip(path=relpath),
        )

    @format.run_scoped
    def match(
        self: Wiki,
        pattern: str,
        *,
        name: Optional[str] = None,
        field: Optional[str] = None,
        ignore_case: bool = False,
        all_files: bool = False,
    ) -> list[tuple[str, int, str]]:
        """Match wiki content lines against a regex pattern.

        By default matches body content of wiki-tracked
        markdown files. Use ``field`` to match specific
        frontmatter fields instead. Use ``all_files`` to
        include non-markdown files. A page that is not valid
        UTF-8 is skipped with a read-skip notice; any other
        file that is not is skipped in silence.

        Args:
            pattern: Regex pattern to match.
            name: Restrict scope to named subtree (relative
                path). ``None`` means the entire wiki.
            field: Comma-separated frontmatter field names to
                match (e.g. ``'tags'``, ``'desc,name'``). When
                ``None``, matches body content only. Patterns match
                each field's value (block-scalar continuation lines
                included), never the ``key:`` prefix.
            ignore_case: Use case-insensitive matching.
            all_files: Include non-markdown files in the
                match. Non-markdown files are matched whole
                (frontmatter is a markdown concept), so ``field``
                mode never matches them.

        Returns:
            List of ``(relative_path, line_number, line_text)``
            tuples. Line numbers are 1-based.

        Raises:
            ValueError: If ``pattern`` is not a valid regex.

        """
        # check every settings block before anything else
        self._validate_settings()
        # compile pattern
        flags = re.IGNORECASE if ignore_case else 0
        # the parser refuses a repeat count past its limit and a nesting past
        # the interpreter's stack with errors of their own
        try:
            regex = wiki.util.re.quiet_compile(pattern, flags=flags)
        except (re.error, OverflowError, RecursionError) as e:
            raise ValueError(f'Invalid regex {pattern!r}: {diagnostic(str(e))}') from e
        # resolve folder scope
        if name:
            folder = self._resolve_folder(name)
        else:
            folder = self._root
        # enumerate files
        files = self._search_files(folder, all_files=all_files)
        # parse target fields ('' is an explicit empty field set, not "search body")
        if field is not None:
            fields = [item.strip() for item in field.split(',')]
        else:
            fields = []
        # search each file
        result = []
        for path in files:
            relpath = str(path.relative_to(self._root))
            # skip binary / non-utf-8 files (e.g. an image under --all) rather
            # than aborting the whole search on one undecodable file; a file
            # vanishing between the walk and the read (a concurrent delete)
            # matches as absent from the walk
            try:
                text = self._read_text(path)
            except FileNotFoundError:
                continue
            except UnicodeDecodeError:
                # a page may hold the pattern, so its skip is narrated: silence
                # would read as no match (a binary file under --all is expected)
                if path.suffix == '.md':
                    self.on_read_skip(path=relpath)
                continue
            lines = wiki.util.str.split_lines(text)
            # frontmatter is a markdown concept -- read slices non-md files
            # whole, so a non-md file's leading '---' pair is body content
            # here too, not a frontmatter block to lift off
            if path.suffix == '.md':
                frontmatter, _ = format.parse_page(text)
            else:
                frontmatter = ''
            # search frontmatter fields
            if fields:
                if not frontmatter:
                    continue
                field_lines = format.field_line_ranges(frontmatter, lines, fields)
                keys = format.line_keys(frontmatter)
                # the line grammar strips only where the composed block names no keys
                default = '' if keys else None
                for lineno, line in enumerate(lines, 1):
                    if lineno not in field_lines:
                        continue
                    # match against the value only -- the 'key: ' prefix (or
                    # continuation indentation) would defeat value anchors and
                    # match key names; surrounding YAML quotes are stripped so
                    # anchors see the value the wiki writes via format.quote,
                    # and the reported line text stays raw; a composed block
                    # names its key lines, so its other lines are value text
                    # whatever their shape
                    key = keys.get(lineno, default)
                    value = format.field_value(line, key=key)
                    if regex.search(value):
                        result.append((relpath, lineno, line))
            else:
                # search body content: skip only the frontmatter (the region the
                # word count and read slicing also exclude), so the three agree --
                # the H1 heading and an index's link block are body content and
                # are searched, since they are part of what read returns
                if frontmatter:
                    body_start = len(frontmatter.split('\n'))
                else:
                    body_start = 0
                for lineno, line in enumerate(lines, 1):
                    if lineno <= body_start:
                        continue
                    if regex.search(line):
                        result.append((relpath, lineno, line))
        return result

    @format.run_scoped
    def map(
        self: Wiki,
        name: Optional[str] = None,
        *,
        depth: Optional[int] = None,
        desc: bool = True,
        desc_limit: Optional[int] = None,
        category: Optional[str | list[str]] = None,
        markdown: Optional[bool] = None,
        words: bool = True,
    ) -> str:
        """Return a compact tree overview of the wiki.

        Walks the ``_index.md`` tree, producing an indented
        list of folders, pages, and files with descriptions
        from their parent index.

        Args:
            name: Restrict scope to named subtree (relative
                path). ``None`` means the entire wiki.
            depth: Maximum tree depth. ``None`` means no limit.
                ``0`` means top-level entries only.
            desc: Show descriptions from parent index.
            desc_limit: Maximum characters per description.
                Longer descriptions are truncated with ``...``
                suffix. ``None`` resolves ``map.desc_limit`` from
                ``settings.json`` (untruncated when unset); ``-1``
                disables truncation.
            category: Filter by category at root level.
                ``None`` means no filter (show all entries).
                A list of category names shows only entries
                matching those categories. An empty list shows
                only uncategorized entries.
            markdown: Filter by file type. ``None`` means show all.
                ``True`` means only folders and ``.md`` pages.
                ``False`` means only folders and non-``.md`` files.
            words: Show word counts (from the ``.wiki/cache/word_counts.json``
                cache, lazily recomputed on stale entries).

        Returns:
            Indented tree string.

        """
        # check every settings block before anything else
        self._validate_settings()
        if isinstance(category, str):
            category = [category]
        # resolve the desc limit (argument > map.desc_limit setting,
        # untruncated if neither is set); -1 explicitly disables truncation
        if desc_limit is None:
            desc_limit = self._map_policy['desc_limit']
        if desc_limit == -1:
            desc_limit = None
        if name:
            folder = self._resolve_folder(name)
        else:
            folder = self._root
        # counts come from the cache (lazily recomputed on stale entries);
        # skip the walk entirely when words are off
        counts = self._load_counts() if words else {}
        folder_words = self._folder_words(counts)
        # a category filter prunes folders by their subtree contents;
        # precompute the match set in one post-order pass over the same
        # link traversal instead of re-probing subtrees while rendering
        matches: set[pathlib.Path] = set()
        if category is not None:
            self._category_matches(
                folder=folder,
                category=category,
                markdown=markdown,
                matches=matches,
            )
        result = self._map_folder(
            folder=folder,
            indent='',
            current_depth=0,
            depth=depth,
            desc=desc,
            desc_limit=desc_limit,
            category=category,
            markdown=markdown,
            words=words,
            counts=counts,
            folder_words=folder_words,
            matches=matches,
        )
        # a markerless index still maps via the reclaimed parse; warn rather
        # than let the CLI read it silently
        self._warn_markerless_index(folder)
        return '\n'.join(result)

    def _utc_now(self: Wiki) -> str:
        """Return the current timestamp string (UTC, ISO 8601, by default).

        The timezone and strftime format are configurable via ``settings.json``
        (``timestamp.timezone`` / ``timestamp.format``); when a timezone is
        configured without an authored format, the default format's literal
        trailing ``Z`` becomes ``%z``, so the stamp carries the zone's real
        offset. A set ``WIKI_FREEZE_TIME`` fixes the instant rendered.
        Override in subclasses for a different time source.

        Returns:
            Timestamp string like ``YYYY-MM-DDTHH:MM:SSZ``.

        """
        policy = self._timestamp_policy
        return _now(policy['zone']).strftime(policy['format'])

    @functools.cached_property
    def logger(self: Wiki) -> logging.Logger:
        """Return stdlib logger named by the fully qualified class."""
        return logging.getLogger(
            f'{self.__class__.__module__}.{self.__class__.__qualname__}'
        )

    def log(self: Wiki, message: str, level: Optional[int] = None) -> None:
        """Log a message (default ``logging.INFO``); handlers are the host's."""
        return self.logger.log(level or logging.INFO, message)

    def on_index_create(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.INFO,
        event: Optional[IndexCreateEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a created-index notice event.

        Constructs an ``IndexCreateEvent`` from ``message`` and the
        payload kwargs unless a pre-built plan-phase ``event`` is passed
        through, then delegates to ``on_notice``. Override in subclasses
        to intercept this notice kind alone; override ``on_notice`` to
        intercept every notice.
        """
        if event is None:
            event = IndexCreateEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_page_adopt(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.INFO,
        event: Optional[PageAdoptEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle an adopted-page notice event.

        Constructs a ``PageAdoptEvent`` from ``message`` and the
        payload kwargs unless a pre-built plan-phase ``event`` is passed
        through, then delegates to ``on_notice``. Override in subclasses
        to intercept this notice kind alone; override ``on_notice`` to
        intercept every notice.
        """
        if event is None:
            event = PageAdoptEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_restamp(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.INFO,
        event: Optional[RestampEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a restamped-edit notice event.

        Constructs a ``RestampEvent`` from ``message`` and the payload
        kwargs unless a pre-built ``event`` is passed through, then
        delegates to ``on_notice``. Override in subclasses to intercept
        this notice kind alone; override ``on_notice`` to intercept
        every notice.
        """
        if event is None:
            event = RestampEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_link_add(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.INFO,
        event: Optional[LinkAddEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a new-link notice event.

        Constructs a ``LinkAddEvent`` from ``message`` and the payload
        kwargs unless a pre-built plan-phase ``event`` is passed
        through, then delegates to ``on_notice``. Override in subclasses
        to intercept this notice kind alone; override ``on_notice`` to
        intercept every notice.
        """
        if event is None:
            event = LinkAddEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_link_prune(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.INFO,
        event: Optional[LinkPruneEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a pruned-link notice event.

        Constructs a ``LinkPruneEvent`` from ``message`` and the payload
        kwargs unless a pre-built plan-phase ``event`` is passed
        through, then delegates to ``on_notice``. Override in subclasses
        to intercept this notice kind alone; override ``on_notice`` to
        intercept every notice.
        """
        if event is None:
            event = LinkPruneEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_desc_overwrite(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.WARNING,
        event: Optional[DescOverwriteEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle an overwritten-desc notice event.

        Constructs a ``DescOverwriteEvent`` from ``message`` and the
        payload kwargs unless a pre-built plan-phase ``event`` is passed
        through, then delegates to ``on_notice``. Override in subclasses
        to intercept this notice kind alone; override ``on_notice`` to
        intercept every notice.
        """
        if event is None:
            event = DescOverwriteEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_name_skip(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.WARNING,
        event: Optional[NameSkipEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle an invalid-name skip notice event.

        Constructs a ``NameSkipEvent`` from ``message`` and the payload
        kwargs unless a pre-built plan-phase ``event`` is passed
        through, then delegates to ``on_notice``. Override in subclasses
        to intercept this notice kind alone; override ``on_notice`` to
        intercept every notice.
        """
        if event is None:
            event = NameSkipEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_symlink_skip(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.WARNING,
        event: Optional[SymlinkSkipEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a symlinked-target skip notice event.

        Constructs a ``SymlinkSkipEvent`` from ``message`` and the
        payload kwargs unless a pre-built plan-phase ``event`` is passed
        through, then delegates to ``on_notice``. Override in subclasses
        to intercept this notice kind alone; override ``on_notice`` to
        intercept every notice.
        """
        if event is None:
            event = SymlinkSkipEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_exclude_skip(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.WARNING,
        event: Optional[ExcludeSkipEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle an excluded-target skip notice event.

        Constructs an ``ExcludeSkipEvent`` from ``message`` and the
        payload kwargs unless a pre-built plan-phase ``event`` is passed
        through, then delegates to ``on_notice``. Override in subclasses
        to intercept this notice kind alone; override ``on_notice`` to
        intercept every notice.
        """
        if event is None:
            event = ExcludeSkipEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_gitignore_skip(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.WARNING,
        event: Optional[GitignoreSkipEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a gitignored-target skip notice event.

        Constructs a ``GitignoreSkipEvent`` from ``message`` and the
        payload kwargs unless a pre-built plan-phase ``event`` is passed
        through, then delegates to ``on_notice``. Override in subclasses
        to intercept this notice kind alone; override ``on_notice`` to
        intercept every notice.
        """
        if event is None:
            event = GitignoreSkipEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_git_fence_unavailable(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.WARNING,
        event: Optional[GitFenceUnavailableEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle an unavailable-gitignore-fence notice event.

        Constructs a ``GitFenceUnavailableEvent`` from ``message`` and
        the payload kwargs unless a pre-built ``event`` is passed
        through, then delegates to ``on_notice``. Override in subclasses
        to intercept this notice kind alone; override ``on_notice`` to
        intercept every notice.
        """
        if event is None:
            event = GitFenceUnavailableEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_path_untrackable(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.WARNING,
        event: Optional[PathUntrackableEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle an untrackable-indexed-path notice event.

        Constructs a ``PathUntrackableEvent`` from ``message`` and the
        payload kwargs unless a pre-built ``event`` is passed through,
        then delegates to ``on_notice``. Override in subclasses to
        intercept this notice kind alone; override ``on_notice`` to
        intercept every notice.
        """
        if event is None:
            event = PathUntrackableEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_merge_driver_unconfigured(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.WARNING,
        event: Optional[MergeDriverUnconfiguredEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle an unconfigured-merge-driver notice event.

        Constructs a ``MergeDriverUnconfiguredEvent`` from ``message``
        and the payload kwargs unless a pre-built ``event`` is passed
        through, then delegates to ``on_notice``. Override in subclasses
        to intercept this notice kind alone; override ``on_notice`` to
        intercept every notice.
        """
        if event is None:
            event = MergeDriverUnconfiguredEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_page_merge_unmapped(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.WARNING,
        event: Optional[PageMergeUnmappedEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle an unmapped-page-merge notice event.

        Constructs a ``PageMergeUnmappedEvent`` from ``message`` and the
        payload kwargs unless a pre-built ``event`` is passed through,
        then delegates to ``on_notice``. Override in subclasses to
        intercept this notice kind alone; override ``on_notice`` to
        intercept every notice.
        """
        if event is None:
            event = PageMergeUnmappedEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_write_skip(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.WARNING,
        event: Optional[WriteSkipEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a concurrent-edit skip notice event.

        Constructs a ``WriteSkipEvent`` from ``message`` and the payload
        kwargs (the live-site path) unless a pre-built ``event`` is
        passed through, then delegates to ``on_notice``. Override in
        subclasses to intercept this notice kind alone; override
        ``on_notice`` to intercept every notice.
        """
        if event is None:
            event = WriteSkipEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_read_skip(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.WARNING,
        event: Optional[ReadSkipEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle an unreadable-page skip notice event.

        Constructs a ``ReadSkipEvent`` from ``message`` and the payload
        kwargs (the live-site path) unless a pre-built ``event`` is
        passed through, then delegates to ``on_notice``. Override in
        subclasses to intercept this notice kind alone; override
        ``on_notice`` to intercept every notice.
        """
        if event is None:
            event = ReadSkipEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_frontmatter_malformed(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.WARNING,
        event: Optional[FrontmatterMalformedEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a malformed-frontmatter notice event.

        Constructs a ``FrontmatterMalformedEvent`` from ``message`` and
        the payload kwargs unless a pre-built plan-phase ``event`` is
        passed through, then delegates to ``on_notice``. Override in
        subclasses to intercept this notice kind alone; override
        ``on_notice`` to intercept every notice.
        """
        if event is None:
            event = FrontmatterMalformedEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_index_truncated(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.WARNING,
        event: Optional[IndexTruncatedEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a truncated-index notice event.

        Constructs an ``IndexTruncatedEvent`` from ``message`` and the
        payload kwargs unless a pre-built plan-phase ``event`` is passed
        through, then delegates to ``on_notice``. Override in subclasses
        to intercept this notice kind alone; override ``on_notice`` to
        intercept every notice.
        """
        if event is None:
            event = IndexTruncatedEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_index_markerless(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.WARNING,
        event: Optional[IndexMarkerlessEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a markerless-index notice event.

        Constructs an ``IndexMarkerlessEvent`` from ``message`` and the
        payload kwargs (the live-site path) unless a pre-built ``event``
        is passed through, then delegates to ``on_notice``. Override in
        subclasses to intercept this notice kind alone; override
        ``on_notice`` to intercept every notice.
        """
        if event is None:
            event = IndexMarkerlessEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_settings_restore(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.INFO,
        event: Optional[SettingsRestoreEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a restored-settings notice event.

        Constructs a ``SettingsRestoreEvent`` from ``message`` and the
        payload kwargs unless a pre-built ``event`` is passed through,
        then delegates to ``on_notice``. Override in subclasses to
        intercept this notice kind alone; override ``on_notice`` to
        intercept every notice.
        """
        if event is None:
            event = SettingsRestoreEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_settings_warning(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.WARNING,
        event: Optional[SettingsWarningEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a settings-warning notice event.

        Constructs a ``SettingsWarningEvent`` from ``message`` and the
        payload kwargs (the settings file, the dotted key and the reason)
        unless a pre-built ``event`` is passed through, then delegates to
        ``on_notice``. Override in subclasses to intercept this notice
        kind alone; override ``on_notice`` to intercept every notice.
        """
        if event is None:
            event = SettingsWarningEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_cache_restore(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.INFO,
        event: Optional[CacheRestoreEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a recreated-cache notice event.

        Constructs a ``CacheRestoreEvent`` from ``message`` and the
        payload kwargs (the live-site path) unless a pre-built ``event``
        is passed through, then delegates to ``on_notice``. Override in
        subclasses to intercept this notice kind alone; override
        ``on_notice`` to intercept every notice.
        """
        if event is None:
            event = CacheRestoreEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_desc_missing(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.INFO,
        event: Optional[DescMissingEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a missing-desc notice event.

        Constructs a ``DescMissingEvent`` from ``message`` and the
        payload kwargs (the live-site path) unless a pre-built ``event``
        is passed through, then delegates to ``on_notice``. Override in
        subclasses to intercept this notice kind alone; override
        ``on_notice`` to intercept every notice.
        """
        if event is None:
            event = DescMissingEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_desc_long(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.INFO,
        event: Optional[DescLongEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a long-desc notice event.

        Constructs a ``DescLongEvent`` from ``message`` and the
        payload kwargs (the live-site path and folded desc length)
        unless a pre-built ``event`` is passed through, then delegates
        to ``on_notice``. Override in subclasses to intercept this
        notice kind alone; override ``on_notice`` to intercept every
        notice.
        """
        if event is None:
            event = DescLongEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_content_empty(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.INFO,
        event: Optional[ContentEmptyEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle an empty-content notice event.

        Constructs a ``ContentEmptyEvent`` from ``message`` and the
        payload kwargs (the live-site path) unless a pre-built ``event``
        is passed through, then delegates to ``on_notice``. Override in
        subclasses to intercept this notice kind alone; override
        ``on_notice`` to intercept every notice.
        """
        if event is None:
            event = ContentEmptyEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_crlf_notice(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.INFO,
        event: Optional[CrlfNoticeEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a CRLF-line-endings notice event.

        Constructs a ``CrlfNoticeEvent`` from ``message`` and the
        payload kwargs (the live-site path) unless a pre-built ``event``
        is passed through, then delegates to ``on_notice``. Override in
        subclasses to intercept this notice kind alone; override
        ``on_notice`` to intercept every notice.
        """
        if event is None:
            event = CrlfNoticeEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_content_control_character(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.INFO,
        event: Optional[ContentControlCharacterEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a control-character-in-content notice event.

        Constructs a ``ContentControlCharacterEvent`` from ``message``
        and the payload kwargs (the live-site path, the first line and
        character, and the count) unless a pre-built ``event`` is passed
        through, then delegates to ``on_notice``. Override in subclasses
        to intercept this notice kind alone; override ``on_notice`` to
        intercept every notice.
        """
        if event is None:
            event = ContentControlCharacterEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_link_stale(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.INFO,
        event: Optional[LinkStaleEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a stale-link notice event.

        Constructs a ``LinkStaleEvent`` from ``message`` and the
        payload kwargs (the live-site path) unless a pre-built ``event``
        is passed through, then delegates to ``on_notice``. Override in
        subclasses to intercept this notice kind alone; override
        ``on_notice`` to intercept every notice.
        """
        if event is None:
            event = LinkStaleEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_link_folder_missing(
        self: Wiki,
        message: Optional[str] = None,
        *,
        logging_level: int = logging.WARNING,
        event: Optional[LinkFolderMissingEvent] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a missing-link-folder notice event.

        Constructs a ``LinkFolderMissingEvent`` from ``message`` and the
        payload kwargs (the entry as written) unless a pre-built
        ``event`` is passed through, then delegates to ``on_notice``.
        Override in subclasses to intercept this notice kind alone;
        override ``on_notice`` to intercept every notice.
        """
        if event is None:
            event = LinkFolderMissingEvent(message, **kwargs)
        return self.on_notice(event, logging_level=logging_level)

    def on_notice(
        self: Wiki,
        event: Event,
        *,
        logging_level: Optional[int] = None,
        **kwargs: Any,
    ) -> Event:
        """Handle a wiki notice event.

        The single diagnostics seam (all engine narration, damage
        reports, and soft notes flow through here): logs
        ``event.description`` at the event's severity and returns the
        event. Override in subclasses to route notices to a different
        logging system; the CLI swaps this hook per instance to capture
        and condense.
        """
        self.log(event.description, logging_level or event.logging_level)
        return event

    def _dispatch_notice(self: Wiki, event: Event) -> Event:
        """Dispatch a pre-built notice event through its per-kind hook."""
        return getattr(self, _NOTICE_HOOKS[type(event)])(event=event)

    def _ensure_settings(self: Wiki, link: Optional[LinkIdentity]) -> list[Event]:
        """Materialize a missing ``.wiki/settings.json`` as ``{}``.

        The settings file is the declared-root marker: ``init`` writes it
        and every mutating command restores a missing one git does not
        hold, so the declaration guarantee is enforced rather than
        assumed. The materialized file is an empty object -- all
        defaults; policy is never invented.

        Returns:
            Notice events describing the restoration (empty when present).

        Raises:
            ValueError: If a root ``_config/settings.json`` exists -- the
                legacy config namespace is never read, so its policy must
                migrate before any policy-reading write proceeds -- if
                git still holds the missing file
                (:meth:`_refuse_lost_settings`), or if the filesystem
                cannot reach the settings path.

        """
        # TODO: remove back-compat in future version
        self._refuse_legacy_layout()
        # a settings file git still holds is never swept past on defaults
        self._refuse_lost_settings()
        path = self._root / WIKI_SETTINGS
        # NOTE: only an absent file is restored -- a write through a path the
        #   filesystem cannot reach fails without naming the settings file
        try:
            os.stat(path)
        except FileNotFoundError:
            path.parent.mkdir(parents=True, exist_ok=True)
            try:
                wiki.util.fs.write_new(path, '{}\n', link=link)
            except FileExistsError:
                # Another writer supplied the settings.
                return []
            return [SettingsRestoreEvent(path=WIKI_SETTINGS)]
        except OSError as e:
            raise _unreadable_settings_error(e.strerror) from e
        return []

    def _refuse_legacy_layout(self: Wiki) -> None:
        """Refuse to plan a sweep on a legacy-layout wiki.

        A root ``_config/settings.json`` marks the legacy config
        namespace, which is never read: until its policy migrates to
        ``.wiki/``, a write sweep would run on defaults and index
        ``_config/`` as content -- and a dry run (``update --check``,
        ``lint``) would preview that same sweep, so every sweep-planning
        path refuses alike. Read paths (``read``, ``search``, ``match``,
        ``map``) stay tolerant.

        Raises:
            ValueError: If a root ``_config/settings.json`` exists.

        Todo:
            Remove back-compat in future versions -- this guard and
            the marked legacy blocks retire together.

        """
        # TODO: remove back-compat in future version
        if (self._root / '_config' / 'settings.json').is_file():
            raise ValueError(
                'Legacy wiki layout. Please perform the following migration:'
                '\n  (1) move `_config/` -> `.wiki/` (delete `.wiki/` first if present)'
                '\n  (2) run `wiki config`'
                '\n  (3) run `wiki update`'
            )

    def _refuse_lost_settings(self: Wiki) -> None:
        """Refuse to plan a sweep without a settings file git still holds.

        A ``.wiki/settings.json`` missing from the working tree while
        HEAD or the index holds it was lost, not left out: a sweep
        without it runs on defaults and adopts every page its
        ``exclude.patterns`` kept out, and a dry run would preview that
        same sweep. Every path the legacy-layout guard covers refuses
        alike, and the read paths (``read``, ``search``, ``match``,
        ``map``) stay tolerant. A missing file git does not hold has
        no copy to come back from: it is restored as ``{}``
        (:meth:`_ensure_settings`).

        Raises:
            ValueError: If the settings file is missing and git holds it.

        """
        # NOTE: only a path that holds nothing is a missing file, and git is
        #   asked about nothing else
        try:
            os.stat(self._root / WIKI_SETTINGS)
        except FileNotFoundError:
            if self._settings_in_git:
                raise ValueError(
                    f'{WIKI_SETTINGS} is missing, but git still holds it. Restore'
                    ' it from git and rerun: the file is recreated with default'
                    ' settings only when git does not hold it.'
                ) from None
        except OSError:
            pass

    def _index_missing_marker(
        self: Wiki,
        folder: pathlib.Path,
        *,
        text: Optional[str] = None,
        listing: Optional[_Listing] = None,
    ) -> bool:
        """Return ``True`` if ``folder``'s index lost its ``***`` delimiter.

        The delimiter separates generated links from user content; without it
        :func:`format.parse_index` must heuristically reclaim the demoted link
        block (see :func:`format.reclaim_link_run`). Reports the gap only when
        the index exists and the folder has on-disk children that should be
        linked, so a genuinely empty wiki is not mistaken for a broken one.
        Lint hands in the index text it read and the folder's listing; the
        standalone probe (map) reads both itself.
        """
        # the index must exist to be missing its marker: text in
        # hand is the proof, the standalone probe checks the file
        index_path = folder / WIKI_INDEX
        if (text is None) and not index_path.is_file():
            return False
        # only a folder with on-disk children (pages or child folders) would
        # lose links to the gap; the parent '..' link is not a child, so read
        # the listing rather than _build_expected_links; a folder vanishing
        # under the probe (a concurrent delete) has no gap to report
        if listing is None:
            try:
                listing = self._find_entries(folder)
            except FileNotFoundError:
                return False
        children, pages = listing
        if not (pages or children):
            return False
        # the marker is a line equal to the delimiter; an index vanishing
        # after the probe (a concurrent delete) has no marker to miss
        if text is None:
            try:
                text = self._read_text(index_path)
            except FileNotFoundError:
                return False
        lines = [line.rstrip() for line in text.split('\n')]
        return self.index_delimiter not in lines

    def _index_mangled_marker(self: Wiki, folder: pathlib.Path) -> bool:
        """Return ``True`` if a thematic break stands where ``***`` belongs.

        Only meaningful when the index is missing its delimiter (see
        :meth:`_index_missing_marker`): a markdown formatter rewrites the
        ``***`` delimiter to a ``---``/``___`` thematic break, so a break
        standing directly after the leading link run (or the H1, when the
        link block is empty) is the signature of formatter damage rather
        than a hand-deleted marker. A break deeper in body prose is
        ordinary content and never matches.
        """
        # an index vanishing under the probe (a concurrent delete) carries
        # no rewritten marker
        try:
            text = self._read_text(folder / WIKI_INDEX)
        except FileNotFoundError:
            return False
        lines = text.split('\n')
        _, line_number = format.extract_frontmatter(lines)
        # unclosed frontmatter extracts as none, leaving its own opening
        # '---' first in the walk (past any leading blanks): a truncated
        # index, not a rewritten marker
        opener = next((line for line in lines if line.strip()), '')
        if (line_number == 0) and (opener.lstrip('\ufeff').strip() == '---'):
            return False
        # walk past the H1 and the leading link run (formatter escapes and
        # desc continuations directly under a link tolerated, mirroring
        # format.reclaim_link_run) to the line standing where the delimiter
        # belongs; the walk is a deliberately coarser damage classifier than
        # the grammar's reclaim -- blanks and the H1 are gaps it keeps
        # walking past, and the escape-undo is unconditional where the
        # reclaim gates on the \[ damage shape -- so it must not be rebuilt
        # on format.match_link_row (unifying them flips lint's damage
        # classification on formatter-damaged inputs)
        in_run = False
        gap = True
        for line in lines[line_number:]:
            stripped = line.strip()
            if not stripped or re.match(r'^#\s', stripped):
                gap = True
                continue
            candidate = re.sub(r'\\([\[\]_])', r'\1', stripped)
            if re.match(r'^\[\[.+?\|.+?\]\](?::\s*.*)?$', candidate):
                in_run = True
                gap = False
                continue
            if re.fullmatch(r'\*{3,}|-{3,}|_{3,}', stripped):
                return True
            # a line directly under a link is a desc continuation
            if in_run and not gap:
                continue
            return False
        return False

    def _warn_markerless_index(self: Wiki, folder: pathlib.Path) -> None:
        """Warn when ``folder``'s index is missing its ``***`` delimiter.

        Used by :meth:`map` so a damaged index is reported (with its fix:
        run ``wiki update``) rather than mapped silently from the reclaimed
        parse.
        """
        if self._index_missing_marker(folder):
            relpath = (folder / WIKI_INDEX).relative_to(self._root)
            self.on_index_markerless(path=str(relpath))

    def _download(self: Wiki, url: str, target: pathlib.Path) -> None:
        """Download ``url`` to ``target``.

        Override in subclasses to use a different fetch mechanism.

        Args:
            url: Source URL to download.
            target: Destination file path.

        Raises:
            OSError: If the connection fails (e.g. no network).
            http.client.HTTPException: If the response is malformed
                (e.g. the connection drops mid-download).

        """
        # fetch the asset (pinned https url; scheme is safe)
        with urllib.request.urlopen(url, timeout=_TIMEOUT_SECONDS) as response:  # noqa: S310
            target.write_bytes(response.read())

    def _enrich_frontmatter(
        self: Wiki,
        path: pathlib.Path,
        frontmatter: str,
    ) -> str:
        """Hook for enriching frontmatter during a plan.

        Called from :meth:`_plan_index` after frontmatter is constructed
        or parsed. Override in subclasses to modify frontmatter
        (e.g. enrich tags from external sources).

        Because the plan backs both ``update`` and ``lint``, an override
        must be idempotent and side-effect-free: it runs on every
        ``lint`` as well, where lint reports drift only when the enriched
        result differs from disk.

        Args:
            path: Path to the index file.
            frontmatter: Current frontmatter string.

        Returns:
            Possibly modified frontmatter string.

        """
        return frontmatter

    def _resolve_path(self: Wiki, name: str) -> pathlib.Path:
        """Resolve a wiki name to a file path.

        Resolution order:

        1. If the path is a directory, return its ``_index.md``.
        2. If the path is an existing file, return it directly.
        3. Try appending ``.md`` extension.

        Args:
            name: Relative path (e.g. ``core/design``).

        Raises:
            FileNotFoundError: If the resolved path does not exist.
            ValueError: If the resolved path is outside the wiki root.

        """
        if not name.strip():
            raise self._entry_not_found(name)
        # check containment on each resolved target, but probe the literal
        # path: realpath can collapse a missing folder before '..' in a link
        literal = self._root / name
        path = literal.resolve()
        if not path.is_relative_to(self._root):
            raise self._outside_root(name)
        if literal.is_dir() and (path / WIKI_INDEX).is_file():
            index = pathlib.Path(os.path.realpath(path / WIKI_INDEX))
            if not index.is_relative_to(self._root):
                raise self._outside_root(name)
            return index
        if literal.is_file():
            return path
        # append (not with_suffix, which would replace a dotted name's last
        # segment -- 'app.config' -> 'app.md') so a page whose name contains a
        # dot (e.g. 'app.config', 'v1.2') resolves to '<name>.md'; the fallback
        # builds from the REQUESTED name, never the resolved path -- resolve()
        # follows a same-stem symlink (broken or foreign) and would probe the
        # target's '.md' sibling instead of the page as typed -- shedding a
        # trailing slash (a page name typed shell-style would otherwise probe
        # '<name>/.md'), and must stay contained before it is probed
        requested = name.rstrip('/')
        page = self._root / f'{requested}.md'
        result = page.resolve()
        if result.is_relative_to(self._root) and page.is_file():
            return result
        # the literal path missed; a bare leaf ('oncall') for a nested page
        # ('team/eng/oncall') is a common miss -- when exactly one page's stem
        # matches, name its full read key in the error so the user can retry
        suggestion = self._suggest_leaf_match(name)
        raise self._entry_not_found(name, suggestion)

    def _suggest_leaf_match(self: Wiki, name: str) -> Optional[str]:
        """Suggest a nested page whose leaf matches a failed ``read`` name.

        Walks the tree for markdown pages whose stem equals the final
        component of ``name`` (e.g. ``oncall`` -> ``team/eng/oncall``).
        Returns the unique match's read key (the path-joined name) when
        exactly one page matches, else ``None`` (no hint for an ambiguous
        or absent leaf).
        """
        # match on the final component of the requested name
        leaf = pathlib.Path(name).name
        matches = []
        for _, pages in self._walk(self._root):
            for page in pages:
                if (page.suffix == '.md') and (page.stem == leaf):
                    matches.append(self._path_to_name(page))
        # only suggest when the match is unambiguous
        if len(matches) == 1:
            return matches[0]
        return None

    def _entry_not_found(
        self: Wiki,
        name: str,
        suggestion: Optional[str] = None,
    ) -> FileNotFoundError:
        """Build the entry not-found error, naming any suggested read key."""
        message = f'Wiki entry not found: {name!r}'
        if suggestion is not None:
            message += f' (did you mean {diagnostic(suggestion)}?)'
        return FileNotFoundError(message)

    def _outside_root(self: Wiki, name: str) -> ValueError:
        """Build the outside-wiki-root error for a caller-supplied path."""
        return ValueError(f'Path is outside wiki root: {name!r}')

    def _resolve_folder(self: Wiki, path: str) -> pathlib.Path:
        """Resolve a wiki name to a folder path.

        Args:
            path: Relative path (e.g. ``core/store``).

        Raises:
            FileNotFoundError: If the resolved folder does not exist.
            ValueError: If the resolved path is outside the wiki root.

        """
        # a missing folder before '..' must not turn a scope into a root sweep
        literal = self._root / path
        resolved = literal.resolve()
        if literal.is_dir():
            if not resolved.is_relative_to(self._root):
                raise self._outside_root(path)
            # canonicalize casing before the exclusion probes below, so
            # they and every downstream consumer see the on-disk spelling
            resolved = self._true_case(resolved)
            # reject a scope that is (or nests under) an excluded dot
            # directory (a symlinked scope already resolved to its real
            # target above): the walk skips those by construction, so
            # scaffolding indexes into .wiki/.git/.obsidian would leave
            # junk no later walk can see or repair; a pattern-excluded
            # scope is refused the same way, naming its pattern
            for ancestor in (resolved, *resolved.parents):
                if ancestor == self._root:
                    break
                if pattern := self._excluded_by(ancestor):
                    raise ValueError(
                        f'Path is inside an excluded directory: {path!r}'
                        f' (excluded by exclude.patterns {pattern!r}'
                        f' in {WIKI_SETTINGS})'
                    )
                if self._is_excluded_dir(ancestor):
                    raise ValueError(f'Path is inside an excluded directory: {path!r}')
            return resolved
        hint = self._suggest_scope(path)
        message = f'Wiki folder not found: {path!r}'
        if hint is not None:
            message += f' ({hint})'
        raise FileNotFoundError(message)

    def _suggest_scope(self: Wiki, path: str) -> Optional[str]:
        """Suggest the fix for a scope name that reaches no folder.

        Two misses have a fix the tree can name. A name that reaches a
        page (``core/store`` for ``core/store.md``) is a read key, and a
        scope is a folder: the hint says so and names the page's folder.
        A name that leads with the root's own folder name (``wiki/core``
        in the wiki at ``wiki``) carries one component too many: the hint
        is the rest. A hint names only a folder that resolves as a scope;
        any other miss returns ``None``.
        """
        requested = pathlib.PurePosixPath(path)
        if requested.is_absolute():
            return None
        # a page: the name as typed, or with the .md suffix read appends
        page = self._root / requested
        if page.suffix != '.md':
            page = self._root / f'{requested}.md'
        if page.resolve().is_relative_to(self._root) and page.is_file():
            if len(requested.parts) == 1:
                return 'a scope is a folder and this is a page in the wiki root'
            folder = str(requested.parent)
            if self._is_scope(folder):
                return (
                    'a scope is a folder and this is a page;'
                    f' did you mean {diagnostic(folder)}?'
                )
            return None
        # the root's own folder name, then a folder below the root
        if (len(requested.parts) > 1) and (requested.parts[0] == self._root.name):
            rest = str(pathlib.PurePosixPath(*requested.parts[1:]))
            if self._is_scope(rest):
                return f'did you mean {diagnostic(rest)}?'
        return None

    def _is_scope(self: Wiki, path: str) -> bool:
        """Return ``True`` if ``path`` resolves as a folder scope."""
        # a miss is answered here: resolving it would look for a hint of
        # its own, one level deeper for each leading root name
        if not (self._root / path).is_dir():
            return False
        try:
            self._resolve_folder(path)
        except ValueError:
            return False
        return True

    def _true_case(self: Wiki, resolved: pathlib.Path) -> pathlib.Path:
        """Return ``resolved`` with every component in its on-disk casing.

        A case-insensitive filesystem resolves a mis-cased scope (e.g.
        ``CORE`` for the on-disk ``core``), and the spelled casing then
        leaks into casing-exact consumers: search's SQL prefix filter
        scopes to nothing, and match reports paths under the caller's
        spelling. Each component found exact-case in its parent skips
        the case-insensitive lookup, so a case-sensitive filesystem's
        scopes -- where an existing component is exact-case by
        construction -- pass through unchanged. The lookup compares
        canonical caseless forms, since a filesystem that folds case
        (APFS) also takes a composed and a decomposed accent as one name.
        """
        current = self._root
        for part in resolved.relative_to(self._root).parts:
            # fast path: an exact-case entry needs no case-insensitive
            # lookup; only a mismatch is folded against the listing, and
            # only a unique match substitutes
            entries = os.listdir(current)
            if part not in entries:
                folded = _caseless(part)
                matches = [entry for entry in entries if _caseless(entry) == folded]
                if len(matches) == 1:
                    part = matches[0]
            current = current / part
        return current

    def _path_to_name(self: Wiki, path: pathlib.Path) -> str:
        """Convert a wiki path (folder or page) to a display name.

        Uses slashes for structural folders (e.g. ``core/store``).
        Returns the root name for the root folder.
        """
        # return root wiki name
        if path == self._root:
            return self._root_name
        # strip .md suffix for pages
        relpath = path.relative_to(self._root)
        if path.is_file():
            relpath = relpath.with_suffix('')
        parts = relpath.parts
        # join parts, composed to NFC: the name is display identity, so a
        # decomposed on-disk form (an NFD-producing filesystem) must not
        # churn a name: field a sibling platform wrote composed
        return unicodedata.normalize('NFC', self.path_sep.join(parts))

    def _link_target(self: Wiki, path: pathlib.Path) -> str:
        """Convert a path to a wikilink target relative to wiki root.

        Targets always join with ``/`` (``as_posix``), the wikilink
        grammar's separator, never the platform's.
        """
        relpath = path.relative_to(self._root)
        return relpath.with_suffix('').as_posix()

    def _relpath(self: Wiki, path: pathlib.Path) -> str:
        """Return ``path``'s root-relative POSIX form; empty for the root itself.

        Callers hand it paths spelled from ``self._root``: a walked entry,
        or a lexical join ``is_relative_to`` has already contained, so the
        form is the text past the root's prefix.
        """
        prefix = self._root.as_posix().rstrip('/')
        return path.as_posix()[len(prefix) + 1 :]

    def _target_page(self: Wiki, target: str) -> Optional[pathlib.Path]:
        """Return the markdown page a link ``target`` names, or ``None``.

        Mirrors read resolution: the literal on-disk file wins, so an
        explicit ``.md`` target is the page itself and a raw file's
        target never dereferences to a same-named sidecar page (e.g.
        ``Makefile`` beside ``Makefile.md`` -- the page's desc and word
        count belong on the page's own row); otherwise the target
        appends ``.md``, the form the wikilink grammar strips.
        """
        literal = self._root / target
        if literal.is_file():
            if literal.suffix == '.md':
                return literal
            return None
        page = self._root / (target + '.md')
        if page.is_file():
            return page
        return None

    def _links_by_stem(self: Wiki, page: pathlib.Path) -> bool:
        """Return ``True`` if ``page`` links by its ``.md``-stripped stem.

        A markdown page normally links by its stem (the form the
        wikilink grammar strips), but one whose stripped name a sibling
        file claims (e.g. ``Makefile.md`` beside ``Makefile``) links by
        its full name, suffix included, like a non-markdown file --
        stripping would collide both entries on one target, duplicating
        rows and shadowing the page on read. The one link identity
        update, lint, and the label reads share.
        """
        return (page.suffix == '.md') and not page.with_suffix('').is_file()

    def _excluded_by(self: Wiki, path: pathlib.Path) -> Optional[str]:
        """Return the ``exclude.patterns`` pattern that excludes ``path``.

        Names the matching pattern (as written) so a caller's message
        can say which pattern excluded the entry, the way
        :meth:`_name_violation` names the broken rule; returns ``None``
        when no pattern matches. A pattern matches the entry's
        root-relative POSIX path or the relpath of any strict in-root
        ancestor -- excluding a directory excludes its whole subtree.
        The root itself (empty relpath) is never tested. When several
        patterns match, the first in list order is the one named.
        """
        if not self._exclude_policy:
            return None
        anchored, floating, wildcards = self._exclude_lookup
        # test the path and every strict in-root ancestor, so a pattern
        # naming a directory covers everything inside it; the wildcard-free
        # patterns are looked up by text, keeping the lowest position found
        first = len(self._exclude_policy)
        candidates = []
        relative = self._relpath(path)
        while relative:
            candidates.append(relative)
            if relative in anchored:
                first = min(first, anchored[relative])
            parent, sep, name = relative.rpartition('/')
            if name in floating:
                # NOTE: a bare name's glob reaches below the root through
                #   a run of folders, which is never empty and never spans a
                #   newline, so the name counts only under such a parent
                if (not sep) or (parent and ('\n' not in parent)):
                    first = min(first, floating[name])
            relative = parent
        # run the wildcard patterns listed before the best lookup
        for position, compiled in wildcards:
            if position > first:
                break
            for candidate in candidates:
                if compiled.match(candidate):
                    return self._exclude_policy[position][0]
        if first == len(self._exclude_policy):
            return None
        return self._exclude_policy[first][0]

    def _is_gitignored(self: Wiki, path: pathlib.Path) -> bool:
        """Return ``True`` if the enclosing repo's gitignore fences ``path``.

        Membership in the batch-probed fence set
        (:attr:`_gitignore_fence`), tested like :meth:`_excluded_by` on
        the path and every strict in-root ancestor -- fencing a
        directory fences its whole subtree.
        """
        if not self._gitignore_fence:
            return False
        relative = self._relpath(path)
        while relative:
            if relative in self._gitignore_fence:
                return True
            relative = relative.rpartition('/')[0]
        return False

    def _is_excluded_file(self: Wiki, path: pathlib.Path) -> bool:
        """Return ``True`` if file should be excluded from index links.

        Excludes wiki index files (handled separately as the folder
        index), files with ``.`` prefix, symlinked files (reading and
        rewriting a page through a symlink would copy the symlink target's
        content -- possibly from outside the wiki root -- into a tracked
        file, the file-level analogue of the ``_is_excluded_dir`` guard),
        files an ``exclude.patterns`` glob matches (:meth:`_excluded_by`),
        and files the enclosing repo's gitignore fences
        (:meth:`_is_gitignored`).
        """
        if (path.name == WIKI_INDEX) or path.name.startswith('.') or path.is_symlink():
            return True
        if self._excluded_by(path) is not None:
            return True
        return self._is_gitignored(path)

    def _manages_page(self: Wiki, path: pathlib.Path) -> bool:
        """Return ``True`` if ``path`` is a Markdown page the walk would index.

        The single-path form of the walk's verdict, for a caller holding
        one path and no walk (the merge driver): a dot segment anywhere
        below the root, an ``exclude.patterns`` match, or the enclosing
        repo's gitignore -- probed directly, with the fence's own
        exemptions -- leaves the path unmanaged. An ``_index.md`` is its
        folder's, not a page.
        """
        relative = self._relpath(path)
        if (path.suffix != '.md') or (path.name == WIKI_INDEX):
            return False
        if any(part.startswith('.') for part in relative.split('/')):
            return False
        if self._excluded_by(path) is not None:
            return False
        matched = self._check_ignore(['.', WIKI_INDEX, relative])
        if (matched is None) or ({'.', WIKI_INDEX} <= matched):
            return True
        return relative not in matched

    def _is_excluded_dir(self: Wiki, path: pathlib.Path) -> bool:
        """Return ``True`` if directory should be excluded from index links.

        Excludes directories with ``.`` prefix (which keeps the ``.wiki``
        tool directory out of the walk by construction), symlinked
        directories (following a symlink re-walks the same inode, producing
        duplicate/conflicting index writes and risking loops), directories
        an ``exclude.patterns`` glob matches (:meth:`_excluded_by`), and
        directories the enclosing repo's gitignore fences
        (:meth:`_is_gitignored`).
        """
        if path.name.startswith('.') or path.is_symlink():
            return True
        if self._excluded_by(path) is not None:
            return True
        return self._is_gitignored(path)

    def _is_indexed_dir(self: Wiki, path: pathlib.Path) -> bool:
        """Return ``True`` if the walk reaches directory ``path``.

        :meth:`_find_dirs` descends top-down, so a directory is indexed
        only when every segment below the root clears
        :meth:`_is_excluded_dir` -- a dot-prefixed or symlinked ancestor
        keeps its whole subtree out, and those two are leaf-local checks
        (``exclude.patterns`` already matches ancestors). Callers that
        resolve an arbitrary target rather than a walked path -- page
        prose -- need the chain, not the leaf.
        """
        current = self._root
        for part in path.relative_to(self._root).parts:
            current = current / part
            if self._is_excluded_dir(current):
                return False
        return True

    def _inside_root(self: Wiki, path: pathlib.Path) -> bool:
        """Return ``True`` if the normalized absolute ``path`` lies under the wiki root.

        Containment is by path components: ``is_relative_to`` spells every
        ancestor of a path in full, a cost quadratic in the path's depth,
        and a link's text (an unclosed link swallowing a page) can run to
        thousands of segments.
        """
        return path.parts[: len(self._root.parts)] == self._root.parts

    def _external_folder(self: Wiki, path: pathlib.Path) -> Optional[pathlib.Path]:
        """Return the ``links.external`` folder holding ``path``, or ``None``.

        Containment is lexical, like every link probe: a link means what
        its text says, and only a stat follows. The most specific entry
        wins, so an ancestor beside an absent sibling never answers for
        the sibling's targets.
        """
        # contain by path components: both sides are normalized absolute
        # paths, and the compare costs a fraction of is_relative_to over a
        # long allowlist
        parts = path.parts
        holders = []
        for _folder, joined in self._links_policy:
            if parts[: len(joined.parts)] == joined.parts:
                holders.append(joined)
        if not holders:
            return None
        return max(holders, key=lambda folder: len(folder.parts))

    def _is_link_wiki_root(self: Wiki, path: pathlib.Path) -> bool:
        """Return ``True`` if ``path`` holds another wiki's settings marker.

        The home directory and the config home are exempt, the two
        exemptions of the CLI's ``_is_wiki_root`` (``wiki/cli/utils.py``;
        keep the pair in lockstep): the trust store lives at
        ``~/.wiki/settings.json`` (or under ``WIKI_CONFIG_DIR``), so a
        home that read as a root would answer for every folder beneath
        it. The marker folder is probed first: the CLI's twin climbs a
        bounded chain from the working directory, while this one climbs a
        link's every ancestor, so the realpath exemptions run only for a
        folder holding one. Raises ``OSError`` for a marker present in a
        visible folder that cannot be read -- an unreadable settings
        file, not a plain folder.
        """
        # the marker folder first, through os.path: a path the filesystem
        # cannot stat (a NUL, a symlink loop, a name past its length limit,
        # an unsearchable ancestor) holds no marker
        if not os.path.isdir(path / WIKI_DIR):
            return False
        # compare through realpath on both sides: an unresolved home or config
        # home under a symlink would never match and the trust store would
        # read as a wiki root, and Path.resolve() raises on a symlink loop
        # before 3.13 where realpath returns the path
        home = pathlib.Path(os.path.realpath(pathlib.Path.home()))
        if pathlib.Path(os.path.realpath(path)) == home:
            return False
        if override := os.environ.get(WIKI_CONFIG_DIR):
            config_home = pathlib.Path(override).expanduser()
        else:
            config_home = pathlib.Path.home() / WIKI_DIR
        config_home = pathlib.Path(os.path.realpath(config_home))
        if pathlib.Path(os.path.realpath(path / WIKI_DIR)) == config_home:
            return False
        # a marker absent from the visible folder is a plain folder; one the
        # user cannot read is the caller's to report
        marker = path / WIKI_SETTINGS
        try:
            os.stat(marker)
        except FileNotFoundError:
            return False
        return os.path.isfile(marker)

    def _link_wiki(
        self: Wiki,
        path: pathlib.Path,
    ) -> Optional[tuple[pathlib.Path, Wiki]]:
        """Return the wiki enclosing external ``path``, or ``None``.

        The root is the nearest ancestor holding the settings marker, as
        the CLI resolves any root; nested wikis are refused everywhere, so
        the first marker up the chain is the root, and the walk runs to
        the filesystem root -- an entry inside a wiki still hands its
        files to that wiki's rules. Returns the marker's folder beside the
        instance, whose own root is resolved.
        """
        # an absent ancestor holds no marker, so the walk starts at the deepest
        # folder that exists, found from the filesystem root down without ever
        # materializing the ancestors of a target thousands of segments long
        # (an unclosed link swallowing a page), which pathlib spells in full
        anchor, *parts = path.parts
        deepest = pathlib.Path(anchor)
        for part in parts:
            candidate = deepest / part
            if not os.path.isdir(candidate):
                break
            deepest = candidate
        for ancestor in (deepest, *deepest.parents):
            # judge each folder once per instance
            if ancestor not in self._link_wikis:
                self._link_wikis[ancestor] = self._judge_link_wiki(ancestor)
            guest = self._link_wikis[ancestor]
            if guest is not None:
                return ancestor, guest
        return None

    def _judge_link_wiki(self: Wiki, folder: pathlib.Path) -> Optional[Wiki]:
        """Return the wiki rooted at ``folder``, or ``None`` for a plain folder.

        The instance is the plain class (a hook loads only through the
        CLI's trust check), its notices (its gitignore fence, say) ride
        the host's funnel where a capturing host sees them, and its
        settings are read as the host's are: a malformed or unreadable
        block -- or a marker the user cannot read -- fails the run naming
        the wiki.
        """
        try:
            if not self._is_link_wiki_root(folder):
                return None
            guest = Wiki(folder)
            guest.on_notice = self.on_notice
            guest._exclude_policy  # noqa: B018
        except ValueError as e:
            relpath = os.path.relpath(folder, self._root)
            raise ValueError(f'links.external wiki {relpath!r}: {e}') from e
        except OSError as e:
            relpath = os.path.relpath(folder, self._root)
            error = _unreadable_settings_error(e.strerror)
            raise ValueError(f'links.external wiki {relpath!r}: {error}') from e
        return guest

    def _external_index_target(
        self: Wiki,
        joined: pathlib.Path,
    ) -> Optional[str]:
        """Return the ``_index`` form of a folder another wiki indexes, or ``None``.

        ``joined`` is an external target read from the wiki root; when the
        wiki enclosing it indexes that folder -- judged by the instance
        built from that wiki's settings, exclusions included -- the folder
        is the directory link there as at home, and the fix is its index
        page spelled relative to the wiki root, the base every link reads
        from.
        """
        guest = self._link_wiki(joined)
        if guest is None:
            return None
        guest_root, guest_wiki = guest
        index_path = joined / WIKI_INDEX
        if not os.path.isfile(index_path):
            return None
        # re-root onto the guest's resolved root, the base its probes contain
        # against, while joined keeps the lexical text the link wrote
        inner = guest_wiki._root / joined.relative_to(guest_root)
        if not guest_wiki._is_indexed_dir(inner):
            return None
        index_target = pathlib.Path(os.path.relpath(index_path, self._root))
        return index_target.with_suffix('').as_posix()

    def _outside_entry(
        self: Wiki,
        joined: pathlib.Path,
    ) -> Optional[str]:
        """Return the ``links.external`` entry that would admit ``joined``, or ``None``.

        ``joined`` is a target outside the wiki that no entry covers. The
        entry words the outside-link issue: the target when a folder is
        there, else the target's folder, spelled relative to the wiki root;
        a file, FIFO, or socket on the path can never become a folder, so
        the entry is the folder above it, while an absent folder keeps its
        own spelling. ``None`` when no entry could admit the target -- a
        chain of ``..`` clamped at the filesystem root, a folder name
        carrying a NUL or a backslash (a folder the policy refuses), or a
        folder that resolves inside the wiki through a symlink alias.
        """
        if os.path.isdir(joined):
            holder = joined
        else:
            holder = joined.parent
            # find the nearest ancestor on disk from the filesystem root down,
            # as _link_wiki finds its anchor, without spelling every ancestor
            # of a target thousands of segments long
            anchor, *parts = holder.parts
            nearest = pathlib.Path(anchor)
            for part in parts:
                candidate = nearest / part
                if not os.path.exists(candidate):
                    break
                nearest = candidate
            if not os.path.isdir(nearest):
                holder = nearest.parent
        if holder.parent == holder:
            return None
        entry = pathlib.Path(os.path.relpath(holder, self._root))
        spelling = entry.as_posix()
        # a folder name carrying a NUL or '\\' spells an entry the policy
        # refuses; it is refused before the alias realpath, which raises on a
        # NUL where the os.path probes read one as missing
        if ('\x00' in spelling) or ('\\' in spelling):
            return None
        if self._inside_root(pathlib.Path(os.path.realpath(holder))):
            return None
        return spelling

    def _external_spelling(
        self: Wiki,
        reading: pathlib.Path,
    ) -> Optional[str]:
        """Return the root-relative spelling of the allowlisted file ``reading`` names.

        ``reading`` is a normalized absolute target; when it lands under an
        allowlisted folder present on this machine and names a real file,
        page, or folder there, the fix is the same path spelled relative to
        the wiki root, the form the scan reads -- a folder another wiki
        indexes by its index page, the directory-link rule's fix. ``None``
        otherwise: a target that reaches nothing has no fix to suggest.
        """
        if self._inside_root(reading):
            return None
        folder = self._external_folder(reading)
        if (folder is None) or not os.path.isdir(folder):
            return None
        # the ladder the scan reads by: a page by stem, a folder another wiki
        # indexes by its index page there, then the literal file or folder;
        # the page form is spelled through the parent, since with_name refuses
        # the filesystem root a chain of '..' can reach
        page_form = reading.parent / (reading.name + '.md')
        spelling = pathlib.Path(os.path.relpath(reading, self._root))
        if os.path.exists(page_form):
            return spelling.as_posix()
        # a wiki whose settings will not read cannot say whether it indexes a
        # folder there, so no hint is drawn from it; only a link whose own
        # verdict needs that wiki fails the run naming it
        try:
            index_target = self._external_index_target(reading)
        except ValueError:
            return None
        if index_target is not None:
            return index_target
        if os.path.exists(reading):
            return spelling.as_posix()
        return None

    def _is_symlink_skipped(self: Wiki, target: str) -> bool:
        """Return ``True`` if link ``target`` names a symlinked file on disk.

        A broken index link whose target still exists as a symlinked file
        is not missing -- :meth:`_is_excluded_file` drops symlinks from
        the walk -- so callers can name the exclusion as the cause instead
        of a generic broken-link report. Probes the target's byte form and
        the ``.md`` form the wikilink grammar strips.
        """
        for name in (target, target + '.md'):
            # a preserved target may carry '..' or an absolute path, so
            # contain the probe to the root lexically (never resolved --
            # the symlink itself may point outside the root)
            joined = os.path.normpath(self._root / name)
            probe = pathlib.Path(joined)
            if not probe.is_relative_to(self._root):
                continue
            # os.path reads an unstat-able target as missing (see the scan)
            if os.path.islink(joined):
                return True
        return False

    def _target_excluded_by(self: Wiki, target: str) -> Optional[str]:
        """Return the pattern excluding link ``target``, or ``None``.

        A broken index link whose target still exists on disk under an
        ``exclude.patterns`` glob is not missing -- :meth:`_excluded_by`
        drops excluded paths from the walk -- so callers can name the
        exclusion as the cause instead of a generic broken-link report;
        a genuinely deleted target stays a plain broken link. Probes the
        target's byte form and the ``.md`` form the wikilink grammar
        strips.
        """
        for name in (target, target + '.md'):
            # a preserved target may carry '..' or an absolute path, so
            # contain the probe to the root lexically (never resolved --
            # a symlinked segment may point outside the root)
            joined = os.path.normpath(self._root / name)
            probe = pathlib.Path(joined)
            if not probe.is_relative_to(self._root):
                continue
            # os.path reads an unstat-able target as missing (see the scan)
            if not os.path.exists(joined):
                continue
            if pattern := self._excluded_by(probe):
                return pattern
        return None

    def _target_gitignored(self: Wiki, target: str) -> bool:
        """Return ``True`` if link ``target`` names a gitignored path on disk.

        A pruned index link whose target still exists under the
        enclosing repo's gitignore fence is not missing --
        :meth:`_is_gitignored` drops fenced paths from the walk -- so
        callers can name the fence as the cause instead of a generic
        broken-link report. Probes the target's byte form and the
        ``.md`` form the wikilink grammar strips.
        """
        for name in (target, target + '.md'):
            # a preserved target may carry '..' or an absolute path, so
            # contain the probe to the root lexically (never resolved --
            # a symlinked segment may point outside the root)
            joined = os.path.normpath(self._root / name)
            probe = pathlib.Path(joined)
            if not probe.is_relative_to(self._root):
                continue
            # os.path reads an unstat-able target as missing (see the scan)
            if not os.path.exists(joined):
                continue
            if self._is_gitignored(probe):
                return True
        return False

    def _find_dirs(self: Wiki, root: pathlib.Path) -> list[pathlib.Path]:
        """Return all non-excluded directories under ``root``, depth-first."""
        # a folder vanishing between the walk and its listing (a concurrent
        # delete) walks as absent, its subtree with it; the next run converges
        try:
            children = sorted(root.iterdir())
        except FileNotFoundError:
            return []
        result = [root]
        for child in children:
            if child.is_dir() and not self._is_excluded_dir(child):
                result.extend(self._find_dirs(child))
        return result

    def _find_pages(self: Wiki, folder: pathlib.Path) -> list[pathlib.Path]:
        """Return non-excluded files in ``folder``."""
        # a folder vanishing between the walk and its listing (a concurrent
        # delete) has no files left to list
        try:
            children = sorted(folder.iterdir())
        except FileNotFoundError:
            return []
        result = []
        for path in children:
            if path.is_file() and not self._is_excluded_file(path):
                result.append(path)
        return result

    def _find_entries(self: Wiki, folder: pathlib.Path) -> _Listing:
        """Return ``folder``'s non-excluded child folders and files, sorted.

        One listing per folder per pass: the readers of a folder's
        entries (:meth:`_build_expected_links`, :meth:`_invalid_links`,
        :meth:`_read_child_labels`, lint's per-folder checks) judge each
        entry against the exclusions once between them. A folder
        vanishing before the listing (a concurrent delete) raises
        ``FileNotFoundError``; each caller answers it as an empty
        listing or an absent folder. An index that is there and is
        neither a file nor a folder, such as a FIFO, or that is a link
        we cannot follow raises ``ValueError`` naming it before any read.
        """
        children = []
        pages = []
        for path in sorted(folder.iterdir()):
            # The index probe below judges a link even when its target
            # cannot be reached. is_dir() can raise before that probe.
            if (path.name.casefold() == WIKI_INDEX) and path.is_symlink():
                continue
            if path.is_dir():
                if not self._is_excluded_dir(path):
                    children.append(path)
            elif path.is_file() and not self._is_excluded_file(path):
                pages.append(path)
        # NOTE: a read of a FIFO waits for a writer, so the index is judged by
        #   the file it is, behind a symlink or a case variant of its name; a
        #   link we cannot follow is refused before any write
        index = folder / WIKI_INDEX
        try:
            status = os.stat(index)
        except OSError as e:
            if reason := _index_link_reason(index, e):
                shown = self._relpath(index)
                raise _unreadable_index_error(shown, reason) from e
            return children, pages
        if not (stat.S_ISREG(status.st_mode) or stat.S_ISDIR(status.st_mode)):
            raise self._not_regular_error(index)
        return children, pages

    def _walk(self: Wiki, folder: pathlib.Path) -> list[_WalkStep]:
        """Return every non-excluded folder under ``folder``, pre-order, with files.

        One listing per folder serves every pass a caller threads the
        walk through; each call site states what keeps the listing
        current. A folder vanishing between the walk and its listing
        (a concurrent delete) walks as absent, its subtree with it, and
        a page or folder created after the walk (a concurrent create)
        stays absent from every pass it serves; the next run converges.
        A single pass over the tree streams :meth:`_iter_walk` instead of
        holding every folder's listing at once. An index that is the same
        file as a file the walk keeps, or a symlink to any other file, is
        refused (:meth:`_refuse_shared_index`).
        """
        walk = list(self._iter_walk(folder))
        self._refuse_shared_index(walk)
        return walk

    def _iter_walk(self: Wiki, folder: pathlib.Path) -> Iterator[_WalkStep]:
        """Yield every non-excluded folder under ``folder``, pre-order, with files.

        The streaming form of :meth:`_walk`: the listings alive at once
        are those from ``folder`` down to the folder it is on, each
        ancestor's frame holding its listing until its children are
        walked, so a pass that reads the tree once holds a depth's worth
        of listings where :meth:`_walk`'s list holds every folder's for
        a run of several passes. Only the whole walk can find an index
        that is the same file as a file it keeps, so the stream refuses
        none.
        """
        try:
            children, pages = self._find_entries(folder)
        except FileNotFoundError:
            return
        yield (folder, pages)
        for child in children:
            for step in self._iter_walk(child):
                yield step

    def _refuse_shared_index(self: Wiki, walk: list[_WalkStep]) -> None:
        """Refuse an index of ``walk`` that is the same file as a file it keeps.

        Through a symlink, a write would replace the link with an index
        built from the file's text, so the folder's index would take that
        page's ``desc`` and body; under a case variant of its name, the
        index and the page would overwrite each other on alternate runs,
        so no run would converge. Only an index found through a symlink,
        or through a case variant of its name on a case-insensitive
        filesystem, can be one, so a walk that finds none stats nothing
        more. The ``ValueError`` names the first file in walk order that
        such an index is. An index that is a symlink to any other file is
        refused next, the first in walk order: a write would copy the text
        of the file the link reaches, such as one outside the wiki or in
        ``.git``, into the regular index it writes in the link's place.
        """
        # key each index found through a symlink or a case variant of its
        # name by the file it is; a path that reaches no file is no index
        aliased: dict[tuple[int, int], pathlib.Path] = {}
        links: list[pathlib.Path] = []
        for folder, pages in walk:
            index = folder / WIKI_INDEX
            variant = any(page.name.casefold() == WIKI_INDEX for page in pages)
            link = os.path.islink(index)
            if not (variant or link):
                continue
            try:
                status = os.stat(index)
            except OSError:
                continue
            if stat.S_ISREG(status.st_mode):
                aliased.setdefault((status.st_dev, status.st_ino), index)
                if link:
                    links.append(index)
        if not aliased:
            return
        # name the first kept file that is such an index; a file vanishing
        # since the walk listed it (a concurrent delete) is no file it is
        for _, pages in walk:
            for page in pages:
                try:
                    status = os.stat(page)
                except OSError:
                    continue
                index = aliased.get((status.st_dev, status.st_ino))
                if index is not None:
                    reason = f'the same file as {diagnostic(self._relpath(page))}'
                    raise _unreadable_index_error(self._relpath(index), reason)
        # then the first index that is a symlink to a file the walk does not keep
        if links:
            raise _unreadable_index_error(self._relpath(links[0]), 'a symlink')

    def _walk_root(self: Wiki) -> Optional[list[_WalkStep]]:
        """Return the root's walk, or ``None`` when it fails without refusing an index.

        A run that writes one folder below the root walks the whole wiki
        only when it refreshes the counts, after the writes, so it walks
        the root here first: an index that is no file of its own raises the
        walk's ``ValueError`` before anything is written. Any other failure
        of the walk is left to the refresh, where the run meets it.

        Returns:
            The root's walk, for the refresh of the counts, or ``None``
            when the walk failed.

        Raises:
            ValueError: If an index in the wiki is not a plain file of its
                own (the walk's refusal).

        """
        try:
            return self._walk(self._root)
        except OSError:
            return None

    def _search_files(
        self: Wiki,
        folder: pathlib.Path,
        *,
        all_files: bool = False,
    ) -> list[pathlib.Path]:
        """Enumerate wiki files for search.

        Returns wiki-tracked files: ``_index.md`` for each
        directory plus markdown pages. When ``all_files`` is
        ``True``, non-markdown pages are included as well.

        Args:
            folder: Root folder to search under.
            all_files: Include non-markdown files.

        """
        result = []
        for directory, pages in self._walk(folder):
            index = directory / WIKI_INDEX
            if index.is_file():
                result.append(index)
            for page in pages:
                if all_files or (page.suffix == '.md'):
                    result.append(page)
        return result

    @typing.overload
    def _read_file(
        self: Wiki,
        path: pathlib.Path,
        *,
        encoding: None = None,
    ) -> bytes: ...

    @typing.overload
    def _read_file(self: Wiki, path: pathlib.Path, *, encoding: str) -> str: ...

    def _read_file(
        self: Wiki,
        path: pathlib.Path,
        *,
        encoding: Optional[str] = None,
    ) -> Union[str, bytes]:
        """Read ``path`` as :func:`wiki.util.fs.read_regular` reads it.

        A read of a FIFO -- one standing as an index, or raced into a
        page's place since the walk -- would hold the run until a writer
        came, so a file that is not regular is refused, and the
        ``ValueError`` names it by its path from the wiki root, as
        ``Cannot read <path> (not a regular file).``
        """
        # managed indexes must be files of their own, even when map skips
        # the counts walk. An explicit read resolves its target first
        try:
            return wiki.util.fs.read_regular(
                path, encoding=encoding, follow=path.name != WIKI_INDEX
            )
        except _NotRegularFileError:
            raise self._not_regular_error(path) from None
        except _SymlinkError:
            raise _unreadable_index_error(self._relpath(path), 'a symlink') from None

    def _not_regular_error(self: Wiki, path: pathlib.Path) -> ValueError:
        """Build the not-a-regular-file error, naming ``path`` from the root."""
        return wiki.util.fs._not_regular_error(str(path.relative_to(self._root)))

    def _read_text(self: Wiki, path: pathlib.Path) -> str:
        """Read ``path`` as UTF-8, naming the file on undecodable bytes.

        A bare ``UnicodeDecodeError`` carries only a byte offset --
        unactionable on a tree of thousands of files -- so the re-raise
        leads with the offending file's relative path. A file that is not
        regular is refused (:meth:`_read_file`).
        """
        try:
            return self._read_file(path, encoding='utf-8')
        except UnicodeDecodeError as e:
            relpath = str(path.relative_to(self._root))
            raise PageDecodeError(
                e.encoding,
                e.object,
                e.start,
                e.end,
                e.reason,
                path=relpath,
            ) from e

    def _has_crlf(self: Wiki, path: pathlib.Path) -> bool:
        r"""Return ``True`` if ``path``'s bytes carry CR line endings.

        Universal-newline reads translate ``\r\n`` (and a lone ``\r``) to
        ``\n``, so a CRLF file reads -- and plans -- as identical to its
        normalized form; this byte probe is what makes the drift visible
        to update and lint. A file that is not regular is refused
        (:meth:`_read_file`).
        """
        # a file vanishing between its read and the probe (a concurrent
        # delete) has no drift left to normalize
        try:
            return b'\r' in self._read_file(path)
        except FileNotFoundError:
            return False

    def _current_text(
        self: Wiki,
        path: pathlib.Path,
        overlay: Optional[dict[pathlib.Path, str]] = None,
    ) -> Optional[str]:
        """Read a file's content, preferring staged plan content.

        During a plan (:meth:`_plan`), earlier passes stage corrected
        content in ``overlay`` without writing to disk. Routing every
        cross-file content read through this resolver makes a cascade
        (a child's category or desc flowing into a parent link label)
        visible without touching disk. When ``overlay`` is ``None``
        (the default, used outside a plan), reads come from disk.

        Args:
            path: File to read.
            overlay: Staged ``{path: content}`` from earlier passes.

        Returns:
            Staged content if present, the on-disk text if the file
            exists, otherwise ``None``.

        """
        if (overlay is not None) and (path in overlay):
            return overlay[path]
        # read-then-catch rather than an exists probe: a file vanishing
        # between probe and read (a concurrent delete) must answer as
        # absent, not raise
        try:
            return self._read_text(path)
        except FileNotFoundError:
            return None

    def _load_counts(
        self: Wiki,
        *,
        walk: Optional[Iterable[_WalkStep]] = None,
    ) -> dict[str, int]:
        """Return body word counts for every markdown file, via the cache.

        Reads ``.wiki/cache/word_counts.json`` under the wiki root, recomputes
        entries whose cached mtime/size no longer match the file's, drops
        entries for files that are gone, and rewrites the cache when anything
        changed. An entry whose count no file of its size can hold (below
        0, or more words than bytes) is recomputed too. A corrupt or
        unreadable cache, one nested past the bound, holding a lone
        surrogate (see :func:`wiki.util.json.bounded_loads`) or holding an
        integer past the interpreter's digit limit included, is discarded
        and fully recomputed, and a failed cache write is swallowed.
        ``update`` calls this after writing, so the cache tracks the tree.

        Args:
            walk: The root's walk, when the caller took it already and
                wrote nothing the walk would miss (a page another writer
                creates after that walk is counted on the next pass);
                streamed here otherwise, one folder's listing at a time,
                so a fault is raised in walk order (an unreadable page
                ahead of an unlistable folder below it).

        Returns:
            Dict mapping root-relative paths to body word counts.

        """
        # a root replaced with a symlink since __init__ resolved it has nothing
        # of its own to count; a file in its place rewrites nothing either (a
        # handed-in walk drops it at the judge, a streamed one fails listing it)
        # NOTE: the cache path resolves through the link, so a rewrite would
        #   empty another tree's cache
        if os.path.islink(self._root):
            return {}
        # load the existing cache, tolerating absence or corruption
        cached = self._read_counts_cache()
        # walk the wiki, reusing fresh entries and recomputing stale ones; a
        # caller's pre-write walk lists the same folders and pages, since
        # update creates no page or folder (only an index, which the loop
        # probes per folder), and every path is re-judged below
        refreshing = walk is not None
        if walk is None:
            walk = self._iter_walk(self._root)
        result = {}
        entries = {}
        dirty = False
        dropped: set[pathlib.Path] = set()
        for folder, pages in walk:
            # re-judge a walked folder as _plan does, dropping one since swapped
            # for a symlink or a file and its walked subtree with it; one made
            # unreadable since the walk passes here, and its index, pages, and
            # walked subfolders drop out at their os.path probes (judging kind,
            # not readability, alike on every interpreter) like deleted files
            plain = not os.path.islink(folder) and os.path.isdir(folder)
            if (folder.parent in dropped) or not plain:
                dropped.add(folder)
                continue
            # a page swapped for a symlink since the walk is not ours to
            # count. A refresh has already checked each index too, so a
            # link now at its name belongs to another writer
            index = folder / WIKI_INDEX
            for path in [index, *pages]:
                if path.suffix != '.md':
                    continue
                if (refreshing or path != index) and os.path.islink(path):
                    continue
                if not os.path.isfile(path):
                    continue
                # keys are composed to NFC, the form index-derived lookups use
                relative = str(path.relative_to(self._root))
                relpath = unicodedata.normalize('NFC', relative)
                # freshness keys on mtime and size: size catches a rewrite
                # landing within the filesystem's mtime granularity, and bool
                # is excluded because it passes an isinstance int check; a
                # file vanishing before the stat (a concurrent delete) drops
                # out of the counts like any deleted file
                try:
                    stat = path.stat()
                except FileNotFoundError:
                    continue
                entry = cached.get(relpath)
                fresh = isinstance(entry, dict)
                if fresh:
                    count = entry.get('words')
                    same_mtime = entry.get('mtime') == stat.st_mtime
                    same_size = entry.get('size') == stat.st_size
                    counted = isinstance(count, int) and not isinstance(count, bool)
                    fresh = same_mtime and same_size and counted
                    if fresh:
                        # a word takes a byte at least, so no file holds more
                        # words than bytes: a count outside that range is one
                        # no run wrote
                        fresh = 0 <= count <= stat.st_size
                # a link to the original index has the same mtime and size;
                # let the reader refuse it as it would with an empty cache
                if fresh and (path == index):
                    fresh = not os.path.islink(path)
                if not fresh:
                    # an undecodable page has no countable body; one vanishing
                    # before the read (a concurrent delete) drops out of the
                    # counts like any deleted file
                    try:
                        words = format.body_words(self._read_text(path))
                    except UnicodeDecodeError:
                        words = 0
                    except FileNotFoundError:
                        continue
                    entry = {
                        'mtime': stat.st_mtime,
                        'size': stat.st_size,
                        'words': words,
                    }
                    dirty = True
                entries[relpath] = entry
                result[relpath] = entry['words']
        # rewrite the cache when entries changed (recomputes, adds, or drops);
        # the cache is a pure optimization, so a failed flush (a read-only
        # tree, a full disk) degrades to a recompute on the next run rather
        # than failing the command
        if dirty or (set(entries) != set(cached)):
            try:
                self._write_counts(entries)
            except OSError:
                pass
        return result

    def _read_counts_cache(self: Wiki) -> dict:
        """Return the entries of the counts cache, as :meth:`_load_counts` reads them.

        A missing, unreadable, or corrupt cache holds no entry, nor does a
        file that is not regular, such as a FIFO.
        """
        cache_path = self._root / WIKI_CACHE / 'word_counts.json'
        # an integer past the interpreter's digit limit raises a plain
        # ValueError, which no run writes, so it reads as corrupt too
        try:
            text = wiki.util.fs.read_regular(cache_path, encoding='utf-8')
            cached = wiki.util.json.bounded_loads(text)
        except (OSError, ValueError):
            cached = {}
        if not isinstance(cached, dict):
            cached = {}
        return cached

    def _write_counts(self: Wiki, entries: dict) -> None:
        """Write the counts cache, materializing a self-ignoring ``.wiki/cache/``.

        The cache directory carries its own ``.gitignore`` (``*``) so the
        derived state never needs host-repo ignore configuration (the
        settings file beside it stays tracked), and the ``.wiki`` dot
        prefix keeps it out of the wiki walk.
        """
        cache_dir = self._root / WIKI_CACHE
        cache_dir.mkdir(parents=True, exist_ok=True)
        gitignore = cache_dir / '.gitignore'
        if not gitignore.exists():
            wiki.util.fs.write_atomic(gitignore, '*\n')
        content = json.dumps(entries, indent=2, sort_keys=True)
        wiki.util.fs.write_atomic(cache_dir / 'word_counts.json', content + '\n')

    def _folder_words(self: Wiki, counts: dict[str, int]) -> dict[str, int]:
        """Sum per-file counts into per-folder tree totals.

        Every file's count contributes to each of its ancestor folders, so
        a folder's total covers its whole subtree (its own index included).
        The root folder is keyed by the empty string.

        Args:
            counts: Root-relative path -> body word count (from
                :meth:`_load_counts`).

        """
        result = {}
        for relpath, words in counts.items():
            parent = pathlib.PurePath(relpath).parent
            while True:
                key = '' if str(parent) == '.' else str(parent)
                result[key] = result.get(key, 0) + words
                if not key:
                    break
                parent = parent.parent
        return result

    def _slice(
        self: Wiki,
        content: str,
        path: pathlib.Path,
        start: Optional[int],
        stop: Optional[int],
        on: str = 'lines',
    ) -> str:
        """Slice content ``on`` ``lines``, ``words``, or ``chars``.

        For markdown the frontmatter is lifted off and re-added around the slice
        so it stays valid; the H1 is ordinary body content and is sliced with the
        rest. Non-markdown files are sliced whole. A ``words`` slice keeps the
        original spacing between the first and last selected words rather than
        collapsing runs of whitespace.

        Args:
            content: Full file content.
            path: File path (used to detect markdown).
            start: Start index (0-indexed, inclusive), in units of ``on``.
            stop: Stop index (exclusive).
            on: Slice unit -- ``lines``, ``words``, or ``chars``.

        Returns:
            Sliced content string.

        """
        # lift frontmatter off markdown so the slice stays valid markdown
        if path.suffix == '.md':
            frontmatter, body = format.parse_page(content)
        else:
            frontmatter = ''
            body = content
        # drop structural leading/trailing blank lines so the indices align
        body = body.strip()
        # slice the body
        if on == 'lines':
            lines = wiki.util.str.split_lines(body)
            result = '\n'.join(lines[start:stop])
        elif on == 'words':
            # words: keep the original span from the first to the last word
            spans = [match.span() for match in re.finditer(r'\S+', body)]
            chosen = spans[start:stop]
            if chosen:
                begin, end = chosen[0][0], chosen[-1][1]
                result = body[begin:end]
            else:
                result = ''
        elif on == 'chars':
            result = body[start:stop]
        else:
            raise ValueError(
                f"Invalid value {on!r} (must be 'lines', 'words', or 'chars')."
            )
        # recombine frontmatter and the sliced body as valid markdown
        parts = [part for part in (frontmatter, result) if part]
        return '\n\n'.join(parts) + '\n'

    def _build_expected_links(
        self: Wiki,
        folder: pathlib.Path,
        *,
        listing: Optional[_Listing] = None,
    ) -> list[tuple[str, str]]:
        """Build expected ``(target, base_label)`` pairs from filesystem.

        Labels are base names only (no category prefix).
        Folders get a trailing ``/``. Targets join with ``/``
        (``as_posix``), the wikilink grammar's separator, never the
        platform's. A caller whose pass listed the folder already hands
        its ``listing`` in (see :meth:`_find_entries`); the default lists
        it here.
        """
        # initialize links
        result = []
        # parent link
        if folder != self._root:
            parent = folder.parent
            target = parent / WIKI_INDEX
            target = target.relative_to(self._root).with_suffix('').as_posix()
            result.append((target, '..'))
        # child directory links and page links from the folder's
        # listing (the caller's, when its pass listed the folder
        # already); a folder vanishing between the walk and this
        # listing (a concurrent delete) has no children left to link
        if listing is None:
            try:
                listing = self._find_entries(folder)
            except FileNotFoundError:
                listing = ([], [])
        children, pages = listing
        for child in children:
            target = child / WIKI_INDEX
            target = target.relative_to(self._root).with_suffix('').as_posix()
            result.append((target, f'{child.name}/'))
        # page links, stem or full name per _links_by_stem
        for page in pages:
            if self._links_by_stem(page):
                target = page.relative_to(self._root).with_suffix('').as_posix()
                result.append((target, page.stem))
            else:
                target = page.relative_to(self._root).as_posix()
                result.append((target, page.name))
        # return links, labels composed to NFC: labels are display identity
        # (like name:), so a decomposed on-disk form must not churn a label a
        # sibling platform wrote composed; targets keep the on-disk byte form
        # they resolve by
        return [
            (target, unicodedata.normalize('NFC', label)) for target, label in result
        ]

    def _invalid_links(self: Wiki, listing: _Listing) -> list[tuple[str, str, str]]:
        """Return ``(target, relpath, reason)`` for entries with invalid names.

        A child folder or page whose name/stem fails :meth:`validate_name`
        (e.g. a denied ``|`` or ``#``) is reported so the plan can drop its
        link rather than emit a malformed wikilink. ``target`` matches the
        wikilink target :meth:`_build_expected_links` would have produced;
        ``relpath`` names the offending path and ``reason`` the broken rule
        for the warning. ``listing`` is the folder's entries per
        :meth:`_find_entries`.
        """
        # initialize results
        result = []
        # child directory entries (validated on the folder name)
        children, pages = listing
        for path in children:
            violation = self._name_violation(path.name)
            if violation is not None:
                target = path / WIKI_INDEX
                target = target.relative_to(self._root).with_suffix('').as_posix()
                relpath = str(path.relative_to(self._root))
                result.append((target, relpath, violation))
        # page entries -- validate what the wikilink would carry
        # (stem or full name per _links_by_stem)
        for page in pages:
            if self._links_by_stem(page):
                violation = self._name_violation(page.stem)
            else:
                violation = self._name_violation(page.name)
            if violation is not None:
                if self._links_by_stem(page):
                    target = page.relative_to(self._root).with_suffix('').as_posix()
                else:
                    target = page.relative_to(self._root).as_posix()
                result.append((target, str(page.relative_to(self._root)), violation))
        # return invalid entries
        return result

    def _merge_links(
        self: Wiki,
        existing: list[Link],
        expected: list[tuple[str, str]],
        *,
        labels: Optional[dict[str, str]] = None,
    ) -> tuple[list[Link], list[Link], list[Link]]:
        """Merge existing links with expected, refreshing labels and preserving descs.

        ``expected`` provides ``(target, base_label)`` pairs from the filesystem.
        ``labels`` maps a target to its categorized label
        (e.g. ``{'path/_index': '[store] name/'}``), supplied every update by
        ``_read_child_labels``.

        Each expected link's label is recomputed from current state: the categorized
        label when ``labels`` has the target, otherwise the base label. Descriptions
        are preserved from existing links; new links get ``...``. Parent links
        (``..``) never get a description. Targets are matched on their
        NFC-composed form, and a matched link keeps its existing target
        string, so a decomposed filesystem (HFS+, NFD-producing mounts)
        never breaks -- or churns -- the composed rows a sibling
        platform wrote.

        Broken links (existing targets no longer on the filesystem) are
        pruned: the merged result carries expected rows only, so a
        deleted target takes its row with it instead of leaving a
        dangle for the next merge to trip on.

        Returns:
            Tuple of ``(merged, broken, new)`` where each is a list
            of ``(target, label, description)`` tuples.

        """
        # lookup existing by NFC-composed target (matched rows keep their own
        # target form, so the index never churns between the two forms)
        existing_by_target = {
            unicodedata.normalize('NFC', target): (target, label, desc)
            for target, label, desc in existing
        }
        expected_targets = {
            unicodedata.normalize('NFC', target) for target, _ in expected
        }
        # identify broken links (in existing but not in expected)
        broken = []
        for target, label, desc in existing:
            normalized = unicodedata.normalize('NFC', target)
            if (normalized not in expected_targets) and (label != '..'):
                broken.append((target, label, desc))
        # build merged list from expected
        result = []
        new = []
        for target, base_label in expected:
            # authoritative label: categorized if available, else base
            if labels and (target in labels):
                label = labels[target]
            else:
                label = base_label
            normalized = unicodedata.normalize('NFC', target)
            if normalized in existing_by_target:
                # preserve target form and description,
                # refresh label from current state
                target, _, desc = existing_by_target[normalized]
                result.append((target, label, desc))
            else:
                # new entry: seed description
                desc = '' if base_label == '..' else '...'
                result.append((target, label, desc))
                if base_label != '..':
                    new.append((target, label, desc))
        # return merged links, broken links, and new links
        return result, broken, new

    def _sort_links(
        self: Wiki,
        links: list[Link],
    ) -> list[Link]:
        """Sort links: parent first, then categorized, then uncategorized.

        Within categorized entries, sorts by ``(category_order index,
        base_name)``. Categories in ``category_order`` come first in
        that order; unlisted categories sort alphabetically after.
        Uncategorized entries sort alphabetically by label, always last.
        """
        # initialize links
        parent = []
        categorized = []
        uncategorized = []
        for link in links:
            _target, label, _desc = link
            if label == '..':
                parent.append(link)
                continue
            category, base_name = self._parse_category(label)
            if category:
                categorized.append((link, category, base_name))
            else:
                uncategorized.append(link)
        # sort categorized by (order_index, base_name)
        order = self.category_order or []

        def category_key(item: tuple) -> tuple:
            _, category, base_name = item
            if category in order:
                return (0, order.index(category), base_name)
            return (1, category, base_name)

        categorized.sort(key=category_key)
        # sort uncategorized by label
        uncategorized.sort(key=lambda link: link[1])
        return parent + [link for link, _, _ in categorized] + uncategorized

    def _parse_category(self: Wiki, label: str) -> tuple[str, str]:
        """Split a label into ``(category, base_name)``.

        If the label has a category prefix (e.g. ``[store] db/``),
        returns ``('store', 'db/')``. Otherwise returns ``('', label)``.
        A category is user data, not a name, so it may hold any
        characters except ``]`` (``to-do``, ``v1.2``, ``my cat``).
        """
        match = re.match(r'^\[([^\]]+)\] (.+)$', label)
        if match:
            return match.group(1), match.group(2)
        return '', label

    def _read_child_labels(
        self: Wiki,
        listing: _Listing,
        *,
        overlay: Optional[dict[pathlib.Path, str]] = None,
        now: Optional[str] = None,
    ) -> dict[str, str]:
        """Read categorized labels from child frontmatter.

        Reads the ``category`` field from each child folder's
        ``_index.md`` and each child ``.md`` page, producing a
        ``[category]`` prefix for the parent's link label. Cross-file
        reads route through :meth:`_current_text`, so staged plan
        content (``overlay``) is honored during a plan, and read the
        block as the write leaves it (``now``, see :func:`_as_written`).

        Args:
            listing: The folder's listing, per :meth:`_find_entries`.
            overlay: Staged ``{path: content}`` from earlier passes.
            now: The run's timestamp, to read each block re-stamped.

        Returns:
            Dict mapping wikilink targets to categorized labels.

        """
        # collect child directories and pages from the folder's listing
        children, pages = listing
        # read folder categories from child indexes
        result = {}
        for child in children:
            child_index = child / WIKI_INDEX
            text = self._current_text(child_index, overlay)
            if text is not None:
                frontmatter, _ = format.parse_page(text)
                if now is not None:
                    frontmatter = _as_written(frontmatter, now)
                category = format.read_frontmatter_category(frontmatter)
            else:
                category = ''
            if category:
                # compose the label to NFC, like _build_expected_links
                target = self._link_target(child_index)
                label = f'[{category}] {child.name}/'
                result[target] = unicodedata.normalize('NFC', label)
        # read page categories from markdown page frontmatter
        for page in pages:
            if page.suffix != '.md':
                continue
            text = self._current_text(page, overlay)
            if text is not None:
                frontmatter, _ = format.parse_page(text)
                if now is not None:
                    frontmatter = _as_written(frontmatter, now)
                category = format.read_frontmatter_category(frontmatter)
            else:
                category = ''
            if category:
                # compose the label to NFC, like _build_expected_links,
                # keyed by the same stem-or-full-name link identity
                if self._links_by_stem(page):
                    target = self._link_target(page)
                    label = f'[{category}] {page.stem}'
                else:
                    target = page.relative_to(self._root).as_posix()
                    label = f'[{category}] {page.name}'
                result[target] = unicodedata.normalize('NFC', label)
        return result

    def _plan(
        self: Wiki,
        folder: pathlib.Path,
        *,
        now: str,
        walk: Optional[Iterable[_WalkStep]] = None,
        root_text: Optional[str] = None,
    ) -> tuple[
        dict[pathlib.Path, str],
        dict[pathlib.Path, Optional[str]],
        list[Event],
    ]:
        """Compute corrected content for every file under ``folder``.

        Runs the two update passes (pages, then indexes bottom-up) into
        an in-memory overlay without writing to disk. The overlay maps
        each file path to its corrected content
        carrying the file's *original* ``updated:`` value, so a caller
        can compare against disk to decide whether to write
        (:meth:`_apply_plan`) or to report drift (:meth:`lint`).

        Args:
            folder: Root folder to plan under.
            now: Single timestamp threaded through every pass (seeds
                missing fields; :meth:`_apply_plan` reuses it to
                re-stamp ``updated:``).
            walk: The scope's walk, when the caller took it already;
                taken here otherwise.
            root_text: The root index's text, when the caller writes it
                between the plan and its writes; read from disk otherwise.

        Returns:
            Tuple of ``(overlay, baseline, notices)`` where ``baseline``
            maps each planned file to the on-disk text it was planned
            from (``None`` when it did not exist) -- the writer compares
            against it to detect a concurrent edit -- and ``notices``
            are the broken/new-link, desc-overwrite,
            malformed-frontmatter, and adoption notice events collected
            across all indexes and pages.

        """
        # walk the scope unless the caller handed a walk in: the judge below
        # is the one pass over it, and its list serves the page pass and,
        # reversed, orders the index pass, which lists each folder afresh
        if walk is None:
            walk = self._walk(folder)
        # re-judge each walked folder before planning from it, its walked
        # subtree with it (each descendant probes as a plain directory through
        # a swap; the walk is pre-order, so a dropped parent is known by then);
        # os.path judges kind, not readability, alike on every interpreter,
        # so an unreadable folder passes the judge and fails at its index read
        # NOTE: a folder a concurrent writer swapped for a symlink or a file
        #   since the walk would be planned and written through the
        #   replacement, into another indexed folder or outside the root
        judged = []
        dropped: set[pathlib.Path] = set()
        for folder, pages in walk:
            plain = not os.path.islink(folder) and os.path.isdir(folder)
            if (folder.parent in dropped) or not plain:
                dropped.add(folder)
                continue
            judged.append((folder, pages))
        walk = judged
        overlay: dict[pathlib.Path, str] = {}
        baseline: dict[pathlib.Path, Optional[str]] = {}
        notices = []
        # plan pages first: a page reads no other file, and an index reads
        # its pages' repaired frontmatter from the overlay, so a row never
        # lags a repair by one run
        for _folder, pages in walk:
            for page in pages:
                if page.suffix == '.md':
                    # re-judge a walked page before reading it; one deleted
                    # since the walk plans as absent, and the index pass,
                    # listing afresh, prunes its row this run
                    # NOTE: a page a concurrent writer swapped for a symlink
                    #   or a directory since the walk would be planned, and
                    #   written, through the replacement -- an out-of-root
                    #   target copied into a tracked page
                    if os.path.islink(page) or not os.path.isfile(page):
                        continue
                    try:
                        text = self._read_text(page)
                    except FileNotFoundError:
                        continue
                    baseline[page] = text
                    content, page_notices = self._plan_page(page, now, text=text)
                    overlay[page] = content
                    notices.extend(page_notices)
        # plan indexes (bottom-up so child categories
        # exist before parents read them)
        for folder, _ in reversed(walk):
            # snapshot the on-disk text before planning from it, so the
            # writer can detect (and skip) a concurrent edit to the file;
            # the plan reads the same snapshot, so plan input and the
            # concurrent-edit compare agree by construction
            index_path = folder / WIKI_INDEX
            if (folder == self._root) and (root_text is not None):
                baseline[index_path] = root_text
            else:
                baseline[index_path] = self._current_text(index_path)
            content, index_notices = self._plan_index(
                folder=folder,
                now=now,
                text=baseline[index_path],
                overlay=overlay,
            )
            overlay[index_path] = content
            notices.extend(index_notices)
        # return overlay, baseline, and notices
        return overlay, baseline, notices

    def _apply_plan(
        self: Wiki,
        overlay: dict[pathlib.Path, str],
        baseline: dict[pathlib.Path, Optional[str]],
        now: str,
    ) -> list[str]:
        """Write corrected content to disk where it differs.

        Thin writer over :meth:`_plan`'s overlay: for each file whose
        corrected content differs from disk, re-stamps ``updated: now``
        and writes. Files already correct are skipped, so a
        timestamp-only difference never triggers a write (the overlay
        carries the original ``updated:``). A file whose disk text no
        longer matches its plan-time ``baseline`` snapshot is skipped
        with a warning: writing the staged content would silently revert
        the concurrent edit, whereas the next run converges.

        Args:
            overlay: Corrected ``{path: content}`` from :meth:`_plan`.
            baseline: Plan-time ``{path: text}`` from :meth:`_plan`.
            now: Timestamp for the ``updated:`` re-stamp (the same
                value threaded through the plan).

        Returns:
            List of relative paths of written files.

        """
        if overlay:
            self._refuse_changed_settings()
        result = []
        for path, content in overlay.items():
            # skip files already correct (ignores updated:-only churn); the
            # byte probe forces the rewrite that normalizes a CRLF file to LF
            try:
                current = self._current_text(path)
                unchanged = (current is not None) and (content == current)
                if unchanged and not self._has_crlf(path):
                    continue
            except _IndexLinkError:
                # a link made since the plan holds the index's name, even
                # if it points nowhere. Neither read follows it
                self.on_write_skip(path=str(path.relative_to(self._root)))
                continue
            # skip a file that changed since the plan read it: writing would
            # revert the concurrent edit; the next run converges
            if current != baseline[path]:
                relpath = path.relative_to(self._root)
                self.on_write_skip(path=str(relpath))
                continue
            # re-stamp updated: only on a real content change; a write forced
            # solely to normalize CRLF->LF (content == disk) must not re-stamp
            # -- on a verbatim passthrough of an unclosed-frontmatter page the
            # re.sub would rewrite an authored body line the parse left as body;
            # neither the plan nor update's restamp changes a block the plan
            # reports as malformed, so only a well-formed block is stamped
            if (current is None) or (content != current):
                # the stamp lives in the frontmatter block alone, so a body
                # line spelled like one is never touched, and a passthrough
                # page (no closed block) is not stamped at all
                block, _ = format.extract_frontmatter(content.split('\n'))
                if block:
                    # the re-stamp may drop the alias that pinned the field
                    # order, or close the quote or bracket that kept a blank
                    # line as content: order the block and strip the stray
                    # now, as the next run's repair would, so the write
                    # converges in one run
                    stamped = format.restamp_updated(block, now)
                    stamped = format.strip_blank_lines(
                        format.order_frontmatter(stamped)
                    )
                    content = stamped + content[len(block) :]
            # a folder vanishing between the plan and the write (a concurrent
            # delete) leaves the write nowhere to land, so drop the file and let
            # the next run converge; a failure with the folder present propagates
            try:
                if current is None:
                    # The name may have been taken since the last read.
                    try:
                        wiki.util.fs.write_new(path, content)
                    except FileExistsError:
                        self.on_write_skip(path=str(path.relative_to(self._root)))
                        continue
                else:
                    wiki.util.fs.write_atomic(path, content)
            except FileNotFoundError:
                continue
            except OSError:
                if path.parent.is_dir():
                    raise
                continue
            result.append(str(path.relative_to(self._root)))
        return result

    def _refuse_conflicted(
        self: Wiki,
        baseline: dict[pathlib.Path, Optional[str]],
    ) -> None:
        """Refuse a sweep whose baseline carries merge conflict markers.

        The plan reads the markers as authored content and would bake
        them into the rewrite -- silently dropping one conflict side --
        so every sweep over an existing tree refuses before writing,
        naming every marked file.
        """
        conflicted = []
        for path, text in baseline.items():
            if text is None:
                continue
            markers = _conflict_marker_lines(text)
            if not markers:
                continue
            # a well-formed no-lint region sanctions marker-shaped lines
            # (e.g. a git tutorial), exactly as lint suppresses them
            masked = wiki.util.markdown.mask_code(text)
            suppressed, _ = self._lint_regions(path, masked)
            if any(n not in suppressed for n in markers):
                conflicted.append(str(path.relative_to(self._root)))
        if conflicted:
            names = ', '.join(diagnostic(name) for name in sorted(conflicted))
            raise ValueError(
                f'Merge conflict markers in: {names}; resolve them and rerun.'
            )

    def _plan_index(
        self: Wiki,
        folder: pathlib.Path,
        now: str,
        *,
        text: Optional[str],
        overlay: dict[pathlib.Path, str],
    ) -> tuple[str, list[Event]]:
        """Compute the corrected ``_index.md`` content for a folder.

        Pure with respect to the filesystem: reads inputs (cross-file
        reads via :meth:`_current_text`, so staged plan content is
        visible) but writes nothing. The returned content carries the
        file's *original* ``updated:`` value -- the re-stamp is the
        writer's job (:meth:`_apply_plan`) -- so ``content`` differing
        from disk is exactly "update would rewrite this file" with
        timestamp-only churn excluded.

        Args:
            folder: Folder whose index to compute.
            now: Timestamp for seeding *missing or blank* ``created:``/
                ``updated:`` fields and fresh frontmatter (never to
                re-stamp an existing ``updated:`` value).
            text: The index's plan-time on-disk text (``None`` when the
                file does not exist) -- the caller's baseline snapshot,
                so plan input and the writer's concurrent-edit compare
                are the same read.
            overlay: Staged ``{path: content}`` from earlier passes.

        Returns:
            Tuple of ``(content, notices)`` where ``notices`` are the
            created-index, new/pruned-link, desc-overwrite, name-skip,
            symlink/exclude/gitignore-skip, and truncated-index notice
            events (emitted by the writer, not here).

        """
        # alias index path
        path = folder / WIKI_INDEX
        # determine name
        name = self._path_to_name(folder)
        # parse existing (the caller's plan-time snapshot)
        if text is not None:
            frontmatter, existing, user_content = format.parse_index(
                text,
                delimiter=self.index_delimiter,
            )
            if frontmatter and format.is_nonmapping_frontmatter(frontmatter):
                # a body that is valid YAML but not a key: value mapping has no
                # fields to repair: keep the index as-is and report it rather
                # than append fields under the text
                relpath = path.relative_to(self._root)
                event = FrontmatterMalformedEvent(path=str(relpath), reason=_NONMAPPING)
                return text, [event]
            elif frontmatter and format.is_unaddressable_frontmatter(frontmatter):
                # a mapping with no column-0 key lines (a flow mapping, an
                # indented one) has nothing the byte-level repair can edit
                relpath = path.relative_to(self._root)
                event = FrontmatterMalformedEvent(
                    path=str(relpath),
                    reason=_UNADDRESSABLE,
                )
                return text, [event]
            elif frontmatter:
                # refresh the name from the folder path, fill the missing
                # or blank desc/created/updated keys, drop an unset title
                # or category, and enforce the canonical field order; a
                # repair that would leave a valid block invalid is refused
                repaired = format.repair_frontmatter(
                    frontmatter,
                    name=name,
                    now=now,
                    title=True,
                    category=True,
                    order=True,
                )
                restamped = format.restamp_updated(repaired, now)
                if format.repair_breaks_frontmatter(frontmatter, restamped):
                    relpath = path.relative_to(self._root)
                    event = FrontmatterMalformedEvent(
                        path=str(relpath),
                        reason=_UNREPAIRABLE,
                    )
                    return text, [event]
                frontmatter = repaired
            else:
                # an existing index with no (closed) frontmatter is an emptied or
                # truncated file: rebuilding it fresh would permanently discard its
                # authored content, so keep it as-is and name the recovery paths
                relpath = path.relative_to(self._root)
                return text, [IndexTruncatedEvent(path=str(relpath))]
        else:
            frontmatter = format.build_frontmatter(
                name=name,
                created=now,
                updated=now,
            )
            existing = []
            user_content = ''
        # enrich frontmatter (hook for subclass tag enrichment)
        frontmatter = self._enrich_frontmatter(path, frontmatter)
        # required-titles mode: seed the null placeholder lint holds open
        # until a title is authored; the seed lands under the first name:
        # line, and the write orders the block, so the plan orders it too --
        # or a duplicated name: would part the two on every run
        if self._titles_required:
            frontmatter = format.seed_frontmatter_title(frontmatter)
            frontmatter = format.strip_blank_lines(
                format.order_frontmatter(frontmatter)
            )
        # list the folder here rather than from the walk, so a page deleted
        # since the walk (its page plan skipped it) draws no row; the expected
        # links, the naming check, and the child labels below read this one
        # listing, each entry judged once, and a folder vanishing since the
        # walk (a concurrent delete) has no children left to link
        try:
            listing = self._find_entries(folder)
        except FileNotFoundError:
            listing = ([], [])
        # build expected links from filesystem
        expected = self._build_expected_links(folder, listing=listing)
        # drop links for filesystem entries whose stem/name fails the naming
        # policy (a denied char like '|' yields a malformed [[a|b|a|b]] link that
        # grows the index every run); skip them and warn once, like match skips
        # an undecodable file rather than aborting the whole run
        relpath = path.relative_to(self._root)
        notices = []
        # announce an auto-created index so its placeholder desc gets filled
        if text is None:
            notices.append(IndexCreateEvent(path=str(relpath)))
        invalid = self._invalid_links(listing)
        for _target, skipped, reason in invalid:
            notices.append(NameSkipEvent(path=skipped, reason=reason))
        invalid_targets = {target for target, _, _ in invalid}
        expected = [(t, label) for t, label in expected if t not in invalid_targets]
        # enrich new entries from child frontmatter
        labels = self._read_child_labels(listing, overlay=overlay, now=now)
        # merge and sort
        links, broken, new = self._merge_links(
            existing=existing,
            expected=expected,
            labels=labels,
        )
        links = self._sort_links(links)
        # collect pruned/new link notices (emitted by the writer, not here);
        # a pruned target still on disk as a symlinked, pattern-excluded, or
        # gitignored file is not missing, so name the exclusion as the cause
        # beside the prune notice -- the symlink cause wins when several apply
        for target, label, _desc in broken:
            symlinked = self._is_symlink_skipped(target)
            excluded = None if symlinked else self._target_excluded_by(target)
            if symlinked:
                notices.append(
                    SymlinkSkipEvent(path=str(relpath), target=target, label=label)
                )
            elif excluded:
                notices.append(
                    ExcludeSkipEvent(
                        path=str(relpath),
                        target=target,
                        label=label,
                        pattern=excluded,
                    )
                )
            elif self._target_gitignored(target):
                notices.append(
                    GitignoreSkipEvent(path=str(relpath), target=target, label=label)
                )
            notices.append(
                LinkPruneEvent(path=str(relpath), target=target, label=label)
            )
        for target, label, _desc in new:
            notices.append(LinkAddEvent(path=str(relpath), target=target, label=label))
        # propagate child desc frontmatter to link descriptions
        propagated = []
        for target, label, link_desc in links:
            if label == '..':
                propagated.append((target, label, link_desc))
                continue
            # resolve child path from target (staged content wins over disk);
            # a row with no markdown page behind it -- a raw file, even one
            # with a same-named sidecar page -- carries no desc to propagate
            # NOTE: a broken/preserved target may carry '..' or an absolute path,
            #   so contain the resolved form to the root before dereferencing --
            #   an out-of-root read would copy a foreign file's desc into the
            #   generated link block; the unresolved path stays the overlay key
            #   (self._root is already resolved, so the two agree for in-root
            #   targets), only the containment test resolves
            child_path = self._target_page(target)
            if child_path is None:
                propagated.append((target, label, link_desc))
                continue
            if not child_path.resolve().is_relative_to(self._root):
                propagated.append((target, label, link_desc))
                continue
            child_text = self._current_text(child_path, overlay)
            if child_text is None:
                propagated.append((target, label, link_desc))
                continue
            child_frontmatter, _ = format.parse_page(child_text)
            child_desc = format.read_frontmatter_desc(
                _as_written(child_frontmatter, now)
            )
            if child_desc and (child_desc != '...'):
                # child desc is source of truth; rstrip each line first
                # (format.parse_index never preserves trailing spaces, so an
                # unnormalized desc re-triggers the overwrite notice on every
                # converged run), then escape lines that would parse as index
                # structure once rendered in the link block
                child_desc = '\n'.join(
                    line.rstrip() for line in child_desc.strip().split('\n')
                )
                child_desc = format.escape_desc(
                    child_desc,
                    delimiter=self.index_delimiter,
                )
                # fold whitespace runs before comparing
                # NOTE: line breaks and blank lines are formatter-owned: a link
                #   desc differing only in wrapping -- or in a blank line the
                #   formatter inserts before a block (list/heading/fence) -- is
                #   already converged; the index's own breaks survive; only a
                #   content change ports the frontmatter desc (with its breaks)
                #   back onto the row
                link_folded = ' '.join(link_desc.split())
                child_folded = ' '.join(child_desc.split())
                if link_folded == child_folded:
                    propagated.append((target, label, link_desc))
                    continue
                # announce a genuine overwrite (a hand-edit would otherwise vanish
                # silently); first-time propagation onto the placeholder stays quiet
                if link_desc not in ('', '...'):
                    # the page's file is the target as written when the
                    # target carries its suffix (a page beside a file of its
                    # stripped name), else the target plus the .md it strips
                    page = target
                    if child_path != self._root / target:
                        page = f'{target}.md'
                    notices.append(
                        DescOverwriteEvent(
                            path=str(relpath),
                            target=target,
                            label=label,
                            page=page,
                        )
                    )
                propagated.append((target, label, child_desc))
            else:
                propagated.append((target, label, link_desc))
        links = propagated
        # resolve the H1: an authored title wins over the path-derived name,
        # read from the block as the write leaves it
        title = format.read_frontmatter_title(_as_written(frontmatter, now))
        # render the corrected index
        content = format.render_index(
            heading=title or name,
            frontmatter=frontmatter,
            links=links,
            user_content=user_content,
            delimiter=self.index_delimiter,
        )
        return content, notices

    def _plan_page(
        self: Wiki,
        path: pathlib.Path,
        now: str,
        *,
        text: str,
    ) -> tuple[str, list[Event]]:
        """Compute the corrected content for a page file.

        Pure with respect to the filesystem (see :meth:`_plan_index`).
        The page's ``name`` is set to the path-joined name (e.g.
        ``core/design``) and the H1 heading follows it, so names stay
        consistent with the tree structure; an authored ``title:``
        (indexes and pages alike) wins the H1 instead, and adopting a
        page with no frontmatter seeds ``title:`` from its authored
        heading, so adoption preserves it, while a page with no H1
        gains the path-joined heading in its body, never a seeded
        title. Missing or blank frontmatter fields
        (``desc``/``created``/``updated``) are filled in. A page
        whose frontmatter never closes is left untouched and reported
        instead: prepending a fresh block would demote the authored
        fields to body text. The returned content carries the file's
        *original* ``updated:`` value (a page has no cross-file reads,
        so it is computed once from its own content).

        Args:
            path: Page file to compute.
            now: Timestamp for seeding missing fields / fresh frontmatter.
            text: The page's plan-time on-disk text -- the caller's
                baseline snapshot, so plan input and the writer's
                concurrent-edit compare are the same read.

        Returns:
            Tuple of ``(content, notices)`` where ``notices`` name a
            malformed frontmatter or an adoption (emitted by the
            writer, not here).

        """
        # parse page (the caller's plan-time snapshot)
        frontmatter, content = format.parse_page(text)
        # unclosed frontmatter parses as none at all: keep the file as-is and
        # report it rather than demote the authored fields to body text
        first_line = text.split('\n', 1)[0].lstrip('\ufeff')
        if not frontmatter and (first_line.strip() == '---'):
            relpath = path.relative_to(self._root)
            return text, [FrontmatterMalformedEvent(path=str(relpath))]
        # a body that is valid YAML but not a key: value mapping (a bare
        # sentence, a list) has no fields to repair: keep the file as-is and
        # report it rather than append fields under the text
        if frontmatter and format.is_nonmapping_frontmatter(frontmatter):
            relpath = path.relative_to(self._root)
            event = FrontmatterMalformedEvent(path=str(relpath), reason=_NONMAPPING)
            return text, [event]
        # a mapping with no column-0 key lines (a flow mapping, an indented
        # one) has nothing the byte-level repair can edit: keep it as-is too
        if frontmatter and format.is_unaddressable_frontmatter(frontmatter):
            relpath = path.relative_to(self._root)
            event = FrontmatterMalformedEvent(path=str(relpath), reason=_UNADDRESSABLE)
            return text, [event]
        # update or create frontmatter
        notices: list[Event] = []
        if frontmatter:
            # refresh the name from the file path, fill the missing or
            # blank desc/created/updated keys, drop an unset title or
            # category, and enforce the canonical field order; a repair
            # that would leave a valid block invalid is refused
            page_name = self._path_to_name(path)
            repaired = format.repair_frontmatter(
                frontmatter,
                name=page_name,
                now=now,
                title=True,
                category=True,
                order=True,
            )
            restamped = format.restamp_updated(repaired, now)
            if format.repair_breaks_frontmatter(frontmatter, restamped):
                relpath = path.relative_to(self._root)
                event = FrontmatterMalformedEvent(
                    path=str(relpath),
                    reason=_UNREPAIRABLE,
                )
                return text, [event]
            frontmatter = repaired
        else:
            # use the path-joined name (not the bare stem), so a fresh page
            # converges in one pass instead of two
            page_name = self._path_to_name(path)
            frontmatter = format.build_frontmatter(
                name=page_name,
                created=now,
                updated=now,
            )
            # drop a UTF-8 BOM: it hides the authored H1 from the seeding
            # below and would land mid-file under the fresh frontmatter
            content = '\n' + text.lstrip('\ufeff')
            # adoption seeds title: from the authored H1, so the heading
            # the author wrote survives the name rewrite below
            adopted_title = None
            heading = wiki.util.markdown.find_heading(content)
            if heading and (authored := heading[1].strip()):
                frontmatter = format.seed_frontmatter_title(frontmatter, authored)
                adopted_title = authored
            elif heading is None:
                # a page with no H1 at all gains the path-joined one in
                # its body; the invented heading is not authored, so it
                # never seeds title:
                content = f'\n# {page_name}\n' + content
            # adoption rewrites the file wholesale, so announce the act
            relpath = path.relative_to(self._root)
            notices.append(PageAdoptEvent(path=str(relpath), title=adopted_title))
        # required-titles mode: seed the null placeholder lint holds open
        # until a title is authored; the seed lands under the first name:
        # line, and the write orders the block, so the plan orders it too --
        # or a duplicated name: would part the two on every run
        if self._titles_required:
            frontmatter = format.seed_frontmatter_title(frontmatter)
            frontmatter = format.strip_blank_lines(
                format.order_frontmatter(frontmatter)
            )
        # rewrite the H1: an authored title wins over the path-joined name,
        # read from the block as the write leaves it
        title = format.read_frontmatter_title(_as_written(frontmatter, now))
        content = format.replace_heading(content, title or page_name)
        # render the corrected page
        result = format.render_page(frontmatter, content)
        return result, notices

    def _map_targets(
        self: Wiki,
        folder: pathlib.Path,
    ) -> tuple[set[str], dict[str, pathlib.Path]]:
        """Return expected targets and the listed child folders map may enter.

        Page rows use the same NFC identity as update and lint. A folder
        row must name a child directory, never a page or the parent index.
        Descend by the listing's spelling: an equivalent spelling in the
        index can name an excluded symlink on a normalization-sensitive disk.
        """
        expected = set()
        children = {}
        for target, label in self._build_expected_links(folder):
            normalized = unicodedata.normalize('NFC', target)
            expected.add(normalized)
            if label.endswith('/'):
                child = (self._root / target).parent
                # exact spellings win over aliases in either listing order
                children[target] = child
                children.setdefault(normalized, child)
        return expected, children

    def _category_matches(
        self: Wiki,
        folder: pathlib.Path,
        *,
        category: list[str],
        markdown: Optional[bool],
        matches: set[pathlib.Path],
    ) -> bool:
        """Collect folders whose subtree renders under a category filter.

        A post-order pass over the same link traversal
        :meth:`_map_folder` renders from -- index link targets, with
        identical broken/unindexed gating, so a subtree reachable only
        through broken links or unindexed folders stays invisible here
        too. Fills ``matches`` bottom-up with every folder whose subtree
        contributes at least one line under ``category``/``markdown``
        and returns whether ``folder``'s did.
        """
        # an unindexed folder renders no children, so it never matches; an
        # index vanishing between the probe and the read (a concurrent
        # delete) matches as unindexed
        index_path = folder / WIKI_INDEX
        if not index_path.is_file():
            return False
        try:
            text = self._read_text(index_path)
        except FileNotFoundError:
            return False
        _, links, _ = format.parse_index(text, delimiter=self.index_delimiter)
        # follow the same listed children as the renderer
        _, children = self._map_targets(folder)
        found = False
        for target, label, _ in links:
            # skip parent link
            if label == '..':
                continue
            # the renderer's category test: an empty filter means uncategorized
            entry_category, base_name = self._parse_category(label)
            is_folder = base_name.endswith('/')
            if category:
                matches_category = entry_category in category
            else:
                matches_category = not entry_category
            # a matching page renders (broken or not) unless the markdown
            # filter drops it
            if not is_folder:
                if not matches_category:
                    continue
                is_markdown = self._target_page(target) is not None
                if (markdown is None) or (markdown == is_markdown):
                    found = True
                continue
            # a matching folder renders its own line; a healthy child is
            # recursed either way so deeper folders join the match set
            child_folder = children.get(target) or children.get(
                unicodedata.normalize('NFC', target)
            )
            if matches_category:
                found = True
            if child_folder is not None:
                child_matches = self._category_matches(
                    folder=child_folder,
                    category=category,
                    markdown=markdown,
                    matches=matches,
                )
                if child_matches:
                    found = True
        if found:
            matches.add(folder)
        return found

    def _map_folder(
        self: Wiki,
        folder: pathlib.Path,
        *,
        indent: str = '',
        current_depth: int = 0,
        depth: Optional[int] = None,
        desc: bool = True,
        desc_limit: Optional[int] = None,
        category: Optional[list[str]] = None,
        markdown: Optional[bool] = None,
        words: bool = True,
        counts: Optional[dict[str, int]] = None,
        folder_words: Optional[dict[str, int]] = None,
        matches: Optional[set[pathlib.Path]] = None,
        _lines: Optional[list[str]] = None,
    ) -> list[str]:
        """Recursively build map lines for a wiki folder.

        Reads the folder's ``_index.md``, iterates non-parent
        links, and appends formatted lines. Recurses into
        child folders respecting ``depth``. ``matches`` is the
        precomputed category match set (:meth:`_category_matches`),
        required whenever ``category`` is set.
        """
        # default lines to empty (use the passed buffer even when it is empty)
        result = _lines if _lines is not None else []
        # map presentation knobs (settings.json map.*)
        policy = self._map_policy
        indent_unit = policy['indent']
        ellipsis = policy['ellipsis']
        # read and parse the folder's index; an index vanishing between the
        # probe and the read (a concurrent delete) maps as unindexed
        index_path = folder / WIKI_INDEX
        if index_path.is_file():
            try:
                text = self._read_text(index_path)
            except FileNotFoundError:
                text = None
        else:
            text = None
        if text is not None:
            _, links, _ = format.parse_index(text, delimiter=self.index_delimiter)
        elif current_depth == 0:
            # top-level target has no index: mark it unindexed
            name = self._path_to_name(folder)
            result.append(f'{indent}{name}/ (unindexed)')
            return result
        else:
            # unindexed child reached during recursion: nothing to add
            return result
        # a bare filesystem probe would pass a case-only mismatch on an
        # insensitive volume, rendering a stale row live while lint calls it broken
        expected_targets, children = self._map_targets(folder)
        # iterate non-parent links
        for target, label, description in links:
            # skip parent link
            if label == '..':
                continue
            # parse category
            entry_category, base_name = self._parse_category(label)
            # check if folder or page
            is_folder = base_name.endswith('/')
            # category filter: a page must match its category; a folder is always
            # recursed and shown only if it or a descendant matches (below)
            matches_category = True
            if category is not None:
                if category:
                    matches_category = entry_category in category
                else:
                    matches_category = not entry_category
            if not is_folder and not matches_category:
                continue
            # resolve the child path from the link target, never the display
            # label (a dangling row pending prune keeps a live sibling's label)
            normalized = unicodedata.normalize('NFC', target)
            child_folder = None
            unindexed = False
            if is_folder:
                child_folder = children.get(target) or children.get(normalized)
                broken = child_folder is None
                child_path = child_folder / WIKI_INDEX if child_folder else None
                unindexed = child_path is not None and not child_path.is_file()
            else:
                # markdown-ness resolves like read (_target_page), since a
                # '.'-in-target test misfires on a dotted stem like my.notes and
                # a raw file's row must not render a same-named sidecar's count
                child_page = self._target_page(target)
                if (markdown is not None) and (markdown != (child_page is not None)):
                    continue
                child_path = child_page or self._root / target
                broken = normalized not in expected_targets
            # recurse into a child folder first so a category filter can prune
            # folders whose subtree contributes nothing
            child_lines = []
            if child_folder is not None and not unindexed:
                if (depth is None) or (current_depth < depth):
                    # warn on a damaged child index before it maps silently
                    # from the reclaimed parse (map() warns the scope root)
                    self._warn_markerless_index(child_folder)
                    self._map_folder(
                        folder=child_folder,
                        indent=indent + indent_unit,
                        current_depth=current_depth + 1,
                        depth=depth,
                        desc=desc,
                        desc_limit=desc_limit,
                        category=category,
                        markdown=markdown,
                        words=words,
                        counts=counts,
                        folder_words=folder_words,
                        matches=matches,
                        _lines=child_lines,
                    )
            # skip a non-matching folder with no matching descendants; a depth
            # cutoff leaves child_lines empty for depth reasons, not content,
            # so consult the precomputed match set -- a match beyond the
            # cutoff still shows this folder (children stay hidden)
            if is_folder and not matches_category and not child_lines:
                if unindexed or broken or (child_folder not in matches):
                    continue
            # read word counts from the cache; always render a count (0 for a
            # non-markdown file); unindexed/broken entries show their marker
            word_label = None
            if words and child_path is not None and not unindexed and not broken:
                # count keys are NFC-composed, matching the cache's
                relative = str(child_path.relative_to(self._root))
                count_key = unicodedata.normalize('NFC', relative)
                count = counts.get(count_key, 0)
                if child_folder is not None:
                    relative = str(child_folder.relative_to(self._root))
                    tree_key = unicodedata.normalize('NFC', relative)
                    tree = folder_words.get(tree_key, 0)
                    page_label = wiki.util.str.format_words(count)
                    tree_label = wiki.util.str.format_words(tree)
                    word_label = f'{page_label}/{tree_label}'
                else:
                    word_label = wiki.util.str.format_words(count)
            # format description (folded to one line)
            desc_text = ''
            if desc and description:
                desc_text = ' '.join(description.split())
                if desc_text == '...':
                    desc_text = ''
                if desc_text and (desc_limit is not None):
                    if len(desc_text) > desc_limit:
                        # for limits too small for content + ellipsis, show raw
                        # chars so a real desc isn't collapsed to the bare '...'
                        if desc_limit >= len(ellipsis) + 1:
                            cutoff = desc_limit - len(ellipsis)
                            desc_text = desc_text[:cutoff] + ellipsis
                        else:
                            desc_text = desc_text[:desc_limit]
            # format line
            if entry_category:
                prefix = f'[{entry_category}] {base_name}'
            else:
                prefix = base_name
            if unindexed:
                prefix += ' (unindexed)'
            elif broken:
                prefix += ' (broken)'
            elif word_label is not None:
                prefix += f' ({word_label})'
            # append detail
            if desc_text:
                result.append(f'{indent}{prefix}: {desc_text}')
            else:
                result.append(f'{indent}{prefix}')
            # append the child folder's already-rendered lines after its entry
            result.extend(child_lines)
        return result

    def _diff(
        self: Wiki,
        path: pathlib.Path,
        overlay: dict[pathlib.Path, str],
        *,
        current: str,
    ) -> Optional[Issue]:
        """Return ``path``'s drift as a header line plus an indented diff.

        The corrected content comes from the plan ``overlay``; the
        comparison is byte-exact, so the result is non-empty exactly
        when ``update`` would rewrite the file. The first line is
        ``{path}: Requires update``; the diff body is indented so it
        reads distinctly from the one-line "needs attention" messages.
        Returns ``None`` when the file is unchanged or has no plan
        entry (a missing index is reported separately).

        Args:
            path: File to diff.
            overlay: Corrected ``{path: content}`` from :meth:`_plan`.
            current: The file's current text (lint reads each file once
                and shares the read).

        Returns:
            The path header plus indented diff, or ``None`` if there is
            nothing to report.

        """
        corrected = overlay.get(path)
        if (corrected is None) or (current == corrected):
            return None
        relpath = str(path.relative_to(self._root))
        # drop difflib's '---'/'+++' header lines; the path header replaces them
        diff = difflib.unified_diff(
            wiki.util.str.split_lines(current),
            wiki.util.str.split_lines(corrected),
            lineterm='',
        )
        body = list(diff)[2:]
        # a byte difference with no line-level delta is a final-newline change
        # (the line split cannot see one; CRLF drift reads clean through
        # universal newlines and never reaches here); still report it so the
        # flag never desyncs from update's byte compare
        if not body:
            return Issue(
                f'{relpath}: Requires update (final newline differs)',
                kind='requires_update',
                path=relpath,
            )
        # drop trailing blank context lines so the diff ends on a real change
        while body and not body[-1].strip():
            body.pop()
        # indent the body; render blank context lines as truly empty (no trailing ws)
        indented = '\n'.join('    ' + line if line.strip() else '' for line in body)
        return Issue(
            f'{relpath}: Requires update\n{indented}',
            kind='requires_update',
            path=relpath,
        )

    def _lint_regions(
        self: Wiki,
        path: pathlib.Path,
        masked: str,
    ) -> tuple[set[int], list[Issue]]:
        """Resolve ``masked``'s ``no-lint`` suppression set and region issues.

        ``masked`` is the file's code-masked text (lint masks each file
        once and shares the mask). Returns the 1-based line numbers
        inside well-formed ``no-lint`` regions -- the lines the
        positional rules skip -- plus a formatted hard issue per
        nesting/dangling violation. A malformed region suppresses
        nothing.
        """
        regions, errors = format.parse_regions(masked)
        suppressed = set()
        for start, end in regions.get('no-lint', []):
            suppressed.update(range(start, end + 1))
        result = []
        if errors:
            relpath = path.relative_to(self._root)
            result = [
                Issue(f'{relpath}: {error}', kind='region_marker', path=str(relpath))
                for error in errors
            ]
        return suppressed, result

    def _lint_desc(
        self: Wiki,
        path: pathlib.Path,
        frontmatter: str,
    ) -> list[Issue]:
        """Check desc is present, concise, and ends in a period."""
        # initialize issues
        result = []
        # an absent or empty desc is the repair path's
        # business, so every check below reads a value
        desc = format.read_frontmatter_desc(frontmatter)
        if not desc:
            return result
        # alias relative path
        relpath = path.relative_to(self._root)
        # a placeholder desc is a soft, "not yet authored" state (init seeds it),
        # so note it without failing lint; a real desc must end in a period
        if desc == '...':
            self.on_desc_missing(path=str(relpath))
        elif not desc.strip().endswith('.'):
            # a plain value with ' #' in its lines lost its tail to a YAML
            # comment, the likely cause of the missing period
            hint = ''
            if format.comment_cuts_desc(frontmatter):
                hint = (
                    " (the text after ' #' is a YAML comment; quote the value"
                    ' if it was meant as text)'
                )
            result.append(
                Issue(
                    f'{relpath}: Missing period in desc{hint}',
                    kind='missing_period',
                    path=str(relpath),
                )
            )
        # desc length is author judgment, not structure, so an oversized desc
        # draws a soft note rather than an issue
        folded = format.join_lines(desc)
        if len(folded) > _DESC_NOTE_CHARS:
            self.on_desc_long(path=str(relpath), length=len(folded))
        return result

    def _lint_title(
        self: Wiki,
        path: pathlib.Path,
        frontmatter: str,
    ) -> list[Issue]:
        """Check the authored title ``titles.required`` demands.

        Under ``titles.required`` every index and page must carry an
        authored ``title:``; update seeds a ``title: null`` placeholder
        on files missing the field, and the file stays a hard issue
        until a value is authored. Without the setting, titles are
        optional and never checked. A truncated index (no frontmatter)
        is reported as such, not as a missing title.
        """
        # initialize issues
        result = []
        # only an authored value satisfies the requirement: the field is
        # absent (update seeds it), blank, or the null placeholder
        if self._titles_required and frontmatter:
            if not format.read_frontmatter_title(frontmatter):
                # alias relative path
                relpath = path.relative_to(self._root)
                result.append(
                    Issue(
                        f'{relpath}: Missing title (author a value)',
                        kind='missing_title',
                        path=str(relpath),
                    )
                )
        return result

    def _lint_timestamps(
        self: Wiki,
        path: pathlib.Path,
        frontmatter: str,
    ) -> list[Issue]:
        """Check ``created:``/``updated:`` parse under the timestamp policy.

        The stamps are tool-owned -- seeded when a file gains
        frontmatter, ``updated:`` rewritten on every actual write -- so
        lint never judges a parseable value against a clock: a hand
        edit goes undetected unless it breaks ``timestamp.format``,
        which is a hard issue. A missing or blank field is the repair
        path's business (update stamps it in place), so only a present,
        non-blank value is parsed.
        """
        # initialize issues
        result = []
        # parse each present stamp against the configured strftime format
        policy = self._timestamp_policy
        for field in ('created', 'updated'):
            value = format.read_frontmatter_field(frontmatter, field)
            # a sequence or mapping under the key is a value no format parses,
            # spelled by its lines below the key or by the key line's own text
            if format.is_collection_field(frontmatter, field):
                text = format.field_text(frontmatter, field)
                # a key line the line grammar cannot place (an indented
                # mapping) is the unaddressable check's finding, not this one
                if text is None:
                    continue
                key_line, _, body = text.partition('\n')
                value = body.strip() or key_line.split(':', 1)[1].strip()
            if not value:
                continue
            try:
                dt.datetime.strptime(value, policy['format'])
            except ValueError:
                # alias relative path
                relpath = path.relative_to(self._root)
                timestamp_format = policy['format']
                result.append(
                    Issue(
                        f'{relpath}: Unparseable {field}: stamp {value!r}'
                        f' (expected timestamp format {timestamp_format!r};'
                        ' a changed timestamp.format needs existing stamps'
                        ' rewritten by hand)',
                        kind='unparseable_stamp',
                        path=str(relpath),
                        field=field,
                        value=value,
                    )
                )
        return result

    def _lint_unrepairable(
        self: Wiki,
        path: pathlib.Path,
        malformed: dict[pathlib.Path, str],
    ) -> list[Issue]:
        """Check the block is one the planners repair rather than keep as written.

        A mapping with no column-0 key lines, and a block whose repair
        (the re-stamp included) would leave a strict reader rejecting
        it, are left untouched by update with a notice on every run (see
        ``_plan_page``); lint surfaces the same refusal as a hard issue,
        with the same reason, so the page does not stay stale in silence.
        The verdict is the plan's own, read off its notices in
        ``malformed`` (path to reason), so lint and update judge one pass
        over each block; a body that is not a mapping is the strict
        reader's finding (``_lint_frontmatter_yaml``), not this one. A
        block rewritten between the plan's read and lint's (a concurrent
        edit) carries the plan's verdict beside the diff row, which
        already compares lint's text against the plan of the earlier
        read; the next run judges the new text, as it judges a file the
        plan never read (one created or renamed after its walk).
        """
        # initialize issues
        result = []
        # the planners' refusal for this block, if any
        reason = malformed.get(path)
        if reason not in (_UNADDRESSABLE, _UNREPAIRABLE):
            return result
        # alias relative path
        relpath = path.relative_to(self._root)
        result.append(
            Issue(
                f'{relpath}: Malformed frontmatter ({reason})',
                kind='malformed_frontmatter',
                path=str(relpath),
            )
        )
        return result

    def _lint_frontmatter_yaml(
        self: Wiki,
        path: pathlib.Path,
        frontmatter: str,
    ) -> list[Issue]:
        """Check the frontmatter body is a mapping a strict YAML reader accepts.

        The wiki's own reader is lenient -- an unquoted ``': '`` inside a
        one-line value still reads as the authored text through the line
        grammar -- but a strict reader (Obsidian's, any YAML library)
        refuses the whole block and loses every field with it, so a body
        the parser rejects is a hard issue naming the line. A duplicate
        top-level key (a strict reader refuses it or keeps the last copy
        where the wiki reads the first), a key that is not a scalar, and
        a body that is not a mapping are reported the same way. The
        fences stay outside the parse -- they are the wiki's grammar, and
        document markers to YAML -- and update never rewrites an authored
        value, so the fix is the author's: quote the value, drop the
        duplicate, or write ``key: value`` pairs. A backslash escape a
        double-quoted value cannot decode (LaTeX typed there) draws the
        quoting remedy instead: the value is quoted already.
        """
        # initialize issues
        result = []
        # an empty or unclosed block has nothing to parse (reported elsewhere)
        if not frontmatter:
            return result
        # the reader's own parse supplies the findings, so lint and update
        # judge one composition of the block
        issues = format.frontmatter_issues(frontmatter)
        if not issues:
            return result
        # alias relative path
        relpath = path.relative_to(self._root)
        for line, reason, cause in issues:
            advice = _YAML_ADVICE[cause]
            result.append(
                Issue(
                    f'{relpath}: Invalid YAML frontmatter (line {line}): {reason};'
                    f' {advice}',
                    kind='invalid_yaml',
                    path=str(relpath),
                    line=line,
                    reason=reason,
                )
            )
        return result

    def _lint_field_controls(
        self: Wiki,
        path: pathlib.Path,
        frontmatter: str,
    ) -> list[Issue]:
        r"""Check no double-quoted text field holds a control character.

        A double-quoted scalar reads a backslash as an escape, so LaTeX
        typed there decodes to controls -- ``\theta`` to a tab, ``\nu`` to
        a line break, ``\frac`` to a form feed -- which update copies into
        the H1 and the parent's row. The generated copies are never
        scanned, so the finding stands once, on the file that caused it.
        An escape that decodes to text (``\u00e9``, ``\"``) is the
        author's spelling and is not judged.
        """
        # initialize issues
        result = []
        for field in _TEXT_FIELDS:
            controls = format.quoted_controls(frontmatter, field)
            if not controls:
                continue
            # a key line the line grammar cannot place (an indented
            # mapping) is the unaddressable check's finding, not this one
            line = format.field_line(frontmatter, field)
            if line is None:
                continue
            # alias relative path
            relpath = path.relative_to(self._root)
            # name each character by its code point, with the escape that
            # spells it where one letter does
            names = []
            for code, escape in controls:
                if escape:
                    names.append(f'{code} ({escape})')
                else:
                    names.append(code)
            named = ', '.join(names)
            characters = [code for code, _ in controls]
            result.append(
                Issue(
                    f'{relpath}: Control character in {field} (line {line}):'
                    f' {named}; {_ESCAPE_ADVICE}',
                    kind='control_character',
                    path=str(relpath),
                    field=field,
                    line=line,
                    characters=characters,
                )
            )
        return result

    def _lint_field_types(
        self: Wiki,
        path: pathlib.Path,
        frontmatter: str,
    ) -> list[Issue]:
        """Check each text field holds text, not a YAML mapping or list.

        An indented ``Key: value`` line under a bare ``desc:`` nests a
        mapping, and ``title: [a, b]`` is a list: update writes the
        field's source lines, joined, into the H1 and the parent's row,
        while every strict reader hands its caller a collection. The
        block is valid YAML, so no other check names it.
        """
        # initialize issues
        result = []
        for field in _TEXT_FIELDS:
            if not format.is_collection_field(frontmatter, field):
                continue
            # a key line the line grammar cannot place (an indented
            # mapping) is the unaddressable check's finding, not this one
            line = format.field_line(frontmatter, field)
            if line is None:
                continue
            # alias relative path
            relpath = path.relative_to(self._root)
            result.append(
                Issue(
                    f'{relpath}: Mapping or list in {field} (line {line}): a'
                    ' strict reader finds no text there, so quote the value or'
                    ' write it as a >- block',
                    kind='nonscalar_field',
                    path=str(relpath),
                    field=field,
                    line=line,
                )
            )
        return result

    def _lint_content_controls(
        self: Wiki,
        path: pathlib.Path,
        text: str,
        frontmatter: str,
        suppressed: set[int],
    ) -> None:
        """Note the control characters in a file's authored content.

        Authored content is a page's body and an index's text below the
        delimiter. The H1 and the link rows are generated from
        frontmatter fields, so a control character there is the field's
        finding (``_lint_field_controls``), on the file that holds the
        field. One note names the first line and character and counts the
        rest; a ``no-lint`` region suppresses its lines.
        """
        found = format.control_characters(text)
        if not found:
            return
        # bound the authored lines: below an index's delimiter, or below a
        # page's frontmatter bar its H1
        lines = text.split('\n')
        start = len(frontmatter.split('\n')) if frontmatter else 0
        generated = None
        if path.name == WIKI_INDEX:
            # find the first delimiter; the authored text starts below it
            end = len(lines)
            for index in range(start, len(lines)):
                if lines[index].rstrip() == self.index_delimiter:
                    end = index + 1
                    break
            start = end
        else:
            heading = wiki.util.markdown.find_heading('\n'.join(lines[start:]))
            if heading is not None:
                heading_index, _ = heading
                generated = start + heading_index + 1
        found = [
            (lineno, code)
            for lineno, code in found
            if (lineno > start) and (lineno != generated) and (lineno not in suppressed)
        ]
        if not found:
            return
        # alias relative path
        relpath = path.relative_to(self._root)
        line, character = found[0]
        self.on_content_control_character(
            path=str(relpath),
            line=line,
            character=character,
            count=len(found),
        )

    def _lint_link_desc(
        self: Wiki,
        path: pathlib.Path,
        target: str,
        label: str,
        link_desc: str,
    ) -> list[Issue]:
        """Check a link description ends in a period.

        A description out of sync with the child's ``desc`` is rewritten
        by ``update`` and surfaced by the generated diff; only the
        trailing period -- which ``update`` never adds -- is checked here.
        """
        # initialize issues
        result = []
        # alias relative path
        relpath = path.relative_to(self._root)
        # check link description ends in period
        joined = format.join_lines(link_desc)
        if joined and (joined != '...') and not joined.endswith('.'):
            result.append(
                Issue(
                    f'{relpath}: Missing period in [[{target}|{label}]]',
                    kind='missing_period',
                    path=str(relpath),
                    target=target,
                    label=label,
                )
            )
        return result

    def _lint_wrap_mangles(
        self: Wiki,
        path: pathlib.Path,
        text: str,
        masked: str,
        suppressed: set[int],
        frontmatter: str,
    ) -> list[Issue]:
        """Flag hand-wrap artifacts that read back as mangled text.

        Two line-level signatures: a hyphen dangle (a break inside a
        hyphenated word -- every folded read rejoins the pair with a
        space) and a list marker opening a line mid-sentence or
        directly under a paragraph line (rendered as a phantom list
        item). The scan covers the content region -- minus ``no-lint``
        suppression -- plus the raw ``desc:`` field lines, whose wrap
        artifacts the folded field reads structurally cannot see; the
        rest of the frontmatter never wraps, so it stays out of scope.
        """
        # scope: content lines minus suppression, plus the raw desc lines
        lines = masked.split('\n')
        in_scope = format.field_line_ranges(frontmatter, lines, ['desc'])
        frontmatter_end = len(frontmatter.split('\n')) if frontmatter else 0
        in_scope.update(
            lineno
            for lineno in range(frontmatter_end + 1, len(lines) + 1)
            if lineno not in suppressed
        )
        # initialize issues
        result = []
        # alias relative path
        relpath = path.relative_to(self._root)
        # a finding needs its pair line in scope too: the dangle reads one
        # line ahead, the marker one line back
        for lineno in format.hyphen_dangle_lines(masked):
            if (lineno in in_scope) and (lineno + 1 in in_scope):
                result.append(
                    Issue(
                        f'{relpath}: Hyphen dangle (line {lineno}): the line'
                        ' break splits a hyphenated word; rejoin the wrapped'
                        ' line',
                        kind='hyphen_dangle',
                        path=str(relpath),
                        line=lineno,
                    )
                )
        for lineno in format.wrapped_marker_lines(masked, text):
            if (lineno in in_scope) and (lineno - 1 in in_scope):
                result.append(
                    Issue(
                        f'{relpath}: Wrapped list marker (line {lineno}): the'
                        ' line reads as a list item; rejoin the wrapped line'
                        ' or open a real list after a blank line',
                        kind='wrapped_marker',
                        path=str(relpath),
                        line=lineno,
                    )
                )
        return result

    def _root_relative_form(self: Wiki, resolved: pathlib.Path) -> Optional[str]:
        """Return the root-relative target an in-root path is linked by, or ``None``.

        A page links by stem, a folder the walk indexes by its ``_index``
        page (the bare folder form is the directory-link hard issue), and
        any other folder or file by its bare path; ``None`` when nothing
        exists there (an unresolvable target has no fix to suggest). The
        probes go through ``os.path``, as the link scan's do.
        """
        # the root links by its index page even before update mints it: its
        # bare form is the relative-link issue itself, and its stem would
        # name a file beside the wiki
        if resolved == self._root:
            return pathlib.Path(WIKI_INDEX).stem
        # only suggest a target that actually exists (as a page, folder, or file)
        if os.path.exists(resolved.with_name(resolved.name + '.md')):
            return resolved.relative_to(self._root).as_posix()
        # a folder the walk indexes canonicalizes to its index page -- the
        # bare folder form is the directory-link hard issue -- while an
        # unindexed folder keeps the bare form, the shape lint leaves live
        if os.path.isdir(resolved) and self._is_indexed_dir(resolved):
            index_target = resolved / WIKI_INDEX
            return index_target.relative_to(self._root).with_suffix('').as_posix()
        if os.path.exists(resolved):
            return resolved.relative_to(self._root).as_posix()
        return None

    def _canonical_link_target(
        self: Wiki,
        path: pathlib.Path,
        target: str,
    ) -> Optional[str]:
        """Return the root-relative form of a folder-relative wikilink target.

        Resolves ``target`` (e.g. ``overview``) from ``path``'s folder and
        expresses it relative to the wiki root, the form prefix-free
        wikilinks use. Returns the canonical target when it resolves
        inside the root (see :meth:`_root_relative_form`) -- else ``None``.
        """
        # resolve the folder-relative target without touching the filesystem
        joined = os.path.normpath(path.parent / target)
        resolved = pathlib.Path(joined)
        if not self._inside_root(resolved):
            return None
        return self._root_relative_form(resolved)

    def _lint_stale_links(
        self: Wiki,
        path: pathlib.Path,
        content: str,
    ) -> list[Issue]:
        """Check wikilinks in content; return the hard issues.

        One base: every wikilink target is read from the wiki root -- a
        prefix-free target must name something inside the wiki, and a
        target carrying a ``.`` or ``..`` segment (most often leading, as
        ``./`` or ``../``) must leave it, reaching a file or another
        wiki's page only under a ``links.external`` folder, whose entry is
        the link's prefix. A prefixed target that lands inside the wiki is
        a hard issue naming the prefix-free form; one that lands outside
        every ``links.external`` folder is a hard issue naming the entry
        to add, whatever is on disk; an absolute target that lands inside
        the wiki is a hard issue naming the prefix-free form too, since the
        path spells one machine's layout. A directory link (a target naming
        an indexed folder rather than its ``_index`` page) is a hard issue
        naming the ``/_index`` form, in this wiki or in an allowlisted
        wiki judged by its own settings. Under a present ``links.external``
        folder a target is live when the file, its ``.md`` form, or the
        folder exists; one that misses there while naming something in
        the wiki from the page's folder (the base Obsidian reads ``../``
        from) is the relative-link issue, since the author meant that
        target; under an absent entry it is left to the run-level note.
        The page's folder never moves a target: it words a fix, and judges
        that one miss. A stale link is a soft note (``on_link_stale``) --
        the generated link block's broken-link check is the hard surface
        -- naming the spelling that would resolve when one does. A target
        reports once per file with its display text riding into the fix;
        code samples, HTML comments, and well-formed ``no-lint`` regions
        (parsed from this content) are exempt from every rule.
        """
        # initialize issues and the targets already reported for this file:
        # the scan is content-local, so a repeat of a target carries no line
        # number to tell it apart from the first -- report each target once
        result = []
        reported = set()
        # alias relative path
        relpath = path.relative_to(self._root)
        # strip fenced code blocks and inline code spans before scanning;
        # the region parse below shares this content-local mask
        stripped = wiki.util.markdown.mask_code(content)
        # no-lint regions suppress the link rules line by line
        suppressed = format.no_lint_lines(stripped)
        # the link rules alone also spare comment bodies and indented code
        # samples; both are masked after the region parse above, whose own
        # directives are comments and would not survive it
        stripped = wiki.util.markdown.mask_comments(stripped)
        stripped = wiki.util.markdown.mask_indented_code(stripped)
        # the masked scan preserves line structure, so a running newline count
        # up to each match maps its offset to its source line without
        # rescanning the page from the top for every link
        lineno = 1
        counted = 0
        for match in re.finditer(r'\[\[([^\]|]+)(?:\|([^\]]*))?', stripped):
            lineno += stripped.count('\n', counted, match.start())
            counted = match.start()
            if lineno in suppressed:
                continue
            # strip trailing backslash (escaped pipe in markdown tables)
            target = match.group(1).rstrip('\\')
            # a link's display text rides into the suggested fix, so the
            # replacement stays copy-pasteable and keeps its rendered label;
            # a table's escaped pipe stays escaped or the paste splits the cell
            escape = '\\' if match.group(1).endswith('\\') else ''
            alias = '' if match.group(2) is None else f'{escape}|{match.group(2)}'
            # drop an anchor suffix (#heading / #^block) for the existence check:
            # '#' is a denied name character, so the suffix always addresses
            # within the page (a bare [[#anchor]] is same-page, never stale)
            page_target, hash_sign, heading = target.strip(' \t').partition('#')
            anchor = hash_sign + heading
            if not page_target:
                continue
            # a target carrying '[' is junk no name can carry (a stray bracket,
            # or one swallowed from the text): never live, never joined, so
            # the stale note quotes it as written
            if '[' in page_target:
                if target in reported:
                    continue
                reported.add(target)
                self._report_stale_link(
                    result,
                    path=str(relpath),
                    target=target + alias,
                )
                continue
            # every target is read from the wiki root: a target carrying a
            # '.' or '..' segment (most often leading, as './' or '../')
            # must leave the wiki, a prefix-free target must stay inside,
            # and an absolute target is read as written
            absolute = os.path.isabs(page_target)
            segments = page_target.split('/')
            prefixed = (not absolute) and (('.' in segments) or ('..' in segments))
            joined = pathlib.Path(os.path.normpath(self._root / page_target))
            # the page form is the text plus '.md', as the in-root probe reads
            # it, so a trailing slash never names a page
            page_name = page_target + '.md'
            page_form = pathlib.Path(os.path.normpath(self._root / page_name))
            if self._inside_root(joined):
                # an absolute target landing inside the wiki is a hard issue
                # naming the prefix-free form, the one spelling every clone reads
                if absolute:
                    if target in reported:
                        continue
                    reported.add(target)
                    canonical = self._root_relative_form(joined)
                    fix = ''
                    fields = {'path': str(relpath), 'target': target}
                    if canonical is not None:
                        fix = f' (use [[{canonical}{anchor}{alias}]])'
                        fields['canonical'] = canonical + anchor
                    result.append(
                        Issue(
                            f'{relpath}: Link [[{target}{alias}]] points inside'
                            f' the wiki through an absolute path{fix}',
                            kind='absolute_link',
                            **fields,
                        )
                    )
                    continue
                # a prefixed target landing inside the wiki is a hard issue naming
                # the prefix-free form, the one spelling of an in-wiki target
                if prefixed:
                    if target in reported:
                        continue
                    reported.add(target)
                    canonical = self._root_relative_form(joined)
                    # a miss from the root may name the target from the page's
                    # folder, the base an Obsidian habit spells from; the folder
                    # never moves a target, it words the fix
                    if canonical is None:
                        canonical = self._canonical_link_target(path, page_target)
                    fix = ''
                    fields = {'path': str(relpath), 'target': target}
                    if canonical is not None:
                        fix = f' (use [[{canonical}{anchor}{alias}]])'
                        fields['canonical'] = canonical + anchor
                    result.append(
                        Issue(
                            f'{relpath}: Link [[{target}{alias}]]'
                            f' {_RELATIVE_LINK_TEXT}{fix}',
                            kind='relative_link',
                            **fields,
                        )
                    )
                    continue
                # probe through os.path: a link target is authored text, so a
                # path the filesystem cannot stat (a name past its length
                # limit, an unreadable directory) is a missing target, never
                # a crash -- pathlib re-raises those errors before 3.14
                if os.path.exists(self._root / (page_target + '.md')):
                    continue
                # a directory link names the folder, not the folder's index
                # page a follow would need -- a hard issue naming the fix,
                # scoped to folders the walk reaches: an unindexed subtree
                # has no maintained index to steer prose at
                index_path = joined / WIKI_INDEX
                if os.path.isfile(index_path) and self._is_indexed_dir(joined):
                    if target in reported:
                        continue
                    reported.add(target)
                    index_target = index_path.relative_to(self._root)
                    index_target = index_target.with_suffix('').as_posix()
                    result.append(
                        Issue(
                            f'{relpath}: Link [[{target}{alias}]] targets a'
                            ' folder, not a page'
                            f' (use [[{index_target}{anchor}{alias}]])',
                            kind='directory_link',
                            path=str(relpath),
                            target=target,
                            canonical=index_target + anchor,
                        )
                    )
                    continue
                if os.path.exists(self._root / page_target):
                    continue
            elif not absolute:
                folder = self._external_folder(joined)
                if folder is None:
                    # a target under no allowlisted folder is a hard issue
                    # whatever is on disk: the verdict reads the link text and
                    # the settings, and the probes below only word its fixes
                    if target in reported:
                        continue
                    reported.add(target)
                    entry = self._outside_entry(joined)
                    # the mirror from the page's folder, the base an Obsidian
                    # habit spells from, words the 'use' fix; the root itself
                    # names no page, so a mirror landing there names none
                    mirror = pathlib.Path(os.path.normpath(path.parent / page_target))
                    if mirror == self._root:
                        canonical = None
                    elif self._inside_root(mirror):
                        canonical = self._root_relative_form(mirror)
                    else:
                        canonical = self._external_spelling(mirror)
                    fixes = []
                    fields = {'path': str(relpath), 'target': target}
                    if entry is not None:
                        fixes.append(
                            f'add {entry!r} to links.external in {WIKI_SETTINGS}'
                            ' to allow it'
                        )
                        fields['folder'] = entry
                    if canonical is not None:
                        fixes.append(f'use [[{canonical}{anchor}{alias}]]')
                        fields['canonical'] = canonical + anchor
                    options = ', or '.join(fixes)
                    fix = f' ({options})' if fixes else ''
                    result.append(
                        Issue(
                            f'{relpath}: Link [[{target}{alias}]] points outside'
                            f' every links.external folder{fix}',
                            kind='outside_link',
                            **fields,
                        )
                    )
                    continue
                elif os.path.isdir(folder):
                    # a page by stem is live wherever it lies
                    if os.path.exists(page_form):
                        continue
                    # inside another wiki its own rules apply, exclusions
                    # included: a folder that wiki indexes is the directory link
                    index_target = self._external_index_target(joined)
                    if index_target is not None:
                        if target in reported:
                            continue
                        reported.add(target)
                        result.append(
                            Issue(
                                f'{relpath}: Link [[{target}{alias}]] targets a'
                                ' folder, not a page'
                                f' (use [[{index_target}{anchor}{alias}]])',
                                kind='directory_link',
                                path=str(relpath),
                                target=target,
                                canonical=index_target + anchor,
                            )
                        )
                        continue
                    # the literal file or folder is there
                    if os.path.exists(joined):
                        continue
                    # a miss that names anything in the wiki from the page's folder
                    # is the in-wiki target the author meant, spelled as Obsidian
                    # reads it: the relative-link issue naming the prefix-free form
                    canonical = self._canonical_link_target(path, page_target)
                    if canonical is not None:
                        if target in reported:
                            continue
                        reported.add(target)
                        result.append(
                            Issue(
                                f'{relpath}: Link [[{target}{alias}]]'
                                f' {_RELATIVE_LINK_TEXT}'
                                f' (use [[{canonical}{anchor}{alias}]])',
                                kind='relative_link',
                                path=str(relpath),
                                target=target,
                                canonical=canonical + anchor,
                            )
                        )
                        continue
                else:
                    # an entry naming no folder on this machine leaves nothing
                    # to check: the run-level note names it once
                    continue
            if target in reported:
                continue
            reported.add(target)
            # name the fix when a reading resolves; the page-folder mirror is the
            # prefixed arm's second rung, wording the fix an Obsidian habit missed
            if absolute:
                canonical = self._external_spelling(joined)
            elif prefixed:
                canonical = self._external_spelling(joined)
                if canonical is None:
                    mirror = pathlib.Path(os.path.normpath(path.parent / page_target))
                    canonical = self._external_spelling(mirror)
            else:
                canonical = self._canonical_link_target(path, page_target)
            if (canonical is not None) and (canonical != page_target):
                self._report_stale_link(
                    result,
                    path=str(relpath),
                    target=target + alias,
                    canonical=canonical + anchor + alias,
                )
            else:
                self._report_stale_link(
                    result,
                    path=str(relpath),
                    target=target + alias,
                )
        return result

    def _report_stale_link(self: Wiki, issues: list[Issue], **fields: Any) -> None:
        """Report a stale link: a soft note, or under ``lint.strict`` an issue.

        The issue carries the note's line and payload, typed ``link_stale``
        as the note is in ``lint --json``, so a consumer reads one kind
        whichever severity the wiki chose.
        """
        if self._lint_strict:
            event = LinkStaleEvent(**fields)
            issues.append(Issue(event.description, kind='link_stale', **fields))
        else:
            self.on_link_stale(**fields)


# ------ issues


class Issue(str):
    """A lint issue: the prose line carrying its typed fields.

    A ``str`` subclass, so the report reads -- and matches -- as its
    prose line everywhere, while a machine consumer (``lint --json``)
    branches on ``kind`` and the per-kind payload ``fields`` (``path``
    always among them) instead of parsing the prose.
    """

    #: machine-readable issue class, in snake case
    kind: str
    #: per-kind payload fields; ``path`` is always present
    fields: dict[str, Any]

    def __new__(cls: type[Issue], text: str, *, kind: str, **fields: Any) -> Issue:
        """Bind ``kind`` and the payload ``fields`` onto the prose line."""
        result = super().__new__(cls, text)
        result.kind = kind
        result.fields = fields
        return result


# ------ events


class IndexCreateEvent(Event):
    """Emitted when update creates a missing index."""

    path: str

    @property
    def description(self: IndexCreateEvent) -> str:
        """Return the created-index notice line."""
        return f'New index: {self.path} (fill in its desc)'


class PageAdoptEvent(Event):
    """Emitted when update adopts a bare page by adding frontmatter."""

    path: str
    title: Optional[str] = None

    @property
    def description(self: PageAdoptEvent) -> str:
        """Return the adopted-page notice line."""
        result = f'Adopted bare page: {self.path} (frontmatter added'
        if self.title:
            result += '; title: seeded from its H1'
        return result + ')'


class RestampEvent(Event):
    """Emitted when update restamps a file edited since its stamp."""

    path: str

    @property
    def description(self: RestampEvent) -> str:
        """Return the restamped-edit notice line."""
        return f'Restamped {self.path}: edited since its updated: stamp'


class LinkAddEvent(Event):
    """Emitted when update adds a new index link."""

    path: str
    target: str
    label: str

    @property
    def description(self: LinkAddEvent) -> str:
        """Return the new-link notice line."""
        return f'New link: [[{self.target}|{self.label}]] in {self.path}'


class LinkPruneEvent(Event):
    """Emitted when update prunes a broken index link."""

    path: str
    target: str
    label: str

    @property
    def description(self: LinkPruneEvent) -> str:
        """Return the pruned-link notice line."""
        return f'Pruned link: [[{self.target}|{self.label}]] from {self.path}'


class DescOverwriteEvent(Event):
    """Emitted when update overwrites a diverged index-side link desc."""

    path: str
    target: str
    label: str
    page: Optional[str] = None

    @property
    def description(self: DescOverwriteEvent) -> str:
        """Return the overwritten-desc notice line."""
        # an event built without its page names the target plus the
        # .md it strips
        page = self.page or f'{self.target}.md'
        return (
            f'Overwrote desc: [[{self.target}|{self.label}]] in {self.path}'
            f' (the page frontmatter desc wins; edit it in {page})'
        )


class NameSkipEvent(Event):
    """Emitted when update skips an entry whose name breaks the policy."""

    path: str
    reason: str

    @property
    def description(self: NameSkipEvent) -> str:
        """Return the invalid-name skip notice line."""
        return f'Skipping {self.path}: invalid name ({self.reason})'


class SymlinkSkipEvent(Event):
    """Emitted when an index link targets a symlinked file the walk skips."""

    path: str
    target: str
    label: str

    @property
    def description(self: SymlinkSkipEvent) -> str:
        """Return the symlinked-target skip notice line."""
        return (
            f'Link targets a symlink: [[{self.target}|{self.label}]] in'
            f' {self.path} (symlinked files are not indexed)'
        )


class ExcludeSkipEvent(Event):
    """Emitted when an index link targets an excluded path the walk skips."""

    path: str
    target: str
    label: str
    pattern: str

    @property
    def description(self: ExcludeSkipEvent) -> str:
        """Return the excluded-target skip notice line."""
        return (
            f'Link targets an excluded path: [[{self.target}|{self.label}]] in'
            f' {self.path} (excluded by exclude.patterns {self.pattern!r};'
            ' excluded paths are not indexed)'
        )


class GitignoreSkipEvent(Event):
    """Emitted when an index link targets a gitignored path the walk skips."""

    path: str
    target: str
    label: str

    @property
    def description(self: GitignoreSkipEvent) -> str:
        """Return the gitignored-target skip notice line."""
        return (
            f'Link targets a gitignored path: [[{self.target}|{self.label}]] in'
            f' {self.path} (gitignored paths are not indexed)'
        )


class GitFenceUnavailableEvent(Event):
    """Emitted when the gitignore fence probe fails inside a repository."""

    @property
    def description(self: GitFenceUnavailableEvent) -> str:
        """Return the unavailable-fence notice line."""
        return (
            'Gitignore fence unavailable: `git check-ignore` failed inside the'
            ' enclosing repository (is git installed?); indexing proceeds'
            ' unfenced, so paths the repository ignores are adopted'
        )


class PathUntrackableEvent(Event):
    """Emitted when the caller's git refuses to track an indexed path."""

    path: str
    source: str
    line: int
    pattern: str

    @property
    def description(self: PathUntrackableEvent) -> str:
        """Return the untrackable-path notice line."""
        return (
            f"{self.path}: indexed, but this machine's git ignores it"
            f' ({self.source}:{self.line} {self.pattern!r}); its generated row'
            ' ships where the file cannot, so every other clone reds on a'
            ' broken link'
        )


class MergeDriverUnconfiguredEvent(Event):
    """Emitted when ``merge=wiki`` is mapped but no driver is configured."""

    @property
    def description(self: MergeDriverUnconfiguredEvent) -> str:
        """Return the unconfigured-merge-driver notice line."""
        return (
            '.gitattributes maps merge=wiki but merge.wiki.driver is not'
            ' configured; run `wiki config` to register the driver (index'
            ' and page merges fall back to a plain text merge until then)'
        )


class PageMergeUnmappedEvent(Event):
    """Emitted when ``merge=wiki`` is mapped for index files but not for pages."""

    @property
    def description(self: PageMergeUnmappedEvent) -> str:
        """Return the unmapped-page-merge notice line."""
        return (
            '.gitattributes maps _index.md files to merge=wiki but not the'
            " wiki's pages; run `wiki config` to map them (pages merge as"
            ' plain text, and conflict on their updated: lines, until then)'
        )


class WriteSkipEvent(Event):
    """Emitted when apply skips a file edited concurrently with the plan."""

    path: str

    @property
    def description(self: WriteSkipEvent) -> str:
        """Return the concurrent-edit skip notice line."""
        return f'Skipping {self.path}: changed during update; re-run `wiki update`'


class ReadSkipEvent(Event):
    """Emitted when search or match skips a page it cannot read."""

    path: str

    @property
    def description(self: ReadSkipEvent) -> str:
        """Return the unreadable-page skip notice line."""
        return f'Skipping {self.path}: unreadable, or not valid UTF-8'


class FrontmatterMalformedEvent(Event):
    """Emitted when a page's frontmatter never closes or is not a mapping."""

    path: str
    reason: str = 'no closing ---'

    @property
    def description(self: FrontmatterMalformedEvent) -> str:
        """Return the malformed-frontmatter notice line."""
        return f'Malformed frontmatter ({self.reason}) in {self.path}'


class IndexTruncatedEvent(Event):
    """Emitted when an emptied or truncated index is kept as-is."""

    path: str

    @property
    def description(self: IndexTruncatedEvent) -> str:
        """Return the truncated-index notice line."""
        return (
            f'Empty or truncated index (no frontmatter) in {self.path};'
            ' restore it from git or delete it to rebuild'
        )


class IndexMarkerlessEvent(Event):
    """Emitted when map reads an index missing its ``***`` delimiter."""

    path: str

    @property
    def description(self: IndexMarkerlessEvent) -> str:
        """Return the markerless-index notice line."""
        return f'{self.path} is missing its *** delimiter; run `wiki update`'


class SettingsRestoreEvent(Event):
    """Emitted when a missing ``.wiki/settings.json`` is restored."""

    path: str

    @property
    def description(self: SettingsRestoreEvent) -> str:
        """Return the restored-settings notice line."""
        return f'Restored missing {self.path} ({{}} -- all defaults)'


class SettingsWarningEvent(Event):
    """Emitted when a command warns of a setting the file holds to no effect."""

    path: str
    key: str
    reason: str

    @property
    def description(self: SettingsWarningEvent) -> str:
        """Return the settings-warning notice line."""
        return f'{self.path}: {self.reason}'


class CacheRestoreEvent(Event):
    """Emitted when a deleted ``.wiki/cache/`` is recreated."""

    path: str

    @property
    def description(self: CacheRestoreEvent) -> str:
        """Return the recreated-cache notice line."""
        return f'Recreated {self.path}/ (derived counts cache)'


class DescMissingEvent(Event):
    """Emitted when lint notes a placeholder desc."""

    path: str

    @property
    def description(self: DescMissingEvent) -> str:
        """Return the missing-desc note line."""
        return f'{self.path}: Needs desc'


class DescLongEvent(Event):
    """Emitted when lint notes an oversized desc."""

    path: str
    length: int

    @property
    def description(self: DescLongEvent) -> str:
        """Return the long-desc note line."""
        return (
            f'{self.path}: Desc is {self.length} chars;'
            f' keep descs under {_DESC_NOTE_CHARS}'
        )


class ContentEmptyEvent(Event):
    """Emitted when lint notes an empty user-content section."""

    path: str

    @property
    def description(self: ContentEmptyEvent) -> str:
        """Return the empty-content note line."""
        return f'{self.path}: Empty content'


class CrlfNoticeEvent(Event):
    """Emitted when lint notes CRLF line endings pending normalization."""

    path: str

    @property
    def description(self: CrlfNoticeEvent) -> str:
        """Return the CRLF note line."""
        return f'{self.path}: CRLF line endings; update will normalize'


class ContentControlCharacterEvent(Event):
    """Emitted when lint notes control characters in authored content."""

    path: str
    line: int
    character: str
    count: int

    @property
    def description(self: ContentControlCharacterEvent) -> str:
        """Return the control-character note line."""
        result = (
            f'{self.path}: Control character in content (line {self.line}):'
            f' {self.character}'
        )
        if self.count > 1:
            result += f', the first of {self.count}'
        return result


class LinkStaleEvent(Event):
    """Emitted when lint notes a stale wikilink in user content."""

    path: str
    target: str
    canonical: Optional[str] = None

    @property
    def description(self: LinkStaleEvent) -> str:
        """Return the stale-link note line."""
        result = f'{self.path}: Stale link [[{self.target}]]'
        if self.canonical:
            result += f' (use [[{self.canonical}]])'
        return result


class LinkFolderMissingEvent(Event):
    """Emitted when lint finds a ``links.external`` entry naming no folder."""

    folder: str

    @property
    def description(self: LinkFolderMissingEvent) -> str:
        """Return the missing-link-folder note line."""
        return (
            f'links.external entry {self.folder!r} names no folder on this'
            ' machine; links into it are not checked'
        )


# plan-phase dispatch: event class -> per-kind hook name (kept in lockstep
# with the events above; the CLI's _UPDATE_CATEGORIES,
# _UPDATE_NOTE_CATEGORIES and _LINT_NOTE_CATEGORIES key on the same classes)
_NOTICE_HOOKS = {
    IndexCreateEvent: 'on_index_create',
    PageAdoptEvent: 'on_page_adopt',
    RestampEvent: 'on_restamp',
    LinkAddEvent: 'on_link_add',
    LinkPruneEvent: 'on_link_prune',
    DescOverwriteEvent: 'on_desc_overwrite',
    NameSkipEvent: 'on_name_skip',
    SymlinkSkipEvent: 'on_symlink_skip',
    ExcludeSkipEvent: 'on_exclude_skip',
    GitignoreSkipEvent: 'on_gitignore_skip',
    GitFenceUnavailableEvent: 'on_git_fence_unavailable',
    PathUntrackableEvent: 'on_path_untrackable',
    MergeDriverUnconfiguredEvent: 'on_merge_driver_unconfigured',
    PageMergeUnmappedEvent: 'on_page_merge_unmapped',
    WriteSkipEvent: 'on_write_skip',
    ReadSkipEvent: 'on_read_skip',
    FrontmatterMalformedEvent: 'on_frontmatter_malformed',
    IndexTruncatedEvent: 'on_index_truncated',
    IndexMarkerlessEvent: 'on_index_markerless',
    SettingsRestoreEvent: 'on_settings_restore',
    SettingsWarningEvent: 'on_settings_warning',
    CacheRestoreEvent: 'on_cache_restore',
    DescMissingEvent: 'on_desc_missing',
    DescLongEvent: 'on_desc_long',
    ContentEmptyEvent: 'on_content_empty',
    CrlfNoticeEvent: 'on_crlf_notice',
    ContentControlCharacterEvent: 'on_content_control_character',
    LinkStaleEvent: 'on_link_stale',
    LinkFolderMissingEvent: 'on_link_folder_missing',
}


# ------ helper functions


def _as_written(frontmatter: str, now: str) -> str:
    """Return the block as a write leaves it -- re-stamped -- when a strict reader accepts that, else as written.

    The ``updated:`` re-stamp can turn a block the parser rejects into one
    it accepts (a quote it closes, a bracket it drops), so a value read
    before the re-stamp lags the write by a run; a block the re-stamp would
    leave rejected reads as written, since the write leaves it so too.
    """
    stamped = format.restamp_updated(frontmatter, now)
    return frontmatter if format.frontmatter_issues(stamped) else stamped


def _stamp_instant(stamp: str, policy: dict) -> Optional[dt.datetime]:
    """Return the instant ``stamp`` names under the timestamp ``policy``, if it parses.

    A zoneless stamp reads in the policy's zone.
    """
    try:
        moment = dt.datetime.strptime(stamp, policy['format'])
    except ValueError:
        return None
    if moment.tzinfo is None:
        moment = moment.replace(tzinfo=policy['zone'])
    return moment


def _updated_stamp(text: Optional[str]) -> Optional[str]:
    """Return the ``updated:`` value of ``text``'s closed frontmatter block, if any."""
    if text is None:
        return None
    block, _ = format.extract_frontmatter(text.split('\n'))
    if not block:
        return None
    return format.read_frontmatter_field(block, 'updated')


def _caseless(name: str) -> str:
    """Return ``name``'s canonical caseless form, ``NFD(casefold(NFD(name)))``.

    Two names with equal forms differ only in case and in how their
    accents are composed.
    """
    decomposed = unicodedata.normalize('NFD', name)
    return unicodedata.normalize('NFD', decomposed.casefold())


def _conflict_marker_lines(text: str) -> list[int]:
    """Return 1-based line numbers of git merge conflict markers.

    Scans the RAW text, deliberately bypassing the code masking every
    other rule uses: a real merge conflict can land entirely inside a
    fenced block, where a masked scan goes blind, and git's marker shape
    -- a line starting with seven or more ``<``/``>`` (the
    ``conflict-marker-size`` attribute lengthens them) then a space or end
    of line -- is never legitimate rendered content. The rare page that
    must show marker lines (e.g. a git tutorial) wraps them in a
    ``no-lint`` region instead.
    """
    result = []
    # a marker line opens with a run of seven:
    # a text without one has no line to scan
    if ('<<<<<<<' not in text) and ('>>>>>>>' not in text):
        return result
    for lineno, line in enumerate(text.split('\n'), 1):
        if _CONFLICT_MARKER.match(line):
            result.append(lineno)
    return result


def _merge_hint_lines(text: str) -> list[int]:
    """Return 1-based line numbers of the merge driver's repair hints.

    Scans the RAW text beside the marker scan: the driver plants its
    hint above the first conflict marker, which -- the merged
    ``updated:`` stamps being the first thing to differ -- normally
    lands inside the frontmatter, where the hint parses as an authored
    key. No other rule can see it there: the generated diff preserves
    authored keys, so a resolution that drops the markers but forgets
    the hint keeps it forever.
    """
    result = []
    # a hint line carries the tail: a text without it has no line to scan
    if _MERGE_HINT_TAIL not in text:
        return result
    for lineno, line in enumerate(text.split('\n'), 1):
        if _MERGE_HINT_TAIL in line:
            result.append(lineno)
    return result


def _is_offline() -> bool:
    """Return ``True`` if ``OFFLINE_MODE`` is set to ``true``.

    Raises:
        ValueError: If ``OFFLINE_MODE`` is set to anything other than
            ``true`` or ``false`` (case-insensitive).

    """
    value = os.environ.get(OFFLINE_MODE, '').strip().lower()
    if value == 'true':
        return True
    if value not in ('false', ''):
        raise ValueError(f'{OFFLINE_MODE} must be "true" or "false", got {value!r}.')
    return False


def _pinned_now() -> Optional[dt.datetime]:
    """Return the instant ``WIKI_FREEZE_TIME`` fixes the clock at, if set.

    Raises:
        ValueError: If ``WIKI_FREEZE_TIME`` is set to anything other than an
            RFC 3339 date-time (capital ``T`` and ``Z``, no leap second, at
            most six fraction digits) that names an instant in the allowed
            UTC years (``_PINNED_YEARS``).

    """
    value = os.environ.get(WIKI_FREEZE_TIME, '').strip()
    if not value:
        return None
    first, last = _PINNED_YEARS
    message = (
        f'{WIKI_FREEZE_TIME} must be an RFC 3339 instant in the UTC years'
        f' {first} to {last}, like 2026-01-02T03:04:05Z, got {value!r}.'
    )
    # NOTE: fromisoformat reads more forms than this one, and which ones turns
    #   on the Python version (24:00:00, a 60-minute offset, a seventh fraction
    #   digit dropped): the pattern fixes the form and leaves it the calendar
    if _PINNED_INSTANT.fullmatch(value) is None:
        raise ValueError(message)
    try:
        pinned = dt.datetime.fromisoformat(value).astimezone(dt.UTC)
    except (ValueError, OverflowError):
        raise ValueError(message) from None
    if not (first <= pinned.year <= last):
        raise ValueError(message)
    return pinned


def _now(zone: dt.tzinfo) -> dt.datetime:
    """Return the current instant in ``zone``.

    The instant is the one ``WIKI_FREEZE_TIME`` fixes, else the clock's.
    """
    pinned = _pinned_now()
    if pinned is None:
        return dt.datetime.now(zone)
    return pinned.astimezone(zone)


def _timestamp_zone(key: str) -> zoneinfo.ZoneInfo:
    """Return the zone ``timestamp.timezone`` names, if its zone file can write stamps.

    The file is the one ``zoneinfo.ZoneInfo(key)`` reads, judged by
    :func:`_tzif.refusal` before ``zoneinfo`` reads it.

    Raises:
        ValueError: If ``zoneinfo`` finds no zone file for ``key``, or the
            file does not read or cannot write stamps.

    """
    unknown = f'Unknown timestamp.timezone {key!r} in {WIKI_SETTINGS}.'
    # zoneinfo can accept ../_/ as a prefix, which leaves the zone folder
    if '..' in key.split('/'):
        raise ValueError(unknown)
    # NOTE: zoneinfo finds a key's file on its search path and then in the
    #   tzdata package, through these two functions alone, and exposes no
    #   public way to find it, so the file judged is the one ZoneInfo reads
    try:
        path = zoneinfo._tzpath.find_tzfile(key)
        if path is None:
            with zoneinfo._common.load_tzdata(key) as stream:
                data = stream.read()
        else:
            data = pathlib.Path(path).read_bytes()
    except (zoneinfo.ZoneInfoNotFoundError, ValueError) as e:
        raise ValueError(unknown) from e
    except OSError as e:
        # a folder, or a name too long for a file, holds no zone, though
        # zoneinfo's lookup in the tzdata package raises an OSError for it
        if isinstance(e, IsADirectoryError) or (e.errno == errno.ENAMETOOLONG):
            raise ValueError(unknown) from e
        reason = f'it cannot be read: {e.strerror}'
    else:
        reason = _tzif.refusal(data)
    if reason is not None:
        raise ValueError(
            f'timestamp.timezone {key!r} names a zone file that cannot be used'
            f' ({reason}) in {WIKI_SETTINGS}.'
        )
    try:
        return zoneinfo.ZoneInfo(key)
    except (zoneinfo.ZoneInfoNotFoundError, ValueError) as e:
        raise ValueError(unknown) from e


def _enclosing_folders(names: Iterable[str]) -> list[str]:
    """Return each root-relative folder of ``names`` with every folder above it.

    Each name is a root-relative POSIX folder (``''`` for the root, which
    is left out); the folders come back sorted, each one once.
    """
    folders: set[str] = set()
    for name in names:
        while name and (name not in folders):
            folders.add(name)
            name = name.rpartition('/')[0]
    return sorted(folders)


def _encloses_wiki_error(nested: pathlib.Path) -> ValueError:
    """Build the path-encloses-a-wiki error, naming the nested root.

    A caller tells this refusal from other failures by its opening phrase,
    ``Path encloses the wiki at``, so a change to it is a breaking change.
    """
    return ValueError(
        f'Path encloses the wiki at: {diagnostic(nested)};'
        ' run the command from that declared root.'
    )


def _malformed_json_error(name: str, e: Exception) -> ValueError:
    """Build the malformed-JSON error, naming the user-editable file."""
    # undecodable bytes read as the package's phrase, not the codec's sentence
    if isinstance(e, UnicodeDecodeError):
        reason = wiki.exceptions._invalid_utf8(e)
    else:
        reason = e
    return ValueError(f'Malformed JSON in {diagnostic(name)}: {reason}')


def _unreadable_settings_error(reason: str) -> ValueError:
    """Build the unreadable-settings error, naming the file and the cause."""
    return ValueError(f'Cannot read {WIKI_SETTINGS} ({reason}).')


def _unreadable_index_error(index: str, reason: str) -> _IndexLinkError:
    """Build the unreadable-index error, naming the index and the cause."""
    return _IndexLinkError(f'Cannot read {diagnostic(index)} ({reason}).')


def _index_link_reason(path: pathlib.Path, error: OSError) -> Optional[str]:
    """Return the refusal reason if an index whose ``os.stat`` failed is a link.

    A broken link is a symlink that reaches no file: its target is missing,
    it loops, or its path runs through a file. A symlink the run may not
    follow is no broken link.
    """
    if not os.path.islink(path):
        return None
    if error.errno in (errno.ENOENT, errno.ENOTDIR, errno.ELOOP):
        return 'a broken link'
    return 'a symlink'


def _link_folder_error(folder: str, reason: str) -> ValueError:
    """Build the invalid ``links.external`` folder error, naming the folder."""
    return ValueError(
        f'Invalid links.external folder {folder!r}: {reason} in {WIKI_SETTINGS}.'
    )


def _vault_install_error(shown: str, reason: str) -> ValueError:
    """Build the Obsidian install error, naming the path and the cause."""
    return ValueError(
        f'Cannot install the Obsidian config: {diagnostic(shown)} {reason}.'
    )


def _wiki_write_error(shown: str, reason: str) -> ValueError:
    """Build the refusal of a path a command writes in the wiki through, naming it and the cause."""
    return ValueError(f'Cannot write to the wiki: {shown} {reason}.')


def _as_json(value: Any) -> str:
    """Return a wrong settings value as the JSON a settings error prints.

    The value reads in the settings file's own notation (``null``,
    ``true``), and a long one is cut so the error stays one legible line.
    """
    text = json.dumps(value)
    if len(text) > _VALUE_CHARS:
        return text[:_VALUE_CHARS] + '...'
    return text


def _refuse_plugin_link(
    root: pathlib.Path,
    path: pathlib.Path,
    listed: _IndexLinks,
) -> None:
    """Check a staged plugin link before deciding whether to copy the folder.

    A dangling link can become a folder when the install creates the
    vault or copies an earlier plugin. Its destination would then get
    a copy the check never saw.
    """
    if path.is_relative_to(root) and os.path.islink(path):
        _refuse_link(root, path, listed)
        if not path.exists():
            shown = str(path.relative_to(root))
            raise _vault_install_error(shown, 'is a broken link')


def _refuse_wrong_kind(
    root: pathlib.Path,
    path: pathlib.Path,
    *,
    folder: bool,
    listed: _IndexLinks,
) -> None:
    """Refuse ``path``, which the install of the staged config makes, if the wrong kind.

    A folder the install makes must be absent or a folder, and no symlink
    git tracks or cannot tell of (:func:`_refuse_link`); a file it writes
    replaces a symlink, so it must only be no folder of its own.
    """
    if folder:
        wrong = os.path.lexists(path) and not path.is_dir()
    else:
        wrong = path.is_dir() and not path.is_symlink()
    if wrong:
        kind = 'not a folder' if folder else 'a folder'
        shown = str(path.relative_to(root))
        raise _vault_install_error(shown, f'is {kind}')
    if folder:
        _refuse_link(root, path, listed)


def _refuse_link(
    root: pathlib.Path,
    path: pathlib.Path,
    listed: Optional[_IndexLinks],
) -> None:
    """Refuse ``path``, where the install of the staged config writes or reads, if a tracked link.

    A clone's committed link would have the install write or read where it
    leads, which may be outside the wiki or a file git does not track,
    such as one in ``.git``, so a symlink git tracks is refused, and so is
    one below a ``.git`` where git cannot tell (:func:`_link_tracking`). A
    link git does not track is the user's own, such as a folder shared
    between vaults, and the install follows it. ``listed`` keeps each
    repository's links for the run; it is ``None`` for the install, which
    follows every link, as its check has refused the ones git tracks.
    """
    # the stock template the package ships is trusted, and an installer may
    # link its files in from a cache below a repository
    if (listed is None) or not path.is_relative_to(root):
        return
    for link, found in _path_links(path):
        tracked = _link_tracking(link, found, listed)
        if tracked is False:
            continue
        shown = str(link.relative_to(root)) if link.is_relative_to(root) else str(link)
        if isinstance(tracked, str):
            raise _vault_install_error(
                shown,
                f'is a symlink, and git could not tell whether it is tracked ({tracked})',
            )
        raise _vault_install_error(
            shown,
            'is a symlink git tracks. Share a folder or file through a symlink'
            ' git does not track',
        )


def _refuse_wiki_link(
    path: pathlib.Path,
    listed: _IndexLinks,
    *,
    root: Optional[pathlib.Path] = None,
) -> None:
    """Refuse a tracked link on ``path``, through which a command writes in the wiki.

    A symlink git tracks is refused, and so is one below a ``.git`` where
    git cannot tell (:func:`_link_tracking`). A path inside the wiki is
    shown relative to ``root``; on the way to the wiki, the refusal names
    the link and where it leads in full.
    """
    for link, found in _path_links(path):
        tracked = _link_tracking(link, found, listed)
        if tracked is False:
            continue
        shown = repr(str(link))
        if (root is not None) and link.is_relative_to(root):
            shown = diagnostic(link.relative_to(root))
        if isinstance(tracked, str):
            raise _wiki_write_error(
                shown,
                f'is a symlink, and git could not tell whether it is tracked ({tracked})',
            )
        remedy = _SHARE_REMEDY
        if root is None:
            remedy = _REAL_PATH_REMEDY.format(target=os.path.realpath(link))
        raise _wiki_write_error(shown, f'is a symlink git tracks. {remedy}')


def _path_links(path: pathlib.Path) -> Iterator[tuple[pathlib.Path, os.stat_result]]:
    """Yield every link on the way to ``path``, including those in a link's target.

    The run can create a missing tail. A folder before ``..`` must
    already exist, and each link must be resolved before the next part
    so ``..`` climbs from the folder the link actually reached.
    """
    pending = list(reversed(path.parts))
    folder = pathlib.Path('/')
    while pending:
        part = pending.pop()
        if part == '..':
            (folder / '..').stat()
            folder = folder.parent
            continue
        path = folder / part
        try:
            found = path.lstat()
        except FileNotFoundError:
            if '..' in pending:
                raise
            return
        if not stat.S_ISLNK(found.st_mode):
            folder = path
            continue
        yield path, found
        # let the filesystem refuse loops even on a link to a new path
        try:
            path.stat()
        except FileNotFoundError:
            pass
        pending.extend(reversed(path.readlink().parts))


def _link_tracking(
    path: pathlib.Path,
    found: os.stat_result,
    listed: _IndexLinks,
) -> Union[bool, str]:
    """Return whether git tracks ``path``, the symlink ``found`` describes, or why git cannot tell.

    git runs only in a folder that holds a ``.git``, each such folder from
    the link's folder up, the innermost first (:func:`_git_folders`): the
    wiki's own repository, a submodule, a repository cloned inside the
    wiki, and the repository around a submodule. A clone can commit no
    ``.git``, so git there finds that one first and never a bare
    repository a clone commits, whatever git's version. Every symlink an
    index holds below the folder is compared with the link by device and
    inode (:func:`_index_links`), so a link committed under a name that a
    volume that folds case finds at ``path``, such as ``.OBSIDIAN`` or
    ``Wiki/.obsidian`` for ``wiki/.obsidian``, is the same link.
    ``listed`` keeps each folder's links for the run. Where git is missing
    or fails in such a folder, as in a repository it refuses for its owner
    or below a ``.git`` that holds no repository, git cannot tell, and the
    answer is the line git failed with.
    """
    # git finds a repository from the folder's real path, so the walk
    # starts there too
    for folder in _git_folders(pathlib.Path(os.path.realpath(path.parent))):
        if folder not in listed:
            listed[folder] = _index_links(folder)
        links = listed[folder]
        if isinstance(links, str):
            return links
        if (found.st_dev, found.st_ino) in links:
            return True
    return False


def _git_folders(path: pathlib.Path) -> Iterator[pathlib.Path]:
    """Yield each folder from ``path`` up that holds a ``.git``, the innermost first.

    The walk stops at the nearest ``GIT_CEILING_DIRECTORIES`` entry above
    ``path``, as git's own search does, but not where the file system
    changes: git run in a folder that holds a ``.git`` finds that one
    first, so it never crosses a mount point to find it.
    """
    # git checks the folder itself whatever the ceiling
    if (path / '.git').exists():
        yield path
    ceilings = _ceilings()
    for ancestor in path.parents:
        if ancestor in ceilings:
            return
        if (ancestor / '.git').exists():
            yield ancestor


def _index_links(folder: pathlib.Path) -> Union[frozenset[tuple[int, int]], str]:
    """Return each symlink an index holds below ``folder``, by device and inode, or why git cannot tell.

    Two submodules can share a git directory on a volume that folds case.
    Its index can then describe the other checkout and miss a committed
    link in ``folder``. Trust the index only where git names ``folder`` as
    its working tree. A ``.git`` file can also name a bare repository,
    which has no working tree and usually no index. An entry
    git lists with a symlink's mode counts where the working tree holds a
    link at its path, which git names from ``folder``. Where git is
    missing or fails, the answer is the line it failed with
    (:func:`_git_failure`).
    """
    cmd = ['rev-parse', '--show-toplevel']
    result = wiki.util.git._git(cmd, cwd=folder, raw=True)
    if (result is None) or (result.returncode != 0):
        cmd = ['rev-parse', '--is-bare-repository']
        if wiki.util.git._git(cmd, cwd=folder, check=False) != 'true':
            return _git_failure(result)
    else:
        # only git's line break goes: the folder's name may end in white space
        top = os.fsdecode(result.stdout.removesuffix(b'\n'))
        try:
            same = folder.samefile(top)
        except OSError:
            same = False
        if not same:
            return 'git names a different working tree'
    # list from folder even for a bare repository, which has no working tree
    cmd = ['--no-optional-locks', f'--work-tree={folder}', 'ls-files', '-z', '--stage']
    result = wiki.util.git._git(cmd, cwd=folder, raw=True)
    if (result is None) or (result.returncode != 0):
        return _git_failure(result)
    links = set()
    # each entry is '<mode> <object> <stage>\t<path>', and a symlink's
    # mode is 120000
    for entry in result.stdout.split(b'\0'):
        fields, _, name = entry.partition(b'\t')
        if not fields.startswith(b'120000 '):
            continue
        try:
            found = os.lstat(folder / os.fsdecode(name))
        except OSError:
            continue
        if stat.S_ISLNK(found.st_mode):
            links.add((found.st_dev, found.st_ino))
    return frozenset(links)


def _git_failure(result: Optional[subprocess.CompletedProcess[bytes]]) -> str:
    """Return the line git failed with, or what stopped it, for a refusal to show."""
    if result is None:
        return 'git was not found'
    lines = os.fsdecode(result.stderr).splitlines()
    first = next((line.strip() for line in lines if line.strip()), None)
    if first is None:
        return f'git ended with exit status: {result.returncode}'
    return diagnostic(first)


def _encloses_repository(path: pathlib.Path) -> bool:
    """Return ``True`` if a git repository encloses ``path``, from the file system alone.

    The search stops where git's own discovery stops, below the nearest
    ``GIT_CEILING_DIRECTORIES`` entry above ``path`` and where the file
    system changes, so a repository a caller's ceiling or a mount point
    hides from the wiki's git calls reads as none here too. Those calls
    never see ``GIT_DISCOVERY_ACROSS_FILESYSTEM`` (:func:`wiki.util.git._git`),
    so the search does not take it either.
    """
    # git checks the folder itself whatever the ceiling
    if (path / '.git').exists():
        return True
    # the file system of the folder, or of the nearest one above it that
    # stands, as the folder may not be made yet
    device = next(filter(None, map(_device, (path, *path.parents))), None)
    ceilings = _ceilings()
    # walk up to the nearest ceiling or the edge of the file system, which
    # git never passes
    for ancestor in path.parents:
        if (ancestor in ceilings) or (_device(ancestor) not in (device, None)):
            return False
        if (ancestor / '.git').exists():
            return True
    return False


def _ceilings() -> set[pathlib.Path]:
    """Return the ceilings of ``GIT_CEILING_DIRECTORIES`` git honors.

    Each absolute entry counts, resolved unless an empty entry comes
    before it.
    """
    ceilings = set()
    resolve = True
    for entry in os.environ.get('GIT_CEILING_DIRECTORIES', '').split(os.pathsep):
        if not entry:
            resolve = False
            continue
        ceiling = pathlib.Path(entry)
        if not ceiling.is_absolute():
            continue
        if resolve:
            ceiling = ceiling.resolve()
        ceilings.add(ceiling)
    return ceilings


def _device(path: pathlib.Path) -> Optional[int]:
    """Return the device of the file system ``path`` is on, or ``None`` where it stands nowhere."""
    try:
        return os.stat(path).st_dev
    except OSError:
        return None


def _refuse_wrong_kinds(
    root: pathlib.Path,
    source: pathlib.Path,
    target: pathlib.Path,
    listed: _IndexLinks,
    folders: dict[pathlib.Path, pathlib.Path],
) -> None:
    """Refuse what stops the copy of ``source`` to ``target`` part way.

    A path the copy writes may be of the wrong kind, or a file of
    ``source`` it reads may be no regular file or not readable, and a
    folder or file of ``source`` may be a symlink git tracks or cannot tell
    of (:func:`_refuse_link`). A dot-named entry, which the copy passes over
    (:func:`_obsidian.copy_folder`), is passed over here too. Each folder
    joins ``folders`` for the check that the install leaves its sources alone.
    """
    _refuse_link(root, source, listed)
    _refuse_wrong_kind(root, target, folder=True, listed=listed)
    folders[source] = target
    for entry in sorted(source.iterdir()):
        if entry.name.startswith('.'):
            continue
        if entry.is_dir():
            _refuse_wrong_kinds(root, entry, target / entry.name, listed, folders)
        else:
            _refuse_unreadable(root, entry, listed)
            _refuse_wrong_kind(root, target / entry.name, folder=False, listed=listed)


def _refuse_unreadable(
    root: pathlib.Path,
    path: pathlib.Path,
    listed: _IndexLinks,
) -> None:
    """Refuse ``path``, a staged file the install copies, if no readable regular file.

    A symlink git tracks or cannot tell of is refused first
    (:func:`_refuse_link`). The open does not wait (``O_NONBLOCK``), as an
    open of a FIFO waits for a writer.
    """
    _refuse_link(root, path, listed)
    try:
        regular = stat.S_ISREG(os.stat(path).st_mode)
        if regular:
            os.close(os.open(path, os.O_RDONLY | os.O_NONBLOCK))
    except OSError as e:
        shown = str(path.relative_to(root))
        raise _vault_install_error(shown, f'cannot be read ({e.strerror})') from e
    if not regular:
        shown = str(path.relative_to(root))
        raise _vault_install_error(shown, 'is not a regular file')


def _read_vault_json(
    target: pathlib.Path,
    texts: dict[pathlib.Path, str],
    *,
    staged: set[pathlib.Path],
) -> Any:
    """Return a user-editable ``.obsidian/`` file's JSON, naming it on bad JSON.

    The text an earlier step of the install planned for ``target`` in
    ``texts`` is read in place of the file's; for a target in ``staged``,
    that text is the staged file's as it stands, and the staged file is
    named. A file that is not regular, such as a FIFO, is refused before
    the read, which would wait for a writer. The check has already
    refused a symlink git tracks or cannot tell of (:func:`_refuse_link`).
    """
    if target in staged:
        name = f'{WIKI_DIR}/obsidian/{target.name}'
    else:
        name = f'.obsidian/{target.name}'
    try:
        if target in texts:
            text = texts[target]
        else:
            text = wiki.util.fs.read_regular(target, encoding='utf-8')
    except _NotRegularFileError:
        raise wiki.util.fs._not_regular_error(name) from None
    # undecodable bytes are corruption too, and escape json's own error
    except UnicodeDecodeError as e:
        raise _malformed_json_error(name, e) from e
    # a file nested past the bound or holding a lone surrogate is malformed
    # too (wiki.util.json.bounded_loads), whatever the interpreter's stack
    try:
        return wiki.util.json.bounded_loads(text)
    except json.JSONDecodeError as e:
        raise _malformed_json_error(name, e) from e
