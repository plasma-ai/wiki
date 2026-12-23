# Changelog

All notable changes to this project are documented in this file. The format is
based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions
follow a `major.minor.patch` scheme: while the project is young, minor releases
may include breaking changes, each listed under a Breaking heading. 2.x minor
releases aim not to break anything, but that is not a promise; a project that
wants no breaking change pins `plasma-wiki~=2.0.0`, which takes only patch
releases.

## [Unreleased]

### Added

- Opt-in evidence delivery and retrieval v5 engine
  (`.wiki/cache/retrieval.v5.db`, separate from `.wiki/cache/search.v2.db` and
  untouched unless requested; zero new Cargo dependencies and zero `unsafe`
  code):
  - `wiki search`: adds `--relaxed` (AND with stopword-filtered OR fallback),
    `--any` (disjunctive OR), `--snippet-tokens`, `--candidates`, `--passages`,
    `--section`, `--with-heading`, `--show-meta`, `--min-score`, `--after`,
    `--before`, and `--max-bytes`, plus opt-in retrieval v5 modes
    (`--unit passage`, `--stem`, `--neighbors`, `--hops`, `--entities`,
    `--snapshot`, `--as-of`, `--changed-since`, `--current-only`, `--blend`,
    `--facets`, `--conversation`, `--turn-budget`, `--order`, `--resolve-dates`,
    `--auto-as-of`, `--focused`, `--reference-date`, `--temporal-intent`,
    `--support-aware`, `--outline`, `--context-budget`).
  - `wiki match`: adds contextual windows (`-C`/`--context`,
    `-B`/`--before-context`, `-A`/`--after-context`), per-file caps
    (`-m`/`--max-count`), `--with-heading`, `--show-meta`, `--sort walk|recent`,
    `--after`/`--before`, `--max-bytes`, and `--normalize-flags`.
  - `wiki read`: adds multi-path batch reads, repeatable 1-based physical line
    ranges (`--range PATH FIRST:LAST`), and `--json` output.
  - `wiki map`: adds `--entities`, `--topics`, `--entity`, `--limit`,
    `--after`/`--before`, and `--json` over the derived retrieval v5 cache.
  - `wiki update`: adds `--rebuild-retrieval` and `--snapshot` to rebuild or
    publish immutable retrieval v5 snapshots.

### Changed

- Search returns paths as spelled on disk. The first search rebuilds the local
  index so distinct Unicode filenames can have separate hits. Map and word
  counts keep those files distinct too. Both caches check file identity and
  nanosecond timestamps, including change time, so restoring a modification time
  after an edit no longer hides the change on most filesystems. Search accepts
  the full range of file timestamps supported by the system.
- Vault setup rejects duplicate JSON keys and numbers it cannot write back
  safely. Staged settings cannot replace a managed plugin's code or manifest.
- An index cannot share a hard link with a page or another index in the walk.
  Use separate files so a rewrite cannot split two names for the same content.
- The regex size limit covers translated patterns as well as the native
  compiler's output. A small pattern that expands beyond the limit can now
  report a size error before compilation.

### Fixed

- `wiki init` refuses an enclosed wiki and legacy hooks before adoption.
  Explicit paths cannot turn the home configuration into a project wiki.
- `wiki update` and `wiki new` preserve edits when pages or folders become
  links, report only completed writes and stop if a loaded policy disappears.
  Section creation rechecks Git exclusions and refuses to sweep a replacement
  parent. Git checks treat scope names containing wildcard characters literally.
- Repairs preserve comments and significant blank lines. A description cannot
  introduce a conflict marker or lint directive in a parent row. A display field
  that aliases `updated` is left for manual repair.
- Git merges protect prose after a damaged index delimiter, preserve quoted keys
  and multiline dates, and leave unsupported YAML to the text merge. A complete
  conflict with short markers also blocks updates.
- Search validates raw queries before combining them with tag filters. A failed
  file lookup keeps the last searchable copy until the next refresh. Ctrl-C
  interrupts a refresh waiting for another writer to release the index. Search
  ranks the same snapshot it refreshed and rebuilds an index with missing
  signatures or full-text rows.
- Interrupting `wiki match` preserves warnings for earlier pages.
- Published wheels cannot link skills to a build checkout. A skill refresh
  stages the replacement before moving the installed copy aside.
- Interrupted commands can stop while a descendant holds an input pipe. Trace
  and timing output ignore special files that could block the command.
- `wiki install` checks both agents' paths before replacing a skill. It refuses
  overlapping source and destination paths, links inside source skills and an
  empty `HOME` for a home install. Empty source directories are skipped.
- `wiki init`, `wiki new` and `wiki update` recheck settings before writing. If
  another writer saves a different policy, rerun the command.
- Repeated leading byte order marks in frontmatter no longer shift fields during
  a timestamp rewrite, duplicate a stamp during a merge or require a second
  update.
- `wiki map` checks linked indexes even on a word-count cache hit and follows
  only listed child folders. A folder label on a page or parent link shows as
  broken. Equivalent Unicode spellings cannot redirect a child link to an
  unlisted directory.
- Search rebuilds a damaged wiki index and leaves unrelated SQLite databases
  intact. It refuses links and special files at database and journal paths. To
  move the index, link the whole cache directory. A read-only index or log
  triggers a temporary rebuild for that query. A busy database stays in place.
- Commands check indirect links on the path to a wiki, its configuration and its
  caches. A missing directory before `..` stops a write.
- Git setup skips existing attributes files whose tracking or local edits Git
  cannot confirm. Regex and search diagnostics escape control characters.
- A command that would write through a symlink refuses it when Git names a
  different working tree for the enclosing repository. This protects checkouts
  where two submodules share a Git directory on a case-insensitive volume.
- `wiki read folder` refuses an `_index.md` link that leads outside the wiki,
  just as `wiki read folder/_index.md` does.
- `timestamp.timezone` rejects a `..` path component before looking up a zone
  file.
- Diagnostics on stderr quote names that contain a control character, a line or
  paragraph separator, a bidirectional control or a byte that is not UTF-8. They
  show the whole name as Python's `repr` does, so a file in a clone cannot add a
  line to a warning or hide part of an error. This also covers the line from git
  in a symlink refusal. Data on stdout keeps its original spelling.
- `wiki _merge` checks all three original inputs before settling timestamps. A
  NUL byte causes a conflict and leaves the current branch's file intact. An I/O
  failure or a failure to start Git or Bash stops the merge (exit 255).
- `wiki config` reads the merge driver's `.gitattributes` files before its first
  write, so one it cannot read, such as a folder or a file it may not read,
  stops it with exit 2 and the vault as it was, naming the file from the wiki
  root. Before, it installed the vault first. `wiki init` and `wiki config`
  append the merge driver's lines to a `.gitattributes` as it stands when they
  write it, so a line committed while `wiki init` ran is kept. 1.x does the
  same.
- `wiki init` and `wiki config` wire the merge driver in a repository whose top
  folder's name ends in white space, such as a space. Before, they read the name
  without it: where a folder of that shorter name beside it held a repository,
  they wrote git's merge config and the index mapping there, and else they
  stopped with exit 2, `wiki init` after it had written the wiki. 1.x does the
  same.
- `wiki init` and `wiki config` name the top folder's `.gitattributes` from the
  wiki root also where a folder between is named with white space alone, such as
  a space, as in `Cannot read ../.gitattributes (not a regular file).` Before,
  they counted one folder too few.
- `wiki init` refuses a new root index or settings file that another writer
  creates after the initial checks. `wiki update` skips a new index or missing
  settings file if another writer claims its name first. On filesystems without
  an exclusive rename or hard links, wiki rechecks the name just before the
  final rename, which narrows the race but cannot eliminate it.
- `wiki init` and `wiki config` skip an untracked `.gitattributes` even when git
  ignores it or `status.showUntrackedFiles` hides it. They also skip the file
  when `git status` fails. The warning names the missing mappings. A symlink at
  that path, even a broken one, stops the run before the first write. 1.x does
  the same.
- `wiki init` and `wiki config` refuse a symlink git tracks where the Obsidian
  install writes in a folder or reads a file, with exit 2,
  `Cannot install the Obsidian config: <path> is a symlink git tracks.` and a
  `hint:` line that says a folder or file can be shared through a symlink git
  does not track, before their first write: `.wiki/obsidian`, `.obsidian`,
  `.obsidian/plugins`, a plugin's folder, a file or folder of a staged plugin,
  and a top-level `.json` file of `.wiki/obsidian/` or `.obsidian/` that the
  install reads, as the wiki's folder and `.wiki` fall under the rule of every
  command that writes in the wiki (below). git tracks a link that the index of a
  repository enclosing the link's folder holds, one a clone checked out or one
  the user added: the wiki's own repository, a submodule, a repository cloned
  inside the wiki, and the repository around a submodule. They run git only in
  each folder that holds a `.git`, from the link's folder up, the innermost
  first, so git finds that `.git` first and never a bare repository whose files
  a clone commits elsewhere, whatever git's version. git reads each folder's
  index with that folder as its working tree, whatever the repository's own
  settings name, so a submodule whose module folder another submodule's settings
  point elsewhere is still read; a bare clone's `.git` file names a repository
  that holds no index of its own, and so lists no link. The link counts under
  any name the volume finds at the path, such as `.OBSIDIAN` or `Wiki/.obsidian`
  for `wiki/.obsidian` where it folds case. A tracked link that stays inside the
  wiki is refused too, as it can lead to a file git does not track, such as one
  in `.git`. A link below a `.git` where git cannot tell whether it tracks the
  link, as where git is missing from the `PATH`, refuses the repository for its
  owner, or finds no repository in a stray `.git` above the wiki, is refused the
  same way, with
  `Cannot install the Obsidian config: <path> is a symlink, and git could not tell whether it is tracked (<the line git failed with>).`
  A link git does not track is the user's own, such as an `.obsidian` folder
  shared between vaults, and they follow it, as they follow every link in a wiki
  outside a repository. Before, they followed each link: a clone's committed
  `.obsidian` link to a folder outside the wiki had `wiki config` merge the
  staged JSON into the files there, such as a tool's settings, and a committed
  link to a private file had its text copied into the vault, where the next
  commit takes it. A file the install copies that stands in the vault as a
  symlink is still replaced with a regular file. 1.x does the same.
- `wiki init`, `wiki config`, `wiki update`, `wiki new`, `wiki search` and
  `wiki map` refuse a symlink git tracks where they would write through one,
  before their first write, with exit 2,
  `Cannot write to the wiki: <path> is a symlink git tracks.` and a `hint:`
  line: each link on the path the command names the wiki by, `.wiki`,
  `.wiki/cache` for each of them but `wiki config`, which writes no cache, and
  the files of the search index there for `wiki search`, its rollback journal
  among them, which SQLite writes through a link. For a link on the path that
  names the wiki, the hint says where the link leads and, if the user made it,
  to name the wiki by its real path or enter its folder with `cd -P`, as where a
  home folder kept as a repository tracks the user's own `work -> ../ext/work`,
  with the path and where its link leads quoted as Python's `repr` shows them,
  so a line end or an escape sequence a clone puts in either prints as text; for
  one below the wiki's root, it says a folder can be shared through a symlink
  git does not track. The path a command names the wiki by is its `--path`, read
  from the current directory where it is relative, or the current directory and,
  where the wiki is the `wiki/` folder under it, that folder. The current
  directory is read as the shell reached it, from `PWD` where `PWD` names it, so
  a shell that changes into a wiki through a committed link has the link
  refused; a command started in a folder with no such `PWD` sees only the folder
  the link leads to. git is asked as for the Obsidian install, and a link below
  a `.git` where git cannot tell whether it tracks the link is refused the same
  way, with
  `Cannot write to the wiki: <path> is a symlink, and git could not tell whether it is tracked (<the line git failed with>).`
  A local link to a folder can still point to a wiki kept elsewhere. Read-only
  commands enforce their own traversal and index rules.
- `wiki install --project` refuses a symlink git tracks at `.claude`,
  `.claude/skills`, `.agents` or `.agents/skills`, with or without `--link`,
  before its first write, with exit 2,
  `Cannot install the skill: <path> is a symlink git tracks.` and a `hint:` line
  that says where the link leads, quoted as Python's `repr` shows it, and, if
  the user made the link, that a folder can be shared through a symlink git does
  not track. So is a link git tracks on the current directory as the shell
  reached it, read from `PWD` as the wiki's commands read it, so a shell that
  changes into a project through a committed link has the link refused, its path
  quoted as its `repr` and its hint, if the user made it, to enter its folder
  with `cd -P`. A link below a `.git` where git cannot tell whether it tracks
  the link is refused the same way, with
  `Cannot install the skill: <path> is a symlink, and git could not tell whether it is tracked (<the line git failed with>).`
  A link git does not track is the user's own, and the install follows it, as it
  follows every link outside a repository. One committed link is followed too: a
  skills folder that leads to the other agent's skills folder in the same
  project, `.claude/skills -> ../.agents/skills` or the reverse, so both agents
  share one folder. Its target must be that folder itself, compared by device
  and inode, or, where the folder is not made yet, by its resolved path. A
  counterpart that is itself a link counts only where git does not track it, as
  the user's own, which its own check follows; one git tracks, or cannot tell
  of, is no shared folder. The other agent's folders are checked as any are.
  Every other committed link is refused, `.claude -> .agents` and a link to
  another project's skills folder among them. The skill's own `wiki` folder is
  removed and written anew, so a link there is still replaced. The home install,
  without `--project`, checks no link, as a home kept as a dotfiles repository
  may track its own, such as `~/.claude/skills -> ../.agents/skills`. Before, a
  clone that committed `.claude` or `.agents`, or a skills folder in either, as
  a link had `wiki install --project` remove and write `skills/wiki` wherever
  the link led. 1.x does the same.
- `wiki install` resolves both agents' skills folders through their links before
  it writes the skill into either, as 1.x does. Before, it resolved each at its
  own turn, so with `--link` an `.agents/skills` link that led through
  `.claude/skills/wiki`, such as `../.claude/skills/wiki/..`, resolved through
  the link the first turn had placed there to the checkout's own skills folder:
  the install removed the checkout's skill and left a link to itself.
- Every command that runs git passes it `safe.bareRepository=explicit`, so where
  a clone commits the files git reads as a bare repository at the wiki root,
  whose config names a command, such as `core.fsmonitor`, git 2.38 or later
  refuses that repository and runs no command, and `wiki update`, `wiki lint`
  and the other commands go on as where git gives no answer. Before, git read
  that repository and ran the command. git before 2.38 ignores the setting and
  still runs it. 1.x does the same.
- A value of `OFFLINE_MODE` that is not UTF-8 is shown stripped and in lower
  case in its refusal, as 1.x shows it and as any other value is shown.
- `wiki init` seeds a settings file over a `.wiki/settings.json` that is a
  broken link before the run, as `wiki update` restores one. Before, it refused
  with `Cannot initialize: .wiki/settings.json was made during init.` 1.x does
  the same.
- A malformed JSON file staged in `.wiki/obsidian/` is named, as in
  `Malformed JSON in .wiki/obsidian/app.json: ...`. Before, `wiki init` and
  `wiki config` named `.obsidian/app.json`, a file that did not exist, or named
  no file. 1.x does the same.
- `wiki update` stamps a tracked file saved with CRLF line ends that differs
  from the last commit as edited, however soon after its `updated:` stamp it was
  saved, and writes it once. Before, an edit saved within a minute of the stamp
  was rewritten for its line ends alone, and the next run stamped it and wrote
  it again.
- `wiki update` leaves a frontmatter block it reports as malformed as written,
  even in a file edited since its stamp. Before, it stamped the block, put it in
  order and stripped its blank lines, which could leave a block the next run
  repaired and wrote again.
- `wiki update`, `wiki lint`, `wiki new` and `wiki init` check a repair of a
  frontmatter block that a strict YAML reader rejects in time linear in the
  block's keys. Before, the check that the repair keeps every key took time
  quadratic in them, so a block of 120,000 keys took about 9 seconds in
  `wiki update` where the same block that the reader accepts takes under half a
  second.
- `wiki update`, `wiki update --check` and `wiki new` read the last commit's
  text of the files that differ from it in time linear in the wiki's size.
  Before, each file's read went through every folder above it again, so the
  pages of one large folder that all differed from the last commit, as after
  `wiki init` or an edit of every page, took time quadratic in the folder's
  size: 50,000 such pages in one folder took about two minutes.
- After SIGTERM, `wiki update`, `wiki new` and `wiki lint` print the notes they
  hold, as after SIGINT, and then end by the signal. 1.x now unwinds on SIGTERM
  the same way.
