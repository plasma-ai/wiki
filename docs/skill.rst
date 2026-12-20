Agent Skill
===========

The ``wiki`` package bundles a skill for coding agents — a set of
instructions that teaches Claude Code and Codex what a wiki is, which commands
to reach for, and the conventions that keep a wiki healthy. Giving an agent the
skill means it navigates and maintains your wiki with the CLI instead of
guessing at the format: it reads pages through ``wiki read``, finds content
with ``wiki search``, and leaves index maintenance to ``wiki update`` rather
than hand-editing generated link blocks.

This page covers installing the skill, when it triggers, and the workflow it
drives. The command surface itself is documented under :doc:`/cli/index`; the
on-disk format under :doc:`/guide/pages` and :doc:`/guide/structure`.

What the skill provides
-----------------------

The skill is a ``SKILL.md`` instruction file (plus a Codex policy file) that
gives the agent:

- **The wiki shape** — a folder tree of markdown pages indexed at every level
  by ``_index.md`` files, with authored content below the ``***`` delimiter
  and generated surfaces above it.
- **A command map** — ``init``/``config`` for setup,
  ``lint``/``update``/``new`` for maintenance, and
  ``map``/``search``/``match``/``read`` for consumption, with the instruction
  to consult ``--help`` for full option surfaces.
- **A bootstrap path** — if the ``wiki`` CLI is not on the agent's ``PATH``,
  the skill instructs it to install the package from PyPI
  (``uv tool install plasma-wiki``; ``pipx install plasma-wiki`` works too).
- **Scaling guidance** — fan wiki work out to sub-agents rather than authoring
  page by page (see `The workflow it drives`_).
- **The conventions** — precise rules for frontmatter, naming, timestamps,
  descriptions, wikilinks, markdown formatters, merges, and what to do with a
  wiki that holds a ``.wiki/wiki.py`` hook (see `Conventions the skill
  teaches`_).

The skill does not add new capabilities to the agent — everything it describes
is the same CLI you run yourself. Its value is that the agent follows the
tool's ownership model (regenerate, don't hand-edit) instead of fighting it.

Installing the skill
--------------------

Plugin marketplace
~~~~~~~~~~~~~~~~~~

The skill is available through the plugin marketplace. In Claude Code:

.. code-block:: text

   /plugin marketplace add plasma-ai/plugins
   /plugin install wiki@plasma

In Codex:

.. code-block:: console

   $ codex plugin marketplace add plasma-ai/plugins
   $ codex plugin add wiki@plasma

``wiki install``
~~~~~~~~~~~~~~~~

The CLI can install the bundled skill directly. ``wiki install`` copies it
into both agents' skill directories — ``.claude/skills/`` (Claude Code) and
``.agents/skills/`` (Codex) — under your home directory:

.. code-block:: console

   $ wiki install
   Installed wiki -> /home/user/.claude/skills/wiki.
   Installed wiki -> /home/user/.agents/skills/wiki.

.. list-table::
   :header-rows: 1
   :widths: 20 15 65

   * - Option
     - Default
     - Behavior
   * - ``--project``
     - off
     - Install under the current directory instead of the home directory, so
       the skill applies to one project only.
   * - ``--link``
     - off
     - Symlink the skill folder of the git checkout the binary was built
       from instead of copying it, so source edits apply without
       re-installing. A binary installed from a wheel, or built from the
       source distribution, has no checkout, so the command fails before it
       writes anything. A binary installed from a git URL, as by
       ``uv tool install git+<url>`` or ``cargo install --git <url>``, links
       into the checkout in the installer's cache, which a cache clean
       removes, so use one built in a development clone.

Each run replaces any prior install at the destinations, so re-running
``wiki install`` after upgrading the package refreshes the copied skill.
A ``--link`` install tracks the checkout and needs no refresh.

``wiki install`` touches only the skill directories — it never reads or
modifies a wiki.

A project's agent folders come with its repository, so ``--project`` refuses
a symbolic link git tracks at ``.claude``, ``.claude/skills``, ``.agents`` or
``.agents/skills``, before its first write, and follows one you made, and a
committed skills folder that leads to the other agent's in the same project,
so both agents share one folder; see :doc:`/cli/index`.

When the skill triggers
-----------------------

The skill never triggers on its own. It ships with model invocation disabled
(``disable-model-invocation: true`` in its frontmatter, mirrored for Codex as
``allow_implicit_invocation: false``), so the agent does not load it
implicitly when a task merely looks wiki-shaped. You invoke it explicitly —
``/wiki`` in Claude Code — when you want the agent working under the wiki
conventions.

This is a deliberate design: the skill's instructions are prescriptive enough
(never hand-edit generated surfaces, never work around a refused wiki)
that they should apply when you decide they apply, not whenever the model
guesses they might.

The workflow it drives
----------------------

Navigating: map, search, match, read
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

For consuming a wiki, the skill directs the agent to the read commands:

- ``wiki map`` for an indented tree overview — the agent's first move when
  orienting in an unfamiliar wiki, scoped and filtered as needed.
