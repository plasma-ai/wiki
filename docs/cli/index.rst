CLI Reference
=============

The ``wiki`` command manages a wiki — a folder tree of markdown pages indexed
at every level by ``_index.md`` files. The command ships in the ``plasma-wiki``
package on PyPI; see :doc:`/guide/getting-started` for installation. This page
is the complete reference for the public command surface; each command has a
section below.

``wiki --version`` (or ``-V``) prints the package version and exits. ``-h``
and ``--help`` print the help page of ``wiki`` or of a command and exit 0, as
``wiki help [command]`` does. ``wiki`` with no command is a usage error: it
prints the same help page on stderr and exits 2.

Conventions
-----------

Wiki root resolution
~~~~~~~~~~~~~~~~~~~~

Commands that operate on an existing wiki accept ``--path <dir>`` to name its
root directly. Without ``--path``, wiki uses the first root it finds.

1. The nearest ancestor of the current directory (itself included) holding the
   declared-root marker ``.wiki/settings.json``.
2. If no marker is declared, the topmost directory of the contiguous
   ``_index.md`` chain climbed from the nearest indexed ancestor (the current
   directory included, so a raw folder of an undeclared wiki resolves like an
   explicit ``--path .``). A raw current directory that holds an indexed
   folder anywhere below it is a project directory, not a folder of an outer
   tree, so resolution declines to climb from it.
3. ``{cwd}/wiki/``, when that directory is declared or indexed.

When none of these produce a wiki, the command fails with ``Could not locate
.wiki/settings.json, _index.md, or wiki/_index.md from the current directory.``

Passing an existing file to ``--path`` exits 2. A directory inside a wiki
resolves upward to the enclosing root with a notice on stderr. Even a
missing path can resolve this way, so ``--path docs`` still works from
inside a wiki named ``docs``. Use the positional ``name`` to limit scope.
``wiki new`` refuses an interior ``--path`` and names the root to pass
instead, since changing the root would move the write target.

Nested wikis are unsupported. Resolution refuses an undeclared root that
encloses a declared wiki or an indexed wiki separated from it by an
unindexed folder. In the latter case it names the inner wiki to pass as
``--path``. Resolution fails with ``Ambiguous wiki root`` when two
``.wiki/settings.json`` markers sit on one ancestor chain. See
:doc:`/guide/structure` for the root and index model.

An empty ``--path`` value is a usage error (``--path must not be empty.``,
exit 2) in every command that takes the option, ``wiki init`` included. It is
never read as no ``--path``, so a script that passes an unset variable does not
run on the wiki the current directory resolves to.

A command that writes in the wiki — ``init``, ``config``, ``update``, ``new``,
``search`` and ``map`` — refuses, before its first write and with exit 2, a
symbolic link git tracks, or one git cannot tell of inside a repository, on
the path it names the wiki by (its ``--path``, or the current directory as the
shell reached it, from ``PWD``) or at ``.wiki`` and the cache folder and files
it writes there: ``Cannot write to the wiki: <path> is a symlink git
tracks.`` This includes links reached through other links. You can use a
local, untracked link to a directory. Keep the search database and its
journals together as regular files. Read-only commands still enforce
the rules for index files and paths outside the wiki. See
:doc:`/guide/structure`.

If the resolved wiki carries a ``.wiki/wiki.py`` hook, every command that
resolves the wiki — reads included — refuses to run with exit 2, naming the
hook: ``the wiki has a hook, "<path>", and this version of wiki runs no hook``.
wiki 1.x ran a trusted hook's code; 2.0 runs none and never ignores one
silently. Only the git merge driver merges such a wiki, without the hook (see
:doc:`/guide/merge-driver`).

Subtree scope
~~~~~~~~~~~~~

``map``, ``search``, ``match``, ``update``, and ``lint`` take an optional
positional ``name`` argument restricting the operation to a subtree. The scope
must resolve to a directory relative to the wiki root. A name that reaches
none fails with ``Wiki folder not found: '<name>'``, followed by a hint in
parentheses when the tree offers a fix: a page name is told that a scope is a
folder and is given the page's folder (``did you mean core?``), a page in the
wiki root is told only that it is one
(``a scope is a folder and this is a page in the wiki root``), and a name that
leads with the root's own folder name (``wiki/core`` in the wiki at ``wiki``)
is given the rest. A scope outside the root is refused, as
is one inside an excluded directory — dot-prefixed (``.wiki``, ``.git``,
``.obsidian``), matched by ``exclude.patterns`` (refused with a message
naming the matching pattern), or fenced by the enclosing repo's gitignore.
A symlinked scope is not refused as such: it resolves to its real target,
and the root and exclusion checks apply to that target.

Option values
~~~~~~~~~~~~~

An option's value is the next argument (``--tag draft``, ``-l 0:5``) or is
attached to the option after an ``=`` (``--tag=draft``, ``-l=0:5``); a short
option also takes it straight after its letter (``-l0:5``). A next argument
that opens with a dash, other than a lone ``-``, is read as an option, not as
the value, so ``wiki search x --tag --json`` is a usage error (exit 2) rather
than a search for the tag ``--json``. Give a value that opens with a dash
attached: ``--path=-notes``, ``--tag=-draft``. The options whose value may open
with a dash also take it as the next argument: the slices of ``wiki read``
(``-l -5:``), ``--desc`` and ``--content`` of ``wiki new``, and a negative
number for a number option (``--desc-limit -1``).

Number arguments
~~~~~~~~~~~~~~~~

A number on the command line — a bound of a ``wiki read`` slice, ``map
--depth``, ``map --desc-limit`` or ``search --limit`` — is an optional sign
followed by ASCII digits, within the signed 64-bit range. Anything else is a
usage error: a padded ``' 10'``, ``1_0``, ``1.0``, or a digit of another
script. A number option given more than once must be a number each time; the
last value wins.

Global options
~~~~~~~~~~~~~~

Every command takes two global options, before or after the command name:

.. list-table::
   :header-rows: 1
   :widths: 22 18 60

   * - Option
     - Default
     - Behavior
   * - ``--color <WHEN>``
     - ``auto``
     - Use ``always``, ``never`` or ``auto`` to control color on stderr for
       ``error:``, ``caused by:``, ``warning:`` and ``hint:``. The default colors
       labels on terminals that support color and follows ``NO_COLOR``,
       ``CLICOLOR`` and ``CLICOLOR_FORCE``. The color setting leaves stdout
       unchanged.
   * - ``-q``, ``--quiet``
     - off
     - Print no progress lines (``Updated 2 files.``, ``Created
       notes/_index.md.``, ``Installed wiki -> <path>.``) and no hints a
       command prints on its own. Notices, warnings, errors and everything on
       stdout still print.

Output streams
~~~~~~~~~~~~~~

stdout carries only a command's output, the data a script reads: a page from
``read``, the tree from ``map``, the results of ``search`` and ``match``, the
issues of ``lint``, the ``Would update: <path>`` lines of ``update --check``,
every ``--json`` document, the help page, the version and a completion script.
Everything else goes to stderr: progress lines, such as ``Updated 2 files.``
and the count line of ``update --check``; notices; warnings, after
``warning:``; hints, after ``hint:``; and errors. A command that changes files
(``update``, ``new``, ``init``, ``config``, ``install``) prints nothing on
stdout, except ``update --snapshot``, which prints the published snapshot ID on
stdout.

