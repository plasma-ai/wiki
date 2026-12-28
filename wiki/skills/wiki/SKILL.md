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

Start with the smallest view that answers the question. For a fact in a long
page, search for a few distinctive words. Rank passages and check the source
using the result's `path` and the passage's `line_start` and `line_end`. This
example assumes a match on lines 10 through 15 of `first.md`.

```bash
wiki search 'project plans' --unit passage --relaxed --passages 2 \
    --with-heading --max-bytes 8192 --json
wiki read --range first.md 10:15
```

- **Check the evidence.** `--relaxed` tries all terms first. A `summary.mode` of
  `any` means Wiki ran the wider search, including when `--blend` ran both. Even
  a partial match can have a `normalized_score` of 1. Verify the claim in the
  text.
- **Check for omissions.** If `summary.truncated` is true, narrow the query or
  raise `--max-bytes`. A hit can leave `results` empty if nothing fits.
- **Find an exchange.** Try
  `wiki search 'ferry booking' --focused --limit 3 --context-budget 3000 --json`.
  Add `--stem` for related word forms or `--blend` for details spread across
  sessions. Read the source if an excerpt cuts off a turn.
- **Check preferences.** Look for the user's own words and later corrections. An
  assistant's suggestion alone does not establish a preference.
- **Find a dated session.** Try
  `wiki search 'booking on March 6, 2025' --temporal-intent --focused` if that
  is when the conversation happened. Omit `--temporal-intent` to find mentions
  of a date in conversations from other days.
- **Read related lines together.** `--range` counts physical lines from 1 and
  includes both endpoints. Repeat it to check several excerpts in one call. For
  whole files use `wiki read --batch first second --json`.

For a quick overview, use the page commands.

```bash
wiki map --depth 0 --no-words
wiki search 'project' --limit 5 --json
wiki match 'project' --lines
wiki read first --lines :20
```

- **Browse** with `wiki map`. It reads the indexes, so a page added since the
  last update can be missing. `--no-words` skips the word-count cache.
- **Rank pages** with `wiki search`. Ordinary queries require all terms. Search
  skips indexes and maintains a local cache. Read the ranked pages from
  `results` in the JSON object.
- **Locate a line** with `wiki match`. It searches page bodies and index rows
  with a regex. Try `wiki match -i -f desc,tags 'draft'` for frontmatter or
  `wiki match '\[\[guides/' --lines` for links into a folder.
- **Check the source** with `wiki read` before relying on a snippet. A folder
  reads its index. A slice like `--lines :20` keeps the frontmatter and takes
  the first 20 body lines. Match numbers lines from 1 across the whole file, so
  its line numbers are not slice offsets.

For both `search` and `match`, exit 0 means a hit, 1 means none, and 2 means the
command failed. After a miss, try a synonym or fewer terms. Inspect warnings
about skipped pages before concluding that something is absent.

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
  Unknown settings keys fail lint.
- **Resolve authored conflicts.** The git driver handles generated links and
  timestamps. Two branches creating the same folder can still conflict on its
  introduction. Coordinate who writes that prose. After merging, check
  `wiki update --check` and run `wiki update` if needed, then lint.

## Setup and compatibility

Check `wiki --version` and the project's version pin. If the command is missing,
install the package with `uv tool install plasma-wiki` or
`pipx install plasma-wiki` when the latest stable version suits the project. Use
`wiki --help` and `wiki <command> --help` for options.

If the project pins Wiki 1.x, use the page commands. Page search returns a JSON
list directly. Lint reports unknown settings keys as notes.

- **Start a wiki** with `wiki init` in the project root. It creates `wiki/` and
  adopts Markdown files already there. For an existing wiki in a fresh clone,
  `wiki config` registers the git merge driver and refreshes the Obsidian
  integration. Review any changes to `.gitattributes`.
- **Preserve hooks.** If Wiki refuses a wiki with a `.wiki/wiki.py` hook, report
  the file to the user and leave it in place. The project may depend on it. The
  Git merge driver works without running it.
