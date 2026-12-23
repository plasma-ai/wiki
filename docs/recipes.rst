Recipes
=======

Task-oriented walkthroughs for common wiki workflows. Each recipe is
self-contained and assumes the ``wiki`` CLI is installed (``uv tool install
plasma-wiki``). Run from anywhere inside the wiki — commands resolve the
enclosing wiki root automatically — or from the project directory when the
wiki sits at its default ``{cwd}/wiki/`` location; from anywhere else
(including the directory above a wiki placed with ``--path``), pass
``--path`` to name the root. See :doc:`/guide/getting-started` for a
first-run tour and :doc:`/cli/index` for every command's full option surface.

Stand up a wiki in an existing repository
-----------------------------------------

Initialize
~~~~~~~~~~

From the repository root, scaffold a wiki under ``{cwd}/wiki/``:

.. code-block:: console

   $ cd myproject
   $ wiki init
   Initialized wiki at: /home/user/myproject/wiki

The wiki is named after the project (the current directory) unless you pass a
name argument. ``wiki init`` creates the root ``_index.md``, seeds
``.wiki/settings.json`` (the file that declares the root — its contents spell
out the default settings so the knobs are discoverable), stages the
Obsidian config under ``.wiki/obsidian/`` and installs it into ``.obsidian/``,
and wires the git merge driver (see the next recipe).

To place the wiki elsewhere, pass ``--path``; the name then defaults to that
folder's name:

.. code-block:: console

   $ wiki init --path docs/notes
   Initialized wiki at: /home/user/myproject/docs/notes

To start with a stricter naming policy, seed settings at creation:

.. code-block:: console

   $ wiki init --settings '{"naming": {"validate": ["ascii", "identifier"], "allow": "-"}}'

``--settings`` takes a JSON object and is validated before anything is written;
see :doc:`/configuration` for every key. ``--quiet`` suppresses the progress
lines and hints; warnings and errors still print. Re-running ``wiki init`` on an existing wiki prints ``Wiki already
initialized at: <path>`` and changes nothing — in particular, ``--settings`` is
ignored once ``.wiki/settings.json`` exists, and a stderr line says so when
the file holds something else (``--settings was not applied: ...``).

Without network access, run ``OFFLINE_MODE=true wiki init``: the Obsidian
plugin download is skipped with a warning, and ``wiki config`` finishes the
setup later when you are online.

Adopt an existing folder of markdown
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

``wiki init`` pointed at a folder that already holds markdown sweeps the whole
tree the way ``wiki update`` does: every folder gains an ``_index.md``, every
bare page is adopted with fresh frontmatter (an authored H1 is preserved by
seeding ``title:`` from it), and every entry is linked into its parent index.
The sweep itself announces nothing — ``wiki init`` prints only its closing
line — so review what it did with ``wiki lint --full``, which names every
seeded placeholder and empty index (pass the same ``--path`` when running
from outside the wiki):

.. code-block:: console

   $ wiki init --path docs/notes
   Initialized wiki at: /home/user/myproject/docs/notes
   $ wiki lint --full --path docs/notes
   _index.md: Needs desc
   _index.md: Empty content
   guides/_index.md: Needs desc
   guides/_index.md: Empty content
   guides/setup.md: Needs desc
   No issues found (5 notes).

New indexes and adopted pages carry the ``desc: ...`` placeholder. Fill each
in — the frontmatter ``desc`` of a page is the source of truth for its link row
in the parent index — and ``wiki lint`` reports the remaining placeholders as
``Needs desc`` notes until you do. See :doc:`/guide/generation` for exactly
what the tool owns and rewrites.

Commit the scaffold
~~~~~~~~~~~~~~~~~~~

``wiki`` never commits anything. Commit the wiki root — the ``_index.md``
files, ``.wiki/settings.json``, and the staged ``.wiki/obsidian/`` template —
plus the ``.gitattributes`` lines the merge-driver wiring wrote. Two artifacts
need no attention: ``.wiki/cache/`` ships its own ``.gitignore`` and ignores
itself, and ``.obsidian/`` is materialized per machine — any clone rebuilds it
with ``wiki config``.

Keep formatters off the generated syntax
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

