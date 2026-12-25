Configuration
=============

``wiki`` reads configuration from the following places:

- the per-wiki settings file, ``.wiki/settings.json``, at the wiki root —
  naming policy, timestamp rendering, map presentation, title requirements,
  indexing exclusions, and external link folders for that wiki;
- the user's config home, ``~/.wiki`` — never a wiki, and 2.0 keeps nothing
  there (see `The config home: ~/.wiki`_);
- the environment variables ``OFFLINE_MODE`` and ``TZDIR``, plus the test
  switch ``WIKI_FREEZE_TIME``.

The per-wiki file doubles as the *declared-root marker*: its presence tells
every command where the wiki begins. This page covers each surface, plus how
the root is resolved when you run a command without ``--path``.

Wiki root resolution
--------------------

For commands that use an existing wiki, ``--path <dir>`` names the candidate
root. The command expands ``~`` and resolves relative paths from the current
directory. An existing file is refused. A directory or missing path skips
the search below but goes through the same checks for an enclosing wiki.
Without ``--path``, the root is resolved from the working directory, in
order:

1. The nearest ancestor (the current directory included) containing
   ``.wiki/settings.json``. The walk checks the whole ancestor chain: two
   markers on one chain fail with ``Ambiguous wiki root`` rather than
   silently picking one.
2. Otherwise, the topmost directory of the contiguous ``_index.md`` chain
   above the nearest indexed ancestor — the current directory included, so
   a raw (not yet indexed) folder of an undeclared wiki resolves like
   ``--path .`` does. One exception: a raw current directory that itself
   holds an indexed directory below it is a project directory, not a folder
   of the outer tree, and the climb declines. The result is an *undeclared*
   wiki, tolerated with a stderr notice that the settings file is missing.
3. ``{cwd}/wiki/``, when that directory is declared or at least indexed.
4. Otherwise the command fails: ``Could not locate .wiki/settings.json,
   _index.md, or wiki/_index.md from the current directory.``

The resolved root must be a real wiki — declared by ``.wiki/settings.json``
or at least indexed by ``_index.md``. Nested wikis are unsupported, so
resolution treats the nesting shapes differently:

- a path *inside* an enclosing wiki (a declared marker above it, or a parent
  ``_index.md`` chain) resolves upward to that wiki's root with a stderr
  notice (``<path>: inside the wiki at <root>; using that root``), so the
  habitual root-relative ``--path`` works from inside the wiki — scoped
  work goes through a command's positional ``name`` argument instead.
  ``wiki new`` is the exception: its ``name`` is a write target a rebased
  root would silently relocate, so an interior ``--path`` fails with
  ``Path is inside the wiki at: <root>; pass --path <root> and the
  root-relative name.`` A path that is itself a declared root names its
  own wiki, never the enclosing one;
- an undeclared root that *encloses* a declared root below it is refused
  outright — run the command from that declared root;
- an undeclared root that encloses an indexed wiki reachable only through
  an unindexed folder — an *islanded* wiki, typically a vendored or nested
  checkout — is refused too, since only a guessed root would sweep it up:
  ``Path encloses the wiki at: <island>, islanded from this tree by an
  unindexed folder; run the command with --path <island>, or index the
  folder between them to make it part of this wiki.``

Non-fatal diagnostics print to stderr when resolution tolerates or adjusts
something: a path inside a wiki resolved upward to its root, a missing
settings marker, a declared root missing its ``_index.md``, or an
``_index.md`` chain extending above the declared root (a foreign or damaged
outer index). ``wiki lint`` also carries each of them as a
``resolver_notice`` note in its report, so a ``lint --json`` consumer reads
them typed instead of scraping stderr.

See :doc:`/cli/index` for the per-command ``--path`` and ``name`` surfaces.

The settings file: ``.wiki/settings.json``
------------------------------------------

A JSON object at the wiki root. An absent file means all defaults; malformed
JSON or a non-object top level fails every command that reads policy, with a
message naming the file. The file is held to strict JSON, so that every reader
takes it the same way: ``NaN``, ``Infinity`` and ``-Infinity``, a number too
large to represent (``1e400``), a lone surrogate escape (``"\ud800"``),
nesting 128 levels deep and a key named twice in one object, at any level, are
each malformed, and the message names the cause (``Malformed JSON in
.wiki/settings.json: duplicate key 'exclude'``). The recognized blocks —
``naming``, ``timestamp``, ``map``, ``titles``, ``lint``, ``exclude``, and
``links`` — are all optional, all objects. A key the wiki does not know, at
the top level or inside a block, is ignored with a warning and fails
``wiki lint`` (below), while a wrong-typed known block or key is an error
naming the file and key. The
error shows the wrong value as JSON
(``map.indent must be a string, got null in .wiki/settings.json.``), and cuts
a value longer than 80 characters there with ``...``.

