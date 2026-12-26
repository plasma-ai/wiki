Structure
=========

A wiki is a folder tree of markdown files, indexed at every level. Each folder
is a section; each markdown file is an entry; every folder carries an
``_index.md`` linking its parent and children together. This page covers the
tree itself — how it is laid out, found, and kept — while :doc:`/guide/pages`
covers the file format inside each entry.

The folder tree
---------------

A typical wiki for a project called ``myproject`` lives in a ``wiki/`` folder
and looks like this:

.. code-block:: text

   wiki/
   ├── .wiki/
   │   ├── settings.json
   │   ├── cache/
   │   └── obsidian/
   ├── _index.md
   ├── overview.md
   └── topics/
       ├── _index.md
       ├── example.md
       └── advanced/
           ├── _index.md
           └── internals.md

Non-markdown files (a diagram, a ``Makefile``) may live in the tree too — they
are indexed alongside pages, linked by their full filename. Five things are
excluded from the tree entirely:

- **Dot-prefixed files and directories** — which is how ``.wiki/``, ``.git/``,
  and ``.obsidian/`` stay out of the indexes by construction.
- **Symlinked files and directories** — never followed, never indexed.
- **The name** ``_index`` — reserved in every folder for the index itself.
- **Paths matching** ``exclude.patterns`` — opt-in gitignore-style globs in
  ``.wiki/settings.json`` (see :doc:`/configuration`).
- **Paths the enclosing git repository ignores** — no configuration needed:
  what the repo's own rules (its ``.gitignore`` files and
  ``.git/info/exclude``, never a personal ``core.excludesFile``) fence out of
  version control is never walked, adopted, or linked, and a pruned row whose
  target is gitignored is announced as a gitignore skip. A force-tracked file
  matching a rule is still fenced; a wiki whose own root and root
  ``_index.md`` are both ignored is exempt (see :doc:`/configuration`).

``wiki map``, ``wiki search``, ``wiki match``, ``wiki update``, and
``wiki lint`` all accept an optional positional argument naming a subtree
to work on. It must be a folder, not a page:

.. code-block:: console

   $ wiki map topics
   $ wiki update topics/advanced

An index at every level
-----------------------

Every folder has an ``_index.md`` whose generated link block names the
folder's entries — the parent, each child folder, and each page — with a
description per row (see :doc:`/guide/pages` for the row format). A reader,
human or agent, navigates by consulting an index and opening only the entries
a task needs.

A folder without an ``_index.md`` is **unindexed**: ``wiki update`` creates
the missing index (with a ``desc: ...`` placeholder to fill in), and until
then ``wiki map`` renders the folder as ``name/ (unindexed)`` with no
children, and ``wiki lint`` reports the missing index.

An ``_index.md`` must be a regular file of its own. A command that needs
the index reports a broken link, a link to a file, a non-regular file such
as a FIFO, or an index that shares a file with another page or index in
the walk, even through a hard link. For example,
``Cannot read notes/_index.md (a symlink).`` names the offending index.
``wiki map`` treats a directory at the index path, including a link to a
directory, as an unindexed folder. It checks for file links even when
reusing cached word counts.

Navigation is index-driven, not filesystem-driven: ``wiki map`` walks the link
blocks, so a file added to disk does not appear until ``wiki update`` links it
in, and a row whose target has vanished renders as ``(broken)`` until pruned.
The map is a view of the indexes — treat drift between map and disk as a
prompt to run ``wiki update``, not as a map bug.

Pages and folders
-----------------

Content starts as leaf pages. A page that grows into several distinct
concerns becomes a folder: a section with its own index, child pages, and room
to keep growing.

To create a folder deliberately, use ``wiki new``: it writes the folder's
``_index.md`` with an authored ``desc:`` and overview prose below the ``***``
delimiter — both required, a blank or ``...`` value is refused — and runs a
scoped update on the parent so the parent's new row carries the description
at once, with no placeholder left to fill in:

.. code-block:: console

   $ wiki new topics/guides --desc "How-to guides." --content "Start here."

The parent folder (``topics/`` here) must already exist and be indexed — each
level carries its own authored index. Each folder name on the path must keep
to the naming policy (see :doc:`/configuration`), and a name that is blank, or
that opens or ends with white space, is refused before the naming policy is
applied to it (``Invalid folder name 'guides ': opens or ends with white
space``), since white space at an end is lost wherever the name is typed. The
first name on the path that breaks either rule is the one named.

To convert a page into a folder — say ``topics/example.md`` into
``topics/example/`` — create the directory, move the page's content into it
(as one or more child pages, with overview prose below the new index's ``***``
delimiter), and run ``wiki update``:

.. code-block:: console

   $ mkdir topics/example
   $ mv topics/example.md topics/example/basics.md
   $ wiki update

``wiki update`` creates the new folder's index, links the children in,
rewrites each moved file's ``name:`` and H1 to match its new path, and prunes
the parent's now-broken row for the vanished page (announcing the removal).
``wiki new`` accepts the folder in this state too — an existing folder of raw
files is its expected shape — so ``wiki new topics/example``, with its
``--desc`` and ``--content``, in place of the bare ``wiki update`` wires the
parent subtree the same way (children linked, the broken row pruned) with
the index's description and overview prose authored up front, leaving no
placeholder to fill in.
Any ``[[topics/example]]`` wikilinks in prose now
name a folder rather than a page, which ``wiki lint`` reports as an issue
naming the ``[[topics/example/_index]]`` form to use instead (a plain rename,
where the old name vanishes, draws a stale-link note — once per target).
A prose link written with ``./`` or ``../`` to a page inside the wiki —
``[[./topics/example/basics]]`` — is an issue too, naming the prefix-free
``[[topics/example/basics]]`` form: every target is read from the wiki root,
and a prefixed target must leave the wiki (see :doc:`/configuration`).
Wikilinks in prose are authored by hand, so find them (``wiki match``) and
update them yourself.

Do not leave a page and a folder with the same name side by side
(``topics/example.md`` beside ``topics/example/``): entry resolution is
directory-first, so ``wiki read topics/example`` returns the folder's index
and the page becomes unreachable by its bare name. ``wiki lint`` flags this as
``Shadowed by folder``.

Converting a folder back into a page is the inverse: collapse its content into
a single ``.md`` file, delete the folder, and run ``wiki update``.

The wiki root
-------------

The root of a wiki is **declared** by the presence of ``.wiki/settings.json``.
``wiki init`` writes it, and every mutating command restores a missing one (as
``{}``, meaning all defaults) unless git still holds it — the file is
load-bearing even when empty, because it marks where the wiki begins.

Every command except ``install`` and ``init`` resolves the wiki to operate on,
in order:

1. An explicit ``--path``, used as given.
2. The nearest ancestor of the current directory (itself included) holding
   ``.wiki/settings.json``.
3. From the nearest directory in the chain holding ``_index.md`` (the current
   directory itself, or — for a raw, not-yet-indexed folder — its nearest
   indexed ancestor): the topmost ``_index.md`` in that chain. Such an
   **undeclared** tree works, with a notice on stderr that the settings file
   is missing. A raw directory that holds an indexed folder of its own is a
   project directory, not part of an outer tree, and does not climb.
4. A ``wiki/`` folder under the current directory, when declared or indexed.

If none match, the command fails, naming what it looked for. See
:doc:`/cli/index` for the ``--path`` option on each command.

Nested wikis are unsupported in every direction: ``wiki init`` refuses to
scaffold inside an existing wiki; a ``--path`` inside an enclosing wiki
resolves upward to that wiki's root with a notice (use the subtree argument
for scoped work), while a path enclosing a declared wiki is refused; two
``.wiki/settings.json`` markers on one ancestor chain are an ambiguous-root
error; and ``wiki update`` refuses to sweep across a nested declared root
(``wiki lint`` completes the sweep and reports the nested root as a hard
issue). An undeclared root is likewise refused when an indexed tree sits
below it behind an unindexed folder — a vendored or nested checkout is its
own wiki, not a subtree, so run the command with ``--path`` at that inner
root or index the folder between them.