- SIGHUP, such as from a terminal that closes or an ssh session that drops, and
  SIGQUIT (`Ctrl-\`) stop a command as SIGINT does: it stops at its next check,
  removes its temporary files, prints the notes it holds and ends by the signal.
  Before, either signal ended the process at once, and one during a write could
  leave a temporary `.<name>.XXXXXXXX` file beside the file written. A signal
  the command started with ignored, as `nohup` starts it with SIGHUP, stays
  ignored.
- `wiki new` never replaces an `_index.md` that appears while it checks the
  parent folder, such as one another `wiki new` run or an editor writes. It
  refuses with
  `Index already exists: <path> (edit it; the generator never overwrites).` and
  exits 2, as it does for an index that was there from the start.
- On a case-insensitive file system, `wiki new` reads a target typed in another
  case, such as `notes/x` for the folder `Notes`, as the folder on disk spells
  it: its name, exclusion and gitignore checks, the scope it sweeps, and the new
  index's path and `name` all use that spelling. Before,
  `exclude.patterns: ["Notes"]` did not stop `wiki new notes/x`. 1.x now reads
  the target the same way.
- On a file system that also takes a composed and a decomposed accent as one
  name, such as APFS, a folder or scope typed in another case finds its folder
  however the accents of either name are composed. Before, `wiki new café/x` or
  `wiki update café` typed composed, for a folder `Café` stored decomposed,
  rewrote the `name`, heading and links of the folder's pages as `café`. 1.x now
  matches the name the same way.
- Every read of a page or an index refuses a file that is not a regular file,
  such as a FIFO or a folder, with `Cannot read <path> (not a regular file).`
  and exit 2, before it reads a byte. A page swapped for a FIFO just before a
  command reads it, such as between the plan and the write of `wiki update` or
  after the walk of `wiki match`, stops the command that way, and `wiki update`
  writes nothing from the page on; `wiki search` skips the page with its note on
  a page it cannot read. A root `_index.md` that is a FIFO stops
  `wiki map --no-words`, which reads it for the wiki's name. Before, each of
  these waited for a writer to open the FIFO, past the first SIGINT, and a page
  swapped for a folder failed with `[Errno 21] Is a directory`. 1.x now refuses
  the same way.
- The Obsidian template that `wiki init` and `wiki config` copy into
  `.wiki/obsidian/`, and the staged plugin settings `wiki config` copies into
  `.obsidian/plugins/`, folders included, take the mode a new file or folder
  gets: the umask, or the folder's default ACL. A file that already exists keeps
  its mode. Before, the template kept the modes it has in the package, and each
  copied file took the mode of the file it was copied from. 1.x now copies them
  the same way.
- `wiki init` and `wiki config` replace a file they copy into `.obsidian/` that
  stands there as a symbolic link with a regular file, and leave the link's
  target as it was. Each file they copy, into `.obsidian/` or `.wiki/obsidian/`,
  takes the time of its copy. Before, `config` wrote through the link, and each
  copy kept the source file's modification time. 1.x now copies them the same
  way.
- `wiki init` and `wiki config` pass over a dot-named file or folder in
  `.wiki/obsidian/`, such as the `._<name>` AppleDouble files macOS keeps on an
  exFAT or SMB volume, and `.DS_Store`: none is read or copied into
  `.obsidian/`. Before, `._community-plugins.json` stopped both commands with a
  malformed JSON error, and a dot-named file in a staged plugin's folder was
  copied into the vault. 1.x now passes over them the same way.
- `wiki config` and `wiki init` refuse a JSON file `config` reads in
  `.wiki/obsidian/` or `.obsidian/` that is not a regular file, such as a FIFO
  or a folder, with `Cannot read <path> (not a regular file).`, the path
  relative to the wiki root, and exit 2. Before, `config` waited for a writer to
  open such a JSON file that is a FIFO, and failed with
  `[Errno 21] Is a directory` for a folder. 1.x now does the same.
- `wiki init`, `wiki new`, and `wiki update` of a folder below the root, refuse
  an `_index.md` anywhere in the wiki that is neither a regular file nor a
  folder, such as a FIFO, is a broken link or is the same file as another file
  of the walk, before they write anything, with exit 2. `wiki init` refuses one
  that is a folder the same way, as its sweep cannot read it. Before,
  `wiki init` wrote the settings file, the Obsidian template and the root index
  first, `wiki new` the new index and `wiki update` the folder's files, and each
  then stopped with exit 2. `wiki init` also refuses these before its first
  write, so a refused run leaves the tree as it was: a page or index with merge
  conflict markers, one that is not UTF-8 or that it may not read, a
  `.obsidian/` or `.wiki/obsidian/` JSON file that does not read or merge, a
  `.gitattributes` it may not read, and a path the Obsidian install makes that
  stands as the wrong kind, such as a file at `.obsidian/plugins` or a folder at
  a plugin's `main.js`, refused with
  `Cannot install the Obsidian config: .obsidian/plugins is not a folder.`; a
  folder where a run online writes a downloaded plugin's `main.js`, in the vault
  or staged under `.wiki/obsidian/plugins/`, is refused the same way, with
  `... is a folder.`, and a file under `.wiki/obsidian/plugins/` that is not a
  regular file, such as a FIFO, or that it may not read, with
  `... is not a regular file.` or `... cannot be read (Permission denied).`; a
  `.wiki/obsidian` that is a file is refused the same way. Before, it wrote
  `.wiki/` and the root `_index.md` first, and for the files it read later also
  the swept indexes, the Obsidian config and git's merge config. A root
  `_index.md` or settings file made while `wiki init` reads the tree is refused
  with `Cannot initialize: _index.md was made during init.`, not written over. A
  write that fails, such as one into a folder it may not write in, still stops
  it part way. `wiki config` reads and merges each top-level `.obsidian/` JSON
  file before it writes any of them, and refuses the same Obsidian paths and
  staged plugin files before its first write, where before it stopped part way.
  1.x now does the same.
- An `_index.md` that is a broken link, a symlink that reaches no file because
  its target is missing, it loops or its path runs through a file, stops every
  command that walks the wiki with `Cannot read <index> (a broken link).` and
  exit 2, before any write, where an index that is not a regular file stops it.
  Before, `wiki update` swept such an index into a fresh one, `wiki init`
  replaced a root one with a fresh index, and `wiki new` refused one as an index
  to edit. 1.x now does the same.
- `wiki init`, `wiki config`, `wiki update`, `wiki new`, `wiki lint`,
  `wiki map`, `wiki search` and `wiki match` refuse an attributes or ignore file
  that their git calls read and that is a FIFO, or a link to one, with
  `Cannot read <path> (not a regular file).` and exit 2, before they write
  anything. Another kind of file there is left to git, which reads the null
  device, such as a `core.excludesFile` set to `/dev/null`, as empty and a
  folder as no rules. git reads the `.gitattributes` and `.gitignore` of the
  repository's top folder and of each folder down to each path it looks at, the
  `info/attributes` and `info/exclude` files of the repository's git folder, and
  the user's global attributes and ignore files (`core.attributesFile` and
  `core.excludesFile`, by default `git/attributes` and `git/ignore` under
  `$XDG_CONFIG_HOME`, or under `~/.config/` when it is unset or empty). A folder
  the walk leaves out, such as an excluded, gitignored or dot folder, counts for
  `update` and `new` when it holds a tracked file, since `git status` reads its
  attributes. The path is relative to the wiki root, or in full for a global
  file or a git folder outside the repository's folder. `update` and `new`
  refuse such a file once they have walked their scope, so a refusal of the
  walk, such as of a wiki of its own below the scope, comes first, and
  `update`'s notes of the paths git would not track come before it. Before,
  `config` waited for a writer to open a FIFO `.gitattributes`, `lint` waited
  inside `git check-attr`, `update` and `new` inside `git status`, `new` with
  its new index written, and every command that walks the wiki inside
  `git check-ignore`, `init` with its first files written. 1.x now refuses the
  same way.
- Every command that writes a file writes one whose name is within 10 characters
  of the longest a folder takes, such as a page of 82 CJK characters on Linux,
  where a name is at most 255 bytes. The temporary file of a write adds 10
  characters to the file's name, so where that is too long, its own name is cut
  short. Before, every `wiki update` failed with `File name too long` and wrote
  nothing.
- `wiki search` reads a page again on the next search where a read failed for a
  reason that can pass with no change to the page, such as a mode it may not be
  read under or too many open files, and prints its `Skipping` warning each
  time. Before, a page that had never been read was left out of every later
  search until its time or size changed, which `chmod` changes neither of. A
  page that is not UTF-8 or not a regular file is still read again only once it
  changes.
- A `WIKI_THREADS` past what the limit of open files leaves room for, two files
  a thread beside 32 for the rest of the run, runs as many threads as fit, with
  a warning that says so: under macOS's default limit of 256 files, 256 threads
  run as 112. Before, reads failed with `Too many open files`: `wiki search`
  skipped the pages it failed and left them out of later searches, and
  `wiki map`, `wiki update` and `wiki lint` stopped with exit 2. The default of
  8 threads is cut the same way, without a word, under a limit below 48.
- `wiki update` of a folder below the root, and `wiki new` of a folder below
  another, list the wiki's folders once, as 1.x does: the word counts take the
  walk of the whole wiki the run made before its writes. Before, they listed
  every folder again after the writes, which took up to a fifth of the run on a
  wiki of 100,000 pages. A page another process adds during the run is counted
  by the next run, as in 1.x.
- A file larger than memory holds, such as a sparse file of a few petabytes,
  fails each command that reads it with exit 2 and `out of memory: '<path>'`,
  where 1.x prints a bare `Error: ` line. `wiki search` fails on such a page
  too, where it skips a page it cannot read for any other reason. Before, the
  process aborted with exit 134.
- A word-count cache, `.wiki/cache/word_counts.v2.json`, that holds an integer
  of more than 4,300 digits is discarded and rebuilt, as a corrupt cache is.
  Before, `wiki map`, `wiki init`, `wiki update` and `wiki new` stopped with
  exit 2 and Python's
  `Exceeds the limit (4300 digits) for integer string conversion` message, which
  told the user to call `sys.set_int_max_str_digits()`. 1.x still fails this way
  on its own `word_counts.json`.
- `wiki search` fails with exit 2 and
  `cannot index <path>: its modification time is out of range` on a page
  modified after April 2262 or before September 1677, whose time in nanoseconds
  the index cannot hold, as 1.x fails. Before, it indexed the page under a wrong
  time and exited 0.
- The word-count cache, and the journal files of the `wiki search` index, are
  opened without waiting, so a FIFO put in place of one while a command runs
  cannot hold the command. Before, a FIFO that took the file's place between the
  check of its kind and its open made the command wait for a peer.
- `wiki install` follows an agent's skills folder that is a link to a folder not
  made yet: it makes that folder and installs into it, and installs once where
  the link leads to the other agent's folder. Before, it stopped with exit 2 and
  `File exists (os error 17)`. 1.x does the same.
- `wiki install` installs into the home the user database names where `HOME` is
  not set, and under `/` where `HOME` is empty. A `HOME` of `~` is refused with
  `Could not determine home directory.` and exit 2. Before, `HOME` unset or
  empty stopped it with exit 2 and
  `` cannot find the home directory, because `HOME` is not set ``, and a `HOME`
  of `~` had it write the skills under a folder named `~` in the working folder.
  1.x does the same.
- The wheels and the source distribution carry the notices for the Rust standard
  library and compiler-builtins, which every binary links statically, and for
  musl libc, which the binary of each musl wheel links.

## [2.0.0rc1] - 2026-12-10

The first release candidate of wiki 2.0. The `wiki` command is a native binary,
written in Rust, in place of the Python package. It reads and writes the same
files as 1.11 and merges with the same git merge driver, so a wiki needs no
change to move unless a breaking change below names it. Its output changes in
ways a script can notice: progress lines go to stderr, errors start with
`error:`, and Ctrl-C ends the process by the signal (Breaking, below). It is
much faster: on large wikis `wiki update` runs about 7 times faster than 1.10,
`wiki lint` about 12 times, and `wiki map` and `wiki match` 3 to 6 times. The
differences from 1.x are listed below.

Install it as a tool, with uv or pipx:

```bash
uv tool install plasma-wiki==2.0.0rc1
pipx install --force plasma-wiki==2.0.0rc1
```

pip and uv skip a pre-release unless the requirement names one, so a plain
install or upgrade stays on 1.x until 2.0.0 is out. A project that pins wiki
moves by its pin: `plasma-wiki<2` keeps 1.x, `plasma-wiki==2.0.0rc1` tries the
candidate, and `plasma-wiki~=2.0.0` takes 2.0 once it is released, with its
patch releases and no minor release, which may break. Run `wiki install` again
after the upgrade to refresh a copied skill.

The wheels hold the binary for macOS on Apple silicon and for Linux on x86-64
and ARM64, with glibc or musl. On any other platform the install builds the
binary from the source distribution, which needs a Rust toolchain. Each wheel
and the source distribution carries `THIRD-PARTY-NOTICES.txt`, the license texts
of the Rust crates the binary links. The binary runs no Python, but the
installers still need Python 3.11 or newer. At run time it needs:

- `git`, as 1.x does, for the gitignore rules, the files git holds and the merge
  driver;
- `bash`, with `awk`, `sed`, `grep` and the other POSIX tools, for merges of
  `_index.md` files, which run the script 1.x runs;
- `curl`, for the Front Matter Title download in `wiki init` and `wiki config`.
  Without it the download is skipped with a warning, as when offline.

### Breaking

- There is no Python API. The package holds only the `wiki` binary, so
  `import wiki`, the `Wiki` class, its event classes and `on_<kind>` hooks, and
  `wiki.exceptions` are gone. Scripts run the command and read its exit code and
  `--json` output.
- A wiki with a `.wiki/wiki.py` hook is refused by every command but the merge
  driver, with exit 2:
  `the wiki has a hook, "<path>", and this version of wiki runs no hook`. The
  merge driver merges such a wiki without the hook: `_index.md` files take the
  index merge script alone and pages take git's text merge. `wiki trust` is not
  a command, and 2.0 writes nothing to `~/.wiki/settings.json`.
- `--install-completion` and `--show-completion` are unknown options, exit 2.
  `wiki completion <shell>` prints the completion script instead (below).
- A key of `.wiki/settings.json` that no setting has, such as a misspelled
  `exclude.pattern`, is a `wiki lint` issue, so lint exits 1:
  `.wiki/settings.json: unknown key 'exclude.pattern' (ignored)`, typed
  `unknown_settings_key` in `--json`, with `path` and `key`. 1.x reports it as a
  note and passes. `wiki update` and `wiki new` still warn of it and go on, and
  the other two settings warnings, a pattern with a space at either end and
  `naming.leading_digits` with no effect, stay lint notes.
- `wiki search --json` prints one object, as `wiki lint --json` does: the
  results under `results`, each with `path`, `snippet` and `score` as before,
  and their count under `summary.results`. 1.x prints the bare list of results.
- In a wiki that sets `timestamp.timezone` and no `timestamp.format`, stamps end
  with an RFC 3339 offset, `+01:00`, where 1.x writes `+0100`. The default
  format is `%Y-%m-%dT%H:%M:%S%:z`, and `timestamp.format` takes the new
  directive `%:z`, which writes the offset with colons and reads it with or
  without them. So stamps that 1.x wrote still read, and a wiki that wants the
  1.x form sets `timestamp.format` to `%Y-%m-%dT%H:%M:%S%z`. The settings error
  for an unknown directive lists `%:z` among the ones it takes.
- A named time zone's file is looked for in the one folder `TZDIR` names, or in
  the system's zone folders where `TZDIR` is not set or is empty. 1.x reads the
  folders `PYTHONTZPATH` lists, which 2.0 ignores.
- `WIKI_CONFIG_DIR` is ignored. The folders never taken for a wiki's root are
  the home directory and, where `~/.wiki` is a link, the folder that holds the
  link's target. 1.x exempts the folder that holds the one `WIKI_CONFIG_DIR`
  names in place of the second, so where that folder is a `.wiki` that holds
  1.x's `settings.json`, 2.0 reads the folder above it as a wiki root, which
  `wiki update` run below it would fill with indexes and frontmatter. Delete
  that `settings.json`, which 2.0 does not read, or make `~/.wiki` a link to the
  folder.
- The command line is read one argument at a time. A help option or `--version`
  before an argument 1.x refuses (an unknown option, a flag given a value, a
  missing option value at the end) prints the page or the version where 1.x
  prints the usage error. An extra argument before a help option is refused
  where 1.x prints the help page, and so is a `--` first. Every other command
  line gets 1.x's answer, apart from the option values below.
- An option no longer takes a value that opens with a dash, other than a lone
  `-`, from the next argument: that argument is read as an option, a usage error
  with exit 2. `wiki search x --tag --json` is refused where 1.x searches for
  the tag `--json`, and `wiki update --path --check` is refused where 1.x runs
  on a folder named `--check`. A value that opens with a dash is given after an
  `=`, as in `--path=-notes` or `--tag=-draft`. The options whose value may open
  with a dash still take it from the next argument: the slices of `wiki read`
  (`--lines`, `--words`, `--chars` and their short forms, as in `-l -5:`),
  `--desc` and `--content` of `wiki new`, and a negative number for a number
  option (`map --depth`, `map --desc-limit`, `search --limit`), as in
  `--desc-limit -1`.
- A short option's value after an `=` is the text after it: `wiki read p -l=1:2`
  reads lines 1 to 2, where 1.x reads the slice `=1:2` and refuses it.
- A number option (`map --depth`, `map --desc-limit`, `search --limit`) given
  more than once reads every value given, so one that is not a number is a usage
  error even where a later value replaces it, as in `--depth x --depth 1`. 1.x
  reads only the last.

#### Output

- stdout carries only a command's output: a page, a map, the results of `search`
  and `match`, the issues of `lint`, the `Would update:` lines of
  `update --check`, every `--json` document, help, the version and a completion
  script. Every other line goes to stderr, so `update`, `new`, `init`, `config`
  and `install` print nothing on stdout, and `update --check` prints only its
  `Would update:` lines there. A script that read the lines below reads stderr,
  or the exit code, instead. These lines move from stdout to stderr, where names
  that could alter the display are quoted:
  - `Installed wiki -> <path>.` and `Linked wiki -> <path>.` of `wiki install`;
  - `Initialized wiki at: <path>` and `Wiki already initialized at: <path>` of
    `wiki init`;
  - `Updated Obsidian config.` of `wiki config`;
  - `Created <path>.` of `wiki new`;
  - `Updated N files.` and `Nothing to update.` of `wiki update`;
  - the blank line and the
    `N files would change (run without --check to apply).` line, and
    `Nothing to update.`, of `wiki update --check`.
- An error starts with `error:` in place of `Error:`, and the message after it
  is unchanged, on one line. An error only 2.0 has, such as a `WIKI_THREADS`
  whose threads cannot start, prints each cause on a `caused by:` line of its
  own. A few errors end with a `hint:` line that names a remedy: `wiki install`
  where it finds no home directory, and `wiki install --link` in a binary with
  no checkout to link. Usage errors keep the parser's own `error:` layout.
- Warnings and hints on stderr carry a label. A warning starts with `warning:`:
  a notice of a kind 1.x logs as a warning, such as a skipped file or name, an
  unknown or idle setting or a missing settings file, and a skipped plugin
  download, a `.gitattributes` left as it stands, `--settings was not applied`
  and the `WIKI_FREEZE_TIME is set` line. A hint starts with `hint:`: the
  `Run with --full to list each line.` line and its kin, the two lines
  `wiki match` prints for a `[[` or a doubled set operator in a pattern, and the
  Obsidian setup reminder. Progress lines and the other notices, such as the
  change counts of `wiki update` (`Added 2 new links`), keep no label. The
  labels are colored when stderr is a terminal that takes color. Only the labels
  take color.
- Ctrl-C ends the process by `SIGINT`, once the command has stopped at its next
  check and removed its temporary files, with no `Interrupted.` line. A shell
  reports it as exit 130, as before, and stops a script there; a program that
  starts wiki sees death by the signal, such as -2 from Python's `subprocess`,
  where 1.x exits 130. Notices a command held when the signal came still print,
  as in 1.x, except the change counts of a write the signal stopped, such as
  `Adopted 15 bare pages (frontmatter added)`: the write may have made any part
  of its plan, so `wiki update` and `wiki new` print none of them, where 1.x
  prints each as made. `SIGTERM` ends the process by the signal, as in 1.x.
- Exit codes change where a stream cannot take a write:
  - A failed write to stderr changes no exit code. A command whose stderr reader
    has gone exits with its own code, 1 for a negative answer and 2 for an
    error, where 1.11 exits 0 once it has dropped a line, or 1 when the error
    line is the first to meet the closed pipe. A usage error whose message meets
    a closed stderr exits 2, where 1.x exits 1.
  - `--help`, a command's `--help` and `--version` exit 0 when the reader closes
    stdout, where 1.11 exits 1. On a stdout that cannot take the write, such as
    a full disk, they print an `error:` line and exit 2, where 1.11 exits 1 with
    nothing on stderr.
  - A command that changes files writes nothing to stdout, so a stdout that
    cannot take a write no longer fails it: `wiki update > /dev/full` exits 0,
    where 1.11 exits 2.
- New global options, given before or after the command: `--color <WHEN>`
  (`auto`, `always`, `never`) colors the `error:`, `warning:` and `hint:`
  labels, and `-q`/`--quiet` prints no progress lines and no hints a command
  prints on its own, never notices, warnings, errors or stdout.
  `wiki init --quiet` keeps working as the global option, with the same effect.
- `-V` prints the version, as `--version` does, and `wiki help [command]` prints
  the help page of `wiki` or of a command. Help summaries end with no period,
  such as `Update wiki files` for `Update wiki files.`, and the help pages list
  the global options.
- `wiki completion <shell>` prints a completion script for `bash`, `elvish`,
  `fish`, `powershell` or `zsh`, of the public commands and their options.

### Changed

These are the differences from 1.11 found by running both versions on the same
wikis and inputs. Written files, exit codes and the output of the read-only
commands match 1.11 apart from them and the output changes under Breaking.

#### Refused input

- `wiki match` supports most of Python's `re` syntax, not all of it. A pattern
  outside the supported set, past the size limits, or with groups nested more
  than 20 deep is refused with a clear error, exit 2, and so is a search that
  runs out of backtracking space. 1.x runs such patterns.
- A file or folder name the wiki manages that is not valid UTF-8 is refused with
  exit 2 before any write, naming the path. 1.x drops its index row but still
  walks it, and writes a `name:` its own YAML reader then rejects. So is a root
  folder whose name is not valid UTF-8 and whose root index gives no `name`.
  Linux only.
- A pattern, query, name or `--tag` given on the command line that is not valid
  UTF-8 is a usage error, exit 2. 1.x reads each such byte as a surrogate
  escape.
- A path that opens with another user's home, `~name`, is refused with
  `Could not determine home directory.` Your own `~` works as in 1.x.
- A named time zone on a host with no system zone files is refused, unless
  `TZDIR` names a folder that holds the zone's file. 1.x can load it from
  Python's `tzdata` package.

#### Messages and help

- `--help` pages and usage errors use the new parser's layout. Help sentences,
  options, defaults, the stream and exit code 2 are unchanged, apart from the
  help changes under Breaking and a sentence the help of `wiki install --link`
  adds on a binary installed from a git URL. An error raised by wiki's own check
  of a parameter prints only its `error: Invalid value: ...` line, without 1.x's
  usage lines before it. A value of `--limit`, `--depth` or `--desc-limit` that
  is not a number is a usage error in the new parser's words, such as
  `invalid value 'x' for '--depth <INTEGER>': invalid digit found in string`.
- The tail of an error message that a library wrote reads differently: an
  invalid regular expression, an SQLite failure, the cause after
  `Malformed JSON in <name>: `, and a failed plugin download, which quotes
  `curl`'s message where 1.x quotes Python's. The wiki-written start of each
  message, its stream and its exit code are unchanged.
- A `wiki search` index failure other than a bad query, such as a lock held past
  30 seconds or a disk error, reads `cannot use the search index` with SQLite's
  cause, where 1.x prints the raw `sqlite3` exception.
- A `wiki install` failure names the step in its own words, such as
  `cannot prepare the skills directory: ...`, where 1.x prints Python's
  `[Errno 17] File exists: '...'`.
- A write that finds every temporary file name it draws already taken gives up
  after 65,536 names with `too many temporary files exist` and the folder, where
  1.x gives up after 238,328 with
  `[Errno 17] No usable temporary file name found`. Both leave the file
  unchanged and exit 2.
- A bug in wiki prints Rust's panic message and exits 101, where a 1.x bug
  prints a Python traceback.

#### Text and encodings

- wiki reads and writes UTF-8 whatever the locale says. 1.x, under a locale
  whose encoding is not UTF-8, encodes its output in that encoding and exits 2
  on a character it lacks, and on Linux writes non-ASCII names into indexes in a
  doubled encoding.
- Under `wiki lint --json`, a `path_untrackable` note whose path or pattern is
  not valid UTF-8 writes each such byte as the escape `\udcXX`. 1.x fails with
  exit 2 and nothing on stdout under a UTF-8 locale.
- The rules that depend on Unicode (name rules, whitespace, `\w` in patterns,
  NFC) follow Unicode 16.0, as Python 3.14 has it, and frontmatter reads as
  libyaml 0.2.5 reads it. 1.x follows whatever Python and PyYAML build it runs
  under.

#### The merge driver

- A page whose path is not valid UTF-8 is merged as a file the wiki does not
  manage: git's text merge, with no stamps settled. An `_index.md` under such a
  path still takes the index merge.
- A merge whose git writes to stderr while stderr is a closed pipe exits with
  git's own code. 1.x exits 243, which git takes as a failed merge, not a
  conflict: where git's code is 0 or 1, 2.0 settles the merge or records the
  conflict, and 1.x stops the merge with
  `error: failed to execute internal merge`.
- A merge interrupted while git runs prints nothing git wrote to stderr, where
  1.x prints it before `Interrupted.`.
- When `bash` or `git` cannot be started, the error line starts `error:` where
  1.x prints `FileNotFoundError:`, both with exit 255. The merge's own output is
  passed on once it ends, with the same bytes. Bash calls the embedded script
  `merge_index.sh` in its own messages, where 1.x names its path. The
  `git_fence_unavailable` notice 1.x can print while it judges a page is not
  printed.

#### Install

- `wiki install` writes the installing version's own skill.
  `wiki install --link` links to the git checkout the binary was built from. A
  binary installed from a wheel or built from the source distribution has no
  checkout to link, so the command exits 2 before any write. A binary installed
  from a git URL links into the installer's cache. Clearing the cache breaks
  those links, so use a binary built in a development clone.

#### Other

- While another process edits the tree during a run, the outcome can differ, as
  it can between two 1.x runs. `wiki lint` lists the tree once, so a page added,
  renamed or replaced during its walk is reported by 1.x alone.
- `wiki map` stops at a depth of 1,000 folders. The depth limit in 1.x depends
  on Python's recursion limit.
- `WIKI_THREADS` sets how many threads a command reads and checks the wiki with,
  8 by default, and changes no output. A value that is not a positive integer up
  to 256 fails every command but the merge driver with exit 2. 1.x reads no such
  variable.
- Every command but the merge driver fails with exit 2 where its threads cannot
  start, such as past the user's limit on processes, with
  `error: cannot start <N> threads` and the cause on a `caused by:` line. 1.x
  runs on one thread.
- 2.0 keeps its caches in files of its own, beside 1.x's `word_counts.json` and
  `search.db`: the word counts in `.wiki/cache/word_counts.v2.json` and the
  `wiki search` index in `.wiki/cache/search.v2.db`. Neither version reads or
  changes the other's files.

## [1.11.0] - 2026-12-21

### Breaking

- `timestamp.format` accepts only `%Y`, `%m`, `%d`, `%H`, `%M`, `%S`, `%z`, `%%`
  and literal text, and the format must read back the stamp it writes. Any other
  directive is a settings error that names it. So is a digit straight after
  `%z`, whether a directive or a literal one (`%z%H`), since it can read as the
  offset's seconds, and so is a format whose stamp does not parse back, such as
  `%Y %Y`. A NUL character anywhere in the format is refused too, since a stamp
  that holds one never reads back, and so is a format longer than 1,024
  characters, before any other rule is checked. Before, wiki accepted any
  `strftime` string: some blanked every stamp (`%Ez`), some made lint report
  every file (`%s`), and `%Y %Y` crashed lint. A wiki with such a format changes
  it and rewrites its stamps by hand, as any format change requires.
- A number on the command line takes an optional sign and plain digits only, and
  must fit a signed 64-bit integer. That covers the bounds of a `wiki read`
  slice and the options `map --depth`, `map --desc-limit` and `search --limit`.
  Forms that Python happened to read, such as `' 10'`, `1_0` and non-ASCII
  digits, are usage errors: write the number in plain digits. The three options
  are labeled `INTEGER` in help and refuse a value as
  `'<value>' is not a valid integer.` whatever version of typer is installed.
- `wiki lint` reports a `name`, `title`, `desc` or `category` in double quotes
  that holds a control character as a new hard issue. YAML reads a backslash
  there as an escape, so `"$\frac{1}{2}$"` holds a form feed, and `wiki update`
  copies it into the parent index. The issue names the field, its line and each
  character, such as `U+000C (\f)`, and says to write LaTeX in single quotes or
  a block scalar, or to double each backslash. In `--json` its kind is
  `control_character`. A wiki that linted clean with such a value now exits 1
  until the value is rewritten; `wiki update` never rewrites an authored value.
  A wiki with no such value draws no new issue and exits as before.
- `wiki lint` reports a `name`, `title`, `desc` or `category` that is a YAML
  mapping or list, such as an indented `Key: value` line under a bare `desc:`,
  or `title: [Draft]`, as a new hard issue. `wiki update` writes the field's
  source lines into the parent index while other tools read a mapping or a list.
  The issue names the field and its line, and says to quote the value or write
  it as a `>-` block. In `--json` its kind is `nonscalar_field`. A wiki that
  linted clean with such a field now exits 1 until the field is quoted or
  rewritten. A wiki with no such field draws no new issue and exits as before.
- `Wiki.match` raises a `ValueError` for a pattern that does not compile, with
  the message `wiki match` prints (`Invalid regex '<pattern>': <reason>`) and
  Python's error as its cause. Before, it raised Python's error itself:
  `re.error`, or `OverflowError` or `RecursionError` for a repeat count or a
  nesting past the parser's limits. A caller that catches `re.error` catches
  `ValueError` instead. The `wiki match` command still exits 2.
- Commands that write through a symlink tracked by Git refuse the write. Use the
  real wiki path or a local link outside the Git index. Keep `_index.md` and
  files inside bundled skills as regular files. If a package installer symlinked
  the skill files, reinstall the package in copy mode.
- Python callers of `wiki.cli.utils.guard_sigterm()` should use
  `guard_stop_signals()`. It also handles SIGHUP and SIGQUIT.
- `wiki.util.glob.translate(pattern)` returns a compiled glob. Call
  `translate(pattern).match(path)` to get a boolean. Passing the result of
  `translate` to `re.compile` no longer works.

### Added

- `wiki init` (when it scaffolds a wiki), `wiki update`, `wiki new` and
  `wiki lint` warn about a key in `.wiki/settings.json` that wiki does not know,
  at the top level or inside a block, named as a dotted path:
  `.wiki/settings.json: unknown key 'exclude.pattern' (ignored)`. Each warning
  prints once per run, on stderr, before the command's other notes, in the order
  the keys stand in the file. The key is still ignored and exit codes do not
  change. `wiki lint --json` lists each warning in its document instead, as a
  note of kind `settings_warning` (`SettingsWarningEvent`, hook
  `on_settings_warning`) with `path`, `key` and `reason` fields, and
  `wiki lint --count` only counts it. `wiki read`, `search`, `match`, `map`,
  `config` and the merge driver print none. A `.wiki/wiki.py` hook that reads a
  key of its own lists it in its class's `settings_keys` table.
- The same warning names an `exclude.patterns` entry that starts or ends with a
  space, such as `"drafts "`. The pattern is not trimmed: the space is part of
  it, so it leaves `drafts/` indexed.
- The same warning names `naming.leading_digits: false` set without the
  `identifier` rule in `naming.validate`, where the flag has no effect.
- `wiki init --settings` says on stderr when the settings given are not the
  wiki's settings once the command has run:
  `--settings was not applied: init leaves the settings of the wiki at <path> as they are.`
  It still exits 0, and `--quiet` does not hide the line. The same object in
  another key order or spacing prints nothing.
- `-h` works as `--help`, on `wiki` and on every command but the merge driver's
  `wiki _merge`, which takes no help option, so a pathname such as `-h.md` is
  always merged.
- `wiki lint` notes a control character in a page body, or in an index's text
  below `***`: a C0 control other than a tab or a line break, or DEL, such as
  the form feed a tool leaves where `\frac` stood. There is one note for each
  file, with the first line and the count, and a `no-lint` region is skipped. It
  is a note under `lint.strict` too. In `--json` its kind is
  `content_control_character` (`ContentControlCharacterEvent`, hook
  `on_content_control_character`).
- `wiki lint` notes a wiki whose index files are mapped to the merge driver but
  whose pages are not: git maps the root `_index.md` to `merge=wiki` and not a
  page in the wiki root. Such pages merge as plain text and conflict on their
  `updated:` lines. `wiki config` adds the mapping, in a `.gitattributes` in the
  wiki root that you commit. A wiki with no mapping at all, a wiki the
  repository ignores and a wiki outside a repository draw no note. In `--json`
  its kind is `page_merge_unmapped` (`PageMergeUnmappedEvent`, hook
  `on_page_merge_unmapped`).
- A public module, `wiki.exceptions`, holds the package's exception classes.
  `PageDecodeError` is the `UnicodeDecodeError` that `Wiki` raises for a file of
  the wiki that is not valid UTF-8. Its `path` attribute is the file's path from
  the wiki root, and a handler for `UnicodeDecodeError` still catches it.

### Changed

- `.wiki/settings.json` and `init --settings` must be strict JSON. `NaN`,
  `Infinity`, a number too large to represent, a lone surrogate escape, nesting
  128 levels deep and a key named twice in one object are refused with a message
  that names the cause. Before, wiki read such a file, kept only the last of two
  equal keys, and `init --settings` could write a file that is not JSON.
- Every command that reads policy (`wiki update`, `wiki new`, `wiki lint`,
  `wiki map`, `wiki search` and `wiki match`) checks the whole settings file
  before it does anything else, so `wiki update --check` no longer passes on a
  file that `wiki lint` or `wiki map` refuses. The blocks are checked in the
  order the documentation lists them, and the first one at fault is named.
  `wiki read`, `wiki config` and the merge driver still run on a wiki with a
  broken block they do not use.
- A `naming.min_length` above `naming.max_length` is a settings error that names
  both keys. Before, every name was skipped and `wiki update` pruned every index
  row.
- An `exclude.patterns` entry that holds `[^` is refused, with a pointer to
  `[!...]`, the spelling that negates a class. Before, `[^a]` matched `a`, the
  opposite of gitignore.
- When `.wiki/settings.json` is missing but git still holds it, in the `HEAD`
  commit or in the index, `wiki update` (and `--check`), `wiki new`, `wiki lint`
  and `wiki config` stop with exit code 2, write nothing and say to restore the
  file from git. So does `wiki init` on a wiki whose root `_index.md` is missing
  too. Before, `wiki update` recreated the file as `{}` and swept the wiki on
  default settings in the same run, adopting every page the lost
  `exclude.patterns` had kept out. `wiki read`, `search`, `match` and `map`
  still run. A file that `git status` does not list counts as held too, so these
  commands stop in a sparse checkout that leaves `.wiki/` out, and for a file
  marked skip-worktree or assume-unchanged. A wiki whose settings file git does
  not hold is restored as before: outside a repository, with a file never staged
  or committed, or once the file's removal is committed.
- The stderr line that names a missing `.wiki/settings.json` says to restore the
  file from git, or to run `wiki update` to recreate it with default settings.
  Before, it said only that `wiki update` will restore the file. The line prints
  only when nothing stands at the path. A `--path` inside an index tree rooted
  at the home folder, where `.wiki/settings.json` is the trust store, no longer
  draws it, nor the note `wiki lint` counted for it.
- `--path ""` is a usage error, `--path must not be empty.`, in every command
  that takes `--path`. Before, an empty value meant the wiki the current folder
  resolves to, so a script with an unset variable ran on the wrong wiki and
  exited 0. When another argument is bad too, the empty `--path` is the error
  reported, ahead of a malformed slice of `wiki read`. Only a value the option
  parser refuses, such as a `--limit` that is not an integer, comes first.
- An empty `--lines`, `--words` or `--chars` value of `wiki read` is an invalid
  slice. Before, it returned the whole page, so a script with an unset variable
  read a page it meant to slice. `wiki read` also checks its slice before it
  looks for the wiki, so a malformed slice is reported as one whatever a
  non-empty `--path` names.
- `wiki` with no command prints the help page, on stderr, and exits 2. Before,
  it printed a usage line and `Error: Missing command.`

### Fixed

- Diagnostics on stderr quote names that contain control characters, line or
  paragraph separators, bidirectional controls or bytes outside UTF-8. A file
  name cannot add lines to a diagnostic or send a command to the terminal. Names
  in command output on stdout, including JSON, stay unchanged.
- `wiki install` checks both agents' paths before replacing a skill. It refuses
  overlapping source and destination paths, links inside source skills and an
  empty `HOME` for a home install. Empty source directories are skipped.
- `wiki init`, `wiki new` and `wiki update` recheck settings before writing. If
  another writer saves a different policy, rerun the command.
- `wiki update` leaves an index alone if a symlink takes its name during the
  update. The counts cache skips the link too.
- Repeated leading byte order marks in frontmatter no longer shift fields during
  a timestamp rewrite, duplicate a stamp during a merge or require a second
  update.
- `wiki map` checks linked indexes even on a word-count cache hit and follows
  only listed child folders. A folder label on a page or parent link shows as
  broken. Equivalent Unicode spellings cannot redirect a child link to an
  unlisted directory.
- Search rebuilds a damaged wiki index and leaves unrelated SQLite databases
  intact. It refuses links and special files at database and journal paths. To
  move the index, link the whole cache directory. A read-only index or log
  triggers a temporary rebuild for that query. A busy database stays in place.
- Commands check indirect links on the path to a wiki, its configuration and its
  caches. A missing directory before `..` stops a write.
- Git setup skips existing attributes files whose tracking or local edits Git
  cannot confirm. Regex and search diagnostics escape control characters.
- A command that would write through a symlink refuses it when Git names a
  different working tree for the enclosing repository. This protects checkouts
  where two submodules share a Git directory on a case-insensitive volume.
- `wiki read folder` refuses an `_index.md` link that leads outside the wiki,
  just as `wiki read folder/_index.md` does.
- `timestamp.timezone` rejects a `..` path component before looking up a zone
  file.
- A settings error shows the wrong value as JSON: `got null` and
  `got {"a": true}`, where it printed Python's `None` and `{'a': True}`. A value
  longer than 80 characters is cut there with `...`. An entry of
  `naming.validate` or `naming.reserved` that is not a string gets a settings
  error that names the key, such as
  `naming.reserved entry must be a string, got ["x"] in .wiki/settings.json.`,
  in place of a raw Python error or, for a number in `naming.reserved`, no error
  at all.
- A `naming.pattern` with a repeat count past the regex parser's limit, such as
  `a{4294967296}`, or nested deeper than the interpreter's recursion limit, is a
  settings error like any other invalid regex:
  `naming.pattern in .wiki/settings.json is not a valid regex: <reason>`.
  Before, a command printed Python's error alone, naming neither the file nor
  the key.
- A `.wiki/settings.json` that cannot be read (no permission, a folder or a
  symlink loop at its path, a file where the `.wiki` folder belongs) stops each
  command that reads it with an error that names the file and the cause, such as
  `Cannot read .wiki/settings.json (Permission denied).`, in place of a raw
  Python error. A folder or a symlink loop at the path is no longer first
  reported as a missing settings file that `wiki update` will restore, and
  neither a symlink loop nor a file in place of `.wiki` leaves `map` and `lint`
  running on default settings. A byte-order mark, which drew Python's
  `Unexpected UTF-8 BOM` sentence after
  `Malformed JSON in .wiki/settings.json: `, gets a message that says to remove
  it. A `links.external` wiki's settings file gets the same sentence after its
  `links.external wiki '<path>': ` prefix.
- `wiki init` on a folder with no root `_index.md` gives the same error, and
  writes nothing, when a symlink loop stands at the settings path or a file
  stands where the `.wiki` folder belongs, such as
  `Cannot read .wiki/settings.json (Not a directory).` Before, it took the
  settings file for missing and failed with Python's error for the path.
- A page that is not valid UTF-8 stops `wiki read`, `wiki update` and
  `wiki lint` with a message that leads with the page's path and gives the
  offset of the first invalid byte, such as
  `notes/draft.md: not valid UTF-8 at byte 4; re-save the file as UTF-8`, in
  place of Python's codec sentence, which put the path last. The exit code is 2,
  as before, and `Wiki` still raises a `UnicodeDecodeError`. A
  `.wiki/settings.json` or `.obsidian/*.json` file that is not UTF-8 gets the
  same wording: `Malformed JSON in <file>: not valid UTF-8 at byte N`. So does a
  JSON file staged under `.wiki/obsidian/`, where `wiki config` printed the
  codec sentence with no file name, and `wiki trust` gives the byte when it
  refuses a trust store that is not UTF-8.
- `wiki match` says when it skips a page it cannot decode, as `wiki search`
  does: `Skipping <path>: unreadable, or not valid UTF-8` on stderr. Before, a
  match inside such a page was reported as `No matches found.` A file that is
  not a page, such as an image under `--all`, is still skipped in silence. The
  line replaces `Skipping <path>: unreadable during search refresh` in
  `wiki search`, which prints it for a page it cannot open or cannot decode, so
  both commands print the same words.
- `wiki match` reports a pattern that does not compile as
  `Invalid regex '<pattern>': <reason>`, which names the pattern and says it is
  read as a regex. A pattern with an unescaped `[[` gets one line on stderr that
  says `[[` opens a character class and that `\[\[` matches a wikilink, and a
  doubled `--`, `&&`, `~~` or `||` inside a character class gets a line of its
  own. Before, each printed a Python warning that showed an install path and a
  line of wiki's source. The matches and the exit code are unchanged. A
  `naming.pattern` that Python warns about no longer prints that warning either.
- `wiki match` no longer reports a line past the end of a file that ends with a
  newline: the final newline ends the last line and opens no empty one. Before,
  `wiki match '^$' --lines` reported line 15 of a 14-line file, and a pattern
  that can match an empty line hit every file.
- `wiki read --lines` counts lines as `wiki match` numbers them: a line ends at
  a newline and at nothing else. Before, a form feed inside a line, or another
  character Python reads as a line boundary, split the line in two and came back
  as a newline. The diff under a `Requires update` issue of `wiki lint` breaks
  lines the same way.
- Output sent to a pipe or a file keeps the escape sequences a page holds, such
  as color codes, so `wiki read page > file` gives the page's exact bytes, as
  its help promises. Before, they were removed unless the output went to a
  terminal. `wiki match`, `wiki search` and `wiki map` print page text the same
  way.
- `wiki search --json` prints `[]` on stdout when nothing matches, so its output
  always parses as JSON. Before, it printed nothing. The `No matches found.`
  line on stderr and exit 1 are unchanged.
- `wiki map` says `No entries match.` when a name, `--category` or
  `--markdown`/`--no-markdown` left nothing to show. Before, it said
  `Wiki is empty.` of a wiki that holds pages.
- A scope that is not found suggests the fix after
  `Wiki folder not found: '<name>'`. A name that leads with the root's own
  folder name, such as `wiki lint wiki/core --path wiki`, gets
  `(did you mean core?)`, and a page name gets
  `(a scope is a folder and this is a page; did you mean core?)`. A page in the
  wiki root has no folder to name and gets
  `(a scope is a folder and this is a page in the wiki root)`. `Wiki.update`,
  `lint`, `map`, `search` and `match` raise the same `FileNotFoundError` with
  the longer message.
- The help of `wiki new` marks `--desc` and `--content` as required once, where
  it said `(required). [required]`, and the help of `wiki search --limit` states
  its default of 10.
- For a bad backslash escape in a double-quoted frontmatter value, such as
  `title: "Uses \(p\) here"` or `desc: "Uses $\xi$."`, `wiki lint` now says to
  write LaTeX in single quotes or a block scalar, or to double each backslash.
  Before, it said to quote a value that was already quoted. The reason it gives
  for a bad `\x` or `\u` number spells `hexadecimal` correctly, where it read
  `hexdecimal`. On a PyYAML build without libyaml, an escape past U+10FFFF, such
  as `"\U00110000"`, gets the same finding as with libyaml, on the escape's
  line. Before, it was reported on the block's first line with the reason
  `ValueError`.
- `wiki update --check --full` says what would change:
  `Would adopt bare page: notes/draft.md`, `Would add link: ...`,
  `Would prune link: ...`, `Would create index: ...`, `Would restamp ...` and
  `Would overwrite desc: ...`. Before, it printed the lines of a writing run,
  such as `Adopted bare page: notes/draft.md (frontmatter added)`, while the
  file was untouched. A run without `--check` prints the same lines as before.
- The condensed output of `wiki update` names a file it skipped. A skip changes
  no file, so its line is the only record of it: one invalid name, one file
  edited during the run, one file with malformed frontmatter or one empty or
  truncated index prints its own line, such as
  `Skipping notes/a|b.md: invalid name (contains a denied character)`. Before,
  it printed `Skipped 1 invalid name` with no path. When a kind repeats, its
  count line (`Skipped 3 invalid names`) stays and the narration ends with
  `Run with --full to list each line.` `wiki new` prints the same lines for the
  sweep it runs, and its pointer names `wiki update --check --full`. A dry run
  cannot list files edited during a run, so that count line alone draws no
  pointer from `wiki new`.
- `wiki update` prints one count line for indexed paths this machine's git
  ignores when there are two or more, as `wiki lint` does:
  `N indexed paths this machine's git ignores; their rows ship where the files cannot`.
  Before, it printed a line for each path, so a personal ignore rule that
  matched many pages filled the condensed output. One path still prints its own
  line, and `--full` lists each.
- The `wiki update` line about an overwritten desc names the page's real file
  when the page sits beside a file of the same name. For `tools/Makefile.md`
  beside `tools/Makefile` it says `edit it in tools/Makefile.md`. Before, it
  said `tools/Makefile.md.md`, a file that does not exist. `DescOverwriteEvent`
  carries the file in a new optional `page` field; an event built without it
  names the target plus `.md`.
- `wiki init` and `wiki config` no longer fail on a `.gitattributes` that is not
  UTF-8, such as one with a Latin-1 comment. They append the merge mapping the
  file lacks and leave its existing bytes as they are.
- `wiki init` and `wiki config` say when they skip a `.gitattributes` that has
  uncommitted changes, and name the line they did not add:
  `Skipping <path>: it has uncommitted changes, so wiki did not add '**/_index.md merge=wiki'`,
  then the remedy: commit the file and run `wiki config`. There is one stderr
  line for each skipped file, `--quiet` does not hide it, and the exit code
  stays 0. Before, they skipped the file in silence, so the files it would map
  kept merging as plain text. `configure_git_merge_driver` returns the lines,
  where it returned `None`.
- A heading or `desc` that YAML reads as a sexagesimal float of 175 or more
  `:`-separated groups, such as `1` followed by 174 `:0` groups and a `.`, is
  written quoted, as is any other value a strict YAML reader cannot read plain.
  The place values of so many groups overflow a float, whatever the value.
  Before, `wiki update`, `wiki lint` and `wiki new` stopped on it with
  `Error: int too large to convert to float`.
- Frontmatter collections nested past 100 levels are refused in every shape,
  with `collections nested deeper than 100 levels` on the line that passes the
  bound, on every Python and PyYAML build. The levels are counted as YAML nests
  them, from the top-level fields down: a mapping nested by indentation alone, a
  flow collection that opens its line, and a collection under an item, an
  explicit key or any kind of key all count, as do the levels that hold it, so
  100 levels of `[` in a `- ` item nest 101 deep. Before, many such blocks
  reached the YAML reader uncounted, which read them down to its own limit, a
  limit that differs by build, and on some builds the process crashed. A wiki
  that linted clean with such a block, such as 100 levels of `[` under a `- `
  item, now exits 1 with `invalid_yaml` until the nesting is reduced. A wiki
  with no such block draws no new issue. A valid block that only holds many
  brackets or dashes as text is no longer refused. Before, some were, such as a
  quoted value wrapped to column 0 holding more than 100 `[`.
- A frontmatter block behind a `%TAG` directive whose prefix is not UTF-8, such
  as `%TAG !e! tag:%C0%80`, is held to the same 100-level nesting bound as any
  other block. Before, the count of levels stopped at such a directive while the
  YAML reader still read the block, so it was read at any depth: past tens of
  thousands of levels a command failed with
  `collections nested too deep to read`, and on some Python versions the process
  crashed.
- A `timestamp.timezone` whose zone file cannot write stamps is a settings error
  that names the zone and the reason, such as
  `timestamp.timezone 'Etc/Built' names a zone file that cannot be used (its transitions are out of order) in .wiki/settings.json.`
  That is a file with no TZif data; one cut short, or malformed in its counts,
  abbreviations or indicators; one whose footer is not a valid rule or disagrees
  with its last transition; and one Python's `zoneinfo` reads otherwise than RFC
  8536 specifies, writing another offset or failing on some stamps: transitions
  out of order, after 9599-12-30T22:00:00Z or too early for 64-bit arithmetic; a
  first local time type of daylight time at another offset than standard time; a
  transition that sets the clock back past the one before it, or two in a row
  that set it back over the same local times; a local time that one transition
  skips and another repeats, such as a clock set forward an hour and back a
  second later; a daylight time type a day or more from standard time; a first
  header that gives version 1 as a digit, or a footer rule after a second header
  below version 2; and a footer rule with a zero-based day, `J59`, daylight time
  a day or more from standard time, two changes within three days of each other
  or of a year's end, or a first change within four days of the last transition.
  On Python before 3.13.13, and 3.14 before 3.14.4, it is also a file with two
  or more transitions whose last transition is to a daylight time type that is
  not the last type and that no earlier transition gave an offset, from a
  daylight time type or from a standard time type at the same offset: `zoneinfo`
  there reads past the end of the transitions for it, and could crash the
  process; Python 3.13.13, 3.14.4 and later read it. Before, wiki wrote stamps
  from such a file, some with the wrong offset, and called a file with no TZif
  data an unknown zone. A file cut short, or a footer that did not open with a
  line break, stopped a command with Python's own error, and a footer with no
  closing line break hung the command on Python 3.11 and 3.12 and was called an
  unknown zone on later versions. No zone of the current IANA data is refused,
  as the `tzdata` package holds it or as `zic` builds it in full. Two that `zic`
  builds otherwise are, since `zoneinfo` writes some stamps from them with the
  wrong time: a zone whose rules end in daylight time all year, and
  `America/Ojinaga` as `zic` 2022g builds it slim.
- A `timestamp.timezone` whose zone file cannot be read, or that gives an offset
  of a day or more from UTC in a local time type or its footer rule, is a
  settings error in the same form, such as
  `timestamp.timezone 'Etc/Built' names a zone file that cannot be used (it cannot be read: Permission denied) in .wiki/settings.json.`
  Before, a command stopped with Python's own error: the read's, such as
  `[Errno 13] Permission denied: '<path>'`, or, whenever it wrote a stamp with
  `%z` in such an offset, `offset must be a timedelta strictly between ...`; a
  format without `%z` wrote stamps from such a file.
- A `timestamp.timezone` that names a folder of the `tzdata` package, such as
  `America`, or a name too long for a file is an unknown zone, as any other key
  with no zone file is. Before, a command stopped with Python's own error:
  `Is a directory` for a folder on Python 3.11 and 3.12, and
  `File name too long` for a long name wherever `tzdata` is installed.
- When stdout cannot take a command's output (a full device, a file descriptor
  open only for reading, a full non-blocking pipe), the command exits 2 after
  its one `Error:` line, such as `Error: [Errno 28] No space left on device`.
  Before, Python failed again to write the output it still held as it exited: it
  printed `Exception ignored while flushing sys.stdout` and the error once more,
  and the exit code was 120. A reader that closes the pipe early, as `| head`
  does, still ends the command with exit 0. `--help`, a command's `--help` and
  `--version` that stdout cannot take exit 1 with nothing on stderr, as they do
  when a reader closes the pipe. Before, they printed a Python traceback and
  exited 120.
- A stderr that takes no write no longer stops a command, which does its work
  and writes its stdout as with stderr open. Where a reader closed stderr's
  pipe, the command runs to its end and exits 0, as with a closed stdout, and so
  does one that loses stdout too, as `wiki lint 2>&1 | head -n 1` can. A usage
  error, a run with no command, and an `Error:` line that meets the closed pipe
  first exit 1. A stderr closed at startup (`2>&-`) or open only for reading
  drops every line and changes no exit code. Before, a closed pipe stopped a
  command at its first line on stderr, so `wiki update --full` wrote nothing,
  and the run exited 120; a stderr open only for reading did the same; and with
  stderr closed at startup, a usage error was printed on stdout, and `wiki init`
  and `wiki config` exited 2 after a setup with nothing to warn of.
- `wiki new` refuses a folder name on its path that is blank or that opens or
  ends with white space, such as
  `Invalid folder name 'notes ': opens or ends with white space`, and writes
  nothing. The check comes before the naming policy for each name, and the first
  name on the path that breaks either is the one named. Before, `wiki new ' '`
  created a folder named with one space, which `wiki read` could not reach, and
  `wiki new 'notes/sub '` created one beside `notes/sub`.
- A page's words are counted again where `.wiki/cache/word_counts.json` holds a
  count for it below 0 or above the file's size in bytes, which no run writes,
  since a word takes a byte at least. Before, `wiki map` showed that count. A
  cache file that holds a lone surrogate escape, such as `"\ud800"`, or that is
  nested more than 512 levels deep holds no entry, as one that is not JSON does,
  so every page is counted again. Before, the first was read for its other
  entries, and the second was read or, nested past the interpreter's stack,
  stopped a command that reads the counts, such as `wiki map`, with Python's
  error.
- `wiki update` stamps a tracked file saved with CRLF line ends that differs
  from the last commit as edited, however soon after its `updated:` stamp it was
  saved, and writes it once. Before, an edit saved within a minute of the stamp
  was rewritten for its line ends alone, which moved its modification time, so
  the next run stamped it and wrote it again.
- `wiki update` leaves a frontmatter block it reports as malformed as written,
  even in a file edited since its stamp. Before, it stamped the block, put it in
  order and stripped its blank lines, which could leave a block the next run
  repaired and wrote again.
- A file that `wiki update`, `wiki new`, `wiki init` or `wiki config` writes for
  the first time takes the mode any new file gets in its folder. On Linux, a
  folder's default ACL sets that mode in place of the umask: under
  `u::rwx,g::rwx,o::---` and umask `022` a new `_index.md` is `0660`. Before,
  wiki set it to `0666` less the umask, `0644`. A file that already exists keeps
  its mode, as before. The same holds for the Obsidian template that `init` and
  `config` copy into `.wiki/obsidian/`, and for the staged plugin settings
  `config` copies into `.obsidian/plugins/`, folders included. Before, the
  template kept the modes it has in the package, and each copied file took the
  mode of the file it was copied from.
- `wiki init` and `wiki config` replace a file they copy into `.obsidian/` that
  stands there as a symbolic link with a regular file, and leave the link's
  target as it was. Each file they copy, into `.obsidian/` or `.wiki/obsidian/`,
  takes the time of its copy. Before, `config` wrote through the link, and each
  copy kept the source file's modification time.
- A SIGINT or SIGTERM that arrives while a file is written leaves no
  `.<name>.XXXXXXXX` temporary file beside it. A SIGTERM now unwinds the run as
  a SIGINT does, so `update`, `new` and `lint` print their notes, and then ends
  the process by the signal, with no `Interrupted.` line. Before, a SIGINT that
  landed just as the temporary file was made, or any SIGTERM during a write,
  left the temporary file behind.
- `wiki new` never replaces an `_index.md` that appears while it checks the
  parent folder, such as one another `wiki new` run or an editor writes. It
  refuses with
  `Index already exists: <path> (edit it; the generator never overwrites).` and
  exits 2, as it does for an index that was there from the start. Before, both
  runs printed `Created` and one index was lost. An `_index.md` that appears as
  a dangling symlink in that time counts as an index too.
- On a case-insensitive file system, `wiki new` reads a target typed in another
  case, such as `notes/x` for the folder `Notes`, as the folder on disk spells
  it: its name, exclusion and gitignore checks, the scope it sweeps, and the new
  index's path and `name` all use that spelling. Before,
  `exclude.patterns: ["Notes"]` did not stop `wiki new notes/x`, the new index
  was named `notes/x`, and the run checked the excluded folder as its scope.
- On a file system that also takes a composed and a decomposed accent as one
  name, such as APFS, a folder or scope typed in another case finds its folder
  however the accents of either name are composed. Before, `wiki new café/x` or
  `wiki update café` typed composed, for a folder `Café` stored decomposed,
  rewrote the `name`, heading and links of the folder's pages as `café`.
- Every read of a page or an index refuses a file that is not a regular file,
  such as a FIFO, a socket or a folder, with
  `Cannot read <path> (not a regular file).` and exit 2, before it reads a byte.
  A page swapped for a FIFO just before a command reads it, such as between the
  plan and the write of `wiki update` or after the walk of `wiki match`, stops
  the command that way, and `wiki update` writes nothing from the page on;
  `wiki search` skips the page with its note on a page it cannot read. A root
  `_index.md` that is a FIFO stops `wiki map --no-words`, which reads it for the
  wiki's name. A word-count cache that is a FIFO is rebuilt, as a corrupt one
  is, by `wiki map` and `wiki update`. Before, each of these waited for a writer
  to open the FIFO, and a page swapped for a folder failed with Python's
  `Is a directory` error.
- `wiki init` and `wiki config` pass over a dot-named file or folder in
  `.wiki/obsidian/`, such as the `._<name>` AppleDouble files macOS keeps on an
  exFAT or SMB volume, and `.DS_Store`: none is read or copied into
  `.obsidian/`. Before, `._community-plugins.json` stopped both commands with a
  malformed JSON error, and a dot-named file in a staged plugin's folder was
  copied into the vault.
- `wiki config` and `wiki init` refuse a staged plugin file that is a FIFO or a
  socket with
  `Cannot install the Obsidian config: <path> is not a regular file.`, and a
  JSON file `config` reads in `.wiki/obsidian/` or `.obsidian/` that is not a
  regular file, such as a FIFO or a folder, with
  `Cannot read <path> (not a regular file).`, the path relative to the wiki
  root, and exit 2, before either writes anything. Before, such a plugin file
  stopped the install with Python's copy error, `config` waited for a writer to
  open such a JSON file that is a FIFO, and failed with
  `[Errno 21] Is a directory` for a folder.
- `wiki new` refuses an `_index.md` from the wiki root down to the new folder's
  parent that is neither a regular file nor a folder, such as a FIFO, with
  `Cannot read <path> (not a regular file).` and exit 2, before it writes
  anything. Before, a FIFO root index above a parent below the root was left
  alone, and the new index and its parent's row were written.
- `wiki init`, `wiki config`, `wiki update`, `wiki new`, `wiki lint`,
  `wiki map`, `wiki search` and `wiki match` refuse an attributes or ignore file
  that their git calls read and that is a FIFO, or a link to one, with
  `Cannot read <path> (not a regular file).` and exit 2, before they write
  anything. Another kind of file there is left to git, which reads the null
  device, such as a `core.excludesFile` set to `/dev/null`, as empty and a
  folder as no rules. git reads the `.gitattributes` and `.gitignore` of the
  repository's top folder and of each folder down to each path it looks at, the
  `info/attributes` and `info/exclude` files of the repository's git folder, and
  the user's global attributes and ignore files (`core.attributesFile` and
  `core.excludesFile`, by default `git/attributes` and `git/ignore` under
  `$XDG_CONFIG_HOME`, or under `~/.config/` when it is unset or empty). A folder
  the walk leaves out, such as an excluded, gitignored or dot folder, counts for
  `update` and `new` when it holds a tracked file, since `git status` reads its
  attributes. The path is relative to the wiki root, or in full for a global
  file or a git folder outside the repository's folder. Before, `config` waited
  for a writer to open a FIFO `.gitattributes`, `lint` waited inside
  `git check-attr`, `update` and `new` inside `git status`, `new` with its new
  index written, and every command that walks the wiki inside
  `git check-ignore`, `init` with its first files written.
- An `_index.md` that is not a file of its own stops every command that walks
  the wiki with an error that names it, and exit 2, before the command writes
  anything. One that is the same file as another file of the walk, through a
  symlink or a name that differs only in case on a case-insensitive filesystem,
  gives `Cannot read notes/_index.md (the same file as notes/page.md).` Before,
  `wiki update` replaced such a symlink with a regular index built from the
  page's text, so the folder's index took the page's `desc` and body; under a
  name that differs only in case, the index and the page overwrote each other on
  alternate runs, so `wiki update` never settled. One that is a broken link, a
  symlink that reaches no file, gives
  `Cannot read notes/_index.md (a broken link).` Before, `wiki update` and
  `wiki init` swept such an index into a fresh one, and `wiki new` replaced one
  at its target with a file. One that is a symlink to any other file, such as
  one outside the wiki or in `.git`, gives
  `Cannot read notes/_index.md (a symlink).` Before, `wiki update` read such a
  link and wrote the text of the file it reaches, where that file held a
  frontmatter block, into a regular index in the tree, where the next commit
  takes it. The commands that walk the wiki are `wiki update`, `wiki new`,
  `wiki lint`, `wiki search`, `wiki match`, `wiki init` when it sweeps a tree,
  and `wiki read` of a name it does not find. `wiki map` checks linked indexes
  when reading them or computing counts. `wiki update` of a subtree and
  `wiki new` stop for such an index anywhere in the wiki, one that is a FIFO
  included, since they refresh the word counts of the whole wiki; before, they
  wrote the folder first, then exited 0, or waited for a writer at a FIFO.
  `wiki update --check` of a subtree looks at its scope alone. `Wiki` raises the
  error as a `ValueError`.
- `wiki init` runs every check that can refuse it before its first write, so a
  refused run exits 2 and leaves the tree as it was. It checks for an
  `_index.md` that is not a file of its own, or that is a folder, which its
  sweep cannot read (`Cannot read notes/_index.md (not a regular file).`); a
  page or index with merge conflict markers, or one that is not UTF-8 or that it
  may not read; a `.obsidian/` or `.wiki/obsidian/` JSON file that does not read
  or merge; a `.gitattributes` that is a folder or that it may not read; and the
  Obsidian install, as the next entry says. Before, it wrote `.wiki/` and the
  root `_index.md` first, and for the files it read later also the swept
  indexes, the Obsidian config and git's merge config; at an index that is a
  FIFO it then waited for a writer, and at one that is a folder it stopped with
  `[Errno 21] Is a directory`. A root `_index.md` or settings file that another
  writer makes while `wiki init` reads the tree is refused with
  `Cannot initialize: _index.md was made during init.`, not written over. A
  write that fails, such as one into a folder it may not write in, still stops
  it part way.
- `wiki init` and `wiki config` check the whole Obsidian install before their
  first write, and `wiki config` reads the merge driver's `.gitattributes` files
  first too, so a refused run exits 2 and writes nothing. A path the install
  makes that stands as the wrong kind, such as a file at `.obsidian/plugins` or
  `.wiki/obsidian`, is refused with
  `Cannot install the Obsidian config: .obsidian/plugins is not a folder.`, and
  a folder where it writes a file with `... is a folder.`: at a bundled plugin's
  `main.js`, or, in a run online, at a downloaded plugin's `main.js` or
  `manifest.json`, in the vault or staged under `.wiki/obsidian/plugins/`. A
  staged plugin file it may not read gives
  `... cannot be read (Permission denied).`, and a `.wiki/obsidian/` folder it
  may not list gives Python's `[Errno 13] Permission denied` line. `wiki config`
  reads and merges every top-level `.obsidian/` JSON file before it writes any
  of them, and names a malformed JSON file staged in `.wiki/obsidian/` as that
  file, as in `Malformed JSON in .wiki/obsidian/app.json: ...`. A run offline
  downloads nothing, so it passes over a folder at a downloaded plugin's
  `main.js` and says to re-run `wiki config` online. Before, each of these
  stopped the run part way, a `.gitattributes` that is a folder with
  `[Errno 21] Is a directory` after the whole vault was written; a
  `.wiki/obsidian` that is a file, or a staged folder it may not list, was
  passed over, and the run exited 0 with part of the config installed; and a
  malformed staged file was named as the vault file the install had just written
  with its text, or not named at all.
- A word-count cache, `.wiki/cache/word_counts.json`, that holds an integer of
  more than 4,300 digits is discarded and rebuilt, as a corrupt cache is.
  Before, `wiki map`, `wiki init`, `wiki update` and `wiki new` stopped with
  exit 2 and Python's
  `Exceeds the limit (4300 digits) for integer string conversion` message, which
  told the user to call `sys.set_int_max_str_digits()`.
- `wiki init` and `wiki config` wire the merge driver in a repository whose top
  folder's name ends in white space, such as a space. Before, they read the name
  without it: where a folder of that shorter name beside it held a repository,
  they wrote git's merge config and the index mapping there, and else they
  stopped with exit 2, `wiki init` after it had written the wiki.
- `wiki init` refuses a new root index or settings file that another writer
  creates after the initial checks. `wiki update` skips a new index or missing
  settings file if another writer claims its name first. On filesystems without
  hard links, wiki rechecks the name just before the final rename, which narrows
  the race but cannot eliminate it.
- `wiki init` and `wiki config` skip an untracked `.gitattributes` even when git
  ignores it or `status.showUntrackedFiles` hides it. They also skip the file
  when `git status` fails. The warning names the missing mappings. A symlink at
  that path, even a broken one, stops the run before the first write.
- The merge driver git runs, `wiki _merge`, reads a wiki in a folder at the top
  of the repository whose name starts with `~`, such as `~`, as that folder.
  Before, it read the home folder's settings in its place, so a merge of the
  wiki's pages and indexes ignored its own settings, such as its timezone, and
  two sides whose zoned `updated:` stamps differed conflicted on the stamp.
- `wiki _merge` checks all three original inputs before settling timestamps. A
  NUL byte causes a conflict and leaves the current branch's file intact. An I/O
  failure or a failure to start Git or Bash stops the merge (exit 255).
- Every command that writes a file writes one whose name is within 10 characters
  of the longest a folder takes, such as a page of 82 CJK characters on Linux,
  where a name is at most 255 bytes. The temporary file of a write adds 10
  characters to the file's name, so where that is too long, its own name is cut
  short. Before, every `wiki update` failed with `File name too long` and wrote
  nothing.
- `wiki search` reads a page again on the next search where a read failed for a
  reason that can pass with no change to the page, such as a mode it may not be
  read under or too many open files, and prints its `Skipping` warning each
  time. Before, a page that had never been read was left out of every later
  search until its time or size changed, which `chmod` changes neither of. A
  page that is not UTF-8 or not a regular file is still read again only once it
  changes.
- SIGHUP, such as from a terminal that closes or an ssh session that drops, and
  SIGQUIT (`Ctrl-\`) stop a command as SIGTERM does: it unwinds as after a
  SIGINT, removes the temporary file of a write in progress, prints the notes it
  holds where stderr still takes them and ends by the signal, with no
  `Interrupted.` line. Before, either signal ended the process at once, and one
  during a write could leave a temporary `.<name>.XXXXXXXX` file beside the file
  written. A signal the command started with ignored, as `nohup` starts it with
  SIGHUP, stays ignored.
- `wiki init` and `wiki config` refuse a symlink git tracks where the Obsidian
  install writes in a folder or reads a file, with exit 2 and
  `Cannot install the Obsidian config: <path> is a symlink git tracks.`, which
  goes on to say a folder or file can be shared through a symlink git does not
  track, before their first write: `.wiki/obsidian`, `.obsidian`,
  `.obsidian/plugins`, a plugin's folder, a file or folder of a staged plugin,
  and a top-level `.json` file of `.wiki/obsidian/` or `.obsidian/` that the
  install reads, as the wiki's folder and `.wiki` fall under the rule of every
  command that writes in the wiki (below). git tracks a link that the index of a
  repository enclosing the link's folder holds, one a clone checked out or one
  the user added: the wiki's own repository, a submodule, a repository cloned
  inside the wiki, and the repository around a submodule. They run git only in
  each folder that holds a `.git`, from the link's folder up, the innermost
  first, so git finds that `.git` first and never a bare repository whose files
  a clone commits elsewhere, whatever git's version. git reads each folder's
  index with that folder as its working tree, whatever the repository's own
  settings name, so a submodule whose module folder another submodule's settings
  point elsewhere is still read; a bare clone's `.git` file names a repository
  that holds no index of its own, and so lists no link. The link counts under
  any name the volume finds at the path, such as `.OBSIDIAN` or `Wiki/.obsidian`
  for `wiki/.obsidian` where it folds case. A tracked link that stays inside the
  wiki is refused too, as it can lead to a file git does not track, such as one
  in `.git`. A link below a `.git` where git cannot tell whether it tracks the
  link, as where git is missing from the `PATH`, refuses the repository for its
  owner, or finds no repository in a stray `.git` above the wiki, is refused the
  same way, with
  `Cannot install the Obsidian config: <path> is a symlink, and git could not tell whether it is tracked (<the line git failed with>).`
  A link git does not track is the user's own, such as an `.obsidian` folder
  shared between vaults, and they follow it, as they follow every link in a wiki
  outside a repository. Before, they followed each link: a clone's committed
  `.obsidian` link to a folder outside the wiki had `wiki config` merge the
  staged JSON into the files there, such as a tool's settings, and a committed
  link to a private file had its text copied into the vault, where the next
  commit takes it. A file the install copies that stands in the vault as a
  symlink is still replaced with a regular file.
- `wiki init`, `wiki config`, `wiki update`, `wiki new`, `wiki search` and
  `wiki map` refuse a symlink git tracks where they would write through one,
  before their first write, with exit 2 and
  `Cannot write to the wiki: <path> is a symlink git tracks.`: each link on the
  path the command names the wiki by, `.wiki`, `.wiki/cache` for each of them
  but `wiki config`, which writes no cache, and the files of the search index
  there for `wiki search`, its rollback journal among them, which SQLite writes
  through a link. For a link on the path that names the wiki, the refusal goes
  on to say where the link leads and, if the user made it, to name the wiki by
  its real path or enter its folder with `cd -P`, as where a home folder kept as
  a repository tracks the user's own `work -> ../ext/work`, with the path and
  where its link leads quoted as Python's `repr` shows them, so a line end or an
  escape sequence a clone puts in either prints as text; for one below the
  wiki's root, it says a folder can be shared through a symlink git does not
  track. The path a command names the wiki by is its `--path`, read from the
  current directory where it is relative, or the current directory and, where
  the wiki is the `wiki/` folder under it, that folder. The current directory is
  read as the shell reached it, from `PWD` where `PWD` names it, so a shell that
  changes into a wiki through a committed link has the link refused; a command
  started in a folder with no such `PWD` sees only the folder the link leads to.
  git is asked as for the Obsidian install, and a link below a `.git` where git
  cannot tell whether it tracks the link is refused the same way, with
  `Cannot write to the wiki: <path> is a symlink, and git could not tell whether it is tracked (<the line git failed with>).`
  A local link to a folder can still point to a wiki kept elsewhere. Read-only
  commands enforce their own traversal and index rules.
- `wiki install --project` refuses a symlink git tracks at `.claude`,
  `.claude/skills`, `.agents` or `.agents/skills`, with or without `--link`,
  before its first write, with exit 2 and
  `Cannot install the skill: <path> is a symlink git tracks.`, which goes on to
  say where the link leads, quoted as Python's `repr` shows it, and, if the user
  made the link, that a folder can be shared through a symlink git does not
  track. So is a link git tracks on the current directory as the shell reached
  it, read from `PWD` as the wiki's commands read it, so a shell that changes
  into a project through a committed link has the link refused, its path quoted
  as its `repr` and, if the user made it, the advice to enter its folder with
  `cd -P`. A link below a `.git` where git cannot tell whether it tracks the
  link is refused the same way, with
  `Cannot install the skill: <path> is a symlink, and git could not tell whether it is tracked (<the line git failed with>).`
  A link git does not track is the user's own, and the install follows it, as it
  follows every link outside a repository. One committed link is followed too: a
  skills folder that leads to the other agent's skills folder in the same
  project, `.claude/skills -> ../.agents/skills` or the reverse, so both agents
  share one folder. Its target must be that folder itself, compared by device
  and inode, or, where the folder is not made yet, by its resolved path. A
  counterpart that is itself a link counts only where git does not track it, as
  the user's own, which its own check follows; one git tracks, or cannot tell
  of, is no shared folder. The other agent's folders are checked as any are.
  Every other committed link is refused, `.claude -> .agents` and a link to
  another project's skills folder among them. The skill's own `wiki` folder is
  removed and written anew, so a link there is still replaced. The home install,
  without `--project`, checks no link, as a home kept as a dotfiles repository
  may track its own, such as `~/.claude/skills -> ../.agents/skills`. Before, a
  clone that committed `.claude` or `.agents`, or a skills folder in either, as
  a link had `wiki install --project` remove and write `skills/wiki` wherever
  the link led.
- Every command that runs git passes it `safe.bareRepository=explicit`, so where
  a clone commits the files git reads as a bare repository at the wiki root,
  whose config names a command, such as `core.fsmonitor`, git 2.38 or later
  refuses that repository and runs no command, and `wiki update`, `wiki lint`
  and the other commands go on as where git gives no answer. Before, git read
  that repository and ran the command. git before 2.38 ignores the setting and
  still runs it.
- `wiki init` and `wiki config` refuse a `.gitattributes` the merge driver's
  wiring reads that is a symlink, with exit 2 and
  `Cannot read <path> (a symlink).`, before their first write, as git reads none
  through a link. Before, they copied the text of the file the link reaches into
  a regular `.gitattributes` in its place, where the next commit takes it.
- A JSON file `wiki init` or `wiki config` merges, in `.obsidian/` or
  `.wiki/obsidian/`, that is nested more than 512 levels deep or that holds a
  lone surrogate escape, one no other escape pairs, such as `"\ud800"`, is
  refused with exit 2 before any write, as
  `Malformed JSON in <path>: nested more than 512 levels deep: ...` or
  `Malformed JSON in <path>: lone surrogate '\ud800' in a string: ...`. Before,
  the file was read as deep as the Python running wiki allows, about 990 levels
  on 3.11 and 3.12 and about 10,000 on 3.13, so whether it merged depended on
  the Python, and a lone surrogate was merged and written back. A staged file
  with no vault copy is still copied as it stands.
- An `exclude.patterns` glob that holds many stars in one segment, such as
  `*a*a*a*a*a*a*a*a*b`, judges a name in time linear in its length. Before, a
  run of stars backtracked through every way to split a name it did not match,
  so every command that walks the wiki could run for minutes, or without end, on
  one page with a long name.
- An `exclude.patterns` glob that holds many `**` segments, such as fourteen
  `**/a/` and then `b`, judges a deep path at once. Before, the runs backtracked
  through every way to place them in a path they did not match, so every command
  that walks the wiki could run without end on one page deep in folders.

## [1.10.0] - 2026-11-27

### Added

- A `WIKI_FREEZE_TIME` environment variable, a test switch, not a setting: an
  RFC 3339 instant, such as `2026-01-02T03:04:05Z`, that every clock read
  returns in place of the current time, so two runs given one value write the
  same stamps whenever they run. While it is set, each command opens stderr with
  `WIKI_FREEZE_TIME is set: timestamps use its fixed instant, not the clock.`; a
  value of any other form fails the command with exit 2 before it does anything.
  Help, `--version`, a command line that does not parse and the git merge driver
  never read it.

### Changed

- Every command that walks the wiki (`map`, `lint`, `update`, `search` and
  `match`) is faster under a long `exclude.patterns` list. A pattern with no
  wildcard (`*`, `?` or `[`) is looked up by its text rather than matched
  against each path and each of its parent folders in turn, so the walk's cost
  no longer grows with the count of such patterns; a pattern that holds a
  wildcard is matched as before. Each path is excluded or kept as it was, and
  the same pattern is named for it.
- `wiki lint`, `wiki update` and `wiki update --check` are faster in a
  repository with a large git index. The check behind the note for a path the
  running machine's git ignores asked git about every page and `_index.md` of
  the wiki with the git index in play, which git answers with a scan of its
  whole index per path. It now asks git first which of those paths an ignore
  pattern on disk matches, and puts only those to the index-aware check.
- `wiki lint`, `wiki update` and `wiki update --check` note ignored pages
  differently in two repository shapes. In a wiki that holds a git submodule, a
  run whose scope takes in the submodule notes an ignored page outside it, where
  such a run drew no note before; an ignored page inside the submodule still
  silences the notes of that run. A page ignored only by a `.gitignore` that a
  sparse checkout keeps in the index and off disk draws no note.
- The first `wiki search` in a wiki, which builds the search index, and a search
  after many pages changed, as a branch switch or a merge leaves them, no longer
  scan the index once per page: the build grows with the count of pages rather
  than with its square, and stale rows are dropped in one pass. A query builds
  snippets for the pages it returns alone, rather than for each page that led
  the ranking at some point of its scan. The results, snippets and scores are
  the same.
- The notices `wiki search` writes for pages it cannot read come in path order,
  rather than in an order that changed from run to run.
- `wiki --help`, each command's help page and usage errors print as plain text,
  without boxes or markup.
- `wiki install` follows a linked `.claude/skills` or `.agents/skills` folder to
  where it leads, so two folders linked to one place get the skill once, and the
  report names the folder the skill lands in.
- The hint the git merge driver plants above an add/add `_index.md` body
  conflict says to leave new-directory index bodies empty until the branches
  have merged.

## [1.9.0] - 2026-10-25

### Fixed

- `wiki update`, and its `--check` dry run, no longer rewrite the git index. The
  check for files edited by hand read them with a working-tree `git diff`, which
  saves refreshed file stat data under `index.lock` even with optional locks
  off, so a `git add` or commit run in the same worktree at that moment could
  fail on the lock. The check now reads `git status` without the lock.

## [1.8.0] - 2026-10-23

### Added

- `wiki update` restamps a file edited by hand since its `updated:` stamp.
  Inside a git repository, a tracked file whose text differs from HEAD while its
  `updated:` still equals HEAD's is restamped as the tool's own writes are,
  named in a `Restamped` line, and listed by `wiki update --check` (not by
  `wiki lint`), unless the file was last modified within its stamp's own period
  (a second by default, a day under a date-only format) or within a minute after
  the stamp, where a write leaves the same stamp. A stamp already moved stands,
  and untracked files, files the wiki does not index, and files with no
  `updated:` are never judged. A clean checkout, a fresh clone, or a wiki
  outside git restamps nothing, so `updated:` no longer falls behind edits made
  outside a run.
- An opt-in `lint.strict` setting in `.wiki/settings.json`. When true,
  `wiki lint` reports each stale link in index or page prose as a hard issue
  that fails the run, rather than a soft note. The line and its `--json` kind,
  `link_stale`, are the same either way, so a gate that filtered the notes for
  that kind can read the issues instead. A `links.external` entry naming no
  folder on this machine stays a note.
- The merge driver settles the `updated:` stamp of every wiki page it merges,
  not only `_index.md`: both sides take the later stamp, and over a base with no
  `created:` the earlier `created:`, before the text merge. A page whose two
  branches each edited their own part and ran `wiki update` now merges clean
  instead of conflicting on the stamp line; an excluded or gitignored page, or
  one whose wiki hook cannot load, gets a plain text merge. `wiki init` and
  `wiki config` map the wiki's pages in a `.gitattributes` in the wiki root
  (`# Wiki page merge driver`, `*.md merge=wiki`), so Markdown outside the wiki
  keeps git's own merge and any rule set for it; the repository root keeps the
  index lines alone. Run `wiki config` and commit the new file to adopt it.
- The registered merge driver falls back to git's own text merge, its conflicts
  labeled `ours`/`theirs`, when `wiki` is not on PATH, so a merge without the
  CLI shows both sides of a conflict rather than leaving the current branch's
  file alone without markers. Each clone picks up the new driver on its next
  `wiki config`.

### Fixed

- A `.wiki/wiki.py` hook that exits while the merge driver loads it (a
  `sys.exit` in its constructor) no longer ends the driver before it merges. The
  driver skips its hook steps, as it does for a hook that fails to load, and the
  merge runs; before, the driver exited with the hook's code, so an exit 0 left
  the current branch's file as the merge, the other side's edits lost.
- A file or folder whose name starts with `:` is judged by the gitignore checks
  as itself. Git read such a path as pathspec magic, so `:notes` was judged as
  `notes`: an ignore rule for `notes` kept `:notes` out of the index and made
  `wiki new` refuse it. Every git probe now names its path literally.
- The `_index.md` merge driver reads a link row as `wiki update` does, as a
  whole line, so a desc line that opens on a wikilink, such as
  `[[core/design|design]] explains each stage.`, stays with its row. A row one
  side edited by adding such a line while the other side deleted it is kept with
  the new line, rather than dropped with the line moved into the row above, and
  a row the other side deleted stays deleted when another row's desc line opens
  on a link to it.
- The `_index.md` merge driver reads a link row a formatter escaped (`\[\[`) as
  `wiki update` does, with the escapes undone, so a side whose link rows carry
  this damage merges like any other: its added rows ride over, its edits land,
  its deletions stay deleted, and an escaped row and the other side's copy of it
  are one entry rather than two rows. A row brought over from the other side
  lands with its row line repaired. A line in the damage shape that still reads
  as no row, such as an escaped desc line opening on a wikilink, holds that
  side's deletions until the next `wiki update`. `Wiki.canonicalize_index`
  returns an index with two rows for one target unchanged, so `wiki _merge`
  leaves such a merge for `wiki update` to resolve.
- A wiki whose enclosing repository a caller's `GIT_CEILING_DIRECTORIES` hides
  reads as outside a repository, as its git calls already read it, so
  `wiki update` and `wiki lint` no longer note on every run that the gitignore
  fence is unavailable and ask whether git is installed.
- `wiki update` and `wiki lint` no longer note a path that a negated ignore
  pattern re-includes as one this machine's git ignores. Git tracks such a path,
  so its row ships with it, and a wiki whose `.gitignore` ignores `*` and
  re-includes `!*.md` no longer draws the note for every page and index.
- `wiki new` judges a folder that does not exist yet by the `_index.md` it would
  write, so a `.gitignore` that ignores `*` and re-includes `!*/` and `!*.md`
  admits the new folder. Git cannot tell that a missing path is a folder, so
  `!*/` never re-included it, and `wiki new` refused every new folder under such
  an allowlist. A repository that ignores `_index.md` files now refuses every
  new folder, since the index could never be committed.
- A wiki at its repository's top level keeps its gitignore fence under a
  `.gitignore` that ignores `*` and re-includes what it tracks (`!*/`, `!*.md`).
  Git reads the top level as ignored under any `*` line, and the wiki took that
  for a wiki its repository keeps out, so it dropped the fence and indexed the
  files the allowlist leaves out. The exemption now also needs the root
  `_index.md` to read as ignored, so a top-level wiki whose `.gitignore` ignores
  everything stays exempt.
- `wiki _merge` replaces a clean `_index.md` merge whole when it sets the H1 and
  row order, so a write that fails leaves the file as the driver merged it and
  the driver's exit code stands: `wiki _merge` no longer exits 2, which git
  reads as a conflict, over a file the failed write left in part. A read-only
  merged file is rewritten too.
- An `_index.md` merge keeps the later of the two sides' `updated:` stamps, so a
  merge in which only the other branch re-stamped the index no longer leaves the
  current branch's older stamp on the merged result. Over a base index with no
  `created:` stamp, the merge keeps the earlier of the two sides' `created:`
  stamps. Stamps compare as instants under the wiki's timestamp policy, and a
  stamp either side spells in a form the policy does not parse keeps the current
  branch's.
- The configuration reference and the skill say how a name is checked: a
  Markdown page by its stem, any other file by its full name, extension
  included. `alpha`, `alphanum`, and `identifier` therefore reject every
  non-Markdown file with an extension unless `naming.allow` contains `.`, the
  remedy the docs now name for a strict wiki that keeps data files or scripts
  beside its pages.

## [1.7.0] - 2026-10-14

### Changed

- A clean `_index.md` merge in which each side only added, deleted or retitled
  entries is current as merged: after the merge driver resolves the region above
  `***`, `wiki _merge` rewrites its H1 from the merged `title:` (else `name:`)
  and puts its rows in the order `wiki update` writes them, sorting with the
  wiki's own class (a trusted `.wiki/wiki.py` hook's `category_order` included)
  when that class leaves the current branch's index as written — an index
  another class wrote, or one whose hook cannot load or run, stays as merged,
  though the check sees another class's category order only where the current
  branch's rows span two or more categories — and a row the base had that one
  side deleted while the other left it alone stays deleted rather than riding
  back in — unless the deleting side's rows carry formatter escape damage, whose
  unread rows say nothing of a deletion. Two branches that each add or delete
  pages in one folder and run `wiki update`, or retitle the index, now merge to
  an index that passes `wiki update --check` and `wiki lint`, unless the merge
  changes the hook's `category_order`; the other side's new rows no longer sit
  below ours', a deleted page's row no longer returns, and a merged-in title no
  longer waits for an update to reach the H1, each failing both until a
  post-merge update. `Wiki.canonicalize_index` exposes the rewrite.
- `wiki lint` condenses its notes by default: a note kind that repeats prints
  one count line, such as `12 indexes have empty content`, where its first note
  would print, and a closing `Run with --full to list each note.`; a kind's lone
  note and every issue still print in full. A wiki with hundreds of notes of one
  kind no longer buries its issues and summary under them. `--full` lists every
  note, and `--count`, `--json`, the summary counts and the exit code are
  unchanged.

### Fixed

- `wiki init` and `wiki config` check `.gitattributes` for uncommitted changes
  without taking git's optional index lock. A plain `git status` briefly locks
  the index to save refreshed file data, so a `git add` or commit run in the
  same repository at that moment otherwise fails on the existing `index.lock`.
- The wiki's git calls keep the caller's `GIT_CEILING_DIRECTORIES` and
  `GIT_OPTIONAL_LOCKS`, two `GIT_*` variables that only restrict git, while
  still dropping those that redirect it, such as the `GIT_DIR` a hook exports. A
  wiki below a ceiling the caller set otherwise still finds the repository above
  it and applies that repository's ignore rules, and a caller's lock-free
  setting otherwise never reaches the wiki's git reads.

## [1.6.0] - 2026-09-22

### Breaking

- Every prose wikilink is read from the wiki root: a prefix-free target must
  name something inside the wiki, and a `./` or `../` target (any target
  carrying a `.` or `..` segment) must leave it, reaching a file or another
  wiki's page only under a `links.external` folder, whose entry is the link's
  literal prefix — so one spelling names an external file from every page
  (`[[../src/main.py]]` from `overview.md` and from `notes/meeting.md` alike)
  and moving a page never changes its links. A `./` or `../` link that lands
  outside every `links.external` folder fails `wiki lint` as a new hard issue,
  `outside_link`, whatever is on disk (with `path` and `target` payload fields,
  plus `folder` — the entry to add — and `canonical` — the root-relative
  spelling the page-folder reading names — when present; `target` is the bare
  target as written, the alias riding only in the prose), in place of the
  `link_outside` note: `LinkOutsideEvent`, the `on_link_outside` hook, and the
  `link_outside` JSON kind are removed. A `./` or `../` link that misses under a
  listed folder while naming anything in the wiki from the page's folder — the
  slip `[[../overview]]` from a nested page, meaning the in-wiki `overview.md` —
  fails as `relative_link` with the prefix-free fix. A `./` or `../` link
  authored from a nested page under 1.4.0 or 1.5.0 climbs one folder too far
  under the root reading and draws one of those issues, or a stale note with the
  root-relative fix (`(use [[../src/main.py]])` for `[[../../src/main.py]]` from
  `notes/meeting.md`); `relative_link` rows drop the `external` field, and
  `canonical` in `link_stale` and `directory_link` rows is root-relative.
  `[[..]]` names the folder holding the wiki and follows the outside-folder
  rule. A 1.4.0 or 1.5.0 clone reads a root-relative `../x` from the page's
  folder: on a root page the two readings agree, and on a nested page it fails
  every such link as `relative_link` — the outside-the-wiki spelling it offers
  (`[[../../src/main.py]]` for `[[../src/main.py]]` from `notes/meeting.md`)
  climbs one folder too far — so upgrade every clone of a shared wiki together.
  A wiki with no `./` or `../` link and no absolute path into the wiki in prose
  draws no new issue and exits as before.
- An absolute path to a target inside the wiki fails `wiki lint` as a new hard
  issue, `absolute_link`, naming the prefix-free form (`(use [[core/design]])`
  for `[[/Users/me/repo/wiki/core/design]]`): an in-wiki target has one
  spelling, and an absolute path spells one machine's layout, which no other
  clone shares. The issue carries `path`, `target`, and `canonical` when a
  target exists there. An absolute target outside the wiki stays a stale note.

### Added

- `wiki init` and `wiki config` seed Obsidian's new-link format to
  vault-absolute paths (`newLinkFormat: absolute` in `.obsidian/app.json`) when
  the vault has no value of its own, so the links Obsidian's autocomplete writes
  are the prefix-free form `wiki lint` reads; a format the vault already carries
  is left alone on every run.
- The Wiki Root Links Obsidian plugin, bundled with the package under its
  Apache-2.0 license: `wiki init` and `wiki config` copy it into
  `.obsidian/plugins/wiki-root-links/` and enable it in `community-plugins.json`
  on every run, beside Front Matter Title, with no download (it installs
  offline) and no change to the staged `.wiki/obsidian/`; Obsidian's Restricted
  Mode toggle enables both plugins in one step. Desktop only. With it enabled,
  Obsidian reads a `./` or `../` link — a wikilink or a markdown-style
  `[text](../page.md)` link, which `wiki lint` does not check — as `wiki lint`
  reads a wikilink, never resolving it to a note in the vault, and a follow of
  one — a click in reading view or Live Preview, or any path Obsidian routes
  through its link-opening method — never creates folders outside the vault: a
  markdown target inside a vault Obsidian registers on this machine opens in
  that vault through an `obsidian://open` URI, any other target draws a notice
  naming the root-relative path (with ` (not found)` when nothing is there), and
  a dot link that lands back inside the vault draws a notice naming its
  prefix-free form (`Inside the vault: use [[overview]]`, or
  `Inside the vault: overview (not found)` when nothing is there). The plugin
  never hands a filesystem path to the operating system and reads no wiki
  settings; when the link resolver or the link-opening method it wraps is
  unavailable it says so at load and falls back to stock behavior.

### Changed

- The fix `wiki lint` suggests for an absolute wikilink target under a
  `links.external` folder is root-relative (`(use [[../src/main.py]])` from
  every page).
- The Restricted Mode reminder `wiki init` and `wiki config` print names both
  plugins: `then enable Front Matter Title and Wiki Root Links if needed`.
- The strict reader's quoting verdicts and composed frontmatter blocks are held
  for one operation rather than for the life of the process: each `Wiki`
  operation (`update`, `lint`, and the rest) memoizes them while it runs and
  frees them when it returns or raises, so a library consumer that runs `update`
  or `lint` many times in one process — on one `Wiki` or a fresh one per call —
  holds one run's working set while an operation runs (the memo itself, about 23
  MB on a 5,000-page wiki of short blocks) and no memo between operations,
  instead of adding 2 to 5 KB per page with every run. A `wiki` command is
  unchanged in time, memory, issues, notices, and written files; a second
  operation in the same process composes the blocks it shares with the first
  once more, about a tenth of a second on a 5,000-page wiki, or about three
  quarters of a second on a wheel without libyaml. A `wiki.core.format` function
  called outside an operation computes without a memo, a process forked from
  inside an operation (a process pool a hook starts) opens its own runs, and a
  subclass operation that reads frontmatter itself carries
  `wiki.core.format.run_scoped` to memoize, whether or not it calls the base
  method.

### Fixed

- `wiki search` returns pages of equal score in path order, so a `--limit` cut
  picks the same pages on every run — tied pages otherwise come back in an order
  that follows the process hash seed and can change between runs. `Wiki.search`
  orders the same way.
- `wiki search` rebuilds the index when a journal file beside it
  (`search.db-wal` or `search.db-shm` under `.wiki/cache/`) cannot be written,
  whatever SQLite build the Python carries. With Apple's system SQLite, which a
  `pyenv`-built Python on macOS typically links, a stale read-only
  `search.db-shm` otherwise fails every search immediately with
  `database is locked` instead of rebuilding as it does under the SQLite that
  `uv` and Homebrew Pythons carry. `Wiki.search` rebuilds the same way.
- `wiki init` and `wiki config` fail a `.obsidian/*.json` file holding bytes
  that are not UTF-8 as `Malformed JSON in .obsidian/<file>: ...`, naming the
  file as they do for bad JSON, instead of the bare codec error.

## [1.5.0] - 2026-09-19

### Changed

- The strict reader's quoting verdicts and composed frontmatter blocks are held
  for the life of the process, however many pages the wiki holds: a `wiki`
  command frees them at exit, while a library consumer that runs `update` or
  `lint` many times in one process keeps them. A command's peak memory rises by
  about 13 MB on a 5,000-page wiki of short blocks, 26 MB on one whose blocks
  carry a paragraph-long `desc`, and about 100 MB on a wiki of over 20,000 pages
  of short blocks; a later run in the same process adds 2 to 5 KB per page.

### Fixed

- `wiki lint` and `wiki update` on a wiki of several thousand pages spend far
  less time in the strict reader: the run's `created:`/`updated:` stamp is
  judged for quoting once rather than parsed as YAML at every write, `wiki lint`
  takes its malformed-frontmatter verdicts from the plan it already diffs
  against rather than repairing every block a second time, and the composed
  blocks are kept across the run's passes rather than evicted between them (the
  Changed entry above states what a long-lived process then holds). On a
  5,000-page wiki this alone brings `wiki lint` to about 1.08x the time before
  the strict reader and `wiki update --check` to 1.15x, down from about 1.4x and
  1.5x; a 300-page wiki pays nothing measurable. On a tree no other writer edits
  during the run, issues, notices, and written files are unchanged, except for
  the one lint row the next entry describes.
- `wiki lint` reports a frontmatter body that is valid YAML but not `key: value`
  pairs — a quoted scalar spanning lines with a column-0 `updated:`-shaped line
  inside, as the whole body or inside a collection, on a page or an index — as
  its `Invalid YAML frontmatter` issue alone, matching `wiki update`'s
  `Malformed frontmatter (not a key: value mapping)` notice, rather than also as
  `Malformed frontmatter (its repair would break the YAML)` for a repair update
  never attempts.
- `wiki lint` and `wiki update` on a wiki of several thousand pages repeat far
  less of their own work: a run walks its scope once for its plan and the checks
  before it, a walk `wiki lint` inside a repository holds until it finishes at
  about 2.5 KB per indexed folder and per non-markdown file (5 MB on a
  5,000-page wiki of about 2,000 folders, 17 MB on one of about 7,000 folders
  and non-markdown files together); an index is planned from one listing of its
  folder; a content scan skips a text that cannot hold the shape it looks for;
  and the frontmatter reader takes a fast path through a block with no blank
  line and a body that cannot nest past its bound. On a 5,000-page wiki
  `wiki lint` runs in about 0.55x the time before the strict reader and
  `wiki update --check` in about 0.63x, a converged `wiki update` in about 0.6x,
  and a 300-page wiki gains about a quarter. On a tree no other writer edits
  during the run, issues, notices, exit codes, and written files are unchanged,
  with two exceptions: `wiki map`, a scoped `wiki update`, and a `wiki new`
  below the top level complete on a tree holding an empty folder the process may
  list but not enter (outside the scope the update or `new` sweeps), instead of
  aborting with an error naming the folder's `_index.md` on an interpreter whose
  `pathlib` raises for it; and on a tree holding a page the process cannot read
  and, later in walk order, a folder it cannot list, the same commands' error
  names the page rather than the folder, with the same exit code. A page or
  folder another writer creates after the run's one walk gains its parent index
  row this run and its own frontmatter or `_index.md` on the next.

## [1.4.0] - 2026-09-17

### Breaking

- `wiki lint` reports frontmatter a strict YAML reader rejects as a new hard
  issue, `invalid_yaml` (with `line` and `reason` payload fields) — for example
  an unquoted `: ` inside a one-line value, a value ending in `:`, a value
  opening with an indicator character (`- % @ * | >` and the like), a duplicate
  key, a control character, a key that is not a scalar, or a body that is not
  `key: value` pairs. A wiki that linted clean may lint red until the offending
  values are quoted; the fix is the author's — `wiki update` never rewrites an
  authored value. The verdict is the installed PyYAML build's: a wheel without
  libyaml runs the pure-Python loader, which words its errors differently and
  rejects a tab inside a plain value the C loader accepts (such a block then
  reads through the line grammar). A tag no reader constructs (`!custom`,
  `!!int` over text) is not checked: the block composes, so it lints clean and
  reads as its text.
- Frontmatter values are read the way a strict YAML reader reads them: a value
  continued on indented lines folds into one, a quoted value decodes, an
  indented `# comment` under a bare key is a comment, a bare key with trailing
  spaces reads its body, a space followed by `#` starts a comment, and `null`
  followed by a comment unsets like `null`. The first `wiki update` after
  upgrading may rewrite a `name:` line, a parent row, a `[category]` label, or
  an H1 once on pages carrying such shapes — run `wiki update --check` after
  upgrading to list them — and the search index rebuilds on the next
  `wiki search`. A clone still on an earlier version reverts those rewrites on
  its next `wiki update` (re-stamping `updated:`) and reads a comment-carrying
  placeholder (`desc: ... # note`) as an authored description, so upgrade every
  clone of a shared wiki together. A block a strict reader rejects still reads
  through the line grammar. A UTF-8 BOM opening a page or index file is removed
  on that first update, as one opening the block's body is. `wiki lint` and
  `wiki update` take longer on wikis of several thousand pages (about 1.5x on a
  5,000-page wiki), since every frontmatter value is read through the YAML
  reader.
- PyYAML (`pyyaml>=6,<7`) is a runtime dependency; environments synced before
  this release need a `uv sync` (or a reinstall).
- `wiki lint` reports a `./` or `../` prose wikilink that lands inside the wiki
  as a new hard issue, `relative_link` (with `path`, `target`, `canonical`, and
  `external` payload fields — the last two only when a fix resolves). A prefixed
  target is read from the page's folder, as Obsidian and markdown read it, and
  must point outside the wiki: the in-wiki form is prefix-free, so the issue
  names it (`(use [[overview]])`) and, when the same text read from the wiki
  root reaches a real file under a `links.external` folder, that file's
  page-relative spelling too
  (`(use [[../../src/main.py]] for the path outside the wiki)`). The
  folder-relative slip `[[../overview]]` from a nested page, which was a soft
  `Stale link` note carrying the same `(use [[overview]])` suggestion, is now
  this issue; so is a `./` target, or a `.` or `..` segment after a plain one,
  that resolved to a real page from the wiki root (`[[./overview]]`,
  `[[core/../overview]]`, `[[../wiki/overview]]` through the wiki's own folder
  name), which linted clean before. A wiki with no such link draws no new issue
  and exits as before.

### Added

- `links.external` external link folders: a list in `.wiki/settings.json` of
  folder paths relative to the wiki root, each climbing out of it with leading
  `..` (`{"links": {"external": ["../src", "../manual"]}}`), under which prose
  wikilinks may leave the wiki. Two link bases, one rule each: a prefix-free
  target is read from the wiki root and must name something inside it; a `./` or
  `../` target is read from the page's folder, as Obsidian and markdown read it,
  and must leave the wiki. Under a listed folder present on this machine
  `wiki lint` holds a link live when the file, its `.md` page, or the folder
  exists and notes a missing target stale; a target inside another wiki (a
  folder holding `.wiki/settings.json`) is judged by that wiki's own settings —
  a page by stem is live, a folder it indexes is the `directory_link` issue
  naming its `_index` page, a folder its `exclude.patterns` keeps out is live —
  read as a JSON parse that runs none of that wiki's code (a settings file there
  that is not valid JSON or not a JSON object, whose `exclude` block is invalid,
  or that cannot be read — its `.wiki` folder included — fails lint naming that
  wiki once a link needs its rules, any target but a page by stem; the home
  directory and the config home never count as a wiki). A real file outside
  every listed folder is noted with the entry to add, and a folder holding an
  `_index.md` with the index page a wiki would link it by (`LinkOutsideEvent`,
  hook `on_link_outside`, JSON kind `link_outside` with `path`, `target`,
  `folder`, and an optional `canonical`), and an entry naming no folder on this
  machine draws one note per run while the links into it go unchecked
  (`LinkFolderMissingEvent`, hook `on_link_folder_missing`, JSON kind
  `link_folder_missing` with `folder` and no `path`). The allowlist is a lint
  rule alone: `wiki read`, `map`, `match`, `search`, `update`, and `new` stay
  confined to the root, and generated index rows never carry an external target,
  so `wiki map` never shows an external folder. Obsidian reads `./` and `../`
  from the note's folder too, so nothing lint accepts renders as a different
  file there, but it cannot see outside the vault, so an external link shows
  unresolved — do not click it: Obsidian creates the missing target at that
  path. `wiki init` does not seed the block but validates one passed through
  `--settings`; `wiki lint` reads it on every run and `wiki update` never does;
  earlier versions ignore it and note external links as stale.