``wiki update`` (``--check`` included), ``wiki new``, ``wiki lint``,
``wiki map``, ``wiki search`` and ``wiki match`` check the whole file before
they do anything else: every block, in the order above, whichever blocks the
command goes on to use. The first block at fault is named and the command
exits 2 before it resolves a scope, walks a folder or writes a file, and
after no note but those about locating the wiki and the ``WIKI_FREEZE_TIME``
line, so ``wiki update --check`` never passes on a file that ``wiki lint`` or
``wiki map`` refuses. Three paths read only the blocks they use and keep
running on a wiki with a broken block elsewhere: ``wiki read``, so a page
stays readable; ``wiki config``, so the repair command stays runnable; and
the merge driver, so a merge still settles stamps. The check reads the
settings file and no other file in or around the wiki. A ``timestamp.timezone``
name is checked against the machine's zone database, so a zone one machine
knows can be refused on another. The one check that follows a path in the
checkout — a ``links.external`` folder that resolves inside the wiki through a
symlink — is left to ``wiki lint`` and ``wiki init``, since a symlink differs
from one checkout to the next.

A setting that is accepted and does nothing draws a warning, one stderr line
each. A key the wiki does not know is named as a dotted path:
``.wiki/settings.json: unknown key 'exclude.pattern' (ignored)``. An
``exclude.patterns`` entry that starts or ends with a space is named too, since
the space is part of the pattern and keeps it off the name it was typed beside:
``.wiki/settings.json: exclude.patterns entry 'drafts ' starts or ends with a
space (the space is part of the pattern)``. So is ``naming.leading_digits``
set to ``false`` while ``naming.validate`` does not list ``identifier``, the one
rule the flag narrows: ``.wiki/settings.json: naming.leading_digits is false
without 'identifier' in naming.validate (it has no effect)``. The unknown key is
still ignored and the pattern is not trimmed, and a warning changes no written
file.

``wiki update`` (``--check`` included) and ``wiki new`` print the warnings
once per run, and ``wiki init`` prints them when it scaffolds a wiki: a re-run
on an initialized wiki prints none. They come before the command's other
notes, after any root-resolution diagnostic, and in the order the keys stand
in the file, and they change no exit code. ``wiki lint`` reports each unknown
key as an issue, on the line of its warning, ahead of the issues of the pages,
so a misspelled key fails lint: ``wiki lint --json`` types it
``unknown_settings_key``, with the fields ``path`` (the settings file) and
``key``. It counts the two other warnings as notes, printed before its other
notes, so ``--count`` shows them in the summary alone, and ``--json`` prints
no line for them and lists them in the document, with the kind
``settings_warning`` and the fields ``path``, ``key`` and ``reason``;
``lint.strict`` leaves them notes. ``wiki read``, ``wiki search``, ``wiki match``, ``wiki map``,
``wiki config`` and the merge driver print none, and a wiki that another
wiki's ``links.external`` admits keeps its warnings for its own runs.

A file that cannot be read fails the same commands with
``Cannot read .wiki/settings.json (<reason>).`` The reason is the system's own
(``Permission denied``, ``Too many levels of symbolic links``), ``not a regular
file`` for a folder or anything else at the path that is not a file, or ``it
starts with a byte-order mark; remove the mark``. An untracked
``.wiki/settings.json`` link whose target is missing at startup counts as
a missing file. When init seeds settings or update restores them, it
replaces the link itself and leaves the target alone.

Seeding and restoration are asymmetric:

- ``wiki init`` seeds the file with the full ``naming`` defaults block (shown
  below) so the knobs are discoverable, or with the object passed via
  ``--settings '<json>'``. The seed is held to the same strict JSON and
  validated before anything is written. ``init`` never overwrites existing
  settings or restores a missing file on an already indexed wiki. When
  ``--settings`` differs from what the file holds, ``init`` says so on stderr
  and exits 0 (see :doc:`/cli/index`).
- ``wiki update``, ``wiki new`` and ``wiki config`` restore a *missing* file
  as ``{}`` (all defaults) when git holds no copy. This applies outside a
  repository or when both the ``HEAD`` commit and the index lack the file.
  A repository that git cannot read, or one on a machine without git, counts
  as holding none. ``wiki update --check`` never restores the file.
- On an existing wiki, ``wiki update`` waits until it has checked the sweep
  for conflicts and hand edits before restoring settings. If ``wiki update``
  or ``wiki new`` reads the file and then finds it missing when it rechecks,
  it stops so you can restore the original settings.
- A missing file that git still holds, in the ``HEAD`` commit or in the
  index, is never replaced. That includes a file ``git status`` does not
  list: one a sparse checkout leaves out, or one marked skip-worktree or
  assume-unchanged. A run without it would sweep the wiki on default
  settings and adopt every page its ``exclude.patterns`` kept out, so
  ``wiki update`` (and ``--check``), ``wiki new``, ``wiki lint`` and
  ``wiki config`` exit 2 and write nothing, as does ``wiki init`` on a wiki
  whose root ``_index.md`` is missing too:

  .. code-block:: text

     error: .wiki/settings.json is missing, but git still holds it. Restore it from git and rerun: the file is recreated with default settings only when git does not hold it.

  From the wiki root, restore the file with
  ``git restore .wiki/settings.json``, or with
  ``git restore --staged --worktree .wiki/settings.json`` after a ``git rm``.
  A file that a sparse checkout leaves out, or that is marked skip-worktree,
  takes ``git restore --ignore-skip-worktree-bits .wiki/settings.json``; a
  sparse checkout can also be widened to include ``.wiki/``.
  To give up its settings for the defaults, commit the file's removal first.
  Until that commit lands, ``HEAD`` still holds the file, so a commit hook
  that runs ``wiki lint`` or ``wiki update --check`` refuses and blocks it:
  such a wiki writes ``{}`` to the file and commits that, or commits the
  removal with the hook skipped.
  ``wiki read``, ``wiki search``, ``wiki match`` and ``wiki map`` still run.

