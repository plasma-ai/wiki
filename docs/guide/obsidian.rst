Obsidian Integration
====================

A wiki doubles as an Obsidian vault. Index link rows and cross-references use
``[[wikilink]]`` syntax, every section is a plain directory of markdown notes,
and the ``.obsidian/`` vault configuration lives at the wiki root — so the
wiki root opens directly as a vault. The ``wiki config`` command materializes
that vault configuration, installing a curated plugin setup that makes the
wiki's naming scheme render properly inside Obsidian and makes Obsidian read
wikilinks as ``wiki lint`` does, from the wiki root.

Front Matter Title requires Obsidian 1.13.4 or later. On older clients,
set ``OFFLINE_MODE=true`` each time you run ``wiki init`` or ``wiki config`` to
keep an existing compatible copy of the plugin. Offline setup leaves the
code and manifest in place. A fresh vault or clone needs a compatible
Obsidian release before you run setup online.

``wiki init`` runs the same setup on a fresh wiki, so a wiki you just
scaffolded needs nothing more. Run ``wiki config`` when you clone an existing
wiki, adopt a tree that predates the integration, or want to refresh the
installed configuration.

The ``wiki config`` command
---------------------------

.. code-block:: console

   $ wiki config
   Updated Obsidian config.

``wiki config`` does the following:

1. **Seeds the staged template.** A missing ``.wiki/obsidian/`` directory is
   created from the stock template bundled with the package. An existing
   ``.wiki/obsidian/`` is left untouched.
2. **Installs the vault configuration.** The staged configuration under
   ``.wiki/obsidian/`` is copied into ``.obsidian/`` at the wiki root, the
   pinned Front Matter Title code is downloaded, and the bundled Wiki Root
   Links plugin is copied from the package and enabled (the merge rules are
   below).
3. **Seeds the link format.** When the vault's ``app.json`` has no
   ``newLinkFormat``, it is set to ``absolute`` (vault-absolute paths), so
   the links Obsidian's autocomplete writes are the prefix-free form
   ``wiki lint`` reads; a format the vault already carries is left alone (an
   ``app.json`` you stage under ``.wiki/obsidian/`` is merged like any
   staged file, staged side winning — see the merge rules below).
4. **Restores the settings marker.** A missing ``.wiki/settings.json`` is
   restored as ``{}`` (all defaults) with a notice on stderr — the file
   declares the wiki root. When git still holds the missing file, the
   command exits 2 instead and says to restore it from git; see
   :doc:`/configuration`.
5. **Wires the git merge driver.** The ``merge.wiki`` driver is registered in
   the enclosing repository's local git config, the ``**/_index.md`` glob is
   written to the repository root's ``.gitattributes``, and ``*.md`` to a
   ``.gitattributes`` in the wiki root; see :doc:`/guide/merge-driver`.

Options:

``--path <dir>``
   Wiki root directory. Defaults to the enclosing wiki root (the ancestor
   declaring ``.wiki/settings.json``, else the outermost ``_index.md``
   chain), else ``{cwd}/wiki/``.

``wiki config`` exits 0 even when the Front Matter Title download fails:
download failures (no network connection, a changed upstream asset, offline
mode) are warnings on stderr and never affect the exit code. Re-run
``wiki config`` online to finish setup. Setting the ``OFFLINE_MODE``
environment variable to ``true`` skips that download outright with the same
re-run warning — the bundled Wiki Root Links plugin is copied from the
package either way and needs no network. Wiki ignores case and surrounding
whitespace. An unset or blank value means ``false``. Wiki rejects any other
value before writing anything.

What gets installed
-------------------

Staged configuration: ``.wiki/obsidian/``
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

The staged configuration lives in the wiki tree and is committed with it, so
the wiki carries its own Obsidian setup and every clone materializes the same
vault. The stock template contains:

- ``community-plugins.json`` — enables the Front Matter Title plugin.
- ``plugins/obsidian-front-matter-title-plugin/data.json`` — curated settings
  for it (described below).

The staged directory is yours to extend: on the next ``wiki config`` run,
any plugin directory you add under ``.wiki/obsidian/plugins/`` is copied
into the vault, and any top-level ``.json`` file is created or merged.

Vault configuration: ``.obsidian/``
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