### Changed

- The fields of a block a strict reader accepts are bounded by the parser's own
  key positions, so a quoted key (`"desc": x`) is the field it names, and a
  quoted scalar or flow collection continued at column 0 moves as one field
  under `wiki update` and matches as one under `wiki match --field`. A block the
  parser rejects keeps one line grammar for the repair, the field order, and
  `match --field` alike: a column-0 `[\w.-]+` key whose colon is followed by a
  space or the line end — so a dotted key (`com.example:`) sorts as a custom
  field below the known fields and above the timestamps instead of riding along
  under the field before it, and a `key:value` line with no space after the
  colon is text to the wiki as it is to YAML (`wiki lint` names it; the fix is
  one space).
- Reading the shapes at the strict reader's edges: a double-quoted `\0` escape
  in a title or desc is dropped on read, a double-quoted carriage-return escape
  in a value reads as a line break, and an escape naming no character (past
  U+10FFFF, or a lone surrogate) reads verbatim; a self-referential or shared
  alias graph (`tags: &a [*a]`) composes in bounded time, and collections nested
  past 100 levels are an `invalid_yaml` finding on the line that passes the
  bound.
- `wiki lint`'s `invalid_yaml` line is the offending line whatever precedes it:
  a NEL, LS, or PS the parser counts as a line break does not shift it; an
  unterminated quote or a stray line is reported where it starts rather than
  where the parser gave up; a `key:value` typo is reported on its own line
  rather than the line after it (a blank line between them included), while a
  `: ` on a key line after a multi-line field is reported on the key line; a
  duplicate key inside a nested mapping is reported on its own line, nested
  duplicate keys are listed in line order, and a duplicate anchor names the
  first occurrence; an unclosed flow collection is reported on the line holding
  it; and a second document's reason reads as a sentence.