The init-seeded file:

.. code-block:: json

   {
     "naming": {
       "validate": [],
       "allow": "",
       "deny": "",
       "pattern": null,
       "min_length": null,
       "max_length": null,
       "leading_digits": true,
       "reserved": []
     }
   }

Seeding a stricter policy at scaffold time:

.. code-block:: console

   $ wiki init myproject --settings '{"naming": {"validate": ["identifier"], "allow": "-"}}'

``naming`` — page and folder names
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

Controls which page and folder names the wiki accepts. The default policy is
lenient: spaces, dashes, mixed case, and unicode are all valid. Stricter
rules are opt-in. If a name breaks the policy, ``wiki update`` warns and
omits the entry from its parent index. ``wiki lint`` flags it. ``wiki new``
also refuses a folder name that is blank or that opens or ends with white
space, whatever the policy (see :doc:`/guide/structure`).

``naming.validate``
   List of strings, default ``[]``. Predicate names applied to a candidate
   name after removing any ``allow`` characters: ``ascii``, ``alpha``,
   ``alphanum``, or ``identifier`` (each maps to the corresponding
   Python ``str.is*`` check). Unknown names are rejected when the policy
   loads, as is an entry that is not a string.

``naming.allow``
   String of characters, default ``""``. Characters stripped from the name
   before the ``validate`` predicates run — for example, allow ``-`` so
   dashed names pass ``identifier``.

A name is checked as a link carries it: a Markdown page by its stem
(``notes`` for ``notes.md``), and every other file by its full name, extension
included (``data.json``), as is a page whose stem a sibling file claims. The
dot of an extension is checked like any other character, so ``alpha``,
``alphanum``, and ``identifier`` reject every non-Markdown file with an
extension (``data.json``, ``main.py``) unless ``allow`` contains ``.``. A
wiki that keeps data files or scripts beside its pages under one of these
predicates sets ``"allow": "."``.

``naming.deny``
   String of characters, default ``""``. Extra characters rejected anywhere
   in a name.

``naming.pattern``
   Regex string or ``null``, default ``null``. When set, the whole name must
   match the pattern. An invalid regex is rejected when the policy loads.

``naming.min_length``
   Integer ``>= 1`` or ``null``, default ``null``. Minimum name length;
   ``null`` means 1, not "no minimum".

``naming.max_length``
   Integer ``>= 1`` or ``null``, default ``null``. Maximum name length;
   ``null`` means no cap. A ``min_length`` above the ``max_length`` is an
   error naming both keys, since no name could pass.

``naming.leading_digits``
   Boolean, default ``true``. Only affects the ``identifier`` predicate: when
   true, a leading digit passes (the check runs with an underscore prefixed).
   Set to ``false`` without ``identifier`` in ``naming.validate``, it has no
   effect and draws a settings warning.

``naming.reserved``
   List of strings, default ``[]``. Names rejected outright. ``_index`` is
   always reserved regardless of this list. An entry that is not a string is
   rejected when the policy loads.

Where the ``naming`` keys require integers, booleans are rejected — the
checks are exact-type.

Some rules apply regardless of the ``naming`` block, because the on-disk
grammar depends on them: the characters ``/``, ``*``, ``\``, ``[``, ``]``,
``|``, and ``#`` are always denied, as are empty names, non-printable names,
and names starting with a dot.

``timestamp`` — ``created:`` and ``updated:`` stamps
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

Controls how the tool-owned ``created:`` and ``updated:`` frontmatter fields
are rendered (see :doc:`/guide/generation` for when they are written).

``timestamp.timezone``
   IANA zone name (e.g. ``America/New_York``) or ``null``, default ``null``
   (UTC). An empty string has the same effect as ``null``.
   An unknown zone name is rejected when the policy loads, and so is a
   zone whose file cannot write stamps: one that cannot be read, one with no
   TZif data, one cut short or otherwise malformed, one with an offset of a
   day or more from UTC, one in which a local time is both skipped and
   repeated, such as a clock set forward an hour and back a second later,
   and one Python's ``zoneinfo`` reads otherwise than RFC 8536 specifies.
   The error names the reason. No zone of the current IANA data is refused,
   as the ``tzdata`` package holds it or as ``zic`` builds it in full. Two
   that ``zic`` builds otherwise are, since ``zoneinfo`` writes some stamps
   from them with the wrong time: a zone whose rules end in daylight time
   all year, and ``America/Ojinaga`` as ``zic`` 2022g builds it slim.
   A named zone is read from its zone file in the folder the ``TZDIR``
   environment variable names, or, where ``TZDIR`` is not set or is empty,
   in the system's zone folders, ``/usr/share/zoneinfo``,
   ``/usr/lib/zoneinfo``, ``/usr/share/lib/zoneinfo`` and ``/etc/zoneinfo``,
   so a host with none of them and no ``TZDIR`` refuses every named zone.
   wiki 1.x reads the folders ``PYTHONTZPATH`` lists instead, and could read
   a zone from the ``tzdata`` Python package.