``wiki config`` materializes ``.obsidian/`` at the wiki root. It is
per-machine state, not part of the wiki: dot-directories are never indexed,
so ``.obsidian/`` (like ``.wiki/`` and ``.git/``) stays out of the page tree.

The install is safe on a vault you already use:

- Each staged plugin directory is copied over the matching
  ``.obsidian/plugins/`` directory. Other installed plugins are untouched.
  For Front Matter Title and Wiki Root Links, setup skips staged copies of
  ``main.js`` and ``manifest.json`` at the plugin root. A skipped or failed
  download leaves the installed Front Matter Title code and manifest in place.
- Each staged top-level ``.json`` file (like ``community-plugins.json``) is
  created when absent. For top-level arrays, setup appends missing staged
  items in order. For example, ``1`` and ``1.0`` count as the same number,
  while ``true`` is a separate value. The order of object keys does not
  affect this comparison. Setup merges objects recursively. Staged values
  win, including nested arrays. Staged and installed files read for this step
  must pass the strict JSON checks in :doc:`/configuration`. Duplicate
  keys, non-finite numbers and nesting 128 levels deep stop setup before
  it writes anything.
- A dot-named entry of ``.wiki/obsidian/``, such as an AppleDouble ``._*``
  file or ``.DS_Store``, is neither read nor copied, at the top level or
  inside a staged plugin.
- A vault file the install writes that is a symbolic link is replaced by a
  regular file; the link's target is left as it was. A symbolic link git
  tracks where the install writes in a folder or reads a file is refused
  with ``Cannot install the Obsidian config: <path> is a symlink git
  tracks.``, before its first write: ``.wiki/obsidian``, ``.obsidian``,
  ``.obsidian/plugins`` and each plugin folder, each file and folder of a
  staged plugin, and each top-level ``.json`` file it reads in
  ``.wiki/obsidian/`` or ``.obsidian/``. The wiki's folder and ``.wiki``
  itself fall under the rule of every command that writes in the wiki, which
  ``init`` and ``config`` apply first (see :doc:`/guide/structure`). A
  clone's committed link could otherwise lead the install out of the wiki,
  to merge the staged settings into another tool's config or copy a private
  file into the vault, or to a file git does not track, such as one in
  ``.git``. git tracks a link that the index of a repository enclosing the
  link's folder holds, committed or added: the wiki's own repository, a
  submodule, a repository cloned inside the wiki, and the repository around
  a submodule. The check runs git only
  in each folder that holds a ``.git``, from the link's folder up to a
  ceiling of ``GIT_CEILING_DIRECTORIES``, the innermost first, so git finds
  that ``.git`` first and never a bare repository whose files a clone
  commits elsewhere, whatever git's version. git reads each folder's index
  with that folder as its working tree, whatever the repository's own
  settings name, so a submodule whose module folder another submodule's
  settings point elsewhere is still read; a bare clone's ``.git`` file names
  a repository that holds no index of its own, and so lists no link. The
  link counts under any name the volume finds at the path, such as
  ``.OBSIDIAN`` or ``Wiki/.obsidian`` for ``wiki/.obsidian`` where it folds
  case. A symbolic link below a ``.git`` where git cannot tell whether it
  tracks the link, as where git is missing from the ``PATH``, refuses the
  repository for its owner, or finds no repository in a stray ``.git``
  above the wiki, such as an empty folder, is refused too, with ``Cannot
  install the Obsidian config: <path> is a symlink, and git could not tell
  whether it is tracked (<the line git failed with>).`` A link git does not
  track is followed, so an ``.obsidian`` folder shared between vaults
  through a link that is not committed, such as one ``.gitignore`` lists,
  takes the install where it leads. Setup refuses a dangling link at a
  JSON file it reads or two destination paths that lead to the same
  folder, even outside a repository.
- The install checks every folder it makes and every file it writes, and
  plans all top-level JSON merges before its first write. A
  path of the wrong kind is refused with ``Cannot install the Obsidian
  config: <path> is not a folder.`` (or ``... is a folder.`` where it writes
  a file), and so is a staged plugin file that is not a regular file or that
  it may not read (``... is not a regular file.``, ``... cannot be read
  (<reason>).``), with nothing written. A malformed staged ``.json`` file is
  named as ``.wiki/obsidian/<name>``.

