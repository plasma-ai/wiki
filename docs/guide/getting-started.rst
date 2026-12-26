Getting Started
===============

A wiki is a folder tree of markdown pages, indexed at every level by
``_index.md`` files. Each folder is a section, each markdown file is an entry,
and the ``wiki`` tool keeps the index links, frontmatter, and headings in sync
with the filesystem — you write pages; the tool wires them together. This page
walks through a complete first session: installing the tool, initializing a
wiki, writing the first pages, and running the update/lint loop that keeps
everything consistent. The commands run top to bottom in an empty project.

Installation
------------

The ``plasma-wiki`` package installs a single command named ``wiki``.
Use uv to install the latest stable version from PyPI.

.. code-block:: console

   $ uv tool install plasma-wiki
   $ wiki --version

``pipx install plasma-wiki`` works too. This guide covers **wiki 2.0**. Check
``wiki --version`` in your project, since it can pin a different version.
If the stable release is still 1.x, you can try a preview by passing the
path to a 2.0 wheel for your platform to ``uv tool install``.

The installers need Python 3.11 or newer. Prebuilt wheels cover macOS 11 or
newer on Apple silicon and Linux on x86-64 and ARM64 with glibc 2.17+ or
musl 1.2+.

Without a matching wheel, including on an Intel Mac or with an x86-64 Python
under Rosetta, the installer may try a source build. This requires Unix,
Rust 1.100.0 or newer, a C compiler for SQLite and a linker. Other platforms
are untested. To stay on the Python release, pin ``plasma-wiki==1.11.0`` with
Python 3.11 through 3.14.

At run time the binary needs ``git``, ``bash`` with the usual POSIX tools for
merges of ``_index.md`` files (see :doc:`/guide/merge-driver`), and ``curl`` for
the plugin download in ``wiki init`` and ``wiki config`` (see
:doc:`/guide/obsidian`).

Installing the agent skill
~~~~~~~~~~~~~~~~~~~~~~~~~~

The package bundles a skill that teaches coding agents to work with wikis
through the CLI. ``wiki install`` copies it into both the Claude Code
(``.claude/skills/``) and Codex (``.agents/skills/``) skill directories:

.. code-block:: console

   $ wiki install
   Installed wiki -> /home/user/.claude/skills/wiki.
   Installed wiki -> /home/user/.agents/skills/wiki.

.. list-table::
   :header-rows: 1
   :widths: 20 80

   * - Option
     - Behavior
   * - ``--project``
     - Install under the current directory instead of the home directory
       (default: off — the skill installs user-wide).
   * - ``--link``
     - Symlink the skill folder of the git checkout the binary was built
       from instead of copying it, so source edits apply without
       re-installing (default: off). Use a development clone. Published
       wheels and source distributions have no checkout to link, so
       ``--link`` exits 2 before writing anything. After a git URL install
       (``uv tool install git+<url>`` or ``cargo install --git <url>``),
       ``--link`` points into the installer's cache. Clearing the cache
       breaks those links.

``wiki install`` replaces each existing ``wiki`` skill, including a symlink.
After upgrading the package, re-run it to refresh a copied skill. The skill
is also available through the plugin marketplace: ``/plugin marketplace add
plasma-ai/plugins``, then ``/plugin install wiki@plasma``. See :doc:`/skill`
for what the skill does and how to invoke it.

Initializing a wiki
-------------------

From an empty project directory, ``wiki init`` creates a ``wiki/`` folder
and gives the wiki the project's name. If the directory is a git
repository, the command also configures the merge driver. Use
``OFFLINE_MODE=true wiki init`` to skip the plugin download and run
``wiki config`` when you're back online.

.. code-block:: console

   $ wiki init
   Initialized wiki at: /home/user/myproject/wiki
   hint: In Obsidian: Settings -> Community plugins -> turn off Restricted Mode, then enable Front Matter Title and Wiki Root Links if needed.

The command sets up:

- ``wiki/.wiki/settings.json`` — the per-wiki settings file, which also marks
  the directory as a wiki root. Init seeds it with the default naming policy
  spelled out so the knobs are discoverable; every key is at its default. See
  :doc:`/configuration` for the full settings surface.
- ``wiki/_index.md`` — the root index, seeded with the wiki's name and a
  ``desc: ...`` placeholder to fill in.
- ``wiki/.wiki/obsidian/`` and ``wiki/.obsidian/`` — the Obsidian integration:
  a staged config template and its materialized copy, including a pinned
  community plugin downloaded at setup time and the bundled Wiki Root Links
  plugin copied from the package. The Restricted Mode step in the hint above
  is the one manual action Obsidian requires. See :doc:`/guide/obsidian`.