``timestamp.format``
   strftime string, default ``%Y-%m-%dT%H:%M:%SZ``. When a ``timezone`` is
   configured and no ``format`` is authored, the default becomes
   ``%Y-%m-%dT%H:%M:%S%:z``, which writes an RFC 3339 stamp such as
   ``2026-11-25T23:57:25+01:00`` — the stock default's literal ``Z`` asserts
   UTC, so the swap keeps the rendered offset honest. wiki 1.x writes this
   default as ``%Y-%m-%dT%H:%M:%S%z``, ``+0100``; its stamps still read, and
   a wiki that keeps that form sets it as its format. An authored format always
   passes through untouched (a literal ``Z`` alongside a non-UTC zone is the
   author's own claim). Five rules are checked when the policy loads, in
   this order:

   - The format is 1,024 characters long or shorter, counted in characters
     whatever bytes each takes: far longer than any real format, and well
     within what every reader of the stamps takes. A longer one is rejected
     before any other rule is checked: ``timestamp.format must be 1024
     characters or fewer, got "%Y-%m-%d xxxxxxxx..." in
     .wiki/settings.json.`` (the value shortened here).
   - The format renders a single non-empty line: empty or whitespace-only
     values and literal line breaks are rejected. A NUL character is
     rejected too: a stamp that holds one never reads back.
   - The format holds only the directives ``%Y``, ``%m``, ``%d``, ``%H``,
     ``%M``, ``%S``, ``%z``, ``%:z`` and ``%%`` (a percent sign), with
     literal text around them. ``%z`` writes the offset from UTC as
     ``+0100`` and ``%:z`` as ``+01:00``, each with the seconds after the
     minutes where the zone's offset has them; either reads an offset
     written with the colons or without. Each renders the same text on every
     machine. Any other ``%`` sequence is rejected by name, a ``%`` that ends
     the format included: ``Unsupported timestamp.format directive '%b'
     (must be one of %Y, %m, %d, %H, %M, %S, %z, %:z, %%), got "%d %b %Y" in
     .wiki/settings.json.``
   - No digit comes straight after ``%z`` or ``%:z``: not ``%Y``, ``%m``,
     ``%d``, ``%H``, ``%M`` or ``%S``, and not a literal digit. A parser can
     read two digits after the offset as the offset's seconds, so some stamps
     of such a format would read back as another instant. Put the offset last
     or follow it with a separator: ``timestamp.format must not follow %z
     with a digit ('%z%H' does), got "%z%H%M" in .wiki/settings.json.``
   - The format reads back the stamp it writes. Two fixed instants are
     rendered in the wiki's zone, parsed under the format and rendered again;
     a format whose stamp fails to parse or comes back as other text is
     rejected with that stamp: ``timestamp.format must read back the stamp it
     writes ('2023 2023' does not), got "%Y %Y" in .wiki/settings.json.`` A
     directive named twice never parses. A date-only format passes: the
     comparison is of text, not of instants. The check reads neither the
     clock nor ``WIKI_FREEZE_TIME``, so a format gets the same verdict on
     every run. Two instants are a sample, and one case passes them: a
     format with ``%m`` and ``%d`` but no ``%Y`` reads its date in the year
     1900, which has no 29 February, so ``wiki lint`` fails each stamp
     written on a leap day. Name the year in a format that names the day.

Changing ``timestamp.format`` on an existing wiki requires rewriting the
existing stamps by hand — ``wiki lint`` flags each stamp that no longer
parses under the configured format.

``map`` — tree rendering
~~~~~~~~~~~~~~~~~~~~~~~~

Presentation defaults for ``wiki map``.

``map.desc_limit``
   Integer ``>= -1`` or ``null``, default ``null`` (equivalent to ``-1``,
   untruncated). Character cap per rendered description. The CLI's
   ``--desc-limit`` flag overrides this setting; ``-1`` at either level
   disables truncation.

``map.indent``
   String, default two spaces. The per-level indent unit of the tree.

``map.ellipsis``
   String, default ``"..."``. Suffix appended to a truncated description.

``titles`` — required titles
~~~~~~~~~~~~~~~~~~~~~~~~~~~~

``titles.required``
   Boolean, default ``false``. When true, every index and page must carry an
   authored ``title:`` — ``wiki update`` seeds a ``title: null`` placeholder
   on files missing the field, and ``wiki lint`` fails each placeholder
   until a value is authored. (When false, a ``null`` title is the transient
   unset idiom and update removes the line — see :doc:`/guide/pages`.)

``lint`` — lint severity
~~~~~~~~~~~~~~~~~~~~~~~~

``lint.strict``
   Boolean, default ``false``. When true, ``wiki lint`` reports each stale
   link in user content — a ``[[wikilink]]`` in index or page prose that
   reaches nothing — as a hard issue that fails the run, rather than a soft
   note (see :doc:`/guide/generation`). The line and its ``--json`` kind,
   ``link_stale``, are the same either way. A ``links.external`` entry
   naming no folder on this machine stays a note, and the links into it go
   unchecked, since the folder's absence says nothing about the wiki.

``exclude`` — indexing exclusions
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

Excludes paths from indexing entirely. An excluded subtree is invisible to
every walk: ``wiki update`` never scaffolds indexes, adopts pages, or
rewrites anything inside it, ``wiki lint`` checks nothing there, ``wiki
map`` and ``wiki match`` never enumerate it (``--all`` included),
``wiki search`` never indexes it, and its word counts drop from the cache.
``wiki read`` stays permissive — exclusion is indexing policy, not access
control, and ``wiki read`` is how one inspects deliberately unindexed
content (dot-paths read the same way).

.. code-block:: json

   {
     "exclude": {
       "patterns": ["vendor/", "**/assets/raw", "*.tmp", "/scratch.md"]
     }
   }

``exclude.patterns``
   List of strings, default ``[]``. Gitignore-style globs matched against
   each entry's root-relative path (``/``-joined), case-sensitively, in the
   on-disk byte form, full-match only:

   - A pattern containing no ``/`` **floats** — ``*.tmp`` matches its
     single segment at any depth. A pattern containing ``/`` is
     **anchored** at the wiki root, as is one with a leading ``/`` (which
     is stripped): ``/scratch.md`` matches only the root-level file.
   - One trailing ``/`` is stripped (before the anchoring rule applies),
     so a pasted gitignore directory line (``vendor/``) just works and
     floats like ``vendor``; there is no file/dir distinction.
   - Excluding a directory excludes its whole subtree: ``vendor`` (or
     ``vendor/``) covers everything under ``vendor``. The wiki root itself
     can never be excluded.
   - A whole segment of ``**`` spans directories: ``**/build`` matches
     ``build`` at any depth, ``a/**/b`` matches ``a/b`` through any
     nesting, and ``vendor/**`` matches everything *strictly inside*
     ``vendor`` — never ``vendor`` itself, which stays indexed as an empty
     folder (use ``vendor`` or ``vendor/`` to exclude the folder too).
   - Within a segment, ``*``, ``?``, and ``[...]`` never cross ``/``.
     Classes are fnmatch-style (``[!...]`` negates); a reversed range
     like ``[z-a]`` matches nothing. An embedded ``**`` (``a**b``)
     collapses to ``*``. A pattern holding ``[^`` is rejected: gitignore
     reads ``[^a]`` as "not ``a``", and the message names ``[!...]``, the
     spelling that negates here.
   - No negation (a leading ``!`` is rejected; the syntax is reserved) and
     no escapes (``\`` is rejected — ``/`` is the separator). Empty or
     whitespace-only patterns, empty segments (``//``), and ``.``/``..``
     segments are rejected when the policy loads. A pattern that matches
     nothing is not an error (the gitignore precedent). A space at either
     end of a pattern is part of it, and draws a settings warning.

The built-in exclusions need no pattern: dot-paths (including ``.wiki``),
symlinked files and directories, and ``_index.md`` files are always
excluded, and are checked first. A pattern matching only an ``_index.md``
path has no effect — indexes are tool-owned per folder, so the unit of
exclusion is the folder or the page.

A parent index row pointing into a newly excluded target is pruned by the next
``wiki update``, which names the matching pattern as the cause beside the prune
notice; until then ``wiki lint`` reports the row as a hard issue naming the
pattern. Prose wikilinks into excluded-but-present files stay live — the
generated index link block is the hard surface, body prose is not. Scoping
``update``, ``lint``, ``map``, ``search``, or ``match`` at or under an excluded
directory is refused with an error naming the pattern.

Any ``_index.md`` files already inside an excluded subtree become inert
unmanaged bytes — never rewritten, never deleted. A nested wiki (a
directory carrying its own ``.wiki/settings.json``) under an excluded
directory no longer trips the nested-wiki sweep refusal, so a vendored or
checked-out wiki can sit inside a host wiki once its subtree is excluded.
From inside the guest a bare invocation reports an ambiguous root (two
``.wiki/settings.json`` markers on one path), but an explicit
``--path <guest>`` names the guest's own wiki — a path that is itself a
declared root never resolves to the enclosing one — so every command can
drive the guest in place.

To exclude an already-indexed subtree: add the pattern, delete any
``_index.md`` inside the subtree, run ``wiki update`` once, and
``wiki lint`` to confirm. Older plasma-wiki versions ignore unknown
settings blocks, so a wiki carrying ``exclude`` silently re-indexes the
subtree when driven by an old version — upgrade, delete the stray
``_index.md`` files, and run ``wiki update`` to recover.

The enclosing git repository's ignore rules are a second exclusion source
needing no configuration: a path the repo's gitignore fences is excluded
from indexing exactly like a pattern match — never walked, adopted, or
linked — so a script's stray output beside tracked content cannot be swept
into the corpus by the next update. Matching is pattern-pure (a
force-tracked file matching a fence is still fenced), and a wiki whose own
root and root ``_index.md`` are both ignored is exempt, so a deliberately
unindexed wiki inside a repo keeps working. At a repository's top level git
reads the root as ignored under any ``*`` line, so a ``.gitignore`` that
ignores ``*`` and re-includes what it tracks (``!*/``, ``!*.md``) keeps its
fence there as in any subfolder. The repository is always the one enclosing
the wiki root: the probe drops the caller's ``GIT_*`` environment, so a
command run from a git hook (which exports ``GIT_DIR``) fences exactly as
the same command run from a shell. Two variables that only restrict git
pass through: ``GIT_CEILING_DIRECTORIES`` stops the search for the
enclosing repository, so a wiki whose repository a ceiling hides reads as
outside one, and ``GIT_OPTIONAL_LOCKS=0`` keeps the wiki's git reads off
the index lock.
Outside a git repository — or with git unavailable — no fence
applies; inside one, an unreadable fence (git off ``PATH``, a broken install)
is narrated as a note, since the sweep is about to adopt what the repository
ignores.