- Under the line grammar an unclosed `[` or `{` reads to the next key line,
  never through the stamps and the closing fence into the H1 and the parent row;
  a quote left open inside a flow collection carries to the next line, so a
  stray blank after the collection is stripped; a quote mid-text is content
  (`title: 'Bob's Page'` reads whole — the close is the quote nothing but
  whitespace or a comment follows — and `wiki match --field` sees the same
  value), and a quoted value ends at its closing quote; a `null` on the key line
  over an indented `null` is the text `null null`; node properties separated by
  more than one space strip as one does; and a `desc: |` or stamp header over
  column-0 comment lines alone is an empty value the repair fills, the comments
  kept under it.
- A repair that would close a quote the line grammar cannot see around the lines
  it writes (`tags: "open` above a `name: "x` line, a stamp continued at column
  0 above an open quote) is refused with the malformed notice, which `wiki lint`
  reports too; a comment line after a quoted stamp's closing quote
  (`updated: "..."` over `# todo: verify`) does not refuse the repair. A `#`
  inside a quoted stamp is text, never a comment for the re-stamp to re-attach,
  and a stamp written as a flow sequence or mapping on its key line
  (`created: [2025-01-01]`, `created: {}`) is an unparseable stamp to
  `wiki lint`, as one written under the key is.
