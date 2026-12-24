Generation and Linting
======================

A wiki's index link blocks, frontmatter scaffolding, and path-derived names
are generated surfaces: the tool owns them, and ``wiki update`` regenerates
them from the filesystem whenever they drift. ``wiki lint`` is the read-only
counterpart — it reports every file ``update`` would rewrite and every problem
``update`` cannot fix. Together they form the maintenance loop: edit pages,
run ``wiki update`` to stitch the tree back together, run ``wiki lint`` to
find what still needs a human.

The boundary between generated and authored content — what belongs to the tool
above the ``***`` delimiter versus what you write below it — is described in
:doc:`/guide/pages` and :doc:`/guide/structure`. This page covers the two
commands that maintain that boundary. For the full command reference, see
:doc:`/cli/index`.

What ``wiki update`` regenerates
--------------------------------

``wiki update`` walks the wiki, computes the corrected form of every file, and
rewrites only the files that differ. It owns:

**Index link blocks.**
   Each folder's ``_index.md`` link block is synced with the filesystem: new
   pages, folders, and files gain link rows (seeded with the ``...``
   placeholder description), labels are refreshed (including ``[category]``
   prefixes read from child frontmatter), and rows are sorted — parent link
   first, then categorized entries, then uncategorized entries alphabetically.
   A folder with no ``_index.md`` gets one created, with a placeholder
   description for you to fill in — or create the folder deliberately with
   ``wiki new``, whose required ``--desc``/``--content`` land it
   lint-complete in one pass; its wiring is a scoped update of the parent
   subtree, so pending maintenance there lands in the same run (see
   :doc:`/cli/index`).

**Description propagation.**
   A page's frontmatter ``desc:`` is the source of truth for its link row in
   the parent index. When the index-side description has diverged, update
   overwrites it and warns, naming the page as the place to edit. Editing a
   description directly in a parent ``_index.md`` is therefore futile whenever
   the child page carries a real ``desc:`` — the next update puts the page's
   value back. Whitespace-only differences (wrapping) are tolerated and never
   rewritten. The one exception is the ``...`` placeholder: a child carrying
   it propagates nothing, so the row keeps whatever it has (a description the
   deleted-and-reminted page used to carry, say) and update reports nothing
   pending — the child's own ``Needs desc`` note is the signal, and filling
   the page's ``desc:`` in resumes propagation.

