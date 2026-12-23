# wiki

[![license](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](https://github.com/plasma-ai/wiki/blob/main/LICENSE)
[![build](https://github.com/plasma-ai/wiki/actions/workflows/build.yaml/badge.svg)](https://github.com/plasma-ai/wiki/actions/workflows/build.yaml)
[![docs](https://github.com/plasma-ai/wiki/actions/workflows/docs.yaml/badge.svg)](https://github.com/plasma-ai/wiki/actions/workflows/docs.yaml)
[![lint](https://github.com/plasma-ai/wiki/actions/workflows/lint.yaml/badge.svg)](https://github.com/plasma-ai/wiki/actions/workflows/lint.yaml)
[![tests](https://github.com/plasma-ai/wiki/actions/workflows/tests.yaml/badge.svg)](https://github.com/plasma-ai/wiki/actions/workflows/tests.yaml)
[![codecov](https://codecov.io/gh/plasma-ai/wiki/branch/main/graph/badge.svg?token=D8LJA7CZ2K)](https://codecov.io/gh/plasma-ai/wiki)
[![pre-commit](https://img.shields.io/badge/pre--commit-enabled-brightgreen?logo=pre-commit&logoColor=white)](https://github.com/pre-commit/pre-commit)

Indexed knowledge bases with command-line tools for agents.

Keep project knowledge in Markdown alongside your code. `wiki` builds an
`_index.md` in each folder, so an agent can find a relevant page without reading
the whole tree. The git merge driver reconciles generated links when branches
change the same index. Authored prose merges as ordinary text.

Andrej Karpathy named this shape the
[LLM Wiki](https://gist.github.com/karpathy/442a6bf555914893e9891c11519de94f)
pattern, and Google's
[Open Knowledge Format](https://cloud.google.com/blog/products/data-analytics/how-the-open-knowledge-format-can-improve-data-sharing)
describes a standardized format for Markdown knowledge bases.

______________________________________________________________________

**Source**:
[https://github.com/plasma-ai/wiki](https://github.com/plasma-ai/wiki)

**Package**:
[https://pypi.org/project/plasma-wiki/](https://pypi.org/project/plasma-wiki/)

**Documentation**: [https://docs.plasma.ai/wiki](https://docs.plasma.ai/wiki)

______________________________________________________________________

## Installation

Install the latest stable release from PyPI with uv or pipx.

```bash
uv tool install plasma-wiki
wiki --version
```

`pipx install plasma-wiki` works too. This guide covers **wiki 2.0**. While 2.0
is in preview, a plain install selects 1.x. Once the first release candidate is
available, try `uv tool install plasma-wiki==2.0.0rc1`. To try a local checkout,
see [Development](#development). Check `wiki --version` in the environment where
you run it, since a project can pin a different version. See the
[migration notes](https://github.com/plasma-ai/wiki/blob/v2/CHANGELOG.md) before
upgrading a script. Version 2.0 removes the Python API and changes the shape of
`wiki search --json`.

The installers need Python 3.11 or newer. The 2.0 wheels contain a native binary
for macOS on Apple silicon and Linux on x86-64 and ARM64 (glibc 2.17+ or musl
1.2+). Building from source requires Unix, Rust 1.100.0 or newer, a C compiler
for SQLite and a linker.

At run time the binary needs `git`, `bash` with the usual POSIX tools for merges
of `_index.md` files, and `curl` for the Obsidian plugin download in `wiki init`
and `wiki config`.

### Skill

Install the skill for your agent via the plugin marketplace (Claude Code and
Codex):

```bash
# Claude Code
/plugin marketplace add plasma-ai/plugins
/plugin install wiki@plasma

# Codex
codex plugin marketplace add plasma-ai/plugins
codex plugin add wiki@plasma
```

Alternatively, copy the skill into `~/.claude/skills` and `~/.agents/skills`
with the CLI. This replaces the `wiki` skill in both locations, including any
existing symlinks. Use `wiki install --project` for the current directory only.

```bash
wiki install
```

After upgrading the package, re-run the install command to refresh the copied
skill. Use `wiki install --link` with a binary built in a development clone to
follow edits to that clone's skill. Published wheels and source distributions
have no checkout to link, so `--link` exits 2 before writing anything. After a
git URL install (`uv tool install git+<url>` or `cargo install --git <url>`),
`--link` points into the installer's cache. Clearing the cache breaks those
links.

## Usage

From the root of this repository, try the
[example wiki](https://github.com/plasma-ai/wiki/tree/main/examples/hello)
without writing any files.

```bash
wiki map --path examples/hello --depth 0 --no-words
wiki match --path examples/hello --lines 'customary'
wiki read --path examples/hello world
```

The map shows one entry, `world: The customary first page.` The match shows the
same description in the index and the page. The page's `desc:` field is the
source of the index entry.

To start your own wiki, run these commands in an empty project directory.

```bash
wiki init
printf '# First page\n\nA note about the project.\n' > wiki/first.md
wiki update
wiki search 'project'
wiki lint --full
```

Fill in `desc: ...` in `wiki/first.md` and `wiki/_index.md`, then run
`wiki update` again. Write index prose below `***`. The tool maintains the links
above it. Use `wiki update --check` to preview changes without writing.

### How a Wiki Works

Run wiki commands from inside a wiki or the project containing `wiki/`.
Otherwise pass `--path` with the folder holding `.wiki/settings.json`. Use
`wiki --help` to list commands and `wiki <command> --help` to see options.

| To                                          | Run                                                             |
| ------------------------------------------- | --------------------------------------------------------------- |
| Browse one section                          | `wiki map guides --depth 1`                                     |
| Find the five most relevant pages           | `wiki search 'parser design' --limit 5 --json`                  |
| Find matching lines by regex                | `wiki match -i 'parsers?' --lines`                              |
| Read the first ten body lines               | `wiki read guides/setup --lines :10`                            |
| Add a folder, description and introduction  | `wiki new notes --desc 'Design notes.' --content 'Start here.'` |
| Check generated files and validate the wiki | `wiki update --check && wiki lint --json`                       |

`wiki map` displays the index rows, so an unlinked page will be missing.
`wiki search` indexes Markdown pages directly, excluding indexes. It requires
all query terms by default and ranks hits in titles, headings, descriptions and
tags above body text. Both commands maintain disposable caches under
`.wiki/cache/`. For agentic retrieval over large or conversational wikis, opt-in
flags (`--relaxed`, `--any`, `--passages`, `--max-bytes`, `wiki match`
`-C`/`-m`, batched `wiki read` with `--range PATH FIRST:LAST` and `--json`, and
the separate `.wiki/cache/retrieval.v5.db` passage/temporal/graph cache via
`--unit passage`, `--conversation`, `--focused`, `--temporal-intent`, and
immutable snapshots) deliver bounded evidence without altering default CLI
output. See the [CLI reference](https://docs.plasma.ai/wiki/cli/index.html) for
every option.

**Editing.** Move the file to change its `name`. Set `title` in the YAML
frontmatter to override its heading. The tool sets `created` and `updated`.
Write links relative to the wiki root, like `[[guides/setup]]` or
`[[guides/_index]]`. To customize name rules, exclusions, external links,
timestamps or map output, see the
[settings reference](https://docs.plasma.ai/wiki/configuration.html).

**Working in git.** Run `wiki config` once after cloning. This registers the
merge driver in the clone's local git config and refreshes the Obsidian
integration. Review and commit the `.gitattributes` mappings if they are new.
For a wiki that uses a `.wiki/wiki.py` hook, stay on 1.x until you remove the
hook. Version 2.0 refuses to open such a wiki and its merge driver runs without
the hook.

**Scripting.** `wiki lint` exits 1 for issues. Notes alone pass.
`wiki update --check` exits 1 for pending updates. `wiki search` and
`wiki match` exit 1 for no results. All four exit 2 on command errors. Use
`--json` for structured lint and search results. In 2.0, read the `issues` and
`notes` arrays for lint and the `results` array for search. See the
[CLI reference](https://docs.plasma.ai/wiki/cli/index.html) for the output
formats.

### Formatters

A formatter that rewrites `***` or escapes `[[wikilinks]]` can break an index.
For mdformat, add [mdformat-wiki](https://pypi.org/project/mdformat-wiki/).
Remove `mdformat-frontmatter` from the same hook to avoid two competing YAML
renderers.

```yaml
- id: mdformat
  additional_dependencies: [mdformat-wiki]
```

For Prettier, add the wiki root to `.prettierignore`.

```text
wiki/
```

### Large Trees on macOS

On macOS, a walk of the wiki slows down sharply when the tree has more entries
than `kern.maxvnodes`, the number of files and folders the kernel keeps cached.
The same happens when several large checkouts are walked in turn and together
exceed it. Check the limit, and if a large wiki is slow, raise it above the
number of files and folders in the trees you walk. The value in the second line
is an example:

```bash
sysctl kern.maxvnodes
sudo sysctl kern.maxvnodes=1052672
```

A reboot resets the value.

## Development

### Install

To try the Rust CLI from a checkout, run these commands at the repository root.

```bash
rustup toolchain install
cargo run --locked -- map --path examples/hello --no-words
```

The lint and docs tools need uv 0.8 or newer. The plugin tests also need Node.js
on `PATH`.

Run `install.sh` with no active virtual environment to sync the project
environment (`.venv` by default, or `UV_PROJECT_ENVIRONMENT`). With an
environment active, the script syncs it in place and can remove packages outside
the requested groups. In a Git checkout it installs the hooks from the same
environment. Linked worktrees share these hooks.

```bash
./install.sh --groups=lint,docs
```

Run `./install.sh --help` for all options. Alternatively, run
`uv sync --group lint --group docs` and `uv run --no-sync pre-commit install` to
set up the environment manually.

Once installed, run tools with `uv run --no-sync <command>`, or activate the
environment first (`source .venv/bin/activate`). After editing Rust, use
`cargo run --locked -- <command>` to rebuild and run the CLI.

To distribute a wheel from a checkout, use
`WIKI_BUILD_WHEEL=1 maturin build --release --locked`. This keeps `wiki install`
from looking for your checkout on another machine.

### Tests

Run the test suite with [cargo-nextest](https://nexte.st), and the doc tests
with cargo:

```bash
cargo nextest run
cargo test --doc
```

### Linting

Run linters and formatters:

```bash
uv run --no-sync pre-commit run --all-files
```

### Contributing

The contribution workflow, repository conventions, and release process (version
sources, tagging, CI guard) are documented in:

- Contribution workflow (organization-wide):
  [CONTRIBUTING.md](https://github.com/plasma-ai/.github/blob/main/CONTRIBUTING.md)
- Repository conventions:
  [AGENTS.md](https://github.com/plasma-ai/wiki/blob/main/AGENTS.md)
- Release process (organization-wide):
  [RELEASING.md](https://github.com/plasma-ai/.github/blob/main/RELEASING.md)

Pull requests should be branched from `dev`, not `main`, and opened against
`dev` — `main` only advances at releases.

## Third-Party Software

`wiki` sets up the
[Front Matter Title](https://github.com/snezhig/obsidian-front-matter-title)
Obsidian plugin by Snezhig, which displays each note's `name` frontmatter as its
title. The plugin is licensed GPL-3.0; `wiki init`/`wiki config` download
version 4.1.0 from the upstream GitHub release at setup time rather than
redistributing it.

`wiki` also bundles its own Wiki Root Links Obsidian plugin, licensed Apache-2.0
with the package: `wiki init`/`wiki config` copy it into the vault so Obsidian
reads a `./` or `../` link from the wiki root as `wiki lint` does, never as a
note in the vault, and a click on one draws a notice or opens a markdown target
in a sibling wiki's own registered vault.

`wiki` builds in a copy of
[unsafe-libyaml-norway](https://github.com/cafkafk/unsafe-libyaml-norway)
0.2.15, a Rust translation of the libyaml parser, kept in
`crates/wiki-yaml/unsafe-libyaml-norway/` with one line changed. It is licensed
MIT; its license text is in that folder and ships with the package.

The binary links Rust crates licensed Apache-2.0, MIT or Unicode-3.0. Their
license texts are in
[THIRD-PARTY-NOTICES.txt](https://github.com/plasma-ai/wiki/blob/main/THIRD-PARTY-NOTICES.txt),
which ships with the package.

The package includes the Rust standard library's
[copyright notices](https://github.com/plasma-ai/wiki/blob/main/licenses/rust/COPYRIGHT-library.html).
The binary also links routines of compiler-builtins, the Rust toolchain's
library of the routines the compiler calls, licensed MIT and Apache-2.0 with the
LLVM exception. Its license texts are in
[licenses/compiler-builtins/](https://github.com/plasma-ai/wiki/tree/main/licenses/compiler-builtins),
which ships with the package.

On Linux with musl, the binary also links [musl](https://musl.libc.org) libc
statically. It is licensed MIT; its copyright notice is in
[licenses/musl/COPYRIGHT](https://github.com/plasma-ai/wiki/blob/main/licenses/musl/COPYRIGHT),
which ships with the package.

## License

Licensed under the Apache License 2.0 — see
[LICENSE](https://github.com/plasma-ai/wiki/blob/main/LICENSE).

Copyright © 2026 Plasma AI