The ``***`` delimiter and ``[[wikilinks]]`` are load-bearing syntax, and
generic markdown formatters mangle both (rewriting ``***`` to ``---``,
backslash-escaping the brackets). ``wiki update`` repairs a mangled index and
``wiki lint`` names the damage signatures, but do not rely on the repair — pick
a lane. For mdformat, add the ``mdformat-wiki`` plugin (and remove
``mdformat-frontmatter`` if present — the two conflict):

.. code-block:: yaml

   - id: mdformat
     additional_dependencies: [mdformat-wiki]

For formatters with no plugin lane, exclude the wiki root instead — for
prettier, add it to ``.prettierignore``:

.. code-block:: text

   wiki/

Adopt the merge driver in a team repository
-------------------------------------------

Parallel edits to a wiki collide most often in ``_index.md`` files, where
``wiki update`` regenerates the link block on every run, and on the
``updated:`` stamps of pages two branches both edited. The bundled git merge
driver auto-resolves that generated churn so merges conflict only on authored
content. See :doc:`/guide/merge-driver` for the full mechanics.

Wire it once and commit
~~~~~~~~~~~~~~~~~~~~~~~

One team member runs ``wiki config`` (``wiki init`` does the same wiring) and
commits the result. The command registers the driver in the clone's local git
config, appends the index mapping to the repository root's
``.gitattributes``:

.. code-block:: text

   # Wiki index merge driver
   **/_index.md merge=wiki

and the page mapping to a ``.gitattributes`` in the wiki root, so Markdown
outside the wiki keeps git's own merge:

.. code-block:: text

   # Wiki page merge driver
   *.md merge=wiki

``wiki config`` writes both files in the working tree only — you stage and
commit them yourself — and skips a file entirely while it has uncommitted
changes. A stderr line names each file it skips and the mapping line it did
not add; commit the file and run ``wiki config`` again.

Once per clone
~~~~~~~~~~~~~~

The committed ``.gitattributes`` only *names* the driver; the driver command
itself lives in each clone's local git config. Every contributor therefore runs
``wiki config`` once after cloning:

.. code-block:: console

   $ wiki config
   Updated Obsidian config.

Without this step, ``_index.md`` merges silently fall back to git's plain text
merge. (``wiki config`` also refreshes the Obsidian integration; a failed
plugin download is a stderr warning, never a failure — the git wiring still
applies. See :doc:`/guide/obsidian`.)

Know what still conflicts
~~~~~~~~~~~~~~~~~~~~~~~~~

During a merge of an ``_index.md`` below a declared wiki root, the driver
normalizes the tool-owned surfaces — the ``name:`` and ``updated:`` frontmatter
keys (plus ``created:`` when both sides added the file independently) and the
generated link block — so they never conflict. Everything authored still gets a
normal three-way merge that can conflict: ``title:``, ``desc:``, ``category:``,
``tags:``, ``sources:``, and the content below the ``***`` delimiter. A page
the wiki manages merges as ordinary text after the driver settles both sides'
``updated:`` stamps (and an add/add ``created:``), so a difference in stamps
alone never conflicts. Any other file merges as ordinary text.

After a merge, run ``wiki update --check``, and ``wiki update`` when it
reports changes. The driver sets a clean merge's H1 from the merged
``title:`` and puts its rows in update's order, but some merges still leave
rows to regenerate, such as a row one side changed and the other deleted,
both sides changing one row, and a
conflict resolved by hand. The update regenerates them from the merged
filesystem.

Rename and restructure pages safely
-----------------------------------

Display names are path-derived: the tool owns each entry's ``name:``
frontmatter and rewrites the H1 to match the path. Renaming therefore means
*moving the file* — editing ``name:`` by hand is futile, because the next
``wiki update`` rewrites it back from the path. Authored fields (``title:``,
``desc:``, ``category:``, the body) travel with the file untouched.

Rename a page
~~~~~~~~~~~~~

Move the file, then update. The old link row in the parent index is now
broken; ``update`` prunes it as part of the rename (git carries the history,
so an accidental deletion is a revert away):

.. code-block:: console

   $ git mv topics/example.md topics/sample.md
   $ wiki update
   Pruned 1 broken link
   Added 1 new link
   Updated 2 files.

The moved page's ``name:`` and H1 are rewritten to the new path, and the
parent index gets a fresh row carrying the page's ``desc``. Until the sweep
runs, the stale row shows up everywhere: ``wiki map`` renders it ``(broken)``
and ``wiki lint`` reports ``Broken link [[topics/example|example]]``.

Move folders
~~~~~~~~~~~~