On stderr, wiki quotes names and paths containing control characters,
Unicode line or paragraph separators, bidirectional controls or bytes that
are invalid UTF-8. It uses Python's ``repr`` notation, so a newline appears
as ``\n`` within the quoted name. This keeps a filename from starting a new
diagnostic line. The rule applies only to stderr. Plain-text results on
stdout can include control characters from the files.

Errors and exit codes
~~~~~~~~~~~~~~~~~~~~~

Commands exit 0 on success. An error prints ``error: <message>`` to stderr,
with a ``hint: <remedy>`` line after it where there is a remedy to give, and
exits 2, as does invalid option usage — mutually exclusive flags, a bad
slice/``--depth``/``--desc-limit`` value, or malformed ``--settings`` JSON,
which prints a usage message. Exit 1 is left to each command's own nonzero
outcome, documented in its section: ``search`` and ``match`` follow the grep
convention (0 match, 1 no match, 2 error), ``update --check`` exits 1 when
changes are pending, and ``lint`` exits 1 when issues are found — so a script
gating on one can never read a failed run as the other.

A closed downstream pipe on stdout exits 0 silently, ``--help`` and
``--version`` included. A write to stderr that fails, such as one to a pipe
whose reader has gone, is dropped and changes no exit code. An interrupted
command (Ctrl-C, ``SIGINT``), a terminated one (``SIGTERM``), one whose
terminal closed (``SIGHUP``) or one told to quit (``SIGQUIT``) stops at its
next check, removes its temporary files and ends by the signal, with no
message, so a shell reports exit 130 for Ctrl-C and stops a script there. It
still prints the notices it held, less the change counts of a write it
stopped, which may have made any part of its plan. A bug in wiki prints
Rust's panic message and exits 101.

``wiki install``
----------------

.. code-block:: text

   wiki install [--project] [--link]

Installs the bundled agent skill into both ``.claude/skills/`` (Claude Code)
and ``.agents/skills/`` (Codex) under the target root — the home directory by
default (``HOME``, or your entry in the user database where ``HOME`` is not
set), the current directory with ``--project``. Each replacement is prepared
before the previous install is moved aside. If a later install fails, earlier
replacements stand. After upgrading the package, run the command again to
refresh the copied skill. See :doc:`/skill` for what the skill does.

Both agents may share a skills folder. Installation stops if replacing a
skill would remove a directory needed to reach the other agent or the
source. In a checkout, each source skill must have a regular ``SKILL.md``
file at the top level. Keep the source folders and their contents free of
symbolic links.

With ``--project``, a symbolic link git tracks at ``.claude``,
``.claude/skills``, ``.agents`` or ``.agents/skills`` is refused before the
first write, with exit 2, ``Cannot install the skill: <path> is a symlink
git tracks.`` and a ``hint:`` line that says where the link leads, quoted as
Python's ``repr`` shows it, and, if the user made the link, that a folder can
be shared through a symlink git does not track. So is a link git tracks on
the current directory as the shell reached it, read from ``PWD`` as the
wiki's commands read it (see :doc:`/guide/structure`): its path is quoted as
its ``repr``, and its hint says, if the user made the link, to enter its
folder with ``cd -P``. A clone's committed link there would otherwise have the
install write, and replace, the skill wherever it leads, outside the
repository. One committed link is followed: a skills folder that leads to the
other agent's skills folder in the same project,
``.claude/skills -> ../.agents/skills`` or the reverse, the layout that shares
one folder between both agents. The link must lead to that folder itself,
compared by device and inode, or, where the folder is not made yet, by its
resolved path. A counterpart that is itself a link counts only where git does
not track it, as the user's own, which its own check follows; one git tracks,
or cannot tell of, is no shared folder. The other agent's folder and skills
folder are checked as any are. Every other committed link is refused,
``.claude -> .agents`` and a link to another project's skills folder among
them. git is asked as for a wiki's own links (see
:doc:`/guide/structure`), so a link where git cannot tell inside a
repository is refused too, with ``Cannot install the skill: <path> is a
symlink, and git could not tell whether it is tracked (<the line git failed
with>).`` A link git does not track, and every link outside a repository, is
followed. The installer replaces the entire destination skill folder or
the link at that location. The home install skips the git check, so a home
kept as a dotfiles repository may track links of its own, such as
``~/.claude/skills -> ../.agents/skills``.

.. list-table::
   :header-rows: 1
   :widths: 20 14 66

   * - Option
     - Default
     - Behavior
   * - ``--project``
     - off
     - Install under the current directory instead of the home directory.
   * - ``--link``
     - off
     - Symlink the skill of the git checkout the binary was built from
       instead of copying, so source edits apply without re-installing. A
       binary from a published wheel or a source distribution has no
       checkout to link, so the option fails there with exit 2 before
       anything is written. Set ``WIKI_BUILD_WHEEL=1`` when building a wheel
       for distribution from a checkout. A git URL install, such as
       ``uv tool install git+<url>`` or ``cargo install --git <url>``, links
       into the installer's cache. Clearing that cache breaks the link,
       so use a binary built in a development clone.

.. code-block:: console

   $ wiki install
   Installed wiki -> /home/user/.claude/skills/wiki.
   Installed wiki -> /home/user/.agents/skills/wiki.

``wiki init``
-------------

.. code-block:: text

   wiki init [name] [--path <dir>] [--settings <json>]