- `wiki match --field` composes a block over 64 KB once per file.
- Pages are planned before their indexes, so a parent index row reads its
  child's repaired frontmatter in the same run and `wiki update` narrates page
  notices — and their condensed count lines — before index notices. The H1 and
  the parent row are read from the block as the write leaves it, so a block the
  parser rejects only until the `updated:` re-stamp closes its quote or drops
  its bracket reads through the parser in the same run; a block whose only alias
  sat on `updated:` is ordered by the write that replaces the alias; a UTF-8 BOM
  at column 0 of any block line (which the C loader skips, so a `# comment`
  behind one is a comment) is dropped by the repair; and under `titles.required`
  the plan orders a block after seeding `title: null`, as the write does — so
  each converges in one run.
- The `wiki update` narration counts files with malformed frontmatter without
  the `(no closing ---)` suffix; each per-file notice names its reason.
- A `./` or `../` prose wikilink that leaves the wiki and resolves to a real
  file or folder outside every `links.external` folder is noted as
  `Link [[../docs/guide]] points outside the wiki (add '../docs' to links.external in .wiki/settings.json to allow it)`
  instead of `Stale link [[../docs/guide]]` — still a note, never an issue; a
  target with nothing at its path keeps the stale note, as does one whose entry
  the policy would refuse (reached through a symlink alias of the wiki, at the
  filesystem root, or through a folder name carrying a backslash).