Because the fence reads the repository's own rules alone, a personal
``core.excludesFile`` never changes what is indexed — but it still decides
what your ``git add`` accepts. A file only you ignore is indexed here and
gets a generated row that ships while the file cannot, so every other clone
reds on a broken link your own ``wiki lint`` never shows. Both the sweep that
mints such a row and the lint that audits it emit a note naming the path and
the excluding source; the row is still minted, since refusing it would make
indexing depend on the machine.

``links`` — external link folders
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

Lets prose wikilinks reach files outside the wiki. Every wikilink target is
read from the wiki root: a prefix-free target (``[[core/design]]``) must name
something inside the wiki, and a target carrying a ``.`` or ``..`` segment
anywhere (most often at its start, as ``./`` or ``../``) must leave it,
reaching a file or another wiki's page only under a folder this block lists,
whose entry is the link's prefix. A sibling wiki's page is
``[[../manual/glossary]]`` from every page, at the root or in
``notes/meeting.md`` alike. ``wiki lint`` accepts such a link when its
target lands under a listed folder and the file, its ``.md`` form, or the
folder exists there;
judges a target inside another wiki by that wiki's own page rules (below);
notes a missing target under a listed folder as a ``Stale link`` (an issue
under ``lint.strict``), unless
the same text read from the page's folder names something in the wiki, in
which case the author meant that in-wiki target and the link is the hard
``points inside the wiki through './' or '../'`` issue naming its
prefix-free form; and fails a ``./`` or ``../`` link that lands outside
every listed folder, whatever is on disk, as the hard ``points outside every
links.external folder`` issue naming the entry to add (no entry is named
for a target the policy would refuse to list — one whose folder is the
filesystem root itself, one that resolves inside the wiki through a symlink
alias, or one under a folder name carrying a NUL or a backslash). The block is
a lint rule and nothing more: ``wiki read``, ``wiki map``, ``wiki match``,
``wiki search``, ``wiki update``, and ``wiki new`` stay confined to the wiki
root (a name under a listed folder still fails with ``Path is outside wiki
root``), generated index rows never carry an external target, and ``wiki map``
never shows an external folder. Every command that reads policy validates the
block with the rest of the settings file, links or none, and only ``wiki lint``
acts on it; ``wiki init`` validates a block passed through ``--settings`` but
seeds none.