Scaffolds a wiki: creates the root directory, seeds ``.wiki/settings.json``
(from ``--settings``, else a block spelling out the naming defaults so the
knobs are discoverable), stages the Obsidian config template under
``.wiki/obsidian/``, writes the root ``_index.md``, sweeps any existing tree
the same way ``wiki update`` would, materializes the ``.wiki/cache/`` counts
cache, installs the Obsidian config into ``.obsidian/`` (downloading the
pinned Front Matter Title code — failures are stderr warnings, not errors —
and copying the bundled Wiki Root Links plugin from the package and enabling
it, and seeding Obsidian's new-link format when the vault has none), and
configures the git merge driver (see :doc:`/guide/merge-driver`).

``init`` refuses a ``.wiki/wiki.py`` hook even on an initialized wiki.
If the root ``_index.md`` is a regular file, re-running ``init`` prints
``Wiki already initialized at: <path>`` and exits 0 without changing anything.
A symlink at that path is refused. ``--settings`` is ignored whenever the
settings file already exists.

``init`` says so when ``--settings`` was given and is not in force. If the
object is not what the wiki's settings file holds once the command has run,
one stderr warning follows, under ``--quiet`` too, and the exit code stays 0:
``warning: --settings was not applied: init leaves the settings of the wiki at
<path> as they are.`` The two are compared as JSON with sorted keys, so the same
object in another key order or spacing prints nothing, and a caller that
passes its seed on every run stays silent. A settings file that is missing or
cannot be read counts as different. The wiki name is not compared.

``init`` leaves a ``.gitattributes`` that has uncommitted changes as it
stands, as ``wiki config`` does. One stderr line names the file and the
mapping line it lacks, under ``--quiet`` too, and the exit code stays 0; see
:doc:`/guide/merge-driver`.

``init`` refuses to scaffold inside an enclosing wiki or to sweep a subfolder
with its own ``.wiki/settings.json``. Excluded subfolders are outside the
sweep. An invalid wiki name, merge conflict markers, a missing settings file
that git still holds or an invalid ``OFFLINE_MODE`` value also stop setup.
``OFFLINE_MODE=true`` skips the Front Matter Title download with a warning.
The bundled plugin needs no network (see :doc:`/configuration`).

Before writing to an existing tree, ``init`` checks for unreadable files,
an ``_index.md`` that is not a file of its own, a symlink at
``.gitattributes`` and links git tracks or cannot check on the path to the
wiki, at ``.wiki`` or at ``.wiki/cache`` (see :doc:`/guide/structure`). It also
checks the Obsidian installation paths (see :doc:`/guide/obsidian`).

.. list-table::
   :header-rows: 1
   :widths: 20 22 58

   * - Argument / option
     - Default
     - Behavior
   * - ``name`` (positional)
     - the project (cwd) name, or the ``--path`` folder name
     - Wiki display name; must satisfy the naming policy (including one seeded
       by ``--settings``) or ``init`` fails before any write.
   * - ``--path``
     - ``{cwd}/wiki/``
     - Directory to create the wiki in.
   * - ``--settings``
     - none
     - Initial ``.wiki/settings.json`` contents as a JSON object string, e.g.
       ``'{"naming": {"validate": ["ascii", "identifier"]}}'``; validated
       before any write. See :doc:`/configuration` for the keys.

The global ``--quiet`` silences the ``Initialized wiki at:`` line and the
Obsidian hint (see `Global options`_).

.. code-block:: console

   $ wiki init myproject
   Initialized wiki at: /home/user/myproject/wiki

``wiki config``
---------------

.. code-block:: text

   wiki config [--path <dir>]

Installs or refreshes the wiki's editor and git integration. The command
syncs the staged ``.wiki/obsidian/`` template into ``.obsidian/`` — plugin
settings are copied, the pinned Front Matter Title code is downloaded with
``curl`` from
the upstream release and verified against pinned sha256 digests, the bundled
Wiki Root Links plugin is copied from the package and enabled, Obsidian's
new-link format is seeded when the vault has none, and top-level
``.json`` files are created when absent or merged when present (arrays
union-merged, dicts deep-merged with the source winning). It restores a missing
``.wiki/settings.json`` as ``{}`` (or exits 2 when git still holds the file,
see :doc:`/configuration`), registers the ``merge.wiki`` driver in the
repository's local git config, and maps the driver in ``.gitattributes`` —
``**/_index.md merge=wiki`` in the repository root's file and
``*.md merge=wiki`` in the wiki root's own — skipping a file that has
uncommitted changes, with one stderr line that names the file and the mapping
line it lacks; it never stages or commits. See :doc:`/guide/obsidian` and
:doc:`/guide/merge-driver`.

Because the merge driver lives in each clone's local git config while
``.gitattributes`` only names it, every contributor runs ``wiki config`` once
per clone.

The command exits 0 even when the Front Matter Title download fails —
download failures (network, ``OFFLINE_MODE=true``, no ``curl`` on ``PATH``, a
digest mismatch) are stderr warnings, never the exit code; re-run online to
finish setup, while the bundled plugin installs either way. It fails (exit
2) on an unresolvable wiki, malformed ``.obsidian/*.json`` or
``.wiki/obsidian/*.json``, a ``.wiki/wiki.py`` hook, a ``.gitattributes`` it
cannot read or that is a symlink, a symlink git tracks or cannot tell of on the
path to the wiki or at ``.wiki`` (see :doc:`/guide/structure`), or an install
that would stop part way or go through such a symlink: a path it makes or
writes that stands as the wrong kind, a staged plugin file it cannot read, or
such a symlink where it writes in a folder or reads a file, refused with
``Cannot install the Obsidian config: <path> ...`` (see
:doc:`/guide/obsidian`). Each refusal comes before its first write.
Obsidian's Restricted Mode step is manual; the reminder prints on stderr only
when attached to a terminal.

.. list-table::
   :header-rows: 1
   :widths: 20 22 58

   * - Option
     - Default
     - Behavior
   * - ``--path``
     - the enclosing wiki root
     - Wiki root directory (see `Wiki root resolution`_).

.. code-block:: console

   $ wiki config
   Updated Obsidian config.

``wiki read``
-------------

.. code-block:: text

   wiki read [name]... [--path <dir>] [-l|--lines n:m] [-w|--words n:m]
             [-c|--chars n:m] [--range <path> <first:last>]... [--json]

Prints one or more named entries to stdout. A single unsliced entry prints with
no appended newline. Reads normalize CRLF and lone CR endings to LF and
preserve all other bytes. Passing multiple names, ``--range``, or ``--json``
switches to batched or structured output without changing single-entry default
output. Slice options (``-l``, ``-w``, ``-c``) are mutually exclusive with
``--range``, ``--json``, and multiple positional names.
An escape sequence the page holds is printed as written, to a pipe or a file as
to a terminal; ``match``, ``search`` and ``map`` print page text the same way.

The name resolves relative to the wiki root: a directory reads its
``_index.md``; an existing file reads itself; otherwise ``.md`` is appended
(appended, not substituted — ``app.config`` resolves to ``app.config.md``). A
miss fails with ``Wiki entry not found: '<name>'``, suggesting the full key
when exactly one page's stem matches; a path escaping the root fails with
``Path is outside wiki root: '<name>'`` — even under a ``links.external``
folder; the allowlist is a lint rule, not a read grant (see
:doc:`/configuration`). Resolution is directory-first: a folder shadows a
same-named page.

The slice options are pairwise mutually exclusive and share the format
``n:m``, ``n:``, or ``:m`` (0-indexed, half-open). A slice applies to the
body only: the frontmatter is lifted off, structural leading and trailing
blank lines are stripped, the slice is taken, and the output re-emits the
frontmatter plus the slice — with a trailing newline appended, unlike an
unsliced read. Non-markdown files slice as a whole. ``--lines`` counts lines as
``wiki match`` numbers them: a line ends at a newline and at nothing else, so a
form feed stays inside its line and comes back unchanged. An empty slice value
is refused as an invalid slice, as any other malformed one is.

.. list-table::
   :header-rows: 1
   :widths: 24 18 58

   * - Argument / option
     - Default
     - Behavior
   * - ``name`` (positional, required unless ``--range`` is given)
     - —
     - One or more file or directory paths to read, relative to the wiki root.
   * - ``--path``
     - the enclosing wiki root
     - Wiki root directory (see `Wiki root resolution`_).
   * - ``-l``, ``--lines``
     - none
     - Slice the body by line range.
   * - ``-w``, ``--words``
     - none
     - Slice the body by word range (original inter-word spacing preserved).
   * - ``-c``, ``--chars``
     - none
     - Slice the body by character range.
   * - ``--range``
     - none
     - Read a 1-based inclusive physical line range ``FIRST:LAST`` from ``PATH``
       (repeatable; includes frontmatter and matches the line numbering of
       ``wiki match --lines``; mutually exclusive with ``-l``/``-w``/``-c``).
   * - ``--json``
     - off
     - Emit structured JSON results (``results`` with ``path``, optional
       ``line_start``/``line_end``, and ``text``, plus ``summary.results``;
       mutually exclusive with ``-l``/``-w``/``-c``).

.. code-block:: console

   $ wiki read topics/example
   ---
   name: topics/example
   desc: An example page.
   tags: []
   sources: []
   created: 2026-01-01T00:00:00Z
   updated: 2026-01-01T00:00:00Z
   ---

   # topics/example

   Body prose for the example page.

``wiki search``
---------------

.. code-block:: text

   wiki search <query> [name] [--path <dir>] [--limit <n>] [--tag <tag>]
               [--prefix] [--raw | --relaxed | --any] [--snippet-tokens <n>]
               [--candidates <n>] [--passages <n>] [--section] [--with-heading]
               [--show-meta] [--min-score <f>] [--after <date>] [--before <date>]
               [--max-bytes <n>] [--json]
               [--unit <page|passage>] [--stem] [--neighbors <n>] [--hops <n>]
               [--entities] [--snapshot <id>] [--as-of <time>]
               [--changed-since <time>] [--current-only] [--blend] [--facets]
               [--conversation] [--turn-budget <n>]
               [--order <relevance|chronological|adaptive>] [--resolve-dates]
               [--auto-as-of] [--focused] [--reference-date <date>]
               [--temporal-intent] [--support-aware] [--outline]
               [--context-budget <n>]

Returns relevant Markdown pages from a local SQLite FTS5 index. The default
index lives at ``.wiki/cache/search.v2.db``, where the cache's own
``.gitignore`` keeps all derived state out of commits. Search refreshes the
whole wiki before ranking results. It checks file identity, size, modification
time and change time to find added, changed and removed pages. A subtree limits
only the results. Text and JSON preserve paths as spelled on disk. Filenames
that differ only in Unicode normalization stay distinct where the filesystem
allows it.

All passage-level, temporal, conversational, and graph retrieval flags are
strictly opt-in. When none of the retrieval v5 flags are active (including
default ``--unit page`` and ``--order relevance``), ``wiki search`` runs
exclusively against ``.wiki/cache/search.v2.db`` with identical default
behavior and never creates ``.wiki/cache/retrieval.v5.db``. Passing an active
retrieval v5 option incrementally maintains a separate disposable cache at
``.wiki/cache/retrieval.v5.db`` (chunked passages, secondary Porter-stemmed FTS5,
temporal anchors, and wikilink/entity graph edges) without altering
``search.v2.db``; ``--snapshot <id>`` instead opens an existing immutable
snapshot at ``.wiki/cache/snapshots/<id>.v5.db`` read-only without rebuilding
``retrieval.v5.db``.

Ordinary queries quote each whitespace-separated term and combine the terms
with AND, so FTS5 operators in user text are not executed. ``--prefix`` turns
the final term into a prefix query. ``--raw`` opts into the full FTS5 query
grammar. The query must be valid on its own even with ``--tag``. A blank
query exits 2 before opening the index.

BM25 ranks title, frontmatter-desc, heading, and frontmatter-tag matches
above body prose. Search omits index pages because their generated link
blocks duplicate child names and descs. Default output prints score, path,
and a highlighted body snippet. ``--json`` emits one object with a ``results``
list and a ``summary.results`` count. A higher score means a more relevant
match within one result set. Scores cannot be compared across queries or
wikis. Text output rounds scores to three decimals. ``--json`` keeps the
full precision.

The exit code follows the grep convention: matches exit 0; no match prints
``No matches found.`` on stderr and exits 1; an invalid FTS5 query, an
unresolved wiki, or an index that cannot be used exits 2. The last prints
``cannot use the search index`` with SQLite's reason, such as a database
another process holds locked for more than 30 seconds. A page too large
to fit in memory also causes search to exit 2. If search cannot inspect, read
or decode a page for another reason, it warns and
keeps any previous entry, so results can include a stale match. The binary
carries its own SQLite, built with FTS5. With ``--json``, no match still
prints an object on stdout with an empty ``results`` list.

.. list-table::
   :header-rows: 1
   :widths: 26 18 56

   * - Argument / option
     - Default
     - Behavior
   * - ``query`` (positional, required)
     - —
     - Terms to search, or raw FTS5 syntax with ``--raw``.
   * - ``name`` (positional)
     - the whole wiki
     - Restrict scope to a subtree (must be a folder).
   * - ``--path``
     - the enclosing wiki root
     - Wiki root directory (see `Wiki root resolution`_).
   * - ``--limit``
     - ``10``
     - Maximum number of ranked pages to return (at least 1).
   * - ``--tag``
     - none
     - Require a matching frontmatter tag token.
   * - ``--prefix``
     - off
     - Treat the final ordinary-query term as a prefix (mutually exclusive
       with ``--raw``).
   * - ``--raw``
     - off
     - Interpret ``query`` as raw FTS5 syntax (mutually exclusive with
       ``--prefix``, ``--relaxed``, and ``--any``).
   * - ``--relaxed``
     - off
     - Try strict AND first, falling back to stopword-filtered OR on zero hits
       (mutually exclusive with ``--raw`` and ``--any``).
   * - ``--any``
     - off
     - Combine query terms with stopword-filtered OR immediately (mutually
       exclusive with ``--raw`` and ``--relaxed``).
   * - ``--snippet-tokens``
     - ``12``
     - Tokens per snippet or passage window (``1``–``64``; ignored when a
       retrieval v5 option is active).
   * - ``--candidates``
     - auto
     - Internal BM25 candidate pool depth before filtering (at least 1).
   * - ``--passages``
     - ``1`` (v2) / ``2`` (v5)
     - Extract up to ``N`` distinct evidence passages per matching page (at
       least 1; floored at 4 in ``--conversation`` mode, and up to 24 anchors
       under ``--conversation --focused``).
   * - ``--section``
     - off
     - Return the enclosing Markdown section for each hit (``search.v2.db``
       evidence mode; ignored when a retrieval v5 option is active).
   * - ``--with-heading``
     - off
     - Include the nearest enclosing Markdown heading and line number.
   * - ``--show-meta``
     - off
     - Include page title and event/created/updated metadata.
   * - ``--min-score``
     - none
     - Minimum normalized relevance score in ``[0.0, 1.0]``.
   * - ``--after`` / ``--before``
     - none
     - Filter entries on or after ``--after`` / strictly before ``--before``
       (ISO-8601 date or timestamp).
   * - ``--max-bytes``
     - none
     - Maximum serialized output size in bytes (at least 1); prints a
       truncation notice on stderr and exits 0 when hits were truncated.
   * - ``--json``
     - off
     - Emit one JSON object for agents and scripts. Default mode emits
       ``results`` entries with ``path``, ``snippet``, and ``score`` plus
       ``summary.results``. Evidence and retrieval v5 modes (triggered by
       ``--passages``, ``--section``, ``--with-heading``, ``--show-meta``,
       ``--max-bytes``, or any active retrieval v5 flag) replace ``snippet``
       with ``results`` entries containing ``path``, ``score``,
       ``normalized_score``, optional ``meta``, and ``passages`` (each with
       ``line_start``, ``line_end``, ``byte_start``, ``byte_end``, ``text``,
       and optional ``heading``, ``heading_line``, ``event_date``,
       ``match_field``, ``role``, ``resolved_dates``), plus ``summary`` keys
       ``results``, ``candidates``, ``mode``, and ``truncated``.

**Opt-in retrieval v5 options** (activates ``.wiki/cache/retrieval.v5.db``;
``--unit page`` and ``--order relevance`` stay on ``search.v2.db``, and
``--snapshot <id>`` reads ``.wiki/cache/snapshots/<id>.v5.db`` directly):

.. list-table::
   :header-rows: 1
   :widths: 28 16 56

   * - Option
     - Default
     - Behavior
   * - ``--unit``
     - ``page``
     - Retrieval unit: ``page`` (whole page) or ``passage`` (sub-document chunks).
   * - ``--stem``
     - off
     - Enable secondary Porter-stemmed FTS5 retrieval fused via reciprocal rank
       fusion.
   * - ``--neighbors``
     - ``0``
     - Include ``N`` adjacent passages before and after each hit (at least 0).
   * - ``--hops``
     - ``0``
     - Bounded structural wikilink graph expansion hops (``0``–``2``).
   * - ``--entities``
     - off
     - Include entity co-mention neighbors during graph expansion.
   * - ``--snapshot``
     - none
     - Query an immutable retrieval v5 snapshot ID directly without walking disk.
   * - ``--as-of``
     - none
     - Include only versions known by this ISO-8601 date or timestamp.
   * - ``--changed-since``
     - none
     - Include only pages modified on or after this ISO-8601 date or timestamp.
   * - ``--current-only``
     - off
     - Exclude pages explicitly superseded within the active snapshot.
   * - ``--blend``
     - off
     - Run single-process strict AND plus disjunctive OR passage union.
   * - ``--facets``
     - off
     - Decompose compound queries into lexical facets with submodular coverage.
   * - ``--conversation``
     - off
     - Reconstruct complete, speaker-balanced conversational turns around
       matched spans (falls back to indexed chunks when ``--snapshot`` is
       active).
   * - ``--turn-budget``
     - ``4000``
     - Maximum character budget per page in live ``--conversation`` mode (at
       least 1; ignored with ``--snapshot``).
   * - ``--order``
     - ``relevance``
     - Presentation order of selected top-K hits: ``relevance``,
       ``chronological`` (earliest to latest), or ``adaptive``.
   * - ``--resolve-dates``
     - off
     - Attach deterministic relative-date anchors resolved against passage
       timestamps.
   * - ``--auto-as-of``
     - off
     - Automatically apply explicit historical cutoffs (``as of`` / ``up to``)
       found in the query.
   * - ``--focused``
     - off
     - Enable IDF-weighted focused turn selection, adaptive mega-session
       anchors, facet turn reservation, and multi-window clipping.
   * - ``--reference-date``
     - none
     - Reference ISO-8601 date or timestamp for relative temporal planning
       (takes effect with ``--temporal-intent``).
   * - ``--temporal-intent``
     - off
     - Enable multi-mode temporal query planning (``as of`` / ``by`` /
       ``before`` / ``on`` / ``after`` / ``between``).
   * - ``--support-aware``
     - off
     - Downweight identity-only or graph-only hits lacking requested attribute
       term support.
   * - ``--outline``
     - off
     - Add deterministic budgeted chronological outlines for ordering and
       summarization queries (requires live ``--conversation`` mode, without
       ``--snapshot``).
   * - ``--context-budget``
     - none
     - Rank-decayed total character budget across delivered hits in live
       ``--conversation`` mode (at least 1; without ``--snapshot``).

.. code-block:: console

   $ wiki search 'parser architecture' topics --json
   {
     "results": [
       {
         "path": "topics/parser.md",
         "snippet": "The >>parser<< follows the project >>architecture<<...",
         "score": 2.4170236587524414
       }
     ],
     "summary": {
       "results": 1
     }
   }

``wiki match``
--------------

.. code-block:: text

   wiki match <pattern> [name] [--path <dir>] [-f|--field <fields>]
              [-i|--ignore-case] [-a|--all] [--lines | --lineno]
              [-C|--context <n>] [-B|--before-context <n>]
              [-A|--after-context <n>] [-m|--max-count <n>] [--with-heading]
              [--show-meta] [--sort <walk|recent>] [--after <date>]
              [--before <date>] [--max-bytes <n>] [--normalize-flags]

Matches wiki content lines against a regular expression in Python's ``re``
syntax. The exit code
follows the grep convention: a match exits 0; no match prints ``No matches
found.`` on stderr and exits 1; an error (invalid regex, a regex outside the
supported set, no resolvable wiki, a
refused hook) exits 2. Scripts should branch on the exit code, not parse the
output.

By default the pattern runs over page bodies — everything below the
frontmatter, which includes the H1 and an index's generated link block — and
the default output is the matching file paths, deduplicated, in match order.
``--field`` switches to frontmatter matching: the pattern runs against each
named field's value (the ``key:`` prefix and YAML quotes are stripped;
block-scalar continuation lines are included). A flow mapping, or a mapping
indented as a whole, has no field lines to match; other mappings the repair
refuses still match through the line grammar. An empty ``--field ""`` is an
explicit empty field set that matches nothing — it does not fall back to a
body match.

The pattern runs on one line at a time. A line ends at a newline, and the
newline that ends a file opens no empty line after it, so ``^$`` matches the
blank lines a file holds and none past its end.

A pattern that does not compile fails with ``Invalid regex '<pattern>':
<reason>``. In a regex an unescaped ``[[`` opens a character class, so a
pattern such as ``[[topics/example`` does not look for a wikilink: the command
says so in one line on stderr and names the form that does, ``\[\[``. A
doubled ``--``, ``&&``, ``~~`` or ``||`` inside a character class is not a set
operation in a Python regex and draws a line of its own. Neither line changes
the matches or the exit code.

The engine runs a subset of Python's ``re``. A pattern that Python compiles
and that holds a construct outside the set fails with exit 2, naming the
first such construct: ``'<pattern>' is a regex this engine does not run:
unsupported construct: <construct>``. The constructs are atomic groups,
possessive quantifiers, conditional groups, the ``a`` flag, ``\N{...}``
named characters, a backreference under the ``i`` flag, a repeat of what can
match the empty text, and groups nested more than 20 deep. A pattern past the
engine's size limits fails the same way, and so does a search whose
backtracking runs out on a line, naming the file
(``cannot match the regex '<pattern>' against a line of <path>``).

A page that is not valid UTF-8 cannot be matched. It is skipped and named on
stderr (``Skipping <path>: unreadable, or not valid UTF-8``, the line
``wiki search`` prints for a page it cannot open or decode), so a pattern it
may hold is never reported as no match in silence.

.. list-table::
   :header-rows: 1
   :widths: 26 18 56

   * - Argument / option
     - Default
     - Behavior
   * - ``pattern`` (positional, required)
     - —
     - Python ``re`` pattern to match.
   * - ``name`` (positional)
     - the whole wiki
     - Restrict scope to a subtree (must be a folder).
   * - ``--path``
     - the enclosing wiki root
     - Wiki root directory (see `Wiki root resolution`_).
   * - ``-f``, ``--field``
     - none (body match)
     - Comma-separated frontmatter fields to match instead of the body.
   * - ``-i``, ``--ignore-case``
     - off
     - Case-insensitive matching.
   * - ``-a``, ``--all``
     - off
     - Include non-markdown files, matched whole (``--field`` never matches
       them; one that is not UTF-8, such as an image, is skipped in silence).
   * - ``--lines``
     - off
     - Print ``path:lineno: line`` for each match.
   * - ``--lineno``
     - off
     - Print ``path:lineno`` for each match (mutually exclusive with
       ``--lines``, ``-C``/``--context``, ``-B``/``--before-context``, and
       ``-A``/``--after-context``).
   * - ``-C``, ``--context``
     - none
     - Show ``N`` lines of leading and trailing context around each match
       (``>= 0``, implies ``--lines``).
   * - ``-B``, ``--before-context``
     - none
     - Show ``N`` lines of leading context before each match (``>= 0``,
       implies ``--lines``, overrides ``-C``).
   * - ``-A``, ``--after-context``
     - none
     - Show ``N`` lines of trailing context after each match (``>= 0``,
       implies ``--lines``, overrides ``-C``).
   * - ``-m``, ``--max-count``
     - none
     - Stop after ``N`` matching lines per file (at least 1; switches from
       path-only output to line-content output unless ``--lineno`` is set).
   * - ``--with-heading``
     - off
     - Show the nearest enclosing Markdown heading for each match group
       (switches to line-content output; ignored with ``--lineno``).
   * - ``--show-meta``
     - off
     - Show page date and title once per match group (switches to line-content
       output; ignored with ``--lineno``).
   * - ``--sort``
     - ``walk``
     - Order match groups by ``walk`` order or ``recent`` (event date
       descending, undated last).
   * - ``--after`` / ``--before``
     - none
     - Include matches on or after ``--after`` / strictly before ``--before``
       (ISO-8601 date or timestamp).
   * - ``--max-bytes``
     - none
     - Maximum serialized output size in bytes (at least 1); prints
       ``Output truncated at N bytes.`` on stderr and exits 0 when matches were
       truncated.
   * - ``--normalize-flags``
     - off
     - Strip redundant standalone ``(?i)`` inline flags when ``-i`` /
       ``--ignore-case`` is set.

.. code-block:: console

   $ wiki match -i 'parser' topics
   topics/example.md
   topics/parser.md

``wiki update``
---------------

.. code-block:: text

   wiki update [name] [--path <dir>] [--check] [--full | --count]
               [--rebuild-retrieval] [--snapshot]

Rewrites whatever drifted from the generated form — the maintenance sweep that
keeps the tool-owned surfaces in sync with the filesystem (see
:doc:`/guide/generation`). An update:

- **Syncs index link blocks** — adds links for new entries (with a ``...``
  placeholder description), refreshes labels and ``[category]`` prefixes from
  child frontmatter, sorts rows, and creates missing ``_index.md`` files.
  Links whose targets no longer resolve to an indexed entry are pruned, each
  removal announced (with a cause line when the target is still on disk as a
  symlink, under an ``exclude.patterns`` glob, or behind the enclosing
  repo's gitignore fence).
- **Propagates descriptions** — a page's frontmatter ``desc`` is the source of
  truth for its parent index's link row; a diverged index-side description is
  overwritten with a warning naming the page as the place to edit.
- **Repairs frontmatter** — refreshes ``name:`` from the path, fills missing
  ``desc``/``created``/``updated`` fields, removes unset ``title:`` and
  ``category:`` lines (under ``titles.required``, a missing or unset title is
  instead seeded as a ``title: null`` placeholder for lint to fail until a
  value is authored), and enforces the canonical field order.
- **Rewrites the H1** to the authored ``title`` or the path-derived name.
- **Adopts bare pages** — a markdown page with no frontmatter gains a fresh
  block, seeding ``title:`` from its authored H1 when one exists.
- **Normalizes CRLF endings** to LF, without re-stamping ``updated:``.
- **Repairs formatter-mangled indexes** (an escaped link block or a rewritten
  ``***`` delimiter) in place.
- **Restores a missing** ``.wiki/settings.json`` as ``{}``, when git holds no
  copy of it, and recreates a deleted ``.wiki/cache/``.

``updated:`` is re-stamped only on files whose content actually changed —
and, inside a git repository, on a tracked file edited since its last commit
while its ``updated:`` still matches the committed one. Use ``--full`` to
see each ``Restamped`` path (see :doc:`/guide/generation`).
Files the sweep cannot safely fix are left alone with a notice: pages whose
frontmatter never closes, is valid YAML but not ``key: value`` pairs, is a
mapping with no column-0 ``key:`` lines, or would be left rejected by its own
repair; emptied or truncated indexes (restore from git or delete to rebuild);
symlinks; and files edited concurrently during the run (re-run to converge).
An entry with a policy-invalid name is left out of its parent index, with a
``Skipping`` notice. A bare page can still gain frontmatter and a folder its
own index. The sweep skips a page whose name would split its heading across
lines and skips index generation where the folder path would break a link.

Writing runs report changes only for files actually written, even if a later
write fails. A link counts when its index is written. If concurrent edits
prevent every planned write, the summary reads ``Updated 0 files.``

Narration goes to stderr — condensed to one count line per category by
default (e.g. ``Created 1 new index (fill in its desc)``, ``Added 2 new
links``); ``--full`` prints every line instead. A skip changes no file, so
one skip of a kind keeps its own line, which names the file (``Skipping
<path>: invalid name (<rule>)``); two or more print a count line (``Skipped 3
invalid names``), and the narration then ends with ``Run with --full to list
each line.`` The narration ends with ``Updated N file(s).`` or ``Nothing to
update.``, and nothing goes to stdout (unless ``--rebuild-retrieval`` or
``--snapshot`` is given, which skip the file update sweep, print rebuild counts
on stderr, and—for ``--snapshot``—print the snapshot ID on stdout). A setting
``.wiki/settings.json`` holds to no effect draws a
settings warning on stderr before the narration, ``--check`` included (see
:doc:`/configuration`).

The sweep refuses (exit 2, dry run included) when the scope crosses a nested
declared wiki or when any in-scope file carries git merge conflict markers
outside a ``no-lint`` region — resolve the conflicts and re-run. It refuses
the same way when ``.wiki/settings.json`` is missing while git still holds
it — restore the file from git and re-run (see :doc:`/configuration`). It
refuses the same way at an ``_index.md`` in the scope that is not a file of
its own (see :doc:`/guide/structure`). A writing run of one folder also
refuses such an index anywhere else in the wiki, before it writes, since it
refreshes the word counts of the whole wiki; ``--check`` of one folder does
not look outside its scope.

.. list-table::
   :header-rows: 1
   :widths: 22 18 60

   * - Argument / option
     - Default
     - Behavior
   * - ``name`` (positional)
     - the whole wiki
     - Restrict scope to a subtree (must be a folder).
   * - ``--path``
     - the enclosing wiki root
     - Wiki root directory (see `Wiki root resolution`_).
   * - ``--check``
     - off
     - Dry run: writes nothing, lists ``Would update: <path>`` lines on
       stdout, ends its narration on stderr with ``N files would change (run
       without --check to apply).`` or ``Nothing to update.``, and exits 1
       when changes are pending, 0 when clean or 2 on error. The preview
       describes pending changes (``Would add 2 new links`` or, with
       ``--full``, ``Would add link: ...``). ``--check`` never restores a
       missing ``.wiki/settings.json``.
   * - ``--full``
     - off
     - Print every narration line in emission order.
   * - ``--count``
     - on (the default behavior)
     - Print one line per narration category: its count, or a lone skip
       (mutually exclusive with ``--full``).
   * - ``--rebuild-retrieval``
     - off
     - Rebuild only the opt-in retrieval v5 cache
       (``.wiki/cache/retrieval.v5.db``: chunks, Porter FTS, anchors, and graph
       edges) and exit without running the Markdown/index update sweep
       (mutually exclusive with ``--check``; ignores ``name``, ``--full``, and
       ``--count``). Prints rebuild counts on stderr.
   * - ``--snapshot``
     - off
     - Implies ``--rebuild-retrieval``, publishes an immutable snapshot under
       ``.wiki/cache/snapshots/<id>.v5.db``, and prints the snapshot ID on
       stdout for ``wiki search --snapshot <id>`` (mutually exclusive with
       ``--check``; skips the Markdown/index update sweep).

.. code-block:: console

   $ wiki update
   Created 1 new index (fill in its desc)
   Added 1 new link
   Updated 2 files.

``wiki new``
------------

.. code-block:: text

   wiki new <name> --desc <text> --content <text> [--path <dir>]

Creates an indexed folder with an authored description and content — the
generator for deliberate index creation, e.g. the mechanical step of an
adoption ceremony. Both inputs are required and refused when blank or the
``...`` placeholder: descriptions and content are authored, never
auto-stubbed, so a mechanically generated adoption lands lint-complete
instead of hiding a hand-fill step. The command creates the folder when
missing (an existing folder of raw files is the expected shape; the parent
must already be indexed), writes its ``_index.md`` carrying the desc and
content, and runs a scoped update on the parent folder, so the folder's own
rows and the parent's new row — desc propagated — wire in the same pass. The
sweep covers the parent's whole subtree — the entire wiki for a top-level
folder — so pending maintenance in that scope (adoptions, prunes) lands in
the same run.

The command refuses (exit 2, nothing written) a blank or placeholder input, the
wiki root itself (``wiki init`` owns it), a target outside the root, without an
existing indexed parent (an unindexed parent would be minted a placeholder
index, dangling from the root chain), or reached through a symlinked segment, a
path segment violating the naming policy, a target excluded from indexing
(``exclude.patterns`` or the enclosing repo's gitignore, naming the cause), and
a folder whose ``_index.md`` already exists — the generator never overwrites.
The gitignore is judged on the ``_index.md`` the command would write, so a
re-include naming folders only (``!*/``) applies to a folder that does not
exist yet: under ``*``, ``!*/`` and ``!*.md`` the new folder is admitted. A
repository that ignores ``_index.md`` files refuses every new folder, since
that index could never be committed.
The wiring sweep's own refusals (merge conflict markers or a nested wiki in the
parent scope, a missing ``.wiki/settings.json`` that git still holds, see
:doc:`/configuration`, or an attributes or ignore file that git reads for the
scope and that is a FIFO) are checked before the index is written —
marker-shaped lines in the authored inputs are refused the same way — so a
refused adoption leaves nothing on disk.