For Front Matter Title and Wiki Root Links, setup replaces each file
atomically. If installing the manifest fails, setup tries to restore the
previous code or remove the new code on a first install. If another run
has replaced the code, setup leaves that copy in place and reports where
it saved any backup. A crash between the two replacements can leave
mismatched files. Re-run ``wiki config`` to finish setup.

The Front Matter Title plugin
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

Entry names are path-derived and live in each note's ``name:`` frontmatter
(see :doc:`/guide/pages`), and every folder's index is a file literally named
``_index.md`` — neither renders usefully as a raw filename. The integration
installs the `Front Matter Title
<https://github.com/snezhig/obsidian-front-matter-title>`_ plugin by Snezhig,
configured to display each note's ``name:`` frontmatter as its title
throughout Obsidian: the file explorer (including sorting), the graph,
bookmarks, search, link suggestions, tab titles, the inline title, and the
window frame. A ``replace`` processor strips any path prefix from the
displayed name, so a page named ``topics/example`` displays as ``example``
and each ``_index.md`` displays as its folder's name. The plugin reads
``name:`` with Obsidian's own YAML parser, so a page whose frontmatter a
strict reader rejects (an unquoted ``': '`` inside a value, say) displays its
raw filename instead; ``wiki lint`` reports such a block as an
``invalid_yaml`` issue.

Offline setup still copies the plugin's settings. To keep custom settings, edit
``.wiki/obsidian/plugins/obsidian-front-matter-title-plugin/data.json`` before
running setup. If the plugin shows the same release notes after each
``wiki config``, set ``version`` in that file to the installed plugin version
after reviewing the update. New wikis include this field.

``wiki`` downloads the plugin from the pinned upstream GitHub release at
setup time. It never redistributes the GPL-3.0 plugin. The
download runs ``curl`` from ``PATH``, which macOS and most Linux systems
ship, and reads no ``.curlrc`` of yours; without ``curl``, the download fails
with a warning, as it does offline. ``curl`` takes a proxy from an environment
variable such as ``https_proxy``, not from the system's network settings, so
behind a proxy that only those settings name the download fails with a
warning too. Setup verifies both downloaded files against SHA-256 digests
pinned in the package. If either file fails verification, setup warns and
leaves the installed code and manifest in place.

The Wiki Root Links plugin
~~~~~~~~~~~~~~~~~~~~~~~~~~

Every wikilink target is read from the wiki root: a prefix-free target must
name something inside the wiki, and a target carrying a ``.`` or ``..``
segment must leave it, reaching a file or another wiki's page only under a
``links.external`` folder, whose entry is the link's prefix (see
:doc:`/configuration`). Stock Obsidian reads a ``./`` or ``../`` link from
the note's folder instead, so the integration installs the bundled Wiki Root
Links plugin, which makes Obsidian read links as ``wiki lint`` does. It
reads every internal link this way, including a markdown-style link whose
target carries a ``.`` or ``..`` segment (``[text](../page.md)``), which
``wiki lint`` does not check: lint reads wikilinks alone. It wraps
Obsidian's link resolver so that a target carrying a ``.`` or ``..`` segment
never resolves to a note in the vault, and it intercepts a follow of such a
link — a click in reading view or Live Preview, or any path Obsidian routes
through its link-opening method — so Obsidian never creates the missing
target as folders outside the vault. On a follow, when the target is a
markdown file inside a vault Obsidian registers on this machine — a sibling
wiki opened as its own vault — the plugin opens it there through an
``obsidian://open`` URI, switching to that vault's window; otherwise (the
vault unregistered, the target a folder or a non-markdown file, or nothing
at the path) it shows a notice naming the root-relative path, with a
trailing ``(not found)`` when nothing is there, and opens nothing. A dot
link that lands back inside the vault — the spelling ``wiki lint`` fails as
``relative_link`` — draws a notice naming its prefix-free form
(``Inside the vault: use [[overview]]``; a folder holding an ``_index.md``
is named by its ``/_index`` page), with a trailing ``(not found)`` when
nothing is there (``Inside the vault: overview (not found)``), and opens
nothing. That URI is the only thing the plugin ever dispatches: it never
hands a filesystem path to the operating system, so a link naming a script
or an application is never run, opened, or revealed in the file manager. It
reads no wiki settings — the ``links.external`` allowlist stays a lint rule.