- A prose wikilink's target is read without surrounding spaces and tabs:
  `[[ page ]]` links `page` (so `[[ notes ]]` is judged as the folder `notes` —
  the directory-link issue where the padded text was a stale note), and a target
  of only spaces and tabs (`[[ ]]`) is no link at all, as `[[]]` never was. A
  target carrying `[` (`[[[page]]`, `[[page[x]]`) is junk no name can carry: it
  stays the stale note it always was, quoted as written, and is never read from
  the page's folder.
- The `(use [[...]])` suggestion also names a raw file's spelling inside the
  wiki — `(use [[Makefile]])` on the relative-link issue for a `[[../Makefile]]`
  slip to a root-level `Makefile`, `(use [[notes/Makefile]])` on the stale note
  for a `[[Makefile]]` in `notes/` that resolves only from the page's folder —
  and the page-relative spelling of an allowlisted file a prefixed or absolute
  link missed (`Stale link [[/repo/src/main.py]] (use [[../../src/main.py]])`).
- An interrupted command (Ctrl-C) prints `Interrupted.` on stderr before it
  exits 130.

### Fixed

- A `.wiki/settings.json` nested past the JSON parser's recursion limit fails as
  `Malformed JSON in .wiki/settings.json: ...`, naming the file (and, for an
  allowlisted wiki, that wiki), instead of a bare recursion error.