- ``wiki/.wiki/cache/`` — word counts, search indexes and any saved
  snapshots share this directory. Wiki gives it its own ``.gitignore``.
  See :doc:`/guide/structure` before clearing it.
- In a git repository, the merge driver for ``_index.md`` files and pages,
  registered in the local git config and named in ``.gitattributes`` — the
  repository root's for indexes, ``wiki/.gitattributes`` for pages. See
  :doc:`/guide/merge-driver`.

.. list-table::
   :header-rows: 1
   :widths: 22 78

   * - Argument / option
     - Behavior
   * - ``name``
     - Optional wiki display name. Defaults to the project (current
       directory) name, or the ``--path`` folder name when ``--path`` is
       given. Must satisfy the naming policy, which is lenient by default —
       spaces, dashes, mixed case, and Unicode are all valid.
   * - ``--path``
     - Wiki root directory (default: ``{cwd}/wiki/``).
   * - ``--settings``
     - Initial ``.wiki/settings.json`` contents as a JSON object, e.g.
       ``--settings '{"naming": {"validate": ["ascii"]}}'`` (default: the
       naming-defaults seed). Held to strict JSON, as the settings file is,
       and validated before anything is written; ignored when the settings
       file already exists, with a stderr line when the file holds something
       else.
   * - ``-q``, ``--quiet``
     - Suppress the progress lines and the Obsidian hint; warnings and errors
       still print (default: off). A global option of every command.

``wiki init`` is safe to re-run: when the root ``_index.md`` already exists it
prints ``Wiki already initialized at: <path>`` and exits without touching
anything. It refuses to scaffold inside an existing wiki — nested wikis are
not supported.

After init, commands that work on an existing wiki find it automatically from
anywhere inside the wiki tree — the nearest ancestor directory holding
``.wiki/settings.json`` wins — and from the project root, via the
``{cwd}/wiki/`` fallback. From anywhere else, pass ``--path`` to point the
command at the wiki root. The full resolution rules are in :doc:`/cli/index`.

Writing the first pages
-----------------------

Pages are plain markdown files. Create a folder for a section and drop a page
in it — no frontmatter or registration needed:

.. code-block:: console

   $ mkdir wiki/topics
   $ cat > wiki/topics/example.md << 'EOF'
   # Example

   A first page: plain markdown, nothing else required.
   EOF

The one structural rule to know is who owns what:

- **In pages**, the body is yours. The tool owns the frontmatter block's
  ``name:``, ``created:``, and ``updated:`` fields (adding the block to a bare
  page when needed) and keeps the H1 heading in sync with the name — or with
  an authored ``title:`` when you set one. Everything else, including ``desc:``,
  ``tags:``, and ``sources:``, is authored. See :doc:`/guide/pages`.
- **In indexes**, the ``***`` delimiter line splits the file: the H1 and the
  link block above it are generated and rewritten by the tool, and the
  frontmatter follows the same ownership as a page's (``name:``, ``created:``,
  and ``updated:`` are tool-owned; ``desc:``, ``tags:``, and ``sources:`` are
  yours); your prose goes below the delimiter. Never hand-edit the link block —
  the next update overwrites it. See :doc:`/guide/structure`.

The core loop: update and lint
------------------------------

``wiki update`` syncs the generated surfaces with the filesystem. It creates
the missing ``topics/_index.md``, adopts the bare page (adding frontmatter and
seeding ``title:`` from its authored H1), and links everything into the
indexes:

.. code-block:: console

   $ wiki update
   Adopted 1 bare page (frontmatter added)
   Created 1 new index (fill in its desc)
   Added 2 new links
   Updated 3 files.

The count lines and the ``Updated N files.`` summary are narration on stderr;
a writing run prints nothing on stdout. The adopted page now carries a full
frontmatter block,
with a ``desc: ...`` placeholder waiting to be authored:

.. code-block:: markdown

   ---
   name: topics/example
   title: Example
   desc: ...
   tags: []
   sources: []
   created: 2026-01-01T00:00:00Z
   updated: 2026-01-01T00:00:00Z
   ---

   # Example

   A first page: plain markdown, nothing else required.

And the new ``topics/_index.md`` links the page, with everything above the
``***`` delimiter generated:

.. code-block:: markdown

   ---
   name: topics
   desc: ...
   tags: []
   sources: []
   created: 2026-01-01T00:00:00Z
   updated: 2026-01-01T00:00:00Z
   ---

   # topics

   [[_index|..]]

   [[topics/example|example]]: ...

   ***