The same flow restructures whole subtrees — move the directory (its
``_index.md`` moves with it) and run ``wiki update`` from the wiki root, so
every affected index on both ends of the move is swept. Any brand-new
folder gains an ``_index.md`` with a ``desc: ...`` placeholder to fill in.

Fix prose cross-links
~~~~~~~~~~~~~~~~~~~~~

``wiki update`` regenerates *index* link blocks; it never rewrites
``[[wikilinks]]`` inside page prose. Find references to the old path and edit
them by hand:

.. code-block:: console

   $ wiki match '\[\[topics/example' --lines
   notes/related.md:10: See [[topics/example]] for the walkthrough.

Any you miss show up as ``Stale link [[topics/example]]`` notes the next time
``wiki lint`` runs (issues, if the wiki sets ``lint.strict``).

Link to files outside the wiki
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

Prose wikilinks may reach a source file, a config, or a sibling wiki's page
once the folder holding it is allowlisted in ``.wiki/settings.json``. Entries
are folder paths relative to the wiki root, climbing out of it with ``..``:

.. code-block:: json

   {
     "links": {
       "external": ["../src", "../manual"]
     }
   }

The links are read from the wiki root, like the entries, so an entry is the
literal prefix of every link it admits and one spelling names a file from
every page. In ``overview.md`` at the wiki root and in ``notes/meeting.md``
one folder down alike:

.. code-block:: markdown

   See [[../src/main.py]] and [[../manual/glossary|the glossary]].

A prefix-free target is read from the wiki root too and names something
inside it. List every link opening with ``./`` or ``../`` with ``wiki match``;
it over-reports (code samples where lint sees no link) and under-reports
(``[[..]]``, ``[[.]]``, an interior ``..`` segment, and a target padded with
spaces), so the notes and issues from ``wiki lint`` are the authoritative
list:

.. code-block:: console

   $ wiki match '\[\[\.\.?/' --lines
   overview.md:12: See [[../src/main.py]] and [[../manual/glossary|the glossary]].

``wiki lint`` accepts a link whose target — the file, its ``.md`` form, or a
folder — exists under a listed folder on this machine, and judges a target
inside another wiki by that wiki's own rules: a folder it indexes is the
``targets a folder, not a page (use [[../manual/guides/_index]])`` issue, as
at home. A prefixed link that lands inside the wiki is a hard issue, ``points
inside the wiki through './' or '../'``, naming the prefix-free form — as is
one that misses under a listed folder while the same text read from the
page's folder names something in the wiki (``[[../overview]]`` from
``notes/meeting.md``, meaning the in-wiki ``overview.md``); a missing target
under a listed folder is otherwise a ``Stale link`` note, suggesting the
root-relative spelling when the text read from the page's folder reaches a
listed file; a link under no listed folder is the hard issue ``points
outside every links.external folder (add '../docs' to links.external in
.wiki/settings.json to allow it)``, whatever is on disk; and an entry naming
no folder on this machine is noted once per run, its links unchecked. The
allowlist is a lint rule alone: ``wiki read ../src/main.py`` still fails
with ``Path is outside wiki root`` (read another wiki with ``wiki read
--path <its root>``), and ``wiki map`` never shows an external folder. In
Obsidian an external target lies outside the vault and shows unresolved; the
bundled Wiki Root Links plugin turns a click on it into a notice, or opens a
markdown target in the sibling wiki's own registered vault, and without the
plugin Obsidian reads the link from the note's folder — do not click it
there: Obsidian creates the missing target at that path. See
:doc:`/configuration` for the entry grammar and :doc:`/guide/obsidian` for
the plugin.

Preview before writing
~~~~~~~~~~~~~~~~~~~~~~

``wiki update --check`` is a dry run: it writes nothing, lists the files the
sweep would rewrite, and exits 1 while changes are pending. Run it between the
move and the real sweep to preview the rename:

.. code-block:: console

   $ wiki update --check
   Would prune 1 broken link
   Would add 1 new link
   Would update: topics/_index.md
   Would update: topics/sample.md

   2 files would change (run without --check to apply).

Audit a wiki with lint
----------------------

Run it
~~~~~~