The ``.wiki/`` directory
------------------------

Every wiki root carries a ``.wiki/`` directory — the tool's namespace. Its dot
prefix keeps it out of the wiki walk, and nothing under it is ever indexed;
never author content there. Contents:

``settings.json``
   The per-wiki settings file and the declared-root marker. All keys are
   optional and documented at :doc:`/configuration`. ``wiki init`` seeds it
   with the full ``naming`` defaults block so the knobs are discoverable;
   a restored marker is bare ``{}`` — both mean the same defaults, so a
   restored file holds no custom policy. A missing file that git still holds
   is not replaced: ``wiki update``, ``wiki new``, ``wiki lint``,
   ``wiki config`` and a scaffolding ``wiki init`` stop until it is restored
   from git (see :doc:`/configuration`).

``cache/``
   Word counts, search indexes and any saved snapshots. Keep snapshots
   you need when clearing the cache (see below).

``obsidian/``
   The staged Obsidian configuration template, copied into ``.obsidian/`` by
   ``wiki init`` and ``wiki config``. See :doc:`/guide/obsidian`.

``wiki.py``
   Wiki refuses to open a wiki with this hook. The Git merge driver
   can still merge files without running it. See :ref:`upgrade-wiki`.

A file at ``~/.wiki/settings.json`` cannot declare your home directory a
wiki or change project settings. See :doc:`/configuration`.

The cache
---------

``wiki map`` shows word counts — ``(N)`` per page, ``(page/tree)`` per folder.
Counts of 1,000 words or more use ``k``, ``m``, ``b`` or ``t`` for thousands
through trillions. Wiki rounds to the nearest tenth, with ties rounded up.
For example, 1,250 words display as ``1.3k`` and 999,950 as ``1.0m``.

Counts cover the body only, including the H1 and an index's link block. This
is the region the ``wiki read`` slice options select and ``wiki match`` scans.
An unsliced read also returns the frontmatter.

Map and search check each file's path, size, modification time, change time,
device and inode. This catches replacements and edits that restore a file's
modification time. A filesystem with coarse timestamps can hide a same-size
edit made within one clock tick if all these values stay the same.

The word counts live in ``.wiki/cache/counts.json``, keyed by
root-relative path. Wiki recalculates stale counts and rejects counts below
zero or greater than the number of bytes in the file. It rebuilds a damaged
or incompatible cache on demand. A failed cache write leaves the command's
result intact. The cache directory carries its own ``.gitignore``. You can
delete the word-count cache while Wiki is idle.

Page search refreshes ``.wiki/cache/pages.db`` before each query and
ranks pages using the same snapshot it checked. A permission change can make
Wiki reread a page. If the searchable fields are unchanged, Wiki updates
the file signature and keeps the existing full-text entry.

Reserve that path for the index. Wiki rebuilds damaged tables it
recognizes and treats an unreadable SQLite header at the local cache
path as corruption. If the index or its write-ahead log is read-only,
Wiki builds a temporary index for the query. Restore write access to
reuse the index between searches.

If Wiki cannot identify the database or finds a journal without its
database, it leaves the files in place. Stop all searches and move
``pages.db`` and its ``-wal``, ``-shm`` and ``-journal`` files together
to a backup folder. The next search builds a fresh index.

Passage search, topic maps and entity maps share a separate index at
``.wiki/cache/retrieval.v9.db``. A read-only database or unreadable header
can cause a query to use a temporary index. Wiki prints a warning when
this happens. An explicit rebuild needs write access. Wiki refuses to
replace an unrecognized database.
For recovery, stop all users of the cache, move the database and its
journals aside together and run ``wiki update --rebuild-retrieval``.