- A `HOME` or `WIKI_CONFIG_DIR` that is a symlink loop no longer fails every
  command with `Symlink loop from ...` on Python 3.11 and 3.12: root resolution
  compares real paths, as the engine's guest-wiki lookup does, and probes the
  root marker through `os.path`, so an unsearchable folder on the way up reads
  as no marker instead of raising.
- `wiki lint` no longer slows quadratically with the number of wikilinks on one
  page: the scan counts line numbers once across the page instead of from its
  top for every link.
- A stamp written as a bare `created:`/`updated:` key over an indented line is a
  value: `wiki update` no longer stamps the run's clock onto the key line and
  strands the authored stamp below it, and the `updated:` re-stamp replaces the
  whole value. A quoted-empty stamp (`created: ''`) is stamped like a blank one;
  a stamp written as a sequence is an unparseable stamp to `wiki lint`.
- Refreshing a `name:` keeps the comment on its key line and an indented
  `# comment` under a bare key, and reads past a UTF-8 BOM opening the body
  instead of hiding the `name:` line behind it and drawing a duplicate.
- `title: null # comment` and `desc: | # comment` are unset like `title: null`
  and `desc: |`: update removes the title line and restores the desc
  placeholder. A block the parser rejects reads its fields the same way:
  `null # comment`, a bare key over an indented `null`, and a comment-only value
  are unset there too, so the reader and the repair agree and update converges
  in one run.
- Filling or removing a valueless field keeps its comments: `desc: # note`
  becomes `desc: ... # note`, the comment on an unset `title:` or `category:`
  stays behind as a column-0 comment line (never indented into a block-scalar
  neighbor as its content), and the comment lines under a stamp stay under the
  fresh stamp, the `updated:` re-stamp's tail comment included. Every leading
  valueless copy of `title:`/`category:` goes in one run.
- A sequence written at column 0 under `desc:`, `category:`, or a timestamp key
  is that field's value, and so is a column-0 `# comment` between a key and its
  indented body: update no longer restores the placeholder or stamps the key
  line and strands the lines under the field before it.
- A frontmatter block that is valid YAML but not `key: value` pairs is left
  untouched with a notice instead of gaining fields appended under the text; so
  is a mapping whose keys the byte-level repair cannot place (a flow mapping, an
  indented one, an explicit `? key`, an alias used as a key, a `<<` merge key,
  two keys on one line broken by a NEL), which `wiki lint` reports as malformed
  frontmatter. A block carrying an alias is never reordered, since the anchor
  must stay above it; a re-stamped or filled stamp keeps the anchor on its key
  line, so an alias of it keeps resolving; and a repair that would leave an
  accepted block rejected is refused with the same notice, which `wiki lint`
  reports too. A trailing `...` document-end marker stays the block's last line.
- A block scalar opened by a sequence item or a nested key (`- k: |+`,
  `meta:\n  inner: |+`), or behind a node property (`key: &a |+`), keeps its
  trailing blank line, and a quoted scalar continued at column 0 keeps the blank
  lines inside it.
- A node property over nothing (`created: !!str`, `desc: &d`) is a blank the
  repair fills behind the property, and `wiki match --field` matches the value
  past a property rather than the property itself; a block scalar behind a node
  property (`desc: &a |`) reads its body and a collection's node property
  (`tags: &t [a]`) is not its text, so neither the parent row nor
  `wiki search --tag` sees the property; a `... # end` marker, or comment lines
  after the marker, stay the block's last lines; a body that is not a mapping
  reads no fields at all, so a `key:` spelled inside a list draws no other
  finding and matches no field.
- `wiki match --field` strips a quoted key whose quotes escape or double a quote
  from its line, keeps a flow collection whole past a `#` inside its quotes
  (`tags: ['alpha #note', beta]`), and leaves a quoted scalar's continuation
  line (`two: three"`) unstripped, since the composed block says it opens no
  key.
- A collection's `' #'` tails (`tags: [a, b] # note`, `- alpha # note`) are not
  its text, so `wiki search --tag` no longer sees comment words as tags; under
  the line grammar a bare key over column-0 items reads the items (as the
  composed block does), a block scalar ends at the first line indented less than
  its body (`title: |4` over a two-space `# note`), and a column-0 item after a
  value on the key line (`name: x` over `- draft`) is text outside the field,
  kept in place rather than deleted with the refreshed name.
- A value a strict reader resolves as a number and cannot construct (`0x_`,
  `0b_`) is written quoted, as a date no calendar has is; `strip_blank_lines`
  reads a block header behind a quoted key spelled with a space before its colon
  (`"desc" : |+`), so its trailing blank survives; and a tab on a trailing
  whitespace-only line of the block is reported on that line.
- `wiki update` and `wiki lint` recognize conflict markers of any length git's
  `conflict-marker-size` attribute lengthens them to, not only the
  seven-character default the driver forwards.
- The `_index.md` merge driver normalizes `created:` whenever the base index
  lacks the stamp (a hand-written or imported index, not only an empty add/add
  base) and gives a side lacking a regenerated key the current branch's copy of
  it where `wiki update` places the key, so two branches that each ran
  `wiki update` over such an index merge clean; and a link row both sides carry
  takes the other side's text when only that side changed it against the base
  (however the rows are spaced on each side), so an authored desc on an asset
  row or a placeholder-desc child is no longer lost to the current branch's
  copy. An add/add merge of two indexes keeps both sides' rows, the H1, and the
  `***` line.
- Under the line grammar a quoted value closing on a later line folds its lines
  up to the closing quote (a hand-wrapped `title: "..."` reads whole instead of
  as its first line with a stray quote), a flow collection's `' #'` tail is not
  its text, a node property over nothing is an absent value, and a `: ` on the
  third or later line of a plain value is reported on its own line. The nesting
  bound counts a bracket only where a value opens with one — a block scalar's
  body, a plain value's text (`rock 'n roll`, `a [b`), and its continuation
  lines are never collections — so a valid block never lints red for its
  brackets.
- A quoted item or scalar wrapped across lines keeps a `#` inside its span
  (`tags: ['a wrapped\n  item #x', beta]` reads whole, so `search --tag` sees
  every item). The `_index.md` merge driver's row rule compares rows without
  their trailing blank lines under CRLF and whitespace-only separators too, so
  such an index does not lose the other side's row edit to a re-spaced current
  branch.
- Under the line grammar a bare `desc:`/`title:` over an indented quoted body
  reads the quoted scalar (`desc:` over `'A: colon here.'` reads
  `A: colon here.`), a quoted item keeps its `#` (`- 'notes #draft'`), and
  `wiki match --field` matches a quoted value continued on the next line from
  its first character. The `_index.md` merge driver treats a bare or
  quoted-empty `created:` in the base as no stamp, so two branches that each
  filled it merge clean.
- A repair that would fold an authored key line into a quoted value it closes
  (`zebra: 27"` moved under `desc: "open`, or a `desc: D.` line inside a quoted
  `name:` the refresh rewrites) is refused with the malformed notice instead of
  written; a `[category]` label reads the block as the write leaves it, like the
  H1 and the row; and a blank line an unclosed quote or bracket in `updated:`
  kept as content goes with the re-stamp that closes it, so neither takes a
  second run.
- A sequence or mapping value reads as its source lines joined (comment lines
  dropped), so `wiki search --tag` sees a tag written at column 0 or on the
  second line of a flow sequence, and a `' #'` inside a quoted item stays; under
  the line grammar a plain value folds its indented continuation lines, node
  properties before a key or value are not the value, and `wiki match --field`
  strips a key spelled with spaces from its line. A date-shaped value no
  calendar has (`2024-02-30`) is written quoted, since a strict reader cannot
  construct it plain.
- The `_index.md` merge driver treats every comment under a regenerated key as
  authored: a deletion or rewording on one side lands through the ordinary
  three-way merge instead of ours' copy resurrecting it or a conflict. A comment
  between the key and its indented value belongs to the value's extent, so it
  moves with the value rather than stranding the value lines under the other
  side's one-liner.
- `wiki new` (`NAME`, `--desc`, `--content`) and `wiki init` (`NAME`) refuse an
  argument holding a byte no UTF-8 decodes, before anything lands on disk; the
  `_index.md` merge driver merges such a byte verbatim instead of aborting.
- Values the tool writes — a `name:`, an adopted heading seeded as `title:`, a
  `wiki new` desc, a timestamp — are quoted whenever a plain scalar would
  misread them: a leading indicator character, a ` #` comment start, leading or
  trailing whitespace; a value holding a control, C1, line-separator, or
  noncharacter code point is double-quoted with it escaped, a multi-line
  `wiki new` desc included, and `wiki match --field` decodes every double-quoted
  escape a strict reader decodes. The tool writes `<<` and `=` quoted, as a
  strict reader constructs them as merge and value indicators otherwise.
- The `_index.md` merge driver moves a regenerated key with its indented
  continuation lines, so a block-scalar `name:` on one side no longer strands
  its body under the other side's one-liner; leaves a blank line separating the
  key from the next field in place on every side, byte for byte (a CRLF or
  whitespace-only separator no longer conflicts); keeps a `# comment` the other
  side wrote under the key; matches a key spelled with a space before its colon;
  and handles an extent of any size.
- `wiki lint`'s "Missing period in desc" names a ` #` comment as the likely
  cause when a plain value's lines carry one, the key line or a continuation
  line, in a block the parser accepts.
- `wiki match --field` sees a sequence item written at column 0 whose text holds
  a colon (`- https://doi.org/...`) and, in a block the parser accepts, a
  flow-sequence continuation line (`https://b]`) as part of its field, and a key
  written with a space before its colon (`desc : x`) as the field it names, so
  `wiki update` no longer inserts a duplicate `desc:` beside one.
- `wiki update` keeps a whitespace-only line indented past a block scalar's body
  and the trailing blank of a keep-chomping block inside a column-0 sequence
  item, both of which are content.
- A multi-line desc whose first content line opens with a space or a tab writes
  its block scalar with an explicit indentation indicator (`desc: |2`), so a
  strict reader takes the leading whitespace as content instead of mis-detecting
  the block's indentation and rejecting it.
- `wiki lint` no longer exits 2 on Python 3.11 to 3.13 when a prose wikilink or
  an index row names a path the filesystem cannot stat (a name over 255 bytes,
  an unreadable directory): every link probe goes through `os.path`, so the
  target reads as missing — a stale note for prose, a broken-link issue for a
  generated row — as it does on 3.14.

## [1.3.1] - 2026-08-25

### Fixed

- A read-only search index heals like a corrupt one: a fault in the
  `SQLITE_READONLY` family — a read-only `search.db`, or the stale read-only WAL
  companion a permission fault leaves behind — discards and rebuilds the derived
  index, so `wiki search` recovers once the cause is gone instead of failing on
  every later query. A read-only cache directory stays a single clean error.
- Duplicate terms in a `wiki search` query collapse before matching, so a
  repeated word no longer inflates query cost quadratically. Results are
  unchanged — with `--prefix`, the final term still keeps its exact twin.
- `wiki update`, `lint`, `search`, `match`, and `map` tolerate pages and folders
  deleted while a run is in flight: a path that vanishes between the walk and
  its read drops out of the walk, and the next run converges, instead of the
  command aborting with an error.

## [1.3.0] - 2026-08-24

### Breaking

- `wiki search` is now ranked full-text retrieval; the regex line search
  previously at `wiki search` lives at `wiki match`, with flags, output, and the
  grep exit triple unchanged. `Wiki.search` and `Wiki.match` split the same way
  in the library API.
- Every command reserves exit 1 for its own nonzero outcome — `lint`'s issues
  found, `search`'s no match, `update --check`'s pending changes: a command
  error (an unresolvable wiki, a bad subtree entry, a refused hook) exits 2 with
  an `Error:` line on stderr, beside typer's usage errors. A script gating on
  `lint` can never read a failed run as a red corpus, and one gating on
  `update --check` can never read a typo'd `--path` as pending drift.
- `wiki update` prunes broken links: an index row whose target no longer
  resolves to an indexed entry is removed, each removal announced
  (`Pruned N broken links`), so a deleted target takes its row with it instead
  of leaving a dangle for the next merge to trip on — git carries the history.
  The `--prune` flag and the `Wiki.update(prune=...)` parameter are removed
  (pruning is the behavior, not a mode), and the preserved-broken-link narration
  (`N broken links (run wiki lint to list them)`) is gone with the
  `LinkBreakEvent`/`on_link_break` hook pair. `wiki lint` still reds on every
  dangling row until the sweep runs.

### Added

- `wiki new <folder> --desc <text> --content <text>` (and `Wiki.new`): the
  generator for deliberate index creation. Both inputs are required — blanks and
  the `...` placeholder are refused outright, since descriptions and content are
  authored, never auto-stubbed — and the command writes the folder's `_index.md`
  and wires its rows plus the parent's new row (desc propagated) in one pass, so
  a mechanically generated adoption lands lint-complete instead of hiding a
  hand-fill step. The wiring runs as a scoped `wiki update` of the parent
  subtree — the whole wiki for a top-level folder — so pending maintenance in
  that scope (adoptions, prunes) lands in the same run. The parent must already
  exist and be indexed — each level carries its own authored index, so an
  unindexed parent is refused rather than minted a placeholder dangling from the
  root chain. Every refusal — the wiring sweep's own included — lands before the
  write, so a refused adoption leaves nothing on disk.
- `wiki lint --json`: one machine-readable JSON document on stdout carrying
  every finding fully typed — an explicit `issue`/`note` severity, a machine
  `kind`, and per-kind payload fields (`path` always among them, plus e.g.
  `target`/`label` on a broken link or `line` on a wrap mangle) beside the
  rendered prose `text` — with a summary carrying both counts; exit 1 still
  means issues found. `Wiki.lint` returns `Issue` rows to back it: a `str`
  subclass reading as the prose line everywhere while carrying `kind` and
  `fields`, so library consumers keep string semantics and machine consumers
  never parse prose. The stream split — issues on stdout, notes on stderr — is
  documented prominently in the command help, the CLI reference, the guide, and
  the skill: scripts branch on the exit code or read `--json`, never scrape the
  prose streams.
- Ranked full-text search through `wiki search`. A zero-dependency SQLite FTS5
  index under `.wiki/cache/` refreshes incrementally before each query, weights
  titles, descs, headings, and tags above body prose, and supports subtree, tag,
  prefix, raw-FTS5, limit, and JSON controls. Index pages stay out of the
  results — their link blocks duplicate child names and descs.

### Changed

- The `_index.md` merge driver resolves the generated link block to the union of
  both sides' rows instead of taking the current branch's copy wholesale: ours'
  layout wins, and rows present only in theirs (desc continuations included) are
  appended above the closing `***`, so a merge never silently drops rows one
  side added. A row deleted on one side rides back in and the next `wiki update`
  prunes it against the filesystem — deletion custody lives with update, never
  with the merge — and lint stays red on any carried row whose target is gone
  until that sweep runs.
- The enclosing git repository's ignore rules now fence indexing, beside
  `exclude.patterns`: a gitignored path is never walked, adopted, minted an
  `_index.md`, or linked, so a script's stray output can no longer turn lint red
  and get committed by the repair that follows (`wiki update` writing
  frontmatter into the stray files and minting index files for them). Matching
  is pattern-pure (`git check-ignore --no-index`), so a force-tracked file
  matching a fence is fenced all the same; a wiki whose own root is ignored is
  exempt, and a pruned row whose target is fenced gets a cause line
  (`GitignoreSkipEvent`/`on_gitignore_skip`) naming the fence. The fence reads
  the repository's own rules only — the user-global `core.excludesFile` is
  pinned out of the probe, so fencing is identical on every clone instead of one
  machine's personal patterns pruning rows every other machine re-adds, and the
  probe drops the caller's `GIT_*` environment, so an inherited `GIT_DIR` (git
  hooks export one) can neither fence corpus content by another repository's
  rules nor, pointed where no repository is discoverable, drop the fence and
  adopt the files it was holding back. A probe that fails inside a repository —
  git off `PATH`, a broken install — narrates the degrade
  (`GitFenceUnavailableEvent`/`on_git_fence_unavailable`, a `lint --json` note)
  instead of sweeping unfenced in silence.