.. list-table::
   :header-rows: 1
   :widths: 22 18 60

   * - Argument / option
     - Default
     - Behavior
   * - ``name`` (positional, required)
     - —
     - Folder to create and index, relative to the wiki root.
   * - ``--desc``
     - required
     - Authored frontmatter description (multi-line values write as a block
       scalar, or double-quoted with escapes when a line holds a character no
       block may carry).
   * - ``--content``
     - required
     - Authored content for the section below the ``***`` delimiter.
   * - ``--path``
     - the enclosing wiki root
     - Wiki root directory (see `Wiki root resolution`_).

.. code-block:: console

   $ wiki new tools/backup --desc 'The backup tool.' --content 'Nightly copies.'
   Created tools/backup/_index.md.

``wiki lint``
-------------

.. code-block:: text

   wiki lint [name] [--path <dir>] [--full | --count | --json]

Checks wiki health. Two severities ride two streams:

- **Issues print to stdout** and gate the exit code: the command exits 1 when
  any are found, 0 when the wiki is clean, and 2 on a command error (an
  unresolvable wiki, a bad subtree, a refused hook) — exit 1 always means
  exactly "issues found".
- **Notes print to stderr** and never affect the exit code. Every issue
  prints, but a note kind that repeats condenses by default to one count line
  (e.g. ``12 indexes have empty content``) followed by
  ``Run with --full to list each note.``; a kind's lone note prints in full,
  and ``--full`` prints every note line instead.