.. code-block:: console

   $ wiki lint
   topics/sample.md: Needs desc
   topics/_index.md: Requires update
       @@ -11,7 +11,7 @@

        [[_index|..]]

       -[[topics/example|example]]: ...
       +[[topics/sample|sample]]: ...

        ***
   topics/_index.md: Broken link [[topics/example|example]]
   topics/sample.md: Requires update
       @@ -1,5 +1,5 @@
        ---
       -name: topics/example
       +name: topics/sample
        desc: ...
        tags: []
        sources: []
       @@ -7,6 +7,6 @@
        updated: 2026-01-01T00:00:00Z
        ---

       -# topics/example
       +# topics/sample

        Body.

   3 issues, 1 note.

``wiki lint`` exits 1 when issues are found and 0 when the wiki is clean.
Issues print to stdout; *notes* print to stderr and never affect the exit code.
Scope the audit to a subtree by passing a folder name (``wiki lint topics``),
and pass ``--count`` to condense the run to the closing summary alone.

Until ``wiki update`` runs, the dangling row shows up twice — as the
``Broken link`` issue and inside the index's ``Requires update`` diff, which
prunes it — and the renamed page reports its own pending ``name:``/H1 rewrite.

Read the output
~~~~~~~~~~~~~~~

Issues come in two flavors. Anything ``wiki update`` would rewrite reports as
``Requires update`` with an indented unified diff of the pending rewrite — run
``wiki update`` to clear the whole class at once. Update also creates missing
indexes (fill in each new ``desc:``), prunes index rows whose target is gone
or unindexable (excluded, gitignored, or symlinked), and repairs a mangled
``***`` delimiter. Everything else needs a human: names that violate the
naming policy, pages shadowed by a same-named folder, merge conflict markers
and leftover merge-repair hint comments, malformed frontmatter, frontmatter a
strict YAML reader rejects, truncated indexes, escaped wikilinks in page prose
and hyphen dangles or wrapped list
markers (formatter and line-wrap damage), descriptions missing their trailing
period, prose wikilinks naming a folder rather than its ``_index`` page (in
this wiki, or in another wiki a ``links.external`` folder admits), prose
wikilinks written with ``./`` or ``../`` that land inside the wiki (the
prefix-free form is the fix) or outside every ``links.external`` folder (the
entry to add is named), unparseable ``created:``/``updated:`` stamps, a
control character in a double-quoted ``name:``, ``title:``, ``desc:``, or
``category:`` (LaTeX whose backslashes YAML read as escapes), one of those
fields holding a YAML mapping or list, a
nested ``.wiki/settings.json`` declaring a foreign wiki root, dangling or
nested region markers, a missing or unfilled ``title:`` under
``titles.required``, and stale ``[[wikilinks]]`` in prose under
``lint.strict``.

Notes flag soft hygiene: placeholder (``...``) and oversized descriptions,
empty index content sections, CRLF line endings, control characters in
authored content (a page body or an index's text below ``***``), and stale
``[[wikilinks]]`` in prose (issues instead under ``lint.strict``). Every
target is read from the wiki root, so a stale note suggests the root-relative
form the author likely meant when one resolves: ``(use [[canonical]])`` for a
prefix-free slip, or the root-relative spelling of an allowlisted file for a
prefixed or absolute one.
Six environment notes ride along and count in the closing summary: a
``.gitattributes`` ``merge=wiki`` mapping with no ``merge.wiki.driver``
configured in the clone (the fresh-clone state — run ``wiki config``); index
files mapped to ``merge=wiki`` while the wiki's pages are not (the pages merge
as plain text — run ``wiki config`` and commit the file it writes); an
indexed path this machine's personal ``core.excludesFile`` ignores (its
generated row ships where the file cannot, so every other clone reds on a
broken link); a ``git check-ignore`` probe that fails inside the enclosing
repository (git missing or broken), so indexing proceeds unfenced; a
``links.external`` entry naming no folder on this machine (links into it go
unchecked); and any root-resolution diagnostic the command printed while
starting — a ``--path`` inside the wiki resolved upward to its root, a
missing ``.wiki/settings.json`` or root ``_index.md``, or an index chain
extending above the declared root. Settings warnings (a key or value
``.wiki/settings.json`` holds to no effect) count in the closing summary too
and print before the other notes; see :doc:`/configuration`.

Exempt intentional content
~~~~~~~~~~~~~~~~~~~~~~~~~~

A page that must *display* otherwise-flagged content — sample conflict markers,
stale-link examples — wraps those lines in a region that suppresses the
positional rules for just that span:

.. code-block:: markdown

   <!-- start: no-lint -->
   <<<<<<< example conflict marker, shown as documentation
   =======
   >>>>>>> theirs
   <!-- end: no-lint -->

Each marker stands alone on its line; a dangling or nested marker is itself a
lint issue, and a malformed pair suppresses nothing.

Gate it in CI
~~~~~~~~~~~~~

The pair of check modes makes a two-command gate — fail the build on generated
drift, then on structural issues:

.. code-block:: console

   $ wiki update --check && wiki lint --count

Both commands signal by exit code: ``update --check`` exits 1 while a sweep is
pending (like a formatter's check mode — nonzero is not an error), and ``lint``
exits 1 on issues, with notes never tipping the result. A command error — a
typo'd ``--path``, a bad subtree, a refused hook — exits 2 in both, so the gate
reports a broken configuration as itself rather than as pending drift.

Search and navigate from the terminal
-------------------------------------

Map the tree
~~~~~~~~~~~~

``wiki map`` prints an indented overview driven by the index link blocks —
entries appear in index order, with descriptions from the parent index and
cached word counts (``(page)`` for a page, ``(page/tree)`` for a folder):

.. code-block:: console

   $ wiki map --depth 1
   guides/ (100/2.0k): Task-oriented guides.
     setup (100): How to set up the project.
   topics/ (100/1.0k): Topic pages.
     sample (100): An example page.

Useful knobs: ``--depth N`` limits recursion (``0`` shows top-level entries
only); ``--no-desc`` and ``--no-words`` trim the annotations; ``--desc-limit N``
caps each description (``-1`` disables truncation; the ``map.desc_limit``
setting supplies the default); ``--category a,b`` filters to entries in those
categories (an empty string shows uncategorized entries only);
``--markdown``/``--no-markdown`` filters pages versus non-markdown files.
Before dumping a large wiki, size it first:

.. code-block:: console

   $ wiki map --stat
   100 lines, 5000 chars, 1000 words

The map reads the indexes, not the filesystem: a file not yet linked
in (update pending) does not appear, and an unindexed folder shows
``(unindexed)`` with no children.

Search content and frontmatter
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

``wiki match`` runs a regex in Python's ``re`` syntax over page bodies
(frontmatter excluded; the
H1 and an index's link block count as body). Default output is matching file
paths; ``--lines`` shows ``path:lineno: line`` and ``--lineno`` just
``path:lineno``:

.. code-block:: console

   $ wiki match 'parser' topics --lines -i
   topics/sample.md:10: The parser accepts one production per line.

Scope with a folder name argument, add ``-i`` for case-insensitive matching,
and ``-a``/``--all`` to include non-markdown files. ``--field``/``-f`` searches
the *values* of named frontmatter fields instead of the body:

.. code-block:: console

   $ wiki match -f desc,tags 'draft'
   topics/sample.md

Match follows the grep convention — a match exits 0, no match prints ``No
matches found.`` on stderr and exits 1, and an error (bad regex, no resolvable
wiki) exits 2 — so scripts branch on the exit code rather than parse output.

Use ranked search when relevance matters more than exact matching lines. The
first call builds a self-ignored SQLite FTS5 index; later calls incrementally
refresh changed, added, and removed Markdown pages before querying it:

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

Safe queries combine whitespace-separated terms with AND. Add ``--prefix``
for partial final terms, ``--tag <tag>`` for a frontmatter-tag filter, or
``--raw`` when the caller intentionally supplies FTS5 syntax.

Read entries
~~~~~~~~~~~~

``wiki read`` normalizes CRLF line endings to LF and adds no final newline.
An LF file round-trips byte-for-byte. A folder name resolves to its
``_index.md``. For a page, wiki appends ``.md`` to the name.

.. code-block:: console

   $ wiki read topics/sample
   $ wiki read guides

To check the match on line 10 above, read lines 8 through 12 of the file.
``--range`` counts from 1, includes both endpoints and counts frontmatter.

.. code-block:: console

   $ wiki read --range topics/sample 8:12

For large pages, slice the body by lines (``-l``), words (``-w``), or
characters (``-c``) — ``n:m``, ``n:``, or ``:m``, 0-indexed and half-open, one
unit at a time:

.. code-block:: console

   $ wiki read topics/sample --lines :10

A sliced read keeps the frontmatter above the slice and appends a trailing
newline. See :doc:`/guide/pages` for the page format the output reflects.