The plugin is bundled with the package under the same Apache-2.0 license:
``wiki init`` and ``wiki config`` copy it into
``.obsidian/plugins/wiki-root-links/`` and enable it in
``community-plugins.json`` on every run, with no download and no digest,
offline or not, and never write it into the staged ``.wiki/obsidian/``. It
is desktop only — the phone build has no filesystem access it could use, so
stock behavior applies there. The methods it wraps are Obsidian internals,
not a public API: when the resolver or the link-opening method is
unavailable after an Obsidian update, the plugin says so in a notice at load
and installs the layers it can. If it cannot read the vault registry or
dispatch the URI, it shows the path in a notice and stops. Other errors
inside a wrapped method fall back to stock behavior.

One step cannot be automated: Obsidian gates community plugins behind
Restricted Mode. When ``wiki init`` or ``wiki config`` completes with no
download warnings, the CLI prints the reminder (on stderr, only when attached
to a terminal; ``--quiet`` suppresses it). A skipped or failed
plugin download prints its warning in place of the reminder — re-run
``wiki config`` online to finish setup and see it:

.. code-block:: text

   hint: In Obsidian: Settings -> Community plugins -> turn off Restricted Mode, then enable Front Matter Title and Wiki Root Links if needed.

How the vault maps onto the wiki
--------------------------------

Open the wiki root as a vault — not a folder above it: Obsidian resolves a
prefix-free link from the vault root, and the Wiki Root Links plugin joins a
``./`` or ``../`` target onto it, so both agree with ``wiki lint`` only when
the vault root is the wiki root. Every markdown page is a note, every folder
is a section, and each folder's ``_index.md`` is its section index — with
the Front Matter Title plugin active, indexes display as their folder's name
and pages as their leaf name. The generated link rows in every index are
ordinary wikilinks: click through them to navigate the tree, and the graph
view shows the wiki's structure because the index links *are* its structure.

Day-to-day use
--------------

- Author page bodies, frontmatter fields like ``title:`` and ``desc:``, and
  index prose below the ``***`` delimiter in Obsidian. The region above the
  delimiter — frontmatter ``name:``/``created:``/``updated:``, the H1, and
  the link rows — is tool-owned and regenerated by ``wiki update``; see
  :doc:`/guide/generation`.
- After creating, moving, or deleting notes, run ``wiki update`` to stitch
  the changes into the indexes, and ``wiki lint`` to check wiki health.
- ``wiki update`` never linkifies prose: author ``[[wikilink]]``
  cross-references in page bodies by hand; Obsidian's link suggestions write
  the prefix-free form under the vault-absolute new-link format the install
  seeds (step 3 above) — a format the vault already carries stands.
- Every wikilink target is read from the wiki root, by ``wiki lint`` and,
  with the Wiki Root Links plugin enabled, by Obsidian: a prefix-free target
  (``[[topics/example]]``) names a note in the vault, and a ``./`` or ``../``
  target leaves the wiki for a file, folder, or another wiki's page under a
  ``links.external`` folder (see :doc:`/configuration`), so Obsidian shows it
  unresolved and the plugin turns a follow into a notice, or opens a markdown
  target in a sibling wiki's own registered vault. Stock Obsidian — the
  plugin disabled, a phone, a clone that has not run ``wiki config`` — reads
  a ``./`` or ``../`` link from the note's folder instead, and ``wiki lint``
  says nothing about it, since the link is correct: a correct ``[[../tools]]``
  from ``sub/page.md`` beside an in-wiki ``tools.md`` (a wiki at ``wiki/``
  with a ``tools/`` folder beside it) opens that in-wiki note there, and
  renaming that note rewrites the link into an in-wiki link; a click on an
  unresolved ``./`` or ``../`` link there creates the missing target at that
  path, as folders outside the vault, through a known bug — do not click it.
  Enable the plugin on every machine that opens the vault.
- Link an outside file, never embed it: ``![[../img.png]]`` shows unresolved,
  since Obsidian cannot render a file outside the vault; write
  ``[[../img.png]]`` instead.
- Keep markdown-formatting plugins away from the wiki: a formatter that
  rewrites ``***`` into ``---`` or backslash-escapes ``[[`` brackets corrupts
  the generated region. ``wiki lint`` names these damage signatures when they
  appear.
