---
name: wiki
description: Indexed knowledge bases with command-line tools for agents.
disable-model-invocation: true
---

# Wiki

A wiki is a tree of Markdown pages. Each folder's `_index.md` links to its
children and holds authored prose below `***`. The `wiki` CLI maintains the
links above that line.

## Find and read pages

Run commands inside the wiki or from the project that contains `wiki/`. For
another location, pass `--path` with the folder holding `.wiki/settings.json`.
Page and folder names are relative to that root, even from a subfolder.

Start with the smallest view that answers the question. These examples use a
wiki with a page named `first.md`.

```bash
wiki map --depth 0 --no-words
wiki search 'project' --limit 5 --json
wiki match 'project' --lines
wiki read first --lines :20
```

- **Browse** with `wiki map`. It reads the indexes, so a page added since the
  last update can be missing. `--no-words` skips the word-count cache.
- **Rank pages** with `wiki search`. Ordinary queries require all terms. Search
  skips indexes and maintains a local cache. Wiki 2.0 puts the ranked pages
  under `results` in the JSON object. Wiki 1.x returns the list directly.
- **Locate a line** with `wiki match`. It searches page bodies and index rows
  with a regex. Try `wiki match -i -f desc,tags 'draft'` for frontmatter or
  `wiki match '\[\[guides/' --lines` for links into a folder.
- **Check the source** with `wiki read` before relying on a snippet. A folder
  reads its index. A slice like `--lines :20` keeps the frontmatter and takes
  the first 20 body lines. Match numbers lines from 1 across the whole file, so
  its line numbers are not slice offsets.

For both `search` and `match`, exit 0 means a hit, 1 means none, and 2 means the
command failed. Inspect warnings about skipped pages before concluding that
something is absent.

### Opt-in evidence and retrieval flags

When exploring large wikis or long conversational histories, opt-in flags let an
agent fetch bounded evidence in fewer round-trips without changing default CLI
behavior:

```bash
wiki search 'parser migration' --relaxed --passages 2 --with-heading --max-bytes 16000 --json
wiki match -i 'migration' -C 3 -m 5 --with-heading --max-bytes 12000
wiki read --range guides/setup 10:40 --range guides/api 1:25 --json
```

- **Relaxed and disjunctive queries:** `--relaxed` tries strict AND first and
  falls back to stopword-filtered OR on zero hits; `--any` runs
  stopword-filtered OR immediately.
- **Bounded passages and context:** `--passages`, `--section`, `--with-heading`,
  `--show-meta`, and `--max-bytes` return self-contained excerpts directly from
  `wiki search`. `wiki match` supports `-C`/`-B`/`-A`, `-m`, `--with-heading`,
  `--sort recent`, and `--max-bytes`. `wiki read` accepts multiple names or
  repeatable `--range PATH FIRST:LAST` with `--json`.
- **Retrieval v5 cache (opt-in):** Passing `--unit passage`, `--stem`,
  `--blend`, `--facets`, `--conversation`, `--focused`, `--temporal-intent`,
  `--hops`, or `wiki map --entities`/`--topics` builds a separate disposable
  cache at `.wiki/cache/retrieval.v5.db` (leaving `search.v2.db` untouched). Use
  `wiki update --snapshot` to publish an immutable snapshot under
  `.wiki/cache/snapshots/<id>.v5.db` and print its ID on stdout, then query it
  read-only with `wiki search --snapshot <id>`. In evidence or retrieval v5
  modes, `--json` returns `passages[]` and `normalized_score` instead of
  `snippet`.

## Write and check pages

1. Read the relevant index and pages. Check `wiki update --check` for pending
   changes if other edits might be in progress.
2. Write or edit the page in Markdown. To create a section with its own
   description and introduction, use
   `wiki new guides --desc 'Project guides.' --content 'Read these before setup.'`.
   This also updates the parent's entire subtree, including unrelated pending
   changes there. For a top-level section that means the whole wiki.
3. Run `wiki update` to adopt bare pages, regenerate indexes and refresh
   timestamps. Fill in each new `desc: ...` in the child file and run
   `wiki update` again to propagate it. Check the diff.
4. Run `wiki update --check` and `wiki lint --full`. Exit 1 means pending
   updates or lint issues respectively. Lint notes alone pass. Use
   `wiki lint --json` for a script and read `issues`, `notes` and `summary`. A
   command error exits 2.

For a large change, split independent writing or review across sections.
Coordinate one update after the edits so writers avoid changing the same index
at the same time.

## Conventions

- **Edit the source of each field.** Give each page or index a short `desc:`
  ending in a period. The parent row takes its text from there. Put an index's
  introduction below `***`. Leave generated link rows to `wiki update`.
- **Rename by moving the file.** The path determines `name`. Set `title` to
  override the generated H1. Update seeds it from the H1 of a newly adopted
  page. Remove `title` or `category` by deleting the field or setting it to
  lowercase `null`. Check `titles.required` and `naming` in settings before
  renaming. The tool owns `created` and `updated`.
- **Write valid YAML.** Quote descriptions containing `: ` or ` #` so a colon or
  comment cannot change the value. Prefer single quotes or a folded block (`>-`)
  for LaTeX. Double quotes interpret backslashes as escapes.
- **Link pages from the wiki root.** Use `[[guides/setup]]` for a page and
  `[[guides/_index]]` for a section. Write prose links by hand. When moving a
  file, use `wiki match` to find references and fix them. Stale prose links are
  notes unless `lint.strict` is enabled. Broken generated links and links to a
  bare folder are issues.
- **Check external links against settings.** A link like `[[../src/main.py]]`
  starts at the wiki root and must leave it under a folder already listed in
  `links.external`. That setting only controls lint. To read another wiki, pass
  its root to `--path`. Use backticks for a path mentioned only as text.
- **Keep the wiki format intact.** Use `mdformat-wiki` without
  `mdformat-frontmatter`, or exclude the wiki from formatters that rewrite `***`
  or escape wikilinks. For examples of invalid syntax, put
  `<!-- start: no-lint -->` and `<!-- end: no-lint -->` on lines of their own
  around the example. File-level checks still apply.
- **Respect the wiki's scope.** Keep pages outside `.wiki/`. Check
  `exclude.patterns` and git's ignore rules if a file is missing from the index.
  If a tracked settings file is missing, recover it from git before updating.
  Unknown settings keys fail lint on 2.0 and draw a note on 1.x.
- **Resolve authored conflicts.** The git driver handles generated links and
  timestamps. Two branches creating the same folder can still conflict on its
  introduction. Coordinate who writes that prose. After merging, check
  `wiki update --check` and run `wiki update` if needed, then lint.

## Setup and compatibility

Check `wiki --version` and the project's version pin. If the command is missing,
install the package with `uv tool install plasma-wiki` or
`pipx install plasma-wiki` when the latest stable version suits the project. Use
`wiki --help` and `wiki <command> --help` for options.

- **Start a wiki** with `wiki init` in the project root. It creates `wiki/` and
  adopts Markdown files already there. For an existing wiki in a fresh clone,
  `wiki config` registers the git merge driver and refreshes the Obsidian
  integration. Review any changes to `.gitattributes`.
- **Handle hooks explicitly.** Wiki 2.0 refuses a wiki with a `.wiki/wiki.py`
  hook. The merge driver works without running it. Report the refusal and let
  the user choose whether to keep that wiki on 1.x or remove the hook.