.. code-block:: json

   {
     "links": {
       "external": ["../src", "../manual", ".."]
     }
   }

Entries and links are both relative to the wiki root, so an entry is the
literal prefix of every link it admits. With the block above, the
``src/main.py`` beside the wiki is ``[[../src/main.py]]`` from
``overview.md`` at the root and from ``notes/meeting.md`` alike — one
spelling per file — and moving a page to another depth never changes any of
its links.

``links.external``
   List of strings, default ``[]``. Each entry names a folder outside the
   wiki:

   - Written with ``/`` as the separator, as one or more leading ``..``
     segments followed by plain segments — ``../src``, ``../../shared``,
     or ``..`` alone. One trailing ``/`` is stripped, and repeated spellings
     of one folder collapse to one entry.
   - An ancestor of the wiki root (``..`` for the enclosing repository)
     admits everything beneath it, sibling wikis included. Prefer the
     narrowest folder that holds what you link.
   - A page inferred by adding ``.md`` must be a regular file under a
     listed folder. Listing ``../manual`` does not admit ``../manual.md``.
   - Containment is byte-lexical: a link's text is joined onto the wiki
     root and compared with the entry before any stat follows. An entry
     and a link must therefore agree in case and Unicode form — ``../Src``
     does not admit a link into ``src/``, even on a case-insensitive
     filesystem — and a case variant of the wiki's own folder name
     (``../WIKI`` beside a wiki at ``wiki/``) is not refused: on a
     case-insensitive filesystem a link written through it is judged as a
     link into another wiki, never failed as an in-wiki link written with
     ``../``.
   - Rejected when the policy loads, with a message naming the entry, the
     reason, and the file: an empty or whitespace-only path; an absolute or
     ``~`` path; a ``\`` separator; a ``#``, ``|``, ``[``, ``]``, or NUL
     character (no wikilink target can carry one); an empty segment
     (``//``); a ``.`` segment; a ``..`` segment anywhere but the start; a
     path naming the whole filesystem; and a path inside the wiki root (an
     in-wiki link needs no allowlist). ``wiki lint`` and ``wiki init`` also
     reject a path that resolves inside the wiki root through a symlink
     alias; the other commands leave that check out, since it depends on
     the checkout and not on the file.
   - An entry may name a folder absent from this machine — a sibling
     checkout missing from a partial clone. ``wiki lint`` notes it once per
     run (``links.external entry '../src' names no folder on this machine;
     links into it are not checked``) and checks nothing under it, so a
     stale link into it stays invisible on that clone. An entry naming a
     file rather than a folder draws the same note: list the folder that
     holds the file.

A target under a listed folder may lie inside another wiki — the nearest
folder holding ``.wiki/settings.json`` on the path from the filesystem root
down to the target, above the entry or below it, so an entry inside another
wiki still hands its files to that wiki's rules. Your home directory and
the config home (``~/.wiki``) are never taken for a
wiki: a home that counted would enclose
every wiki beneath it. Such a target is judged by that wiki's own page
rules, read from its settings: a page links by stem
(``[[../manual/glossary]]``); a folder that wiki indexes — one its
``exclude.patterns`` and its repository's gitignore leave in its walk,
holding an ``_index.md`` — is the same hard directory-link issue as at home
(``Link [[../manual/guides]] targets a folder, not a page (use
[[../manual/guides/_index]])``); a folder it excludes is live in the bare form.
The read is a JSON parse of that wiki's settings plus, on the first folder
link into it per run, its indexed-folder walk and one ``git check-ignore``
(a note that walk raises, such as its gitignore fence being unavailable, is
that wiki's, worded as during its own update); no code of that wiki runs, and
its ``.wiki/wiki.py``, if it has one, is not read. A settings file there that
is not valid JSON, not a JSON
object, whose ``exclude`` block is invalid, or that cannot be read — the
marker folder itself included — fails this lint with exit 2, naming it
(``links.external wiki '../manual': ...``), as soon as a link's verdict needs
that wiki's rules — any target but a page by stem; a link judged without
them (one landing inside this wiki, or an absolute target) keeps its verdict,
and its suggestion names only a spelling that needs none of that wiki's rules
— a page there by stem, never a folder or raw file there. And because that
wiki's own
``wiki update`` mints an ``_index.md`` in every folder it indexes, a bare
folder link here turns into the issue the moment it does — exactly as inside
one wiki. A target under a plain folder, with no wiki marker on the path
down to it, is judged by existence alone; a stray ``_index.md`` there has no
effect.

With the bundled Wiki Root Links plugin enabled, Obsidian resolves a
wikilink as ``wiki lint`` does: a prefix-free target from the vault root —
the wiki root — and never a ``./`` or ``../`` target to a note in the vault.
An external target lies outside the vault, so Obsidian shows the link
unresolved; the plugin turns a click on it into a notice, or opens a
markdown target in the sibling wiki's own vault when Obsidian registers that
vault on this machine. Without the plugin, Obsidian reads a ``./`` or ``../``
link from the note's folder, so a correct external link may open a
different in-wiki note, and a click on an unresolved one creates the missing
target at that path — as folders outside the vault, through a known bug — so
do not click it. See :doc:`/guide/obsidian`.

The settings file is committed with the wiki and takes effect on every clone
without a consent step. A ``./`` or ``../`` link that lands under no listed
folder is judged without a probe — the verdict reads the link text and the
settings alone — and the stats that word its message reveal only whether the
target is a folder and whether a file, FIFO, or socket stands on the path
above it, and where (the entry named is the target itself when a folder is
there, else its parent, or the folder above a file, FIFO, or socket on the
path, since one can never become a folder; an absent folder reads like a
real one and keeps its own spelling); under a listed folder ``wiki lint``
stats the target, so a page can reveal whether a file exists at any path
beneath a listed folder, within the lint user's permissions, and the probes
that word a fix stay inside the wiki or under listed folders. The probes
never read content and never raise (a path the filesystem cannot stat reads
as missing), and lint output travels (stderr, ``--json``, CI logs): list the
narrowest folder that holds what you link. Restoring a deleted settings file
as ``{}`` drops the list, as it drops every other block. A plasma-wiki 1.4.0
or 1.5.0 clone reads a ``./`` or ``../`` link from the page's folder. On a
root page the two readings agree, and that clone notes an unlisted or missing
target rather than failing it. On a nested page every root-relative
``[[../x]]`` lands inside the wiki under the page-folder reading and fails as
``relative_link`` — ``[[../src/main.py]]`` from ``notes/meeting.md`` draws
``(use [[../../src/main.py]] for the path outside the wiki)``, a spelling
that climbs one folder too far under the root reading — so upgrade every
clone of a shared wiki together.

The config home: ``~/.wiki``
----------------------------

The user's config home is ``~/.wiki``. wiki 2.0 reads and writes nothing
there; wiki 1.x keeps its trust store for ``.wiki/wiki.py`` hooks in its
``settings.json``, and reads the ``WIKI_CONFIG_DIR`` environment variable as
another folder for it, which 2.0 ignores. Neither your home directory nor
the config home can serve as a wiki root. This also rules out any folder
whose ``.wiki`` resolves to the config home. These checks apply to
``wiki init`` and to explicit ``--path`` values. ``WIKI_CONFIG_DIR`` grants no
exemption. If it names a ``.wiki`` that holds 1.x's ``settings.json``,
2.0 reads the folder above it as a wiki root, and ``wiki update`` run below
that folder would fill it with indexes and frontmatter: delete that
``settings.json``, which 2.0 does not read, or make ``~/.wiki`` a link to the
folder.

Environment variables
---------------------

``OFFLINE_MODE``
   ``true`` or ``false``. Wiki ignores case and surrounding whitespace.
   An unset or blank value means ``false``. Wiki rejects other values
   before writing anything. For example, ``OFFLINE_MODE=1`` fails
   ``wiki init`` outright.

   With ``OFFLINE_MODE=true``, ``wiki init`` and ``wiki config`` skip the
   Front Matter Title plugin download with a warning ("Re-run ``wiki config``
   online to finish setup"). The bundled Wiki Root Links plugin is copied
   from the package and needs no network. See :doc:`/guide/obsidian`.

``TZDIR``
   Path. The folder a named ``timestamp.timezone`` is read from, in place of
   the system's zone folders, as the C library reads it; a relative path is
   read from the working directory. Unset or empty means the system's
   folders.

``WIKI_FREEZE_TIME``
   A test switch, not a setting: an RFC 3339 instant, such as
   ``2026-01-02T03:04:05Z``, that every clock read returns in place of the
   current time. Stamps render it through the wiki's own ``timestamp`` policy,
   so two runs given one value write the same bytes whenever they run. The
   value takes one form — a capital ``T``,
   an offset of ``Z``, ``+HH:MM`` or ``-HH:MM``, no leap second, at most six
   fraction digits, a UTC year from 1001 to 9998 — with surrounding whitespace
   ignored, and an empty value counts as unset. A command reads the variable as
   it starts, once its command line has parsed. A value of any other form fails
   the command with exit 2 before it does anything, whether or not it reads the
   clock and ahead of its own option checks. While the variable is set, each
   command opens stderr with the warning ``warning: WIKI_FREEZE_TIME is set:
   timestamps use its fixed instant, not the clock.`` — if that line appears
   outside a test, unset the variable. Help, ``--version`` and a command line
   that does not parse never read the variable. Neither does the git merge
   driver: its exit code is the merge's outcome, and it reads no clock. File
   modification times stay real. With the clock frozen, ``wiki update --check``
   can report ``Would restamp`` for a hand edit even if the resulting stamp is
   identical. ``wiki update`` reports ``Restamped`` only for files it writes.

``WIKI_THREADS``
   A positive integer up to 256, in ASCII digits: the number of threads a
   command reads and checks the wiki's files with. Unset or empty means 8. The
   count changes no output, only how fast a command runs. A command reads the
   variable as it starts, once its command line has parsed, and any other
   value, such as ``0``, ``-1`` or ``1000``, fails it with exit 2 before it
   does anything. Help, ``--version``, a command line that does not parse and
   the git merge driver never read the variable.

Other files under ``.wiki/``
----------------------------

``.wiki/`` is the tool's namespace at the wiki root; nothing under it is ever
indexed, and you should not author content there. Besides ``settings.json``
it holds:

``.wiki/cache/word_counts.v2.json``
   The derived word-count cache behind ``wiki map``'s counts. Stale entries
   recompute lazily; the cache directory writes its own ``.gitignore``
   (containing ``*``), so it never needs host-repo ignore configuration.
   Safe to delete at any time; it is rebuilt on demand.

``.wiki/cache/search.v2.db``
   The SQLite FTS5 index for page search, built on the first query
   and refreshed before each one. Search rebuilds an outdated index
   automatically. It shares the cache directory's ``.gitignore``.
   SQLite may leave transient ``search.v2.db-wal``,
   ``search.v2.db-shm`` and ``search.v2.db-journal`` files beside the
   database. To relocate the cache, move the folder and link the folder
   as a unit. To reset the index, stop all searches and move the database
   and its journals aside together. See :doc:`/guide/structure` for recovery.

``.wiki/cache/retrieval.v9.db``
   The separate SQLite index for passage search and entity and topic maps.
   Wiki refreshes it on demand. Keep its journals with it as for the page
   index.

``.wiki/cache/snapshots/``
   Read-only copies of the passage index created by ``wiki update --snapshot``.
   Save any you need before clearing the cache. See :doc:`/guide/structure`.

``.wiki/cache/word_counts.json`` and ``.wiki/cache/search.db``
   The word-count cache and ``wiki search`` index of wiki 1.x, present only
   where 1.x has run. Wiki 2.0 leaves them alone. To reset the 1.x index,
   stop all searches and move ``search.db`` and its journals aside together.

``.wiki/obsidian/``
   The staged Obsidian configuration template that ``wiki init`` and
   ``wiki config`` install into ``.obsidian/``. See :doc:`/guide/obsidian`.

``.wiki/wiki.py``
   A hook of wiki 1.x, which ran its Python class in place of the engine once
   you trusted the wiki. wiki 2.0 runs no hook: every command refuses a wiki
   that holds one, with exit 2, naming it (``the wiki has a hook, "<path>",
   and this version of wiki runs no hook``). Only the git merge driver merges
   such a wiki, without the hook (see :doc:`/guide/merge-driver`). Remove the
   file, or stay on 1.x for a wiki that needs it.

The settings marker also drives the git merge driver: ``wiki _merge``
dispatches an ``_index.md`` to the index-aware merge, and settles a page's
stamps before its text merge, only when the file sits below a declared root
— see :doc:`/guide/merge-driver`.

Legacy layout
~~~~~~~~~~~~~

A wiki whose settings live at the legacy ``_config/settings.json`` location
makes every sweep-planning command (``init``, ``update``, ``update --check``,
``new``, ``lint``, ``config``) refuse with a migration message:
move ``_config/`` to ``.wiki/``, run ``wiki config``, then ``wiki update``.
Read paths (``read``, ``search``, ``match``, ``map``) keep working in the
meantime — a half-working wiki is the migration signature.