The number in ``retrieval.v9.db`` identifies the database format. Each
format builds its own index on first use. Allow space for both indexes
if you switch between formats. A live passage
query waits up to 30 seconds for a refresh or rebuild to finish.
If Wiki reports that the index is busy, retry after the other command
finishes. Page searches and searches of saved snapshots use separate
files and can continue during the rebuild.

``wiki update --snapshot`` saves a read-only copy of the passage index
under ``.wiki/cache/snapshots/<id>.v9.db``. The ID identifies the indexed source
paths, their contents and the settings used to interpret them. For local
timestamps the ID includes the time zone rules. If each stamp supplies
its own UTC offset, changing the zone for future writes leaves the ID
alone. Each distinct ID takes space for a full copy. Wiki reuses an
existing copy for the same ID.
A snapshot belongs to the index format that created it. To query a
snapshot from a different format, use the matching Wiki build. To save the current
pages in the new format, run ``wiki update --snapshot`` again.
A snapshot can retain text you have since edited or deleted. Protect it
like the original pages. Deleting it can make saved queries impossible
to repeat. The snapshots folder must be a real directory.

To move this cache, move the entire cache folder while Wiki is idle and
point an untracked directory link at the new location. Keep a separate
cache for each wiki. SQLite expects its database and journal files together.
Search refuses individual symbolic links and hard links at those names.

Symbolic links git tracks
-------------------------

A command that writes in the wiki — ``init``, ``config``, ``update``,
``new``, ``search`` and ``map`` — refuses a symbolic link git tracks where it
would write through one, before its first write: each link on the path it
names the wiki by, ``.wiki``, ``.wiki/cache`` for each of them but
``config``, which writes no cache, and the files of each index it writes,
including SQLite's journals. A committed link such as
``wiki -> ../elsewhere`` could otherwise direct writes to pages, indexes,
settings or caches outside the repository.
The refusal is ``Cannot write to the wiki: <path> is a symlink git
tracks.``, with exit 2 and a ``hint:`` line. For a link on the path that
names the wiki, the hint says where the link leads and, if the user made the
link, to name the wiki by its real path or enter its folder with ``cd -P``,
either of which holds no link. That is for a link the user made that a
repository above the wiki tracks, such as a home folder kept as one that
tracks ``work -> ../ext/work``; a clone's committed link leads where the
clone chose, so check where it leads first. A clone may choose both names, so
the path and where its link leads are quoted, as Python's ``repr`` shows them,
with a line end or an escape sequence in them shown as text. For a link below
the wiki's root, it says that a folder can be shared through a symlink git
does not track. git is asked as the Obsidian install asks it (see
:doc:`/guide/obsidian`), so a link below a ``.git`` where git cannot tell
whether it tracks the link is refused too, with ``Cannot write to the wiki:
<path> is a symlink, and git could not tell whether it is tracked (<the line
git failed with>).`` Wiki checks each link it encounters, including links
inside the target of a local link. A local directory link can point to
a wiki or cache stored elsewhere. All directories traversed before
``..`` must exist. The search index and journals have the additional
file checks above.

The path a command names the wiki by is its ``--path``, read from the current
directory where it is relative, or, with no ``--path``, the current directory
and, where the wiki is the ``wiki/`` folder under it, that folder. The current
directory is read as the shell reached it, from ``PWD``, where ``PWD`` names
the current directory: a shell that changes into ``wiki`` through a committed
link keeps that path in ``PWD``, while the process sees only the folder the
link leads to. A command started in a folder with no such ``PWD``, as another
program may start it, has no path to that folder but the folder's own, so a
link it was reached through is not checked.

``update --check``, ``map --no-words``, ``lint``, ``read`` and ``match`` write
nothing. They can reach a wiki through a linked folder. Index checks still
apply during a walk. A named read cannot follow a link out of the wiki.