The prose report is for humans — a script must branch on the exit code or
read ``--json``, never classify findings by scraping either stream (a
stderr note is not a blocking issue). ``--json`` replaces the prose report
with one JSON document on stdout carrying every finding under an explicit
``severity`` (``issue``/``note``) and a machine ``kind`` with its per-kind
payload fields (``path`` on every issue and on most notes — the
``resolver_notice``, ``merge_driver_unconfigured``, ``page_merge_unmapped``,
``git_fence_unavailable``, and ``link_folder_missing`` notes carry none — plus
e.g. ``target``/``label``
on a broken link, ``line`` on a wrap mangle, or ``line``/``reason`` on
invalid YAML frontmatter), the rendered prose under ``text``, and a
``summary`` with both counts; the exit-code contract is unchanged.

**Issues** (hard, exit 1) cover everything ``wiki update`` would rewrite but
the restamp of a hand-edited file, which only ``wiki update --check`` lists —
each shown as ``<path>: Requires update`` with an indented unified diff — plus
problems update cannot fix: missing indexes, invalid page/folder names, pages
shadowed by same-named folders, merge conflict markers, leftover merge repair
hints, malformed frontmatter (no closing ``---``, a mapping with no column-0
``key:`` lines, or a block its own repair would leave rejected), frontmatter a
strict YAML reader rejects (an unquoted ``': '`` inside a value, a duplicate
key, a body that is not ``key: value`` pairs), empty or truncated indexes,
nested wiki roots, formatter-damage signatures (escaped wikilinks, a missing
``***``
delimiter), hand-wrap mangles, authored descriptions missing their trailing
period, unparseable ``created:``/``updated:`` stamps, a control character in a
double-quoted ``name:``, ``title:``, ``desc:``, or ``category:`` (a backslash
escape decoded where LaTeX was typed), a ``name:``, ``title:``, ``desc:``, or
``category:`` whose value is a YAML mapping or list, broken links in the
generated index block, prose wikilinks naming a folder rather than its
``_index`` page (in this wiki, or in another wiki a ``links.external``
folder admits, judged by that wiki's own settings), prose wikilinks written
with ``./`` or ``../`` that land inside the wiki (every target is read from
the wiki root, and a prefixed target must leave the wiki; the issue names the
prefix-free form — as it does for a prefixed link that misses under a
``links.external`` folder while naming something in the wiki from the page's
folder), prose wikilinks whose target is an absolute path landing inside the
wiki (the path spells one machine's layout; the issue names the prefix-free
form, as the ``./``/``../`` issue does), prose wikilinks written with ``./``
or ``../`` that land outside every ``links.external`` folder (whatever is on
disk; the issue names the entry to add), dangling or nested region markers,
missing titles when the ``titles.required`` setting is on, stale
``[[wikilinks]]`` in authored prose when the ``lint.strict`` setting is on,
and a key of ``.wiki/settings.json`` that no setting has.

**Notes** (soft, stderr) flag placeholder (``...``) descriptions, descriptions
over 500 characters, empty index content sections, CRLF line endings, control
characters in authored content (a page's body or an index's text below
``***``; one note per file, with the first line and the count), stale
``[[wikilinks]]`` in authored prose unless ``lint.strict`` is on (inside the
wiki, or under a ``links.external`` folder present on this machine; the note
suggests the root-relative form of the target, or the root-relative spelling
of an allowlisted file, when one resolves), a ``links.external`` entry naming no
folder on this machine (noted once per run; links into it go unchecked), an
indexed path this machine's git ignores (a personal ``core.excludesFile`` rule
— the row ships where the file cannot, so every other clone reds on a broken
link), a gitignore fence the probe cannot read inside an enclosing repository
(``git check-ignore`` failed — git off ``PATH`` or a broken install — so
indexing proceeds unfenced and adopts what the repository ignores), a
``.gitattributes`` mapping ``merge=wiki`` with no ``merge.wiki.driver``
configured — the fresh-clone state where index and page merges silently fall
back to a plain text merge until ``wiki config`` registers the driver —
index files mapped to ``merge=wiki`` while the wiki's pages are not, so the
pages merge as plain text until ``wiki config`` adds their mapping, and a
setting ``.wiki/settings.json`` holds to no effect (an ``exclude.patterns``
entry with a space at either end, or ``naming.leading_digits`` false without
``identifier`` in ``naming.validate``; printed before the other notes and
after any resolver diagnostic, typed ``settings_warning`` in ``--json``; see
:doc:`/configuration`). A key the settings file holds that no setting has is
an issue, not a note: ``.wiki/settings.json: unknown key '<key>' (ignored)``,
typed ``unknown_settings_key`` in ``--json``, listed ahead of the pages'
issues. Resolver
diagnostics (an upward resolution, a missing settings marker or root index,
an outer index above the declared root) join the notes too — counted in the
closing summary and typed as ``resolver_notice`` rows in ``--json`` — beside
their stderr prose.