The ``desc: ...`` placeholder is the cost of letting ``wiki update`` mint the
index for you. To create a section deliberately instead, run
``wiki new topics --desc 'Topic pages.' --content 'Overview prose.'``: it
writes ``topics/_index.md`` with the description and the below-delimiter prose
authored up front (creating the folder when it does not exist yet, and adopting
any bare pages already in it) and runs the same update sweep over the parent
folder, so the new row lands in the root index with its description and the
section is lint-complete in one pass — no ``Needs desc`` note to chase. Both
options are required; blanks and the ``...`` placeholder are refused. See
:doc:`/cli/index`.

``wiki lint`` checks wiki health. With every description still a placeholder,
it reports them as notes, one count line per repeated kind (``wiki lint
--full`` lists each note with its path):

.. code-block:: console

   $ wiki lint
   3 pages need a desc
   2 indexes have empty content
   hint: Run with --full to list each note.
   No issues found (5 notes).

Lint distinguishes **issues** from **notes**. Issues are hard problems — files
that drifted from the generated form (shown as a diff), invalid names, broken
index links, malformed frontmatter — and any issue makes lint exit 1. Notes
are advisory (placeholder or oversized descriptions, empty index content,
stale prose links unless the wiki sets ``lint.strict``, CRLF endings, control
characters in authored content (a page body or an index's text below
``***``)), print on stderr, and never affect the exit code.

Now author the descriptions. A page's ``desc:`` frontmatter is the source of
truth for its link row in the parent index — edit it in the page, not in the
index. Set ``desc: An example page.`` in ``topics/example.md``,
``desc: Topic pages.`` in ``topics/_index.md``, and
``desc: The myproject wiki.`` in the root ``wiki/_index.md`` (authored
descriptions end in a period — lint flags a missing one), then run the loop
again:

.. code-block:: console

   $ wiki update
   Updated 2 files.
   $ wiki lint
   2 indexes have empty content
   hint: Run with --full to list each note.
   No issues found (2 notes).

Update propagated each description into the parent index's link row, and lint
is down to two advisory notes — fill the sections below each index's ``***``
delimiter with prose (or leave them empty) as you see fit. This is the whole
rhythm of working with a wiki: add or move markdown files, run
``wiki update``, and let ``wiki lint`` tell you what needs a human.
``wiki map`` prints the resulting tree at any time.

``wiki update`` options:

.. list-table::
   :header-rows: 1
   :widths: 22 78

   * - Argument / option
     - Behavior
   * - ``name``
     - Optional subtree scope, a folder path relative to the wiki root
       (default: the whole wiki).
   * - ``--path``
     - Wiki root directory (default: the enclosing wiki root).
   * - ``--check``
     - Dry run: write nothing, list ``Would update: <path>`` lines, and exit 1
       when changes are pending, 0 when clean (default: off). Like a
       formatter's check mode, the nonzero exit signals pending work, not an
       error.
   * - ``--full``
     - Print every narration line instead of per-category counts
       (default: off).
   * - ``--count``
     - Print one line per narration category, its count or a lone skip — the
       default; mutually exclusive with ``--full``.

``wiki lint`` options:

.. list-table::
   :header-rows: 1
   :widths: 22 78

   * - Argument / option
     - Behavior
   * - ``name``
     - Optional subtree scope, a folder path relative to the wiki root
       (default: the whole wiki).
   * - ``--path``
     - Wiki root directory (default: the enclosing wiki root).
   * - ``--full``
     - Print every note line instead of one count line per repeated note kind
       (default: off).
   * - ``--count``
     - Print only the closing summary, e.g. ``2 issues, 1 note.`` (default:
       off; mutually exclusive with ``--full``).
   * - ``--json``
     - Emit one JSON document on stdout — ``{"issues": [...], "notes": [...],
       "summary": {"issues": N, "notes": M}}``, every finding typed with a
       ``severity`` and ``kind`` — instead of the prose report; the exit code
       is unchanged (default: off; mutually exclusive with ``--full`` and
       ``--count``).

Where next
----------

:doc:`/guide/pages` covers the page format in depth — every frontmatter field,
titles, and categories — and :doc:`/guide/structure` covers folders, indexes,
naming rules, and the link grammar. :doc:`/guide/generation` details exactly
what ``wiki update`` owns and how ``wiki lint`` judges health.
:doc:`/guide/obsidian` and :doc:`/guide/merge-driver` explain the
integrations ``wiki init`` set up. The full command surface, including
``wiki new``, ``wiki read``, ``wiki search``, and ``wiki map``, is in
:doc:`/cli/index`; per-wiki settings are in :doc:`/configuration`; the agent
skill is in :doc:`/skill`.
:doc:`/recipes` collects task-oriented walkthroughs, and :doc:`/examples`
tours the committed ``hello`` example wiki.
