Agent Skill
===========

The bundled ``wiki`` skill teaches Claude Code and Codex how to find pages,
edit authored text and regenerate indexes. It uses the same CLI you do.
Check ``wiki --version`` against your project's version pin first.
See :doc:`/guide/getting-started` for CLI installation.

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

Using the skill
---------------

Invoke the skill explicitly, for example with ``/wiki`` in Claude Code.
Its frontmatter sets ``disable-model-invocation: true`` and its Codex policy
sets ``allow_implicit_invocation: false``.

Find an answer
~~~~~~~~~~~~~~

Ask the agent to find a fact and show the source. In the example wiki
(:doc:`/examples`), try asking where the customary first page is and what to do
after adding another page. The agent can answer with three read-only commands
from the repository root.

.. code-block:: console

   $ wiki map --path examples/hello --depth 0 --no-words
   world: The customary first page.
   $ wiki match --path examples/hello --lines 'customary'
   _index.md:13: [[world|world]]: The customary first page.
   world.md:13: The customary first page. Add more pages beside this one and run `wiki update`
   $ wiki read --path examples/hello world

The map gives the page name. The match finds the description in both the
generated index and the page. The full page explains that ``wiki update``
links new pages into the index.

For larger wikis, ``wiki search`` ranks pages and returns snippets. The skill
explains when to use a regex instead, how to read a slice and how to tell
an empty result from a failed command. See :doc:`/cli/index`.

Edit a page or section
~~~~~~~~~~~~~~~~~~~~~~

Ask the agent to edit the source of a description, add a page, or create
a section with ``wiki new``. The skill distinguishes the text you own from
the parts that ``wiki update`` generates.

- Edit the child's ``desc:`` field to change its description in the parent
  index. A description ends in a period. Set ``title:`` to override the
  heading. See :doc:`/guide/pages`.
- Put an index's introduction below ``***``. Link to ``[[guides/_index]]``
  for a section or ``[[guides/setup]]`` for a page, with paths relative to
  the wiki root. See :doc:`/guide/structure`.
- For a large change, split work across independent sections and coordinate
  one update. Review the diff, run ``wiki update --check`` and inspect the
  findings from ``wiki lint --full``. See :doc:`/guide/generation`.
- When branches touch the same section, resolve conflicts in authored text
  and check the generated files again after merging. See
  :doc:`/guide/merge-driver`.

Wikis with a hook
-----------------

Wiki 2.0 refuses to open a wiki with a ``.wiki/wiki.py`` hook. The merge
driver can merge it without running the hook. The skill directs the agent
to report the refusal and let you choose whether to remove the hook or keep
the wiki on 1.x. See :doc:`/configuration`.