A ``<!-- start: no-lint -->`` ... ``<!-- end: no-lint -->`` region suppresses
the position-based rules (conflict markers, escaped wikilinks, wrap mangles,
stale-link notes, control-character notes, outside-link, directory-link,
relative-link and absolute-link issues) for the lines it wraps; a malformed
pair is itself an issue and suppresses nothing.

.. list-table::
   :header-rows: 1
   :widths: 22 18 60

   * - Argument / option
     - Default
     - Behavior
   * - ``name`` (positional)
     - the whole wiki
     - Restrict scope to a subtree (must be a folder).
   * - ``--path``
     - the enclosing wiki root
     - Wiki root directory (see `Wiki root resolution`_).
   * - ``--full``
     - off
     - Print every note line in emission order instead of one count line per
       repeated note kind.
   * - ``--count``
     - off
     - Print only the closing summary (mutually exclusive with ``--full``).
   * - ``--json``
     - off
     - Emit one JSON document on stdout instead of the prose report
       (mutually exclusive with ``--full``/``--count``).

.. code-block:: console

   $ wiki lint
   topics/example.md: Needs desc
   topics/drafts/: Missing index

   1 issue, 1 note.

.. code-block:: console

   $ wiki lint --json
   {
     "issues": [
       {
         "severity": "issue",
         "kind": "missing_index",
         "path": "topics/drafts",
         "text": "topics/drafts/: Missing index"
       }
     ],
     "notes": [
       {
         "severity": "note",
         "kind": "desc_missing",
         "path": "topics/example.md",
         "text": "topics/example.md: Needs desc"
       }
     ],
     "summary": {
       "issues": 1,
       "notes": 1
     }
   }