**Frontmatter repair.**
   On every page and index, update refreshes the tool-owned ``name:`` field
   from the file's path, fills a missing or blank ``desc:`` with the ``...``
   placeholder, stamps missing ``created:``/``updated:`` timestamps, removes
   an unset ``title:`` or ``category:`` line (blank or plain ``null``), drops
   stray blank lines, and enforces the canonical field order. Authored values
   — ``title:``, ``desc:``, ``category:``, ``tags:``, ``sources:``, and any
   custom keys — are preserved, and so are the comments on a field the
   repair fills or removes (``desc: # note`` becomes ``desc: ... # note``).
   Values are read the way a strict YAML reader reads them (a value continued
   on indented lines folds, a quoted value decodes, ``null # comment`` unsets
   like ``null``); a block a strict reader rejects still reads through the
   line grammar, as authored.

**Headings.**
   The H1 of every page and index is rewritten to the authored ``title:`` when
   one is set, else to the path-derived name. A page that has no H1 keeps
   none.

**Bare-page adoption.**
   A markdown page with no frontmatter gains a fresh block. An authored H1 is
   preserved by seeding ``title:`` from it; a page with no H1 gains the
   path-derived heading in its body instead. Each adoption is announced.

**Line endings.**
   Update converts CRLF line endings to LF, even when nothing else
   drifted. Files skipped because a repair would be unsafe keep their
   original line endings.

**Formatter-damage repair on indexes.**
   An index mangled by a generic markdown formatter — the ``***`` delimiter
   rewritten to a thematic break, wikilinks backslash-escaped — is repaired in
   place rather than having its link block duplicated. This repair applies to
   index structure only; escaped wikilinks in page prose are a human fix that
   ``wiki lint`` flags.

   If Wiki cannot tell where the listing ends and your prose begins, it
   warns and leaves the index alone. Check the rows against the child pages
   or the last committed index. Restore ``***`` on a line of its own before
   the overview. If a line such as ``---`` belongs inside a description,
   escape it as ``\---`` in the index row.

   A rule just below the heading can mark an empty listing. A row between
   that rule and a later ``***`` could be an example or the only description
   of a file or folder. Wiki checks the names on disk, including equivalent
   Unicode spellings. It warns even for a placeholder row if the child
   has no description of its own. If the row belongs in the listing, remove
   the first rule. If it is an example, replace the first rule with ``***``.
   Run ``wiki update`` and check the listing and overview in the diff.

**Tool housekeeping.**
   A missing ``.wiki/settings.json`` (the declared-root marker) is restored as
   ``{}`` — all defaults; custom settings are never reinvented — and a deleted
   ``.wiki/cache/`` directory is recreated, each with a notice. A missing
   settings file that git still holds is not restored: update refuses to run
   (below). If settings disappear during the run, restore the file before
   retrying. Update never replaces a policy it just read with defaults.

``wiki init`` runs the same sweep over any existing tree when it scaffolds a
wiki, and running ``wiki update`` after a git merge regenerates the merged
link rows — see :doc:`/guide/merge-driver`.

Running update
--------------

.. code-block:: console

   $ wiki update
   Created 1 new index (fill in its desc)
   Added 2 new links
   Updated 2 files.

The summary line (``Updated N file(s).`` or ``Nothing to update.``) closes the
narration on stderr, and a writing run prints nothing on stdout. Update exits
0 after a successful run — warnings such as skipped names or files do not
change the exit code. Reports describe changes that reached disk. If a
write fails, earlier files stay written. Correct the error and rerun
``wiki update`` to finish the sweep.

.. list-table::
   :header-rows: 1
   :widths: 22 14 64

   * - Argument / option
     - Default
     - Effect
   * - ``name`` (positional)
     - whole wiki
     - Restrict the sweep to a subtree. Must name a folder relative to the
       wiki root; a page name fails with ``Wiki folder not found``.
   * - ``--path``
     - resolved root
     - Wiki root directory. Defaults to the enclosing wiki root (the ancestor
       declaring ``.wiki/settings.json``, else the outermost ``_index.md``
       chain), else ``{cwd}/wiki/``.
   * - ``--check``
     - off
     - Dry run: report the files that would change without writing them.
   * - ``--full``
     - off
     - Print every narration line individually, in emission order.
   * - ``--count``
     - on (the effective default)
     - Print one line per narration category: its count, or a lone skip.
       Mutually exclusive with ``--full``.

One caveat on scoped runs: a category change on the page or index at the
scope's root cannot refresh its label in the *parent* index, because the
parent folder sits outside the scope. A whole-wiki run picks it up.

Broken links
~~~~~~~~~~~~

When an index row's target no longer resolves to an indexed entry, update
**prunes** the row, announcing each removal — the filesystem is the source of
truth, so a deleted target takes its row with it (git carries the history,
and a dangling row would otherwise trip every later merge). Until the sweep
runs, ``wiki map`` renders such rows as ``(broken)`` and ``wiki lint``
reports each one:

.. code-block:: console

   $ wiki update
   Pruned 2 broken links
   Updated 1 file.

A pruned row whose target is still on disk — as a symlink, under an
``exclude.patterns`` glob, or behind the enclosing repo's gitignore fence —
gets a cause line naming the exclusion beside the prune notice, so nobody
hunts for a deleted file that is not deleted.

Checking without writing
~~~~~~~~~~~~~~~~~~~~~~~~

``--check`` computes the same plan but writes nothing, listing each pending
file:

.. code-block:: console

   $ wiki update --check
   Would add 2 new links
   Would update: _index.md
   Would update: topics/_index.md

   2 files would change (run without --check to apply).

Like a formatter's check mode, it **exits 1 when changes are pending** and 0
(``Nothing to update.``) when the wiki is clean — a nonzero exit is not an
error, and a real error (an unresolvable wiki, a bad subtree) exits 2, so a
gate reading 1 as pending drift never mistakes a typo'd path for one.
Pending-action narration (create, adopt, restamp, add, prune, overwrite) uses
``Would ...`` wording, in the count lines and in the lines ``--full`` prints
(``Would adopt bare page: topics/sample.md``); the state-report categories —
skipped names and files, malformed frontmatter, truncated indexes — keep
their normal wording. A dry run performs no housekeeping either: it neither
restores a missing ``.wiki/settings.json`` nor reports it (the resolver's
stderr diagnostic covers the gap).

What update leaves alone
~~~~~~~~~~~~~~~~~~~~~~~~

Some states are skipped with a notice rather than rewritten, because a rewrite
would destroy authored content or race a concurrent editor:

- **A page whose frontmatter never closes** (opening ``---`` with no closing
  ``---``) is left untouched — update cannot tell frontmatter from body.
- **A frontmatter block that is not a mapping** (valid YAML, but a bare
  sentence or a list between the fences) is left untouched — it has no fields
  to repair, and appending fields under the text would leave a block no
  reader accepts.
- **A mapping whose keys are not column-0** ``key:`` **lines** (a flow mapping
  such as ``{name: x}``, a mapping indented as a whole, an explicit ``? key``)
  is left untouched the same way — the repair edits column-0 key lines, and
  has none to edit — as is a block whose repair would leave it rejected by a
  strict reader; ``wiki lint`` reports both as malformed frontmatter, and
  their fields still read through the parser.
- **An emptied or truncated index** (an ``_index.md`` with no closed
  frontmatter) is kept as-is rather than rebuilt; rebuilding would discard
  whatever authored content survives. Restore it from git, or delete it so
  the next update regenerates it from scratch.
- **Entries whose names violate the naming policy** are not linked into their
  parent index (see :doc:`/configuration` for the ``naming`` settings).
  A name containing a line break cannot supply a heading. If a folder path
  would break the link syntax, update skips its index.
- **A title, description or category that aliases** ``updated`` can make
  the proposed timestamp change the heading or a parent row on every run.
  Update leaves the file alone and warns. Give the field its own value.
- **Symlinked files and directories** are excluded from the walk entirely; an
  index row targeting one is named as a symlink skip rather than a broken
  link when its prune is announced.
- **Paths the enclosing git repository ignores** are excluded from the walk
  the same way ``exclude.patterns`` paths are: what the repo fences out of
  version control is not wiki content, so a script's stray output is never
  adopted, never gains a minted ``_index.md``, and never draws a parent link
  row. A wiki whose root and root ``_index.md`` both read as gitignored is
  exempt — the fence never empties a deliberately unindexed wiki.
- **Concurrent edits** are checked by reading each file again before writing
  it. If the contents changed or a symlink took the place of a page, index
  or enclosing folder inside the wiki, update skips the file. It publishes
  through the folder it opened for the last read. Changes to an existing
  file after this last read can still be overwritten. For a new index, update
  uses an exclusive rename or a hard link to claim the name. On filesystems
  that support neither, it checks the name again before an ordinary rename.
  Another writer can still create the file between that check and the rename.

When update refuses to run
~~~~~~~~~~~~~~~~~~~~~~~~~~

These conditions abort the whole sweep (write and ``--check`` alike, exit 2 —
the error code, never ``--check``'s pending-changes 1):

- **Merge conflict markers** in any in-scope file: the plan would read the
  markers as authored content and bake one conflict side into the rewrite.
  The error names every marked file; resolve the conflicts and rerun. A page
  that intentionally demonstrates conflict markers must wrap them in a
  ``no-lint`` region (below). See :doc:`/guide/merge-driver` for how index
  merges are auto-resolved in the first place.
- **A nested declared wiki**: a scope that sits inside, or sweeps across, a
  directory declaring its own ``.wiki/settings.json``. Nested wikis are
  unsupported, unless the nested root sits under an ``exclude.patterns``
  subtree — an excluded nested root drops out of the sweep entirely (see
  :doc:`/configuration`).
- **A legacy** ``_config/settings.json`` **layout**, refused with a migration
  message.
- **A lost settings file**: ``.wiki/settings.json`` is missing from the
  working tree while git still holds it, in the ``HEAD`` commit or in the
  index. The sweep would run on default settings and adopt every page the
  file's ``exclude.patterns`` kept out, so the error says to restore the
  file from git. ``wiki new``, ``wiki lint``, ``wiki config`` and a
  ``wiki init`` that scaffolds refuse alike; see :doc:`/configuration`.

What ``wiki lint`` checks
-------------------------

``wiki lint`` reads the whole scope, computes the same plan update would, and
reports two kinds of problem — without writing anything:

- **Issues** (stdout): drift that update would rewrite, plus everything update
  *cannot* fix. Any issue makes lint **exit 1** — and nothing else does: a
  command error exits 2, so 1 always means exactly "issues found".
- **Notes** (stderr): soft advisories — unauthored descriptions, stale prose
  links (issues under ``lint.strict``), a ``links.external`` entry naming no
  folder on this machine,
  pending CRLF normalization, an unconfigured merge driver in a fresh clone,
  pages left out of the merge driver's mapping.
  Notes **never affect the exit code**. A note kind that repeats condenses to
  one count line (``12 indexes have empty content``) unless you pass
  ``--full``.

.. code-block:: console

   $ wiki lint
   topics/example.md: Needs desc
   guides/: Missing index
   topics/_index.md: Requires update
       @@ -8,3 +8,5 @@
        [[topics/example|example]]: An example page.
       +
       +[[topics/other|other]]: ...

   2 issues, 1 note.

After the walk, lint prints notes to stderr and issues to stdout.
By default it condenses repeated notes. Use ``--full`` to see each note.

Every issue line begins with the root-relative path. The output is prose for
humans; a script must branch on the exit code (0 clean, 1 issues found,
2 error) or read ``wiki lint --json`` — one JSON document on stdout with
every finding severity-tagged and typed (a machine ``kind`` plus per-kind
payload fields beside the rendered ``text``) — never classify findings by
scraping the streams: a stderr note is not a blocking issue.

.. list-table::
   :header-rows: 1
   :widths: 22 14 64

   * - Argument / option
     - Default
     - Effect
   * - ``name`` (positional)
     - whole wiki
     - Restrict the check to a subtree (a folder, as for update).
   * - ``--path``
     - resolved root
     - Wiki root directory (resolved as for update).
   * - ``--full``
     - off
     - Print every note line instead of one count line per repeated note
       kind.
   * - ``--count``
     - off
     - Print only the closing summary (``N issue(s), M note(s).``). Mutually
       exclusive with ``--full``.
   * - ``--json``
     - off
     - Emit one machine-readable JSON document on stdout instead of the prose
       report; same exit codes. Mutually exclusive with ``--full``/``--count``.

Both commands condense by default and list every line under ``--full``, but
lint condenses only its notes: every issue prints unless you pass
``--count`` — issues are lint's product.

Out-of-date files
~~~~~~~~~~~~~~~~~

Lint reports each pending repair as ``<path>: Requires update`` followed by
an indented unified diff. It compares the file byte for byte with the plan
before update applies the final write-time stamp. A file that needs only a
new stamp because of a hand edit since its last commit (below) appears in
``update --check`` alone. The diff breaks lines on newlines alone, as the
file does. A change only to the file's final newline reports as
``Requires update (final newline differs)``. A bare page
(no frontmatter) is additionally named — ``Bare page (no frontmatter); update
will adopt it`` — so the pending adoption is legible without reading its diff.

The fix for every out-of-date file is the same: run ``wiki update``.

Problems update cannot repair
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

The remaining issues need a human (or a different command). Each message and
its meaning:

``Missing index``
   The folder has no ``_index.md``. Update creates it.

``Invalid folder name: <rule>`` / ``Invalid page name: <rule>``
   The name violates the naming policy (see :doc:`/configuration`); update
   skips the entry rather than linking it. Rename the file or folder. An
   invalid root display name reports as ``Invalid wiki name '<name>':
   <rule>`` on the root index.

``Shadowed by folder <name>/``
   A page and a folder share a name; ``wiki read`` resolves directory-first,
   so the page is unreachable by name. Rename one of them.

``Merge conflict markers``
   The file carries ``<<<<<<<``/``>>>>>>>`` lines; update refuses the whole
   sweep until they are resolved. The file's drift diff is suppressed while
   the markers stand.

``Leftover merge repair hint; delete the hint comment line``
   An ``_index.md`` still carries a hint the merge driver planted for the
   hand-resolution (see :doc:`/guide/merge-driver`). Landing inside the
   frontmatter it reads as an authored key that update carries forward, so
   delete the line.

``Malformed frontmatter (no closing ---)``
   A page's frontmatter block never closes; update leaves the file untouched.
   Close the block by hand.

``Malformed frontmatter (keys are not column-0 key: value lines)`` / ``Malformed frontmatter (its repair would break the YAML)``
   A mapping the byte-level repair cannot edit — a flow mapping, a mapping
   indented as a whole, an explicit ``? key``, an alias used as a key, a
   merge key, two keys on one line — or a block whose repair (the
   ``updated:`` re-stamp included) would leave a strict reader rejecting it
   or would land its fields inside a quoted value, such as an anchored
   ``name:`` with an alias of it below or a ``name:`` line inside a quote
   left open above it and closed below; update leaves the file untouched and
   the parser still reads the fields it can. Rewrite the block as plain
   ``key: value`` lines. (A block that is valid YAML but not ``key: value``
   pairs — a bare sentence, a list — draws update's ``Malformed frontmatter
   (not a key: value mapping)`` notice and lint's ``Invalid YAML
   frontmatter`` issue below.)

``Invalid YAML frontmatter (line N): <reason>; <advice>``
   A strict YAML reader rejects the block — an unquoted ``': '`` inside a
   one-line value, a value ending in ``:``, a duplicate key, a control
   character, a backslash escape a double-quoted value cannot decode, a key
   that is not a scalar, or a body that is not ``key: value`` pairs — so
   Obsidian and any YAML library lose every field, while the wiki
   still reads the block through its line grammar (or, for a body that is not
   a mapping, leaves it untouched). The advice names the cause: a parse error
   (``a strict reader drops the whole block, so quote or rewrite the value``),
   a bad backslash escape in a double-quoted value, such as the ``\(`` of
   ``"\(p\)"`` or the ``\x`` of ``"$\xi$"`` (``a backslash starts an escape
   inside double quotes, so write LaTeX in single quotes or a block scalar, or
   double each backslash``),
   a duplicate key (``a strict reader rejects the block or keeps the last
   copy, the wiki reads the first``), a key that is not a scalar (``the wiki
   reads the block by its line grammar alone``), or a body that is not a
   mapping (``no strict reader finds key: value pairs in it``). Quote the
   value, requote the LaTeX, drop the duplicate, or rewrite the block.

``Control character in <field> (line N): <characters>; <advice>``
   A double-quoted ``name:``, ``title:``, ``desc:``, or ``category:`` holds a
   control character: a C0 control (a tab and a line break included), DEL,
   U+0085, U+2028, or U+2029. YAML reads a backslash inside double quotes as
   an escape, so LaTeX typed there decodes — ``\theta`` opens with a tab,
   ``\nu`` with a line break, ``\frac`` with a form feed — and update copies
   the result into the H1 and the parent index's row. Each character is named
   once by its code point, with the one-letter escape that spells it where it
   has one (``U+000C (\f)``); N is the field's key line. The advice is ``a
   backslash starts an escape inside double quotes, so write LaTeX in single
   quotes or a block scalar, or double each backslash``. The decoded value is
   what is judged, so a control character typed raw between the quotes — a
   tab, or the line break a blank line inside a multi-line value folds to —
   draws the same finding and the same advice, though no backslash wrote it.
   An escape that decodes to text (``\u00e9``, ``\"``) is not reported, and
   neither are the generated copies: the finding stands once, on the file that
   holds the field. Typed ``control_character`` in ``--json``, with ``path``,
   ``field``, ``line``, and ``characters`` (the code points) fields.

``Mapping or list in <field> (line N): a strict reader finds no text there, so quote the value or write it as a >- block``
   A ``name:``, ``title:``, ``desc:``, or ``category:`` whose value YAML reads
   as a mapping or a list: an indented ``Key: value`` line under a bare
   ``desc:``, a ``title: [Draft]``, a ``category:`` over ``- item`` lines.
   The block is valid YAML, so it is not an ``Invalid YAML frontmatter``
   issue; update writes the field's source lines, joined, into the H1 and the
   parent index's row, while Obsidian and any YAML library read a collection.
   N is the field's key line. Quote the value, or write it as a block scalar.
   A field that is a list by design (``tags:``, ``sources:``) is not judged.
   Typed ``nonscalar_field`` in ``--json``, with ``path``, ``field``, and
   ``line`` fields.

``Empty or truncated index (no frontmatter); restore it from git or delete it to rebuild``
   An emptied or truncated ``_index.md``; update keeps it as-is. Restore or
   delete it.

``Nested wiki root (declared by .wiki/settings.json); update refuses to sweep across it``
   A subdirectory declares its own wiki root. Remove the nested marker or
   move the tree out.

``Escaped wikilinks: likely formatter damage (keep generic markdown formatters off the wiki; see README)``
   Backslash-escaped ``[[`` brackets — the signature of a generic markdown
   formatter run over the wiki. Update repairs index structure, but escaped
   links in page prose must be fixed by hand.

``Index missing *** delimiter``
   The generated/authored boundary is gone; when a ``---``-style thematic
   break stands in its place, the message names likely formatter damage.
   Update repairs the index when it can identify the boundary.

``Ambiguous index delimiter``
   A thematic break makes the end of the listing unclear. Check the rows
   on either side of the break. Restore the ``***`` delimiter and remove
   any stray rule or escape a break inside a description before running
   ``wiki update``.

``Hyphen dangle (line N)`` / ``Wrapped list marker (line N)``
   Hand-wrapping artifacts: a line break inside a hyphenated word, or a
   wrapped continuation line that renders as a phantom list item. Rejoin the
   wrapped line.

``Missing period in desc`` / ``Missing period in [[target|label]]``
   An authored description must end in a period. (A description propagated
   from a child page is exempt here — its drift shows up in the diff
   instead.)

``Unparseable created: stamp '<value>'`` (likewise ``updated:``)
   The timestamp does not parse under the configured ``timestamp.format``.
   Changing the format requires rewriting existing stamps by hand; the
   message says so. A stamp that parses is never judged for freshness — the
   fields are tool-owned.

``Broken link [[target|label]]``
   A generated-index row whose target no longer exists. Run ``wiki update``
   to prune it, or restore the target. A target that still exists as a
   symlink reports as ``Link [[target|label]] targets a symlink; symlinked
   files are not indexed`` instead; one under an ``exclude.patterns`` glob or
   the enclosing repo's gitignore fence is likewise named with its cause.

``Link [[target]] targets a folder, not a page (use [[target/_index]])``
   A prose wikilink naming a folder rather than the folder's index page.
   The link renders but does not resolve when followed; append ``/_index``
   (an anchor suffix rides along, and a target reports once per file).
   Only a folder the walk reaches is flagged — a dot-prefixed, symlinked,
   or ``exclude.patterns`` segment keeps its whole subtree out of the
   index, leaving nothing to name. The same issue covers a folder that
   another wiki indexes, reached through a ``links.external`` folder and
   judged by that wiki's own settings — ``Link [[../manual/guides]] targets a
   folder, not a page (use [[../manual/guides/_index]])`` (see
   :doc:`/configuration`).

``Link [[target]] points inside the wiki through './' or '../' (use [[canonical]])``
   A prose wikilink written with a ``./`` or ``../`` segment that lands
   inside the wiki. Every target is read from the wiki root, and a target
   carrying such a segment must leave the wiki; the in-wiki form is
   prefix-free, so the message names it: a page by stem, an indexed
   folder's ``_index`` page, or the bare path of a raw file or unindexed
   folder — ``[[./overview]]`` names ``(use [[overview]])``, and the wiki
   root itself always names ``_index``. When nothing exists at the root
   reading, the same text read from the page's folder is tried, so
   ``[[./sibling]]`` from ``notes/`` beside ``notes/sibling.md`` names
   ``(use [[notes/sibling]])``; with nothing to name either way, the ``(use
   ...)`` tail is omitted. The same issue covers a ``./`` or ``../`` link
   that lands under a listed ``links.external`` folder and misses there
   while the same text read from the page's folder names anything in the
   wiki — a page, a file, or a folder — since the author meant that in-wiki
   target: the folder-relative slip ``[[../overview]]`` from a nested page,
   meaning the in-wiki ``overview.md``, is this issue with ``(use
   [[overview]])`` as its fix, and under no listed folder it is the ``points
   outside`` issue below. An anchor and alias ride along, and a target
   reports once per file. Typed ``relative_link`` in ``--json``, with
   ``path``, ``target``, and (when a fix resolves) ``canonical`` fields.

``Link [[target]] points inside the wiki through an absolute path (use [[canonical]])``
   A prose wikilink whose target is an absolute path to something inside
   the wiki. An in-wiki target has one spelling, the prefix-free form every
   clone reads alike, and an absolute path spells this machine's layout, so
   the message names the prefix-free form as the ``relative_link`` issue
   does — a page by stem, an indexed folder's ``_index`` page, or the bare
   path of a raw file or unindexed folder — and omits the ``(use ...)`` tail
   when nothing exists there. An anchor and alias ride along, and a target
   reports once per file. Typed ``absolute_link`` in ``--json``, with
   ``path``, ``target``, and (when a fix resolves) ``canonical`` fields. An
   absolute target outside the wiki is never live and draws the stale note.

``Link [[target]] points outside every links.external folder (add '<folder>' to links.external in .wiki/settings.json to allow it, or use [[canonical]])``
   A prose wikilink written with a ``./`` or ``../`` segment that lands
   outside the wiki and under no ``links.external`` folder — whatever is on
   disk: the verdict reads the link text and the settings, nothing else.
   The ``add`` clause names the entry that would admit the link, spelled
   relative to the wiki root: the target itself when a folder is there, else
   the target's folder. A file, FIFO, or socket on the path can never become
   a folder, so the entry is the folder above it — ``[[../src/main.py/x]]``
   with a file at ``../src/main.py`` names ``(add '../src' ...)`` — while an
   absent folder keeps its own spelling. The clause is omitted for an entry
   the policy would refuse: the filesystem root itself (a target that is the
   root, or a file or absent name directly under it, whose folder is the
   root), a folder that resolves inside the wiki through a symlink alias, or a
   folder name carrying a NUL or a backslash. The ``use`` clause names what
   the same text read from the page's folder reaches: the prefix-free form of
   an in-wiki target (the folder-relative slip ``[[../overview]]`` from
   ``notes/deep.md`` names ``(use [[overview]])``), or the root-relative
   spelling of a file under a listed folder (``[[../../src/main.py]]`` from
   ``notes/meeting.md``, one ``..`` too many, names ``(use
   [[../src/main.py]])``); with neither clause the ``(...)`` tail is omitted.
   Add the entry to allow the link, or put the reference in backticks. An
   anchor and alias ride along, and a target reports once per file. Typed
   ``outside_link`` in ``--json``, with ``path``, ``target`` (the bare target
   as written, anchor kept, alias absent — the alias rides only in the prose),
   and, when present, ``folder`` (the entry) and ``canonical`` (the ``use``
   form) fields.

``Nested '<!-- start: no-lint -->' (line N)`` / ``Dangling '<!-- start: no-lint -->' (line N)`` / ``Dangling '<!-- end: no-lint -->' (line N)``
   A malformed region directive (below): a second start inside an open
   region, a start never closed (N is the start's line), or an end with no
   open start. A malformed pair suppresses nothing.

``Missing title (author a value)``
   Only under ``titles.required`` (see :doc:`/configuration`): the file's
   ``title:`` is absent, blank, or the seeded ``null`` placeholder.

``Stale link [[target]]``
   Only under ``lint.strict`` (see :doc:`/configuration`): the stale-link
   note below, reported as an issue with the same line and fix.

``.wiki/settings.json: unknown key '<key>' (ignored)``
   The settings file holds a key the wiki does not know, so it sets nothing:
   a misspelled key leaves its policy off. The key is a dotted path inside a
   block (``exclude.pattern``). Fix or remove the key. Listed ahead of the
   pages' issues, in file order, whatever the scope. Typed
   ``unknown_settings_key`` in ``--json``, with ``path`` (the settings file)
   and ``key`` fields. ``wiki update`` and ``wiki new`` print the same line
   as a warning and go on (see :doc:`/configuration`).

Soft notes
~~~~~~~~~~

Notes print to stderr and are counted in the summary, but a wiki with only
notes is clean — lint exits 0.

.. list-table::
   :header-rows: 1
   :widths: 45 55

   * - Note
     - Meaning
   * - ``<path>: Needs desc``
     - The ``desc:`` is still the ``...`` placeholder; author one.
   * - ``<path>: Desc is N chars; keep descs under 500``
     - The description is oversized; length is author judgment, not
       structure.
   * - ``<path>: Empty content``
     - An index's user-content section below ``***`` is empty.
   * - ``<path>: CRLF line endings; update will normalize``
     - The next writing update rewrites the file to LF.
   * - ``<path>: Control character in content (line N): <character>``
     - Authored content — a page's body, or an index's text below ``***`` —
       holds a C0 control character other than a tab or a line break, or
       DEL: typically what is left of LaTeX once a tool decoded a backslash
       escape (a form feed where the ``\f`` of ``\frac`` stood). One note per
       file names the first line and its character by code point
       (``U+000C``); when the file holds more, the line ends ``, the first
       of M``. Code samples are scanned too. Generated text — a page's H1,
       an index's link rows — is not: a control character there is copied
       from a frontmatter field and reported on the file that holds the
       field (``Control character in <field>``, above). It stays a note
       under ``lint.strict``. Typed ``content_control_character`` in
       ``--json``, with ``path``, ``line``, ``character``, and ``count``
       fields.
   * - ``<path>: Stale link [[target]]``
     - A ``[[wikilink]]`` in authored prose points at nothing — inside the
       wiki for a prefix-free target, or under a ``links.external`` folder
       present on this machine for a ``./`` or ``../`` target (see
       :doc:`/configuration`); an absolute target that leaves the wiki is
       never live. The note
       names the fix when one reading resolves: for a prefix-free target
       whose folder-relative reading lands on something real inside the
       wiki, its root-relative form — ``(use [[canonical]])``: a page by
       stem, an indexed folder's ``_index`` page, or the bare path of a raw
       file or unindexed folder; for a prefixed target that misses only by
       a trailing slash, the same path without it — ``(use
       [[../docs/guide]])``; for an absolute target, or a prefixed one
       whose text read from the page's folder reaches a real file under a
       ``links.external`` folder, that file's root-relative spelling —
       ``(use [[../src/main.py]])``.
       Prose links are soft because pages come and go — the generated link
       block's broken-link check is the hard surface — unless the wiki sets
       ``lint.strict``, which makes each one a hard issue (above). A target
       notes once per file, however often the prose repeats it.
   * - ``<path>: indexed, but this machine's git ignores it (<source>:<line> '<pattern>'); its generated row ships where the file cannot, so every other clone reds on a broken link``
     - The gitignore fence reads only the repository's own rules (pinned, so
       indexing is identical on every clone), but the named ignore rule —
       typically a personal ``core.excludesFile`` pattern — stops this
       machine's ``git add`` from tracking the file, so its generated row
       would be committed without it. Drop the rule, or keep the path out of
       the index with ``exclude.patterns``. Only emitted inside a git
       repository.
   * - ``.gitattributes maps merge=wiki but merge.wiki.driver is not configured; run `wiki config` to register the driver (index and page merges fall back to a plain text merge until then)``
     - A fresh clone carries the committed ``.gitattributes`` map but not the
       per-clone ``merge.wiki.driver`` config, so git text-merges
       ``_index.md`` files and pages until ``wiki config`` registers the
       driver (see :doc:`/guide/merge-driver`).
   * - ``.gitattributes maps _index.md files to merge=wiki but not the wiki's pages; run `wiki config` to map them (pages merge as plain text, and conflict on their updated: lines, until then)``
     - Git maps the root ``_index.md`` to the merge driver but not a page in
       the wiki root: the repository root's ``.gitattributes`` holds
       ``**/_index.md merge=wiki`` and nothing maps the wiki's ``*.md``
       files, typically because the wiki root has no ``.gitattributes`` of
       its own. Two branches that both ran ``wiki update`` on a page then
       conflict on its ``updated:`` line. ``wiki config`` writes the missing
       file; commit it. A page mapped by any file counts, the repository
       root's included. A wiki with no ``merge=wiki`` mapping at all, a wiki
       the repository ignores, and a wiki outside a repository draw no note.
       Typed ``page_merge_unmapped`` in ``--json``, with no ``path``.
   * - ``links.external entry '<folder>' names no folder on this machine; links into it are not checked``
     - A ``links.external`` entry names a folder absent from this clone (a
       sibling checkout missing from a partial clone) or names a file
       rather than a folder. Lint notes it once per run, links or none, and
       skips every link into it — neither live nor stale — so a stale link
       under it stays invisible on this machine. An environment condition:
       nothing in the wiki needs to change. Typed ``link_folder_missing`` in
       ``--json``, with a ``folder`` field and no ``path``.
   * - ``Gitignore fence unavailable: `git check-ignore` failed inside the enclosing repository (is git installed?); indexing proceeds unfenced, so paths the repository ignores are adopted``
     - A ``.git`` directory encloses the wiki root but ``git check-ignore``
       could not run (git missing or broken), so the walk proceeds without
       the gitignore fence and adopts paths the repository ignores.
   * - ``.wiki/settings.json: exclude.patterns entry '<pattern>' starts or ends with a space (the space is part of the pattern)``
     - The pattern is matched as written, so it excludes only a name that
       carries the space: remove the space to exclude the name beside it.
       Printed before the other notes, after any resolver diagnostic, in
       file order. Typed ``settings_warning`` in ``--json``, with ``path``
       (the settings file), ``key`` (``exclude.patterns``) and ``reason``
       fields (see :doc:`/configuration`).
   * - ``.wiki/settings.json: naming.leading_digits is false without 'identifier' in naming.validate (it has no effect)``
     - The flag only narrows the ``identifier`` rule, so without that rule a
       name that opens on a digit still passes: add ``identifier`` to
       ``naming.validate``, or drop the flag. A ``settings_warning`` with
       the ``key`` ``naming.leading_digits``.
   * - resolver diagnostics (``resolver_notice`` in ``--json``)
     - Emitted by wiki-root resolution before the walk, prefixed with the
       absolute root rather than a root-relative path: an upward resolution
       into an enclosing root (``<path>: inside the wiki at <root>; using
       that root``), a missing settings marker (``.wiki/settings.json
       missing; restore it from git, or run `wiki update` to recreate it
       with default settings``), a declared root missing
       its ``_index.md`` (``restore it from git or run `wiki update` to
       rebuild it``), or an ``_index.md`` extending above the declared root.
       They stream to stderr as resolution runs and join the note count and
       the ``--json`` document as typed rows.

Suppressing positional checks: ``no-lint`` regions
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

A region directive wraps lines that intentionally contain lint-triggering
text — conflict-marker samples, escaped-bracket examples, deliberately
wrapped lines:

.. code-block:: markdown

   <!-- start: no-lint -->
   A demonstration line with escaped \[\[brackets]] that lint must not flag.
   <!-- end: no-lint -->

Each marker stands alone on its line. The region suppresses the positional
rules — conflict markers, escaped wikilinks, wrap mangles, stale-link notes,
control-character notes, outside-link, directory-link, relative-link and
absolute-link issues — for the wrapped lines only; file-level checks are
unaffected. Content inside fenced or inline code is already masked, so those
code samples need no region — except for the control-character note, which
scans code too. The link
rules — the stale-link notes, the outside-link, directory-link, relative-link
and absolute-link issues — also skip a wikilink inside an HTML comment or an
indented code block, so a link sample in either needs no wrapping; the
escaped-wikilink and wrap-mangle checks do not mask those, so an
escaped-bracket sample or a deliberately wrapped line in a comment or indented
block still does. A nested or dangling marker is itself a hard issue, and a
malformed pair suppresses nothing. Conflict markers in particular *must* be
wrapped: the scan that makes update refuse the sweep deliberately looks inside
code fences (a real conflict can land there), so only a ``no-lint`` region
sanctions them.

Update narration reference
--------------------------

Update's narration streams to stderr. By default each category of change
condenses to one count line; ``--full`` prints every event individually, in
emission order (e.g. ``New link: [[topics/example|example]] in
topics/_index.md``). The condensed lines and what they mean:

.. list-table::
   :header-rows: 1
   :widths: 52 48

   * - Count line (default narration)
     - What happened
   * - ``Created N new indexes (fill in their descs)``
     - Missing ``_index.md`` files were created, each with a placeholder
       description to author.
   * - ``Adopted N bare pages (frontmatter added)``
     - Frontmatterless pages gained a fresh block; an authored H1 is
       preserved as a seeded ``title:``.
   * - ``Restamped N files edited since their stamps``
     - Tracked files edited by hand since their last commit, their
       ``updated:`` still the committed one, were restamped (see
       *Stamps follow hand edits* below).
   * - ``Added N new links``
     - New entries were linked into their parent indexes with ``...``
       placeholder descriptions.
   * - ``Pruned N broken links``
     - Rows whose targets no longer resolve to an indexed entry were
       removed.
   * - ``Overwrote N link descs (page frontmatter descs win)``
     - Diverged index-side descriptions were replaced by the child pages'
       ``desc:`` values; edit the page, not the index.

A skip changes no file, so its line is the only record of what was skipped.
One skip of a kind prints its own line, which names the file. Two or more
print the kind's count line, and the narration then ends with ``Run with
--full to list each line.``

.. list-table::
   :header-rows: 1
   :widths: 36 30 34

   * - One skip
     - Two or more
     - What happened
   * - ``Skipping <path>: invalid name (<rule>)``
     - ``Skipped N invalid names``
     - Entries violating the naming policy were left unlinked.
   * - ``Skipping <path>: changed during update; re-run `wiki update```
     - ``Skipped N concurrently-edited files (re-run `wiki update`)``
     - Files changed while update was planning; re-run to converge.
   * - ``Malformed frontmatter (<reason>) in <path>``
     - ``N files with malformed frontmatter``
     - Left untouched; the reason says what to fix — close an unclosed block
       by hand, rewrite a body that is not ``key: value`` pairs or a flow or
       indented mapping as column-0 ``key: value`` lines, or remove the alias
       the repair would break.
   * - ``Empty or truncated index (no frontmatter) in <path>; restore it from
       git or delete it to rebuild``
     - ``N empty or truncated indexes (restore from git or delete to rebuild)``
     - Left untouched; restore or delete.

The note for an indexed path this machine's git ignores condenses the same
way. One path prints its line (``<path>: indexed, but this machine's git
ignores it (<source>:<line> '<pattern>'); its generated row ships where the
file cannot, so every other clone reds on a broken link``). Two or more print
``N indexed paths this machine's git ignores; their rows ship where the files
cannot``, the count line ``wiki lint`` prints for them.

``wiki new`` narrates its sweep the same way. It takes no ``--full``, so its
pointer names a dry run: ``Run `wiki update --check --full` to list each
line.`` A dry run writes nothing, so it never skips a file edited during a
run: that count line alone draws no pointer from ``wiki new``, and the line
itself says to re-run ``wiki update``.

Under ``--check`` the pending-action categories read ``Would create ...``,
``Would add ...``, ``Would prune ...``, and so on; the skips keep their
wording. The lines ``--full`` prints for a change follow the run the same
way:

.. list-table::
   :header-rows: 1
   :widths: 50 50

   * - ``--full`` line
     - Under ``--check``
   * - ``New index: <path> (fill in its desc)``
     - ``Would create index: <path>``
   * - ``Adopted bare page: <path> (frontmatter added)``
     - ``Would adopt bare page: <path>``
   * - ``Adopted bare page: <path> (frontmatter added; title: seeded from its
       H1)``
     - ``Would adopt bare page: <path> (would seed title: from its H1)``
   * - ``Restamped <path>: edited since its updated: stamp``
     - ``Would restamp <path>: edited since its updated: stamp``
   * - ``New link: [[target|label]] in <path>``
     - ``Would add link: [[target|label]] in <path>``
   * - ``Pruned link: [[target|label]] from <path>``
     - ``Would prune link: [[target|label]] from <path>``
   * - ``Overwrote desc: [[target|label]] in <path> (the page frontmatter
       desc wins; edit it in <page>)``
     - ``Would overwrite desc: [[target|label]] in <path> (the page
       frontmatter desc wins; edit it in <page>)``

A few notices have no category and always print verbatim, even in condensed
mode:

- ``Link targets a symlink: [[target|label]] in <path> (symlinked files are
  not indexed)`` — likewise the excluded-path and gitignored-path cause
  lines beside a prune
- ``.wiki/settings.json: unknown key '<key>' (ignored)`` — a settings
  warning, printed before the other notes and after any resolver diagnostic,
  as are the ones for an ``exclude.patterns`` entry that starts or ends with
  a space and for a ``naming.leading_digits`` that has no effect (see
  :doc:`/configuration`)
- ``Restored missing .wiki/settings.json ({} -- all defaults)``
- ``Recreated .wiki/cache/ (derived counts cache)``
- ``Gitignore fence unavailable: `git check-ignore` failed inside the
  enclosing repository (is git installed?); indexing proceeds unfenced, so
  paths the repository ignores are adopted``

Idempotency and safety of re-running
------------------------------------

Both commands are safe to run at any time, as often as you like:

- **Update converges.** It writes only files whose corrected content differs
  byte-for-byte from disk; an immediate second run reports ``Nothing to
  update.`` The only exception is a concurrently-edited file, which is
  skipped with a notice — the next run picks it up.
- **Timestamps never churn.** ``updated:`` is re-stamped only on a real
  content change — a write update makes, or a hand edit (below); a would-be
  timestamp-only difference never triggers a write, and a rewrite forced
  solely to normalize CRLF endings does not re-stamp. Re-running update on a clean wiki changes nothing, including the
  stamps.
- **Stamps follow hand edits.** Inside a git repository, a tracked file whose
  text differs from HEAD while its ``updated:`` still reads as HEAD's was
  edited after it was stamped, so update re-stamps it as it would its own
  write, names it (``Restamped <path>: edited since its updated: stamp``),
  and ``update --check`` lists it; lint does not. A difference in line
  endings or file mode alone is no edit. A stamp names a period at the
  configured format's resolution — a second by default, a day under a
  date-only format — and a file last modified within its stamp's period, or
  within a minute after the stamp, counts as stamped: a write in that period
  leaves the same stamp, and a run takes its stamp as it starts, its writes
  landing moments later. A file whose bytes hold a carriage return and whose
  text differs from HEAD is an edit however soon after its stamp it was
  modified, since update never writes a carriage return, and the run that
  rewrites its line ends stamps it. A file whose frontmatter update reports as
  malformed is never re-stamped: update leaves its block as written. A
  stamp that already moved stands, so the first run after an edit sets it
  and later runs leave it until the next commit. Untracked files and files
  the wiki does not index are never judged, and a file with no ``updated:``
  gains none this way. A clean checkout, a fresh clone, or a wiki outside git
  restamps nothing. Before a merge is committed, a file the merge changed
  whose ``updated:`` is still HEAD's reads as edited too, and is restamped.
- **Authored content is never regenerated away.** User content below ``***``,
  authored frontmatter values, and unrecognized frontmatter keys are
  preserved; damaged files (unclosed frontmatter, truncated indexes) are
  skipped with a notice rather than rebuilt. The two authored surfaces
  update does remove or overwrite — a broken row's description goes with its
  pruned row (git carries it), and a diverged index-side link description is
  replaced — are each announced, the latter naming the page whose ``desc:``
  is the place to edit.
- **Lint writes nothing**, and ``update --check`` writes nothing — not even
  the settings-marker restore.
- **Keep snapshots you need.** Update can recreate word counts and search
  can rebuild its indexes from the current files. Neither can restore a
  deleted snapshot of older content. See :doc:`/guide/structure` before
  clearing ``.wiki/cache/``.
- **A restored** ``.wiki/settings.json`` **is empty.** Update restores the
  missing marker as ``{}`` — all defaults — only when git holds no copy of
  the file. While git still holds it, update refuses to run until the file
  is restored from git; see :doc:`/configuration`.