- ``wiki search`` for ranked lexical retrieval when the agent needs the most
  relevant pages and snippets rather than exact matching lines.
- ``wiki match`` for regex matching over page content (or frontmatter fields
  with ``--field``).
- ``wiki read`` to print a named entry, optionally sliced by lines, words, or
  characters to keep large pages out of the context window.

Maintaining: update, new, and lint
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

For writing, the ownership model is central: the agent authors page bodies,
frontmatter descriptions, and index content below ``***``, then runs
``wiki update`` to sync everything generated — index link blocks, frontmatter
order and placeholders, path-derived names. ``wiki new`` is the
deliberate-creation complement to update's placeholder minting: where a sweep
adopts what it finds and stubs a placeholder desc for a later hand-fill,
``wiki new`` takes the authored desc and content up front, so a new indexed
folder lands lint-complete in one pass. ``wiki lint`` verifies the result
and names anything the agent must fix by hand (missing descriptions, broken
links, naming violations). The generated surfaces are never edited directly.

Setup: init, config
~~~~~~~~~~~~~~~~~~~

The skill also covers standing up a wiki: ``wiki init`` to scaffold one, and
``wiki config`` to install the Obsidian integration and register the git merge
driver (once per clone).

Working at scale
~~~~~~~~~~~~~~~~

A wiki is many small, independent pages, so the skill tells the agent to
parallelize rather than author or audit page by page in one context:

- **Fan out sub-agents.** When seeding or expanding a wiki, each independent
  page (or each source to digest) goes to its own sub-agent; a single
  ``wiki update`` afterwards stitches the new pages into the indexes. Update
  maintains index link rows and frontmatter only — it never linkifies mentions
  in page prose, so the agent authors ``[[...]]`` cross-links by hand.
- **Drive sweeps with a dynamic workflow.** Audits, relinking, and
  restructures pipeline pages through a workflow so each is read, revised, and
  verified on its own.

Conventions the skill teaches
-----------------------------

The bulk of ``SKILL.md`` is a conventions list — precise rules that keep agent
output indistinguishable from tool output. Highlights, with the pages that
document each area in full:

- **The tool's namespace is off limits.** The agent never authors content
  under ``.wiki/`` (see :doc:`/guide/structure`).
- **Names are path-derived; titles are authored.** Renames happen by moving
  files, never by editing ``name:``; ``title:`` and ``category:`` are unset
  with lowercase ``null`` only (see :doc:`/guide/pages`).
- **Timestamps are tool-owned.** The agent never hand-edits ``created:`` or
  ``updated:``; formats are configured via the ``timestamp`` settings block
  (see :doc:`/configuration`).
- **Descriptions live in the child page's frontmatter** and end in a period;
  ``wiki update`` propagates them onto parent index rows, and placeholder
  ``desc: ...`` values get filled in promptly.
- **Wikilinks stay inside the wiki unless a folder is allowlisted.** Every
  target is read from the wiki root: a prefix-free target names something
  inside the wiki, and a ``./`` or ``../`` target must leave it for a file —
  or another wiki's page — under a folder the wiki lists in
  ``links.external``, whose entry is the link's prefix (see
  :doc:`/configuration`). Files elsewhere are referenced in backticks, never
  linked, and a folder is linked as ``folder/_index``, never ``folder``.
  Stale prose links are soft lint notes (issues under ``lint.strict``); broken
  generated-index links, prose
  links naming a folder — this wiki's or an allowlisted wiki's — a ``./`` or
  ``../`` link that lands inside the wiki, an absolute path that lands inside
  the wiki, and a ``./`` or ``../`` link outside every allowlisted folder are
  hard issues. The allowlist is a lint rule alone: ``wiki read`` never serves
  an external target, and Obsidian, which cannot see outside the vault, shows
  an external link unresolved — the bundled Wiki Root Links plugin makes
  Obsidian read such a link from the wiki root and turns a click on it into a
  notice (or opens a markdown target in the sibling wiki's own registered
  vault).
- **Markdown formatters need the wiki plugin.** Generic formatters corrupt the
  ``***`` delimiter and ``[[wikilinks]]``; the sanctioned fixes are the
  ``mdformat-wiki`` plugin or excluding the wiki root (see the formatter
  recipe in :doc:`/recipes`; :doc:`/guide/generation` covers the damage
  repair).
- **Merges follow the driver contract.** The agent runs ``wiki update`` after
  a merge and leaves new-directory index bodies empty during concurrent work
  so add/add merges resolve cleanly (see :doc:`/guide/merge-driver`).
- **Lint suppression is local.** Content that must display flagged material
  (sample conflict markers, stale-link examples) is wrapped in a ``no-lint``
  region rather than left failing.

Wikis with a hook
-----------------

wiki 1.x could run a wiki's own Python hook, ``.wiki/wiki.py``. wiki 2.0 runs
none: every command but the merge driver refuses a wiki that holds one, with
exit 2. The skill makes that refusal a hard stop for the agent: it must
surface the error and leave the choice to *you* — remove the hook, or keep
that wiki on wiki 1.x — and never delete, rename or work around the hook
itself. See :doc:`/configuration` for the hook file.