- A `--path` (or cwd resolution) landing inside an existing wiki resolves upward
  to the enclosing root — declared, or the topmost index of a bare chain — with
  a stderr notice naming it, instead of aborting with "Path is inside the wiki".
  The habitual root-relative invocation (e.g. `wiki update --path docs` from
  inside `docs/`) now works from anywhere in the tree; scoped work still goes
  through the entry argument. `wiki new` keeps the refusal: its name argument is
  a write target, so a rebased root would silently relocate the write. A
  `--path` naming a declared root resolves to that root itself — a vendored wiki
  inside an excluding host is a sovereign tree, never silently retargeted to the
  host.
- `wiki update` and `wiki lint` note an indexed path the running machine's git
  ignores — a personal `core.excludesFile` rule the repository does not carry.
  The fence stays pinned to the repository's own rules, so what gets indexed
  never varies by machine; but the row that ships for such a file points at
  content the author's `git add` refuses, reddening every other clone while
  their own lint stays green. The note (`PathUntrackableEvent`, a typed
  `path_untrackable` row in `lint --json`) names the path, the excluding source
  and line, and the pattern. The row is still minted: refusing it would make
  indexing machine-dependent, the non-determinism the pinned fence exists to
  prevent.
- `wiki lint` folds resolver diagnostics into its notes: the upward resolution
  notice, a missing settings marker or root index, and an outer index above the
  declared root are counted in the closing summary and land typed in
  `lint --json` (`resolver_notice` rows carrying the diagnostic `text`), so a
  machine consumer no longer has to scrape them off stderr. Resolved `Wiki`
  instances expose them as `resolver_notices`.
- `wiki lint` notes an unconfigured merge driver: a `.gitattributes` mapping
  `merge=wiki` whose repository has no `merge.wiki.driver` configured — the
  fresh-clone state, since only the attributes map travels — draws a soft note
  (`MergeDriverUnconfiguredEvent`, a typed `lint --json` row) naming
  `wiki config` as the fix, instead of the clone's first merge silently
  text-merging `_index.md` files.
- Bare invocation and `--path .` agree from a raw (unindexed) folder of an
  undeclared wiki: cwd resolution climbs the ancestor index chain from the
  nearest indexed ancestor at any depth — exactly the climb an explicit path
  runs — instead of erroring or falling through to a different wiki via the
  `wiki/` fallback. An indexed path still climbs only a contiguous parent chain,
  so a standalone wiki under a stray outer index stays its own root. The climb
  declines from a raw folder that holds a wiki of its own — that folder is a
  project directory, not a folder of the outer tree — so the `wiki/` fallback
  still answers there and the standalone wiki is never handed to an outer chain
  to absorb. An undeclared root that would sweep up a wiki islanded below it by
  an unindexed folder refuses instead, naming the island and both ways out (run
  against it, or index the folder between them).
- The merge-driver wiring (`wiki init`/`wiki config`) drops git's repo-discovery
  environment the way the gitignore fence does: an inherited `GIT_DIR` can no
  longer land `merge.wiki.driver` in an unrelated repository's config while
  dropping `.gitattributes` inside the wiki itself (`GIT_DIR` defaults the work
  tree to the probe's cwd). The wiring pins to the repository enclosing the
  wiki.

### Fixed

- A case-mismatched subtree scope (`wiki search ... CORE` for the on-disk
  `core`) on a case-insensitive filesystem canonicalizes to the on-disk
  spelling, so `wiki search` and `wiki match` agree — search's path prefix
  filter matched nothing under the spelled casing while match still found the
  pages — and reported paths carry the true casing.
- `wiki trust` bounds its wait for the trust-store lock instead of blocking on
  it forever: one stopped holder (or a stalled network-filesystem write) wedged
  every later trust call with no diagnostic at all. The wait polls a
  non-blocking acquisition and, once the budget is spent, refuses naming the
  lock path.
- Undecodable bytes in the trust store read as corruption instead of escaping as
  a `UnicodeDecodeError`: one bad byte — a partial write, a truncated restore,
  an encoding mishap — turned every `wiki update`/`lint`/`map` on a hooked wiki
  into a hard failure whose message named no file. Reads fail safe (nothing is
  trusted) and the rewrite refuses naming the store, as both already did for
  unparseable JSON.
- An unreadable trust store is refused in plain language
  (`Cannot read the trust store: <path> (check its permissions).`) rather than
  leaking a bare `EACCES` — the one store state the guarded open never
  converted, and the one a restrictive umask or a chmod typo reaches by
  accident.
- A config home symlinked at a non-directory — a dotfiles target not yet
  materialized, a link into an unmounted volume — reaches the
  `Refusing symlinked config home` refusal instead of a bare `File exists` about
  a path that, to the user, does not exist: the named refusal sat downstream of
  a `mkdir(parents=True, exist_ok=True)` that raised first.
- `wiki lint` reports a leftover merge repair hint in an `_index.md` as an
  issue. The driver plants its hint above the first conflict marker, which
  normally lands inside the frontmatter (the `updated:` stamps differ first),
  where the hint parses as an authored key — so a resolution that dropped the
  markers but forgot the hint kept it in every later rewrite with both
  instruments blind to it.
- The description-propagation docs state the `...` placeholder exemption: a
  child carrying the placeholder propagates nothing, so its parent row keeps the
  description it has — no overwrite, no warning, nothing pending — rather than
  the unconditional overwrite the guide described.
- Lint's wrapped-list-marker rule no longer false-flags a legal bullet that
  follows a multi-line item whose continuation line is only a code span (for
  example a bare backticked path): such a line masks to blank but the list is
  still open, so list state now closes only at a raw blank line.
- `import wiki.cli.utils` works in a fresh interpreter: the top-level package no
  longer star-exports the Typer app runner over the `wiki.cli` subpackage
  attribute. The `wiki.cli(...)` callable was an accidental top-level alias —
  the CLI is the `wiki` console script (an entry point), not library API.

### Security

- The trust store is refused inside a wiki, on the read path and the write path
  alike: a wiki holding the store can list itself as trusted, so cloning a
  repository and pointing `WIKI_CONFIG_DIR` inside it would run its own
  `.wiki/wiki.py`. Pointed at a wiki's own `.wiki/`, the store and the
  declared-root marker are one file, which also merged the machine-local trust
  map into the repository's committed settings; both are named by one refusal.
- The trust store's permission self-heal opens `~/.wiki/settings.json` with
  `O_NOFOLLOW` and tightens the opened descriptor (`fchmod`), mirroring the lock
  file; a `settings.json` symlinked out of the config home is now refused
  outright, so a pre-planted symlink can never retarget the repair — or the
  rewrite behind it — onto a file outside the store. A multiply-linked store is
  refused the same way (`st_nlink > 1` on the opened descriptor): a hard link is
  the same attack without the symlink `O_NOFOLLOW` can see — the store is the
  attacker's inode, so the repair would re-mode their file and every trusted
  root written afterwards would be editable through a name the `0700` home does
  not cover.
- The trust store's READ path now opens through the same tamper guards as the
  write path: a symlinked or hard-linked `settings.json` is refused when
  `is_trusted` (and the hook gate behind it) consults the store, so a file
  outside the config home can never confer hook-execution trust that the write
  path would refuse to record. A non-regular file planted as the store is
  refused up front with a plain message naming the path — a FIFO no longer
  blocks every trust-consulting invocation on a writer that never comes, and a
  directory no longer fails deep in the rewrite with a cryptic error.
- The config home directory gets the same custody: `wiki trust` tightens it
  through an `O_NOFOLLOW`/`O_DIRECTORY` descriptor and refuses a symlinked home
  outright — a planted link can no longer have the `0700` repair chmod a foreign
  directory (and the store then written inside it). The refusal names the
  sanctioned relocation: point `WIKI_CONFIG_DIR` at the real directory.
- The `.settings.lock` sibling gets the store's custody too: its mode is
  re-tightened to `0600` on every locked write (`O_CREAT` applies its mode at
  creation only, umask-masked, so a loosened lock stayed loose forever), and a
  symlinked lock is refused with the store's plain-language message instead of
  surfacing a raw `ELOOP` errno.
- `wiki trust` refuses to rewrite a corrupt store: a tolerant read folds
  unparseable JSON into an empty store — right for a trust decision (nothing is
  trusted, fail-safe), catastrophic for the rewrite, which silently dropped
  every trusted root with a clean exit. The refusal names the store and the
  stakes; the corrupt bytes survive for repair.
- The config home's symlink guard moved onto the open the read path and the
  write path share, so a redirected home can no longer decide trust.
  `O_NOFOLLOW` on `settings.json` covers only its final component, so a
  `~/.wiki` (or `WIKI_CONFIG_DIR`) symlinked at a foreign directory was refused
  for `wiki trust` while `wiki map` still read the `settings.json` inside that
  directory — and executed the `.wiki/wiki.py` of a wiki the user had never
  trusted. The store is now opened relative to the guarded home descriptor, so
  there is no window between the check and the open either.
- A group- or world-writable trust store is refused, read path and write path
  alike. It is the hard-link attack without the hard link — any local user
  rewrites the list that decides which wikis run code, needing write permission
  on one file rather than control of a second name — and re-tightening the mode
  cannot unplant an entry already written, so the store is refused (naming the
  mode and the fix) instead of self-healed. Loosened *read* bits still
  self-heal: nothing behind them was forgeable.
- The `.settings.lock` sibling gets the store's full custody, not just
  `O_NOFOLLOW`. The `st_nlink` probe refuses a lock hard-linked to a file
  outside the config home — the per-call `fchmod` re-moded that file to `0600`,
  with the process holding a writable descriptor and an exclusive lock on a
  foreign inode — and the `S_ISREG` probe refuses a FIFO or a directory in plain
  language instead of a raw `ENOTSUP`/`EISDIR` (on Linux, `flock` on a planted
  FIFO succeeds, silently voiding the mutual exclusion the lock exists to
  provide). The lock is opened read-only now: `flock` and `fchmod` need no write
  access.
- A `trusted` value that is not an object is refused by the rewrite exactly as a
  corrupt top level is, instead of being discarded and replaced by a fresh
  single-entry map — the one key that matters was the one shape the strict read
  did not cover, so a hand-edit or a version skew that made it a list lost every
  root on the next trust call. A *blank* store is the opposite case and now
  writes cleanly: an empty file holds no trusted roots, so the "a rewrite would
  drop every trusted root" refusal was vacuous and served only to wedge every
  trust call on the machine until a human removed the file.

## [1.2.0] - 2026-07-28

### Added

- `exclude.patterns` indexing exclusions: gitignore-style globs in
  `.wiki/settings.json` that hide paths from indexing entirely. An excluded
  subtree is invisible to every walk — `wiki update` never scaffolds or rewrites
  inside it, `wiki lint` checks nothing there, and `wiki map` / `wiki search`
  never enumerate it — while `wiki read` stays permissive so deliberately
  unindexed content is still inspectable.
- Comprehensive Sphinx documentation — a guide (getting started, structure,
  pages, generation, merge driver, Obsidian), a configuration reference, the
  full CLI reference, recipes, and the skill overview.

### Changed

- `wiki lint` now flags a root-relative prose wikilink that targets a folder
  rather than its `_index` page as an issue; such a link was previously accepted
  silently, so a wiki that linted clean before may now report issues and exit
  non-zero. Stale-link notes suggest the `_index` form of the link.
- `wiki trust` is now idempotent and concurrency-safe: re-trusting an
  already-trusted root leaves the store untouched, and the trust store is
  updated under a file lock so parallel `wiki trust` calls — such as several
  processes started at once — never lose each other's entries.
- The `wiki` package is now POSIX-only: the concurrency-safe trust store uses
  `fcntl` file locking (declared via an `Operating System :: POSIX` classifier),
  so `import wiki` no longer works on Windows — the library as much as the CLI.

### Fixed

- The home directory is never a wiki root, so a trust store left at
  `~/.wiki/settings.json` no longer reads as a root marker when
  `WIKI_CONFIG_DIR` points the store elsewhere — which had made `$HOME` enclose
  every wiki beneath it, refusing every command (including `wiki init`) anywhere
  under it. `wiki init` now refuses at the home directory outright, where a wiki
  would write its policy into the store.
- `exclude.patterns`: a pattern with consecutive `**` segments no longer takes
  exponential time to match on a deep tree.
- Lint reads prose only: a wikilink in an indented code block or an HTML comment
  is no longer flagged, and a flagged link's display text is carried into the
  suggested `_index` fix.
- Merge driver: fixed a SIGPIPE race when splitting an `_index.md` file's
  frontmatter from its body.

## [1.1.0] - 2026-07-20

### Added

- Obsidian plugin downloads are verified against pinned digests before install,
  so `wiki config` never runs unvetted third-party plugin code.

## [1.0.0] - 2026-07-19

First stable release of `plasma-wiki`: the indexed-knowledge-base engine with
its `wiki` command-line tools, the `_index.md` generation model, the git merge
driver for generated index regions, and the Obsidian integration.

## [0.1.0] - 2026-07-01

Initial release.

[0.1.0]: https://github.com/plasma-ai/wiki/releases/tag/v0.1.0
[1.0.0]: https://github.com/plasma-ai/wiki/compare/v0.1.0...v1.0.0
[1.1.0]: https://github.com/plasma-ai/wiki/compare/v1.0.0...v1.1.0
[1.10.0]: https://github.com/plasma-ai/wiki/compare/v1.9.0...v1.10.0
[1.11.0]: https://github.com/plasma-ai/wiki/compare/v1.10.0...v1.11.0
[1.2.0]: https://github.com/plasma-ai/wiki/compare/v1.1.0...v1.2.0
[1.3.0]: https://github.com/plasma-ai/wiki/compare/v1.2.0...v1.3.0
[1.3.1]: https://github.com/plasma-ai/wiki/compare/v1.3.0...v1.3.1
[1.4.0]: https://github.com/plasma-ai/wiki/compare/v1.3.1...v1.4.0
[1.5.0]: https://github.com/plasma-ai/wiki/compare/v1.4.0...v1.5.0
[1.6.0]: https://github.com/plasma-ai/wiki/compare/v1.5.0...v1.6.0
[1.7.0]: https://github.com/plasma-ai/wiki/compare/v1.6.0...v1.7.0
[1.8.0]: https://github.com/plasma-ai/wiki/compare/v1.7.0...v1.8.0
[1.9.0]: https://github.com/plasma-ai/wiki/compare/v1.8.0...v1.9.0
[2.0.0rc1]: https://github.com/plasma-ai/wiki/compare/v1.11.0...v2.0.0rc1
[unreleased]: https://github.com/plasma-ai/wiki/compare/v2.0.0rc1...HEAD