``wiki map``
------------

.. code-block:: text

   wiki map [name] [--path <dir>] [--depth N] [--desc/--no-desc]
            [--desc-limit N] [--category <list>] [--markdown/--no-markdown]
            [--words/--no-words] [--stat]
            [--entities | --entity <name> | --topics] [--limit N]
            [--after <date>] [--before <date>] [--json]

Prints an indented tree overview of the wiki, driven by the index link blocks
rather than a raw directory walk: each folder's ``_index.md`` rows are
iterated in index order, so a file not yet linked (update pending) does not
appear. An unindexed folder renders as ``name/ (unindexed)`` with no children;
a row whose target is gone (pending prune) renders ``(broken)`` and is never
recursed into. Only the first link to a folder expands its children.
Each line has the shape ``[category] name[/] (count): desc``.
An empty result prints ``Wiki is empty.``, or ``No entries match.`` when a
``name``, ``--category`` or ``--markdown``/``--no-markdown`` narrowed the run;
an index missing its ``***`` delimiter still maps via a best-effort recovery of
its link block, with a stderr warning to run ``wiki update``.

.. list-table::
   :header-rows: 1
   :widths: 30 24 46

   * - Argument / option
     - Default
     - Behavior
   * - ``name`` (positional)
     - the whole wiki
     - Restrict scope to a subtree (must be a folder).
   * - ``--path``
     - the enclosing wiki root
     - Wiki root directory (see `Wiki root resolution`_).
   * - ``--depth``
     - none (unlimited)
     - Maximum tree depth; ``0`` means top-level entries only; a negative
       value is rejected.
   * - ``--desc`` / ``--no-desc``
     - ``--desc``
     - Show link descriptions, folded to one line each; the ``...``
       placeholder is hidden.
   * - ``--desc-limit``
     - the ``map.desc_limit`` setting, else untruncated
     - Character cap per description, truncated with the configured ellipsis;
       ``-1`` disables truncation. See :doc:`/configuration` for the ``map``
       settings block.
   * - ``--category``
     - none (no filter)
     - Show only entries in these comma-separated categories; an empty string
       shows uncategorized entries only. Folders show when they or a
       descendant match.
   * - ``--markdown`` / ``--no-markdown``
     - unset (show all)
     - Show only markdown pages, or only non-markdown files; folders are
       always shown.
   * - ``--words`` / ``--no-words``
     - ``--words``
     - Show word counts — ``(N)`` for a page, ``(page/tree)`` for a folder
       (its index over its whole subtree) — abbreviated with ``k``/``m``/
       ``b``/``t`` suffixes past a thousand and cached under ``.wiki/cache/``.
   * - ``--stat``
     - off
     - Print a one-line size summary (lines, chars, words) of the tree the
       same flags would render, instead of the tree — the cheap probe before
       dumping a large wiki.
   * - ``--entities``
     - off
     - List extracted entities from the derived retrieval v5 cache (mutually
       exclusive with ``--topics``; writes ``retrieval.v5.db`` even with
       ``--no-words``).
   * - ``--topics``
     - off
     - List corpus-weighted topics from the derived retrieval v5 cache
       (mutually exclusive with ``--entities`` and ``--entity``; writes
       ``retrieval.v5.db`` even with ``--no-words``).
   * - ``--entity``
     - none
     - Inspect mentions of one named entity from the derived retrieval v5 cache
       (mutually exclusive with ``--topics``; may be used alone or combined with
       ``--entities``; writes ``retrieval.v5.db`` even with ``--no-words``).
   * - ``--limit``
     - ``40`` (entities) / ``20`` (topics)
     - Maximum number of entities or topics to return (at least 1).
   * - ``--after`` / ``--before``
     - none
     - Include entity or topic mentions on or after ``--after`` / strictly
       before ``--before`` (ISO-8601 date or timestamp).
   * - ``--json``
     - off
     - Emit structured JSON for ``--entities``/``--entity`` (``entities`` and
       ``summary.entities``) or ``--topics`` (``topics`` and
       ``summary.topics``).

.. code-block:: console

   $ wiki map --depth 1
   guides/ (100/2.0k): Task-oriented guides.
     setup (100): How to set up the project.
   notes (100): Loose notes.
   topics/ (100/1.0k): Topic pages.
     example (100): An example page.

``wiki completion``
-------------------

.. code-block:: text

   wiki completion <shell>

Prints a completion script for ``bash``, ``elvish``, ``fish``, ``powershell``
or ``zsh`` on stdout. The script completes the public commands and their
options; the hidden commands are left out. Load it from the shell's
startup file:

.. code-block:: console

   $ echo 'eval "$(wiki completion bash)"' >> ~/.bashrc
   $ wiki completion zsh > "${fpath[1]}/_wiki"
   $ wiki completion fish > ~/.config/fish/completions/wiki.fish
