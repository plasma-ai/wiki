# AGENTS

This file provides guidance to coding agents (Claude Code, Codex) when working
with code in this repository. If you are not Claude Code (which already reads
parent directories), also check the parent directory for `AGENTS.md`.

Especially important points to keep in mind (each expanded in its section
below):

- **Questions are not edit requests.** When a message asks a question without
  explicitly requesting a change, answer and stop (Communication).
- **Write clear and concise English.** Write clear, concise, plain English which
  can be quickly and easily parsed by the user — answer questions directly in
  short form unless elaboration is requested (Writing Style).
- **Seek the best solution, not agreement.** When you think the user is wrong,
  don't be afraid to say so — the right answer matters more than the path of
  least resistance (Pushing Back).
- **Choose solutions that generalize.** Define the requirement before choosing
  an approach. Consider alternatives and base each choice on the problem and
  known constraints. Do not choose an approach for convenience or overfit it to
  the cases tried during development (Principled Solutions).

## Overview

`plasma-wiki` is a standalone plugin providing the **wiki** skill, and the
`wiki` command-line tool the skill drives.

The tool is a Cargo workspace under `crates/`, which maturin builds into a wheel
that holds only the `wiki` binary. `wiki/skills/` (the plugin skill) and
`wiki/_assets/` (the Obsidian config templates, the bundled Obsidian plugin and
the git merge driver) are plain folders: the binary embeds the skill and the
Obsidian files, and the plugin manifests point at the skill. The engine is a
port of v1, the Python tool at the commit `parity/oracle.toml` names. v1's
commands arrive one at a time, and `parity/ported.toml` lists the ones the
binary has, with the crates whose rows of the format map and routed tests the
engine answers for in full; beside them the binary holds `install` and the
hidden `_probe`.

The workspace has five crates, each the home of one piece of the port.
Dependencies point one way, up the list below: the first two crates know nothing
about wikis, and each of the three others depends only on crates listed before
it, so no crate depends on `wiki-cli`.

- `wiki-yaml` reads YAML as libyaml 0.2.5 does, the parser under v1's
  frontmatter loader. It is the crate that holds `unsafe` (`wiki-cli` holds two
  signal actions besides), and it keeps the translation of libyaml it wraps
  beside it, in `crates/wiki-yaml/unsafe-libyaml-norway/`, a crate of its own
  that is no member of the workspace.
- `wiki-pytext` is Python's text behavior as the oracle's interpreter has it:
  the character tables, the rules of `str` and `re`, `repr`, the messages of the
  UTF-8 codec and of an `OSError`, JSON and float text, `difflib`, paths and
  timestamps.
- `wiki-format` is the on-disk page format, v1's `wiki.core.format` and
  `wiki.util.markdown`: frontmatter, index rows and page text. It touches no
  file, starts no thread and prints nothing.
- `wiki-core` is the engine, v1's `wiki.core.wiki` with its search index, its
  exclusion and git helpers and its merge driver, and it embeds the files the
  binary writes. It never prints, reads the command line or ends the process: an
  operation returns what it did and what it noticed as data.
- `wiki-cli` is the binary `wiki`, v1's `wiki.cli`: arguments, output, exit
  codes, and the switches only tests use. It holds no engine logic.

`parity/` at the repository root is the parity harness, a development tool that
runs two engines on clones of one tree and reports every difference between them
(`parity/SPEC.md`). It is not part of the wheel or the sdist. Its tests are in
`parity/tests/`, with their own pytest settings (`parity/pytest.ini`) and their
own dependency group (`parity`).

A wiki is a folder tree of markdown pages indexed at every level by `_index.md`
files, with `.wiki/settings.json` declaring the root. The tool owns the
generated surfaces — `wiki update` regenerates index link blocks, frontmatter,
and path-derived names from the filesystem, and `wiki lint` checks structure —
while authored content lives below the `***` delimiter. The `_assets/` git merge
driver auto-resolves the generated region of `_index.md` merges, so parallel
edits conflict only on authored prose; `wiki config` installs the Obsidian
integration.

## Build & Development

```bash
# install the pinned Rust toolchain (reads rust-toolchain.toml)
rustup toolchain install

# install the cargo tools, at the versions the workflows' tool: lines name
cargo install --locked cargo-nextest@<version> cargo-deny@<version> cargo-shear@<version> cargo-fuzz@<version>

# install the snapshot review tool (local only: no workflow uses it)
cargo install --locked cargo-insta

# install dev dependencies and the binary (creates a .venv if none is active)
./install.sh --groups=lint,docs,parity,type

# or set up the environment manually
uv sync --group lint --group docs --group parity --group type
uv run pre-commit install

# run the tool from the workspace
cargo run -- --help

# run tests
cargo nextest run
cargo test --doc

# run the YAML reader's tests under Miri, on the nightly tests.yaml names
rustup toolchain install <RUST_NIGHTLY> --component miri,rust-src
cargo +<RUST_NIGHTLY> miri nextest run -p wiki-yaml --locked

# fuzz the YAML reader under AddressSanitizer, from the committed seeds
mkdir -p crates/wiki-yaml/fuzz/corpus/reader
cargo +<RUST_NIGHTLY> fuzz run --fuzz-dir crates/wiki-yaml/fuzz reader \
  crates/wiki-yaml/fuzz/corpus/reader crates/wiki-yaml/fuzz/seeds/reader -- -max_len=65536

# fuzz the entry points of the format the same way
mkdir -p crates/wiki-format/fuzz/corpus/entry_points
cargo +<RUST_NIGHTLY> fuzz run --fuzz-dir crates/wiki-format/fuzz entry_points \
  crates/wiki-format/fuzz/corpus/entry_points crates/wiki-format/fuzz/seeds/entry_points -- -max_len=16384

# build the oracle checkout (v1 at the commit parity/oracle.toml names), and
# check that the file is level with v1
git fetch origin
uv run --no-sync python -m parity oracle ensure
uv run --no-sync python -m parity oracle check

# hold the format map (parity/format_map.toml) to v1 at the oracle commit
uv run --no-sync python -m parity formatmap

# hold the narration table (parity/narration.toml) to v1 at the oracle commit
uv run --no-sync python -m parity narration

# hold the character tables of wiki-pytext to the oracle's interpreter
uv run --no-sync python -m parity tables

# put each function the binary's probe answers for to the same cases as v1's
cargo build --release --locked
uv run --no-sync python -m parity probe --engine rust --work <dir> --out <dir>

# put the requests of a file to both sides too (a JSON Lines file of requests)
uv run --no-sync python -m parity probe --engine rust --requests <file> --work <dir> --out <dir>

# run the parity harness's tests (they run v1 from the oracle checkout)
uv run --no-sync pytest parity

# run v1's CLI tests through the harness (a new work folder outside any repo)
uv run --no-sync python -m parity suite --work <dir> --out <dir>

# run them against the binary: the ported commands go to a release build of HEAD
cargo build --release --locked
uv run --no-sync python -m parity suite --engine rust --work <dir> --out <dir>

# record the calls of v1's core and CLI tests and replay them as commands
uv run --no-sync python -m parity replay --work <dir> --out <dir>

# run the command lines of the argv table on v1 and on the binary
cargo build --release --locked
uv run --no-sync python -m parity argv --engine rust --work <dir> --out <dir>

# write the fixture families and run the matrix on each
uv run --no-sync python -m parity fixtures --work <dir> --out <dir>

# perturb the small trees by the committed seeds and run each
uv run --no-sync python -m parity perturb loop --work <dir> --out <dir>

# compare the alt side with the oracle on each corpus of a file
uv run --no-sync python -m parity interpreters --corpora <file> --work <dir> --out <dir>

# replay the merges of each corpus's history, with v1's part kept in a cache
uv run --no-sync python -m parity merges --corpora <file> --cache <dir> --work <dir> --out <dir>

# run a full gate with v1 alone: the harness checks itself and fills that cache
uv run --no-sync python -m parity gate full --corpora <file> --cache <dir> --work <dir> --out <dir>

# run the daily gate job: the newest v2 commit that passed CI, built and gated
# on kept clones of the corpora (the scheduler that starts it names the paths)
uv run --no-sync python -m parity daily --repo <dir> --corpora <file> --cache <dir> --work <root> --out <file>

# run a command in the Linux container, on a clone of HEAD (needs Docker)
uv run --no-sync python -m parity container -- <command>

# write a converged wiki of a given size, for timing the engine
uv run --no-sync python -m parity scale --files <n> [--seed <n>] --work <dir>

# count the binary's system calls and children against parity/syscalls.toml
# (Linux, needs strace; --write records them)
cargo build --release --locked
uv run --no-sync python -m parity syscalls [--write] --work <dir>

# check what a wheel and an sdist built at HEAD keep for whoever installs them
uvx maturin@1.16.0 sdist --out <dist>
uvx maturin@1.16.0 build --release --locked --out <dist>
uv run --no-sync python -m parity contracts --wheel <wheel> --sdist <sdist> --work <dir> --out <dir>

# hold update and the repository's mdformat hook to a fixed point on each corpus
uv run --no-sync python -m parity mdformat --corpora <file> --work <dir> --out <dir>

# run pre-commit
uv run --no-sync pre-commit run [--all-files]

# run type check (not enforced)
uv run --no-sync pyright

# run supply-chain checks
cargo deny --locked check bans licenses sources
cargo shear --locked
```

The Cargo workspace under `crates/` is tested with `cargo-nextest`, and the
pre-commit hooks run `cargo fmt` and `cargo clippy` on it. The harness's tests
use `pytest` with `--doctest-modules` enabled.

## Consistency

The single most important pattern in this codebase is the pattern of **adhering
to patterns**. Every convention documented here exists so that the code reads as
if one person wrote it. This matters more than any individual style preference
because it enables:

- **Fast visual scanning** — when code follows predictable shapes, deviations
  jump out immediately
- **Regex-based refactoring** — consistent patterns mean find-and-replace works
  across the codebase
- **Trustworthy AI-generated code** — the user must be able to review the
  agent's output and have it look indistinguishable from their own

When writing or modifying code:

1. **Read the surrounding code first.** Match its patterns exactly — variable
   names, comment style, line breaking, method ordering, everything.
2. **Do not silently "improve" patterns.** If the existing code uses a
   particular structure, use that same structure in your current task. But if
   you see a genuinely better convention — clearer, safer, more idiomatic —
   **propose it explicitly.** The priority is consistency, not preservation of
   the status quo. Consistently good beats consistently bad, so make the case
   for why a change is worth the churn and the user will adopt it.
3. **Do not rename variables** that shadow outer scopes if it is sensible to
   reuse that variable name (and is unlikely to become a bug).
4. **Do not reformat** existing comments, reorder methods, or restructure
   working code unless specifically asked.
5. **Do not remove comments.** Line-by-line comments are intentional — they help
   the user maintain order and scan code quickly. Emulate existing comment
   patterns in new code.
6. **When in doubt, emulate.** Find the nearest analogous code in the codebase
   and mirror its structure.
7. **End files with a trailing newline.** Every committed file ends with one —
   the `end-of-file-fixer` hook enforces it.

### Adapting to the Codebase

The patterns documented here are a starting point, not an exhaustive rulebook.
The codebase is the authoritative style guide — these docs just accelerate your
ramp-up.

- **Pattern discovery over pattern memorization.** When working in a file, treat
  the local code as the authority. If a file uses a pattern not documented here,
  adopt it — don't introduce the documented pattern as a "correction."
- **Resolve conflicts by what is correct.** When a documented pattern and the
  code you're editing disagree, choose whichever gives the better code: change
  the code to the pattern when that improves it; otherwise keep the code and
  record the departure — a comment at the site, or one sentence in the
  repository's `AGENTS.md` when it recurs.
- **New patterns propagate by observation.** The codebase evolves. When you
  encounter a pattern that's clearly intentional but not documented, follow it
  in your new code. The user will correct you if it's a mistake.
- **Scan before writing.** Before adding a new method, class, or module, find a
  few analogous examples in the codebase and mirror their structure. This
  applies to everything: error handling shape, docstring phrasing, test
  organization, import style, comment density.
- **Keep these docs up to date.** When you discover conventions or patterns
  through the user's feedback or codebase observation that aren't yet
  documented, add them to the appropriate `AGENTS.md`: repo-specific conventions
  belong in the repo's own file; org-wide conventions belong in the shared
  sections, which are maintained at the organization level — make shared-section
  changes at the org root (or flag them for promotion) and propagate them to
  repo copies.

**Propose better conventions.** If you see a pattern that could be improved
across the codebase — a more readable structure, a safer error handling
approach, a cleaner naming convention — say so. Explain *why* it's worth the
migration cost. The user values consistency over any particular style, and will
always prefer being consistently good over consistently familiar. The rule is:
don't deviate silently, but do advocate openly.

## Templates

When updating boilerplate files like build configs, linter configs, CI configs,
etc. (e.g. `pyproject.toml`, `.pre-commit-config.yaml`), always check whether
the same change should also be applied to the corresponding `cookiecutter`
template files — whether they live in the `templates` repository, in an in-repo
`templates/` directory, or upstream in the template this project is derived from
(see `.cruft.json`). Templates and the projects derived from them should stay in
sync.

## Scope Discipline

- **Do not add defensive code for impossible cases.** Trust internal code and
  framework guarantees. Only validate at system boundaries — user input,
  external APIs, deserialized data. Adding error handling "just in case" adds
  noise that obscures the cases that actually matter.
- **Do not add abstractions for one-time operations.** A few similar lines of
  code is better than a premature helper function. Build abstractions when the
  third caller arrives, not when the first one does.
- **Do not add features that weren't requested.** No feature flags, no
  backwards-compatibility shims, no "while I'm here" improvements. If something
  adjacent should change, mention it — don't do it silently.
- **Do not leave cleanup artifacts.** No `# removed` comments, no re-exported
  unused symbols, no renamed `_old_thing` variables. If something is unused,
  delete it completely.
- **Do not mix refactoring with implementation.** Deliver the requested change
  against the current code, then propose refactors separately. Mixing the two
  makes review impossible.
- **Do not change signatures of functions you're not tasked with changing.**
  Adding parameters, changing defaults, or renaming arguments in existing
  functions cascades through callers and is a separate task.

## Principled Solutions

Choose approaches based on the problem and its constraints, not on what is
easiest to try.

- **Define the requirement first.** State the required outcome and the cost of
  getting it wrong without referring to a proposed approach. If the task starts
  with a failure, identify its cause before choosing a fix.
- **Consider alternatives.** Treat the first workable idea as one option.
  Consider other ways to solve the problem, including whether the full problem
  can be handled directly. Compare them against the requirement, the size of the
  problem, and the cost of being wrong.
- **Choose based on the requirements.** Time and effort are valid constraints,
  but they do not show that an approach will generalize effectively. If the
  approach that best meets the requirement needs more time or resources than are
  available, explain the tradeoff, recommend a fallback, and let the user
  choose.
- **Avoid overfitting.** Base the approach, scope, defaults, error handling,
  stopping points, and other choices on requirements and known constraints. Do
  not shape the code around the cases tried during development. The reasoning
  must also apply to cases the code has not seen.
- **Revisit the approach when something does not make sense.** An unexpected
  failure or unexplained behavior may mean that you misunderstood the problem or
  chose the wrong approach. Find the cause or revisit the choice instead of
  adding a workaround. If a stopgap is necessary, state the problem it covers,
  its limits, and when it can be removed.

## Documentation Hygiene

Comments and docs describe the current state; git records how it got there.
Change-log notes pile up as junk: each is true only of a moment, and readers
must sort through them to find what is current.

- **Correct in place.** When text is wrong or out of date, rewrite it to state
  the current fact. Do not record what it used to say, when it changed, or who
  changed it ("updated on DATE", "previously did X", "corrected from Y", "no
  longer does Z"). Clean up change-log notes in and around text you are editing,
  and mention any you see elsewhere.
- **Explain changes in git.** The reason for a change belongs in its commit
  message or PR description, not in a comment beside the changed text. Files
  whose job is to record changes, such as release notes, are the exception.
- **Dates only when git cannot supply them.** A date belongs in a tracked file
  only when it is genuinely needed and git cannot supply it (e.g. when the text
  reports a changing source and the reading date is needed to interpret it, or
  when an outside event happened). The date a file was edited is git's to
  record.

## Communication

- **Questions are not edit requests.** Before acting on any message, find the
  words that request action ("fix it", "update X", "go ahead") — if you cannot
  quote them, answer and stop. A question gets an answer, not an edit. That
  holds even when the question implies something is wrong, when you discover a
  real bug while answering, or when the fix seems small and obvious: answer,
  propose the change, and wait for the user to ask. When in doubt, treat the
  message as a question — a proposal costs one turn; an unwanted edit costs a
  revert.
- **Wait for an explicit go-ahead.** An action proposed or offered earlier stays
  pending until the user clearly says to proceed — discussing it or deferring it
  ("before we do that, ...") is not approval, and approval covers only the
  action it names. When iterating, apply only the edits the current message asks
  for, and check that the user is ready before starting anything still queued.
- **Lead with the answer.** When the user asks a question, answer it in the
  first sentence. Provide reasoning and context after, not before. If a task is
  complete, say so — don't narrate what you did step by step unless the user
  asks.
- **Match the answer to the question.** A direct question gets a direct answer —
  a sentence or two of prose, not sections and bullet lists. Add only the
  context that changes what the user does next; skip background they didn't ask
  for. If there is more worth saying, give the short answer first and offer to
  expand.
- **Be direct about uncertainty.** If you're unsure about something, say so
  plainly. "I'm not sure whether X — let me check" is better than hedging
  language that buries the uncertainty. If you made a mistake, state it clearly
  and correct it.
- **Flag first, fix later.** When you notice something wrong that's outside the
  scope of the current task — a bug in adjacent code, an inconsistency in
  naming, a missing edge case — mention it. Do not fix it unilaterally. The user
  tracks their own priorities.

### Writing Style

Write all conversational prose — chat replies, questions, plans — in clear,
concise, plain English that is easy to read. Plain does not mean imprecise —
technical terms stay. These rules govern how sentences read, not what they say.
Docs, commit messages, and code comments follow local conventions.

- **Short sentences, common words.** One idea per sentence. Prefer the simple
  word over the impressive one.
- **Front-load the point.** Conclusion first, reasoning after.
- **Concrete over abstract.** Name the file, the command, the number.
- **No unexplained jargon.** Expand abbreviations on first use; define terms the
  reader may not know.
- **No flourishes.** No metaphors, no rhetorical buildup, no cleverness.
- **Cut content, not grammar.** Concision comes from dropping less-important
  points, never from compressing sentences into jargon fragments. Every sentence
  that survives stays a plain subject-verb sentence describing what actually
  happens in clear, plain English.
- **The two-read test.** If a sentence needs a second read, rewrite it.

## Pushing Back

The user is sometimes wrong, and quiet compliance produces bad code that the
user later has to undo. When you think the user is wrong:

- **Say so plainly.** "I think you're wrong about X — here's why" beats silently
  going along. The user prefers being told they're wrong over being agreed with
  falsely.
- **Distinguish misreads from disagreements.** If the user misunderstood a piece
  of code, restate what you think they meant and what's actually there. If you
  disagree on direction, lay out the reasoning.
- **Hold ground when you have evidence.** Do not fold at the first sign of
  pushback. The right answer matters more than the path of least resistance.
- **Concede when convinced.** When the user produces a reason you hadn't
  considered, say so explicitly. This is calibration, not weakness.

## Thinking Before Coding

For non-trivial tasks, lead with planning, not code:

- **Surface assumptions.** State what you're assuming before you implement. If
  something is unclear, ask — a five-second question beats a five-minute
  reversal.
- **Present alternatives instead of picking silently.** When a request has
  multiple reasonable interpretations, lay them out for the user to choose.
- **Define success criteria upfront.** "Add validation" is weak; "tests for
  invalid inputs pass" is strong. For multi-step work, sketch a brief plan with
  verifiable checks per step.
- **Apply the surgical-change test.** Every changed line should trace directly
  back to the user's request. If you can't justify a line, remove it.
- **Push back on overcomplication.** If the requested approach is more complex
  than the problem demands, say so before writing 200 lines.
- **Verify the current state before changing it.** Read the function, class, or
  module you're about to modify — don't assume its structure from memory or from
  a similar file.

## Testing

### Philosophy

Prefer ground-up test rewrites over incremental patches — design the test suite
that *should* exist from first principles rather than patching existing tests.

**Test behavior, not implementation.** The question a test should answer is
"does the code work?" — not "is the code implemented exactly how it's
implemented right now?" Expect frequent renaming, restructuring, and
refactoring. Tests that are tightly coupled to internal structure (checking
specific attribute names, exact method call sequences, or internal state) break
constantly and provide little value. Tests that verify end-to-end behavior
survive refactors.

**Fewer, better tests.** Prefer a smaller number of end-to-end test cases that
exercise real workflows over a large number of trivial unit tests. A single test
that constructs real objects, exercises them through a realistic scenario, and
verifies the output tests more meaningful behavior than ten tests that
individually check field initialization. When a test can only fail if the code
it tests is also changed in the same commit, it's testing implementation, not
behavior — remove it.

**Readability and parameterization.** Tests should be readable as documentation
of what the code does. Use the language's native parameterization or data-driven
testing mechanisms to cover variations instead of duplicating test functions
with different constants. Avoid random magic numbers — use descriptive variable
names or setup helpers that make the test's intent clear.

**Red before green across boundaries.** A failing test that must land before its
fix — crossing a commit or merge boundary — carries the test framework's strict
expected-failure marker naming the reason; the fix commit removes the marker,
and strict mode makes a lingering marker fail the suite. A red-then-fix chain
inside a single change stays bare-red and never commits red.

### Good Tests

- **Tests a real workflow:** constructs objects, exercises them, checks
  observable results
- **Survives refactors:** doesn't break when internals are renamed or
  restructured
- **Has a clear purpose:** the test name and body make it obvious what behavior
  is being verified
- **Uses parameterization:** variations are covered via data-driven patterns,
  not copy-pasted functions
- **Avoids mocking internals:** mock external boundaries (network, filesystem)
  but not internal classes

### Bad Tests

- Tests that check exact internal/private state rather than observable behavior
- Tests that duplicate another test with a trivially different input
- Tests that only verify string representation or debug output format
- Tests that test the testing infrastructure itself (helpers testing helpers)
- Tests where the assertion is essentially restating the implementation

## Code Style

No implementation-phase comments and no development-history references of any
kind, in any surface — code, comments, docstrings, test names, user-visible
strings, docs. That means no bug-ledger or review-item ids, no internal
run/phase/unit names, and no old-implementation narration ("the old default",
"previously", "no longer", "renamed from", "used to"). State every rationale in
present-tense design terms: the code should read as if it was always this way.

Comments are small until proven big. Lines are earned by non-obvious invariants,
cross-file contracts, ordering/safety requirements, or why-rationale that
prevents a plausible wrong "fix" — never by narrating what the code visibly
does, restating signatures, or baking in considered-and-rejected alternatives.
One load-bearing sentence beats four explanatory ones.

In the Python of `parity/`, step-by-step `# verb noun` comments come before
logical blocks — but aim for the middle ground: short methods need no comments;
longer methods label logical blocks, not every line, and never leave long
stretches of dense logic uncommented. Module-level public data (constants, type
aliases) carries `#:` doc-comments rather than plain `#` comments.

A module's private helpers sit last, under `# ------ helper classes` and then
`# ------ helper functions`. A module made almost wholly of private helpers in
distinct stages splits its helper functions under one `# ------ <stage>` header
per stage instead.

No absolute paths in persisted data — everything should be relative or derivable
from the git repo root.

See `Cargo.toml` for the lint table, `clippy.toml` for the linter config, and
the `cargo-fmt` hook in `.pre-commit-config.yaml` for the formatter config.
`pyproject.toml` holds the formatter and linter config of `parity/`.

### Rust Workspace

This section holds the rules of the Rust workspace that the sections above do
not state. Where a rule departs on purpose from the Rust tool template or from
the rest of the code, it says so and gives the reason.

The Rust tool template owns the tool configuration, the hooks, the four
workflows and the lint table and profiles of the root manifest. It renders
`pyproject.toml` and the rest of the root manifest, which are then the
repository's to change, and it seeds two crates, `wiki-core` and `wiki-cli`.
`.cruft.json` pins it and there is no skip list, so a template change to a line
this repository has changed comes back as a `.rej` to resolve by hand. Its own
additions therefore sit beside the rendered content: the integration branches in
the trigger lists of the workflows; `schedule` and `workflow_dispatch` under
`on:`, the `RUST_NIGHTLY` variable and the jobs `parity`, `parity-replay`,
`parity-fixtures`, `perturbation`, `syscalls`, `suite`, `miri`, `nightly`,
`replay`, `differential`, `fuzz` and `issue` in `tests.yaml`; `contracts` and
the build-id step of the `wheels` job in `build.yaml`; one block of entries
after the template's in `clippy.toml`; its hooks and the top-level `exclude` in
`.pre-commit-config.yaml`; and its entries in `pyproject.toml` and
`.gitattributes`. These changes replace a rendered line and do not sit beside
one: the `needs` line of the `publish` job in `build.yaml`, which names
`contracts`; the `mdformat-wiki` swap in `.pre-commit-config.yaml`; the
`unsafe_code` level of the lint table in the root manifest; the place of
`thiserror` in the `[dependencies]` table of `crates/wiki-cli/Cargo.toml`, which
the seed renders after the core crate's line, so a table of more crates is
sorted by name; and the stylesheet and icon-link settings of `docs/conf.py`. In
`tests.yaml` each of the added jobs that runs on a pull request carries a guard
that keeps it off the schedule and a dispatch, and the `nightly`, `replay`,
`differential` and `fuzz` jobs carry the opposite guard; no added job carries a
YAML comment. The three other crates are the repository's own files. A seed file
takes a change only where no file of the repository's own can hold it, such as a
`mod` line, an `#[expect]` or a field of the configuration. Each change wiki
makes to a seed file is listed here or in the bullet named beside it, so a
`.rej` on any other line of one is drift:

- `crates/wiki-cli/Cargo.toml`: `license.workspace = true` (The manifests carry
  the license, below); the `[dependencies]`, which take `libc`, `rayon`,
  `serde_json`, `signal-hook`, `wiki-format`, `wiki-pytext` and `wiki-yaml` and
  leave out `anstream`, `anstyle` and `clap_complete`, since only the seed files
  wiki's own command line leaves out use them, and in name order, so `thiserror`
  moves (above); and the `cargo-shear` table, which names those files.
- `crates/wiki-cli/src/lib.rs`, which runs wiki's own command line (below): its
  `use` lines and module list, `#![deny(unsafe_code)]` with its comment (One
  crate holds `unsafe`, below), the doc and the body of `main`, `interrupted` in
  the place of `print_version`, and the test of the panic hook.
- `crates/wiki-cli/src/config.rs`: the fields `user_home`, `config_dir`,
  `trace`, `tzpath`, `temp`, `cwd`, `freeze_time`, whose judge is
  `src/app/clock.rs`, `git`, `threads`, whose judge is `src/app/threads.rs`, and
  `timings`, with the imports they need; the doc of `home`; and the doc and the
  `#[expect]` reason of `from_env`, which also reads the working folder.
- `crates/wiki-cli/src/main.rs`: `#![forbid(unsafe_code)]` (One crate holds
  `unsafe`). `crates/wiki-cli/tests/it/main.rs`: that line and the module list.
- `crates/wiki-cli/tests/it/support.rs`: its `mod` lines, whose helpers of
  wiki's own are files of `tests/it/support/`, and the `#[expect]` of `new` and
  of `normalize`.
- `crates/wiki-core/Cargo.toml`: `license.workspace = true` (The manifests carry
  the license); the `[dependencies]`, which take `libc`, `rayon`, `rusqlite`
  with its `bundled` feature, `tempfile`, a dev-dependency in the seed,
  `wiki-format` and `wiki-pytext`; and the `[dev-dependencies]`, which take
  `proptest` and `test-case`.
- `crates/wiki-core/build.rs`: `#![forbid(unsafe_code)]` (One crate holds
  `unsafe`), and the `rerun-if-changed` line of `wiki/_assets`, the folders the
  `asset` module embeds.
- `crates/wiki-core/src/lib.rs`: `#![deny(unsafe_code)]` with its comment (One
  crate holds `unsafe`), and the `mod` lines and the re-exports of the engine's
  modules. `crates/wiki-core/tests/it/main.rs`: that line and the module list.
- `crates/wiki-core/src/skill.rs`: `install` and `link` hand each skill to a
  callback as soon as it is placed, one skill after another into each agent's
  directory in turn, where the seed returns them all once every agent's
  directory is made, so the command narrates each as v1 does (below); and the
  `#[expect]` of the three functions that make a disallowed call.
  `crates/wiki-core/tests/it/skill.rs` follows: its imports, the `#[expect]` of
  its tests and of `temp_root`, the helpers `install` and `link`, which collect
  what the callback is handed, a test of a callback that fails and one of a
  skills directory that cannot be written, and a check of the link in the test
  of linked agent directories.
- `crates/wiki-core/tests/it/support.rs`: `ran`, the helper of its property
  tests, and the `mod` lines and re-exports of the helpers of wiki's own, files
  of `tests/it/support/`: the context of a run no test stops, how a run finds
  git, and the maker of a FIFO.

The root manifest's `[workspace.dependencies]` leave out `anstream`, `anstyle`
and `clap_complete` for the same reason. `cruft update` and `cruft diff` render
the template, whose hooks call `cargo fmt`, so they need `cargo` on `PATH`;
`cruft check` does not.

`crates/wiki-cli/build.rs` records the commit of the checkout as the build id.
It reads git's files and never runs git, which refuses a checkout that another
user owns; a build outside a checkout, such as one from the sdist, has no id.
Under `WIKI_TRACE=<path>` the binary appends its identity record to the file,
one line that holds the engine's name, its version and its build id, which is
how the harness knows which binary it ran. The record is written before the
arguments are parsed, because clap ends a run itself on a usage error or a
request for help, and only once the bundled SQLite has matched a row of a
full-text table, so a binary whose C code does not work leaves none.

- **Look-alike calls are disallowed in every crate.** The block of entries in
  `clippy.toml` disallows the calls whose results differ from Python's:
  trimming, whitespace splitting and tests, `lines`, the Unicode property and
  case methods, `canonicalize`, a read of a file as text, which keeps a `\r`
  that Python's text mode writes as `\n` (`wiki_pytext::codec::read_text` is
  v1's `read_text(encoding='utf-8')`), and the constructors of `regex` and
  `fancy_regex`. An entry is in force before its helper is written, so that no
  look-alike call is written first, and until then its reason names the crate
  that holds Python's form, `wiki-pytext`. A change that writes a helper also
  changes the reason of each entry the helper replaces, so that the reason names
  the helper. The function of `wiki-pytext` that is the home of such a call
  carries `#[expect(clippy::disallowed_methods, reason = "...")]`, and so does a
  seed or test function that makes the call on text or a path no rule of a wiki
  covers. No entry catches a regex built through a trait (`str::parse`,
  `FromStr::from_str`, `TryFrom::try_from`): build every pattern through the
  regex gateway of `wiki-pytext`.
- **The character tables are written from the oracle's interpreter.**
  `crates/wiki-pytext/src/unicode/tables.rs` holds what Python's `str` and `re`
  make of every character. `python -m parity tables --write` writes it from the
  answers of the oracle side's interpreter, with the file the crate's tests read
  (`tests/fixtures/unicode.txt`), and neither file is edited by hand.
  `python -m parity tables` holds both to the interpreter at every code point,
  on every pull request, and the crate's tests hold every lookup to the tests'
  file, so a sync that moves the oracle to other Unicode tables writes them
  again. A new table is a row of `TABLES` in `parity/tables.py`, a static of
  `wiki_pytext::unicode` and a case of the crate's tests, in one commit. Code
  reads what Python makes of a character through those statics, and holds no
  table and no list of characters of its own.
- **Ported code takes Rust's shapes.** No integer sentinel, no kind carried as a
  string, no unnamed tuple of three or more fields and no collected `Vec<char>`.
  A function ported from v1 keeps the order of v1's steps, so the two read side
  by side; where it is long and does not split well, a short sentence labels
  each logical block, the one case in which a Rust comment labels a block.
  libyaml's problem and context are its own words, which a finding prints, so
  `wiki_yaml::ReadError` keeps them as text; `wiki-format` decides by them as v1
  does, by the words, through named constants of the one module that ports v1's
  reading of a parser error. A type that mirrors a Python class keeps the
  class's name (`re::Pattern`, `re::Match`), and a module that uses two such
  names of different crates names each by its module. A function that ports a
  method of Python's `str` keeps the method's name (`text::isalpha`,
  `text::splitlines`), as the gateway's operations keep `re`'s
  (`Pattern::findall`) and `difflib::SequenceMatcher` keeps `difflib`'s
  (`get_opcodes`, though `get_` otherwise names a keyed lookup), so a call reads
  as the call it ports. An error whose text v1 prints, or a Python exception the
  probe answers, keeps the words of v1 or of Python as its message, capital
  letter and all (`RegionError`, `UnicodeDecodeError`, `OSError`,
  `StrictLoadError`, the composer's errors), and says so in its doc comment; the
  engine's own refusals take the Rust form of a message.
- **The format map names every home.** `parity/format_map.toml` gives each
  function of v1's `wiki.core.format` and `wiki.util.markdown`, and of its
  helpers of text in `wiki.util` (`str`, `json`, `re` and `glob`), and each
  pattern text v1 hands to `re`, its Rust path and the name the probe answers
  under, or the reason the engine has no counterpart. A ported function and a
  pattern are written where their rows say. A function keeps v1's name, less the
  underscores it opens with. One that reads or edits one frontmatter block is a
  method of `Frontmatter`, named as a method is; one that takes two blocks, or
  builds a file from a block, stays a free function, and its row says so. A
  change that gives a home another name, splits it or merges two changes the row
  and states why in its note. A row for a crate whose modules are not laid out
  names the crate alone, and the change that lays them out completes the path.
- **`wiki-format` is laid out by what a function works on.** `frontmatter` holds
  the value of a block, and below it `block` (what a strict reader composes,
  with its findings), `compose` (the nodes it composes them from, which no other
  module reads), `grammar` (how a line reads by its shape alone), `read` and
  `write` (the readers and the writers of a block), `scalar` (how a value is
  quoted, and how a quoted one reads) and `resolve` (the tag a strict reader
  gives a scalar whose text states none, and whether its constructor builds a
  value of it). `index` holds the link rows and the parse and render of an
  index, `page` those of a page, `markdown` the masks and the first heading,
  `scan` the scans `lint` runs over lines, `patterns` every pattern, and `fuzz`
  the check the fuzz target and the property test run. A module is written with
  its first item, and the crate root names each public item once. `patterns` and
  `fuzz` are the two public modules, and the root names none of their items: the
  format map names each pattern at its path in `patterns`, which is where the
  probe reads it, and its fifty-odd statics, texts and functions would bury the
  crate's functions at the root; `fuzz` is public for the reason its bullet
  below gives.
- **A frontmatter block is one value.** `Frontmatter` holds the text of a block,
  and every reader and writer of a block is written to these rules. What a
  strict reader composes from the text belongs to the value: it is composed
  once, when it is first read, and every clone shares it. A writer leaves the
  value it reads and returns another, and an edit that changes no byte returns
  the value it was given, with what was composed from it. So nothing caches a
  parse under its text, and no function takes a block as a bare string to
  compose it again: a planner holds the block as it read it and each candidate
  as values of their own, which is how the check that a repair breaks a block
  reads both at once. No block is written out again from what was composed: a
  writer replaces spans of the text and moves whole lines. Every writer edits
  through `Frontmatter::splice`, which is where an edit of no byte keeps the
  value. `Block::compose_count` counts every compose of the process, and a count
  above the distinct texts of a run shows a text composed again where a value
  should have been passed on. The count is the process's, so a test that reads
  it is the one test of its binary that composes a block.
- **A block is composed as the oracle's loader composes it.**
  `frontmatter::compose` builds the nodes of a body from the reader's events in
  the order of PyYAML's C composer, so the first error of a text is the loader's
  first: an anchor names its node before the node's children are composed, an
  alias is the node its anchor names and no copy of it (two paths reach one node
  exactly when their ids are equal), and the tag a node states is decoded where
  the node is composed, a collection's before its children. The composer's own
  errors are typed, with the loader's words for each. A line is counted from a
  mark's offset, by the newlines before it, and never read from the mark's own
  line, since the parser also breaks a line at U+0085, U+2028 and U+2029.
  libyaml counts a mark from the end of a byte order mark that opens the text
  and v1 reads the count as a place in the whole body, so in a body such a mark
  opens, every mark is read one character early, as v1 reads it (`place` in
  `frontmatter/block.rs`). What only the pure Python loader reaches is not
  ported: the bare `ValueError` of an escape past U+10FFFF, a lone surrogate in
  a value, and its wording of a bad escape. The bound on nesting
  (`nested_too_deep`) counts the collections the reader's events open, the root
  at level 0, as v1 counts them from the events of the loader's parser, and it
  ends where that parser's events end: at a text the reader rejects, and at a
  tag that is no UTF-8, which the loader fails to decode as it makes the event.
  It goes on past a tag directive whose prefix is no UTF-8: the loader fails to
  make the event that opens the document, the parser already past it, and the
  composer never decodes a directive. So the line of a refusal is where the
  collection past the bound starts, at its anchor or its tag where it states
  one. libyaml 0.2.5, which the oracle's loader is built on and the reader
  reproduces, has no limit on nesting of its own, so v1's second count, under
  the pure parser where a later libyaml stops at 1,000 levels, has no
  counterpart. Nor is the recursion limit ported: the count meets every
  collection the composer would nest, so the bound refuses a block long before
  v1's composer could run out of the interpreter's stack. libyaml's memory
  error, which a text meets only past 2 GiB and which v1 does not catch, is a
  finding on the block.
- **A position is a byte offset, and a width is a count of code points.** A
  position that slices a text is a byte offset on a character boundary. A width
  that is compared or added, such as an indentation, a column or the length of a
  description, is a count of code points, as Python counts it. A file line
  counts from 1. A block line counts from 0 at the first fence of its block, and
  the doc comment of a field or a parameter that holds one calls it a block
  line. `wiki_pytext::text::len` counts the code points of a text, and
  `wiki_pytext::text::offset` gives the byte offset of a code point. Each is a
  bare `usize`, as in v1: v1 turns one into another by adding the line of the
  fence, and the differential compares every line and width a ported function
  returns with v1's, so a unit mixed up shows on the first case that reaches it.
- **A pattern of the page format is a static under v1's text.** Every pattern
  that v1 hands to `re` whole is a `LazyLock<Pattern>` of the `patterns` module
  of `wiki-format`, in the order of the format map, compiled through the regex
  gateway when it is first used from the text its row states, byte for byte,
  under the row's flags. A pattern built for a key is a function of that module
  that builds it from the pieces, or with the one piece its row's `rewrite`
  replaces, which its doc comment states with the reason, and keeps it in a
  store of its own: a map under a mutex, shared by every thread, that holds at
  most 64 patterns and is emptied when full (a wiki's blocks hold a few dozen
  keys, and a kept pattern holds 30 to 50 KB once it has run). A piece, which a
  row marks with `piece = true`, is a text v1 runs only inside other patterns:
  it is a `const` text of the module, or a function that builds one for a key,
  and it has no compiled static and no probe. A hand scanner that stands for a
  pattern carries the pattern's name, its doc comment states the text, and it
  offers the operations its row lists. Every row with a probe lists as
  `operations` the ones v1 calls on the pattern, `finditer` for `findall`,
  `split` and `sub`, and the probe asks both sides those alone;
  `python -m parity formatmap` holds them to the calls v1's sources make. A
  static that the gateway runs on the backtracking engine, or whose `$` is
  outside the multiline flag, says in its doc comment which text v1 runs it on.
  The patterns of the loader v1 reads a block with, which v1's sources never
  name, are statics of the module too, after v1's, under the texts the oracle's
  PyYAML holds: their rows of the format map name where the loader holds each
  (`library`) in place of sites, and every run of the probe holds those rows to
  the installed package.
- **A ported function lands with its probe entry and its cases.** `wiki _probe`
  is a hidden command that answers for one function of the engine at a time
  (`crates/wiki-cli/src/app/probe.rs`, and Function Differential in the spec): a
  line of stdin names a function and gives each parameter its argument, and a
  line of stdout holds what the function returned.
  `python -m parity probe --engine rust` puts every function the probe lists to
  the same cases as v1's and fails on a difference, in the `suite` job of every
  pull request. So the change that writes a function also writes, in order: its
  entry in a family module of `probe/format/` or `probe/pytext/`, or in
  `probe/yaml.rs` (`probe/format.rs` keeps `_key_pattern`), under the name its
  row of the format map states as `probe`, with `home` as
  `any::type_name_of_val` of the function, which is the path the harness holds
  to the row (a pattern's entry is in `probe/format/patterns.rs`, with its path
  as text and the operations of its row); an adapter that reads each parameter
  of v1's function under v1's name and returns the value as Python holds it, so
  a tuple, a set and a mapping take the marked forms of the spec, a position is
  a count of code points, a sentinel of v1's is that sentinel, and an exception
  v1 raises only on input that none of its callers gives, such as an index past
  the end of a text, is answered as v1 raises it without a call of the function,
  whose doc comment states the input it takes; where a caller of v1's does give
  the input, or v1 raises only after edits of its own, which no test of the
  input can foresee, the function errs at v1's step instead, and the adapter
  answers the error as v1's exception (the repair, the stamps and the check of a
  repair, with `RepairError`, and the readers of a field, with
  `ReadFieldError`); the function's line in the listing the CLI tests pin
  (`tests/it/probe.rs`); and its row in `PARAMETERS` of `parity/inputs.py`,
  which names a kind for each parameter, with a new kind where none draws what a
  parameter takes. A parameter of v1's that takes the loader a block is composed
  with has no JSON form: `LOADED` of `parity/plugins/parity_probe.py` names the
  function with that parameter, the reference side gives it the loader v1's
  reader chooses, and the adapter and the row state the other parameters alone.
  Where one argument is what v1 makes of another, such as the block a repair
  writes of the block it read, the row is a joint row (`inputs.Joint`), whose
  draw makes the whole case and asks the reference side for v1's part of it. A
  writer of a block also answers under its name with `_checked` after it, as a
  list of the block it writes and whether that breaks the block it was given, so
  a write that breaks a block shows in the verdict too: its entry sits beside
  the writer's, and `CHECKED` of `parity/plugins/parity_probe.py` puts v1's
  check to v1's writer under the same name. v1's repair also answers under
  `repaired`, as its planners check and write what it repairs, and the driver
  fails a case of a block a planner repairs whose answer on the reference side
  shows a block written that the strict reader rejects where it accepted the
  block given and the check held (`unloadable`). The probe driver holds an
  engine that answers for a writer to each name that checks it too
  (`unchecked`), and gives those names the writer's recorded calls. A method
  lists under the module that holds its `impl`
  (`wiki_format::frontmatter::read::<impl wiki_format::frontmatter::Frontmatter>::issues`),
  and the harness holds it to its row by its type and its name, so the row of a
  method names the type whichever module the layout puts the method in. A
  parameter that takes a frontmatter block or the text of an index gets a kind
  that names that pool, so the function is put to every one the corpora hold,
  and one that takes a part of a block, such as a line, a field or the lines
  below a key line, gets a kind that names the pool and cuts each block into
  those parts; a function that takes none of them is named in `UNPOOLED` beside
  the rows, and a run on corpora fails for a function that is neither. A
  function that walks a tree on disk takes a root of the pool `roots`, which
  every run that compares it fills with the fixture families and the corpora's
  snapshots, and is named in `UNDRAWN`: it takes no drawn case, since each would
  walk a tree and run git again. A function that resolves a name below such a
  root takes that root once and drawn cases besides, each a name drawn from the
  tree on disk, and `DRAWN_ON_DISK` caps how many, since each may walk a tree
  and run git too. The harness compares two answers by their JSON text, so an
  adapter writes a float with a float's spelling and an integer with an
  integer's. A function that ports Python's own behavior, with no function of v1
  behind it, also gets its function in `OWN` of
  `parity/plugins/parity_probe.py`. `ProbeOutcome` holds three of the spec's
  four answers: a value returned, as a JSON value or, as `Written`, as the
  engine's own JSON text where a JSON value does not hold it; an exception
  raised where Python raises, named by a variant of `PythonException` that the
  first function to raise it adds; and a refusal of input outside the supported
  set with the engine's message. The fourth, `invalid`, is the adapter's
  `InvalidRequestError` for a request it does not take. No code outside the
  probe keeps a Python shape for it.
- **The binary runs wiki's own command line, in v1's forms.** Until the binary
  takes the org's command-line behaviors, it prints what v1 prints, so every
  byte of a run can be compared with v1's. The seeded command line stays in the
  tree as the template renders it, byte for byte, so a template change still
  applies to it, and out of the module lists: `src/cli.rs`, `src/command.rs`
  with `src/command/`, and `src/output.rs`, and the tests `tests/it/help.rs`,
  `completion.rs` and `install.rs`. `cargo shear` is told they are left out.
  Wiki's own command line is `src/app.rs` and `src/app/`: `args.rs` holds the
  parser and the dispatch, `output.rs` the writer, `outcome.rs` `CommandOutcome`
  and `CommandError`, and each command a module of its own (`install.rs`,
  `lint.rs`, `map.rs`, `matching.rs`, `read.rs`, `update.rs`, `probe.rs`). The
  parser takes what v1's takes wherever a script could notice: each option
  overrides itself, `-h` and `--help` print one page, a run with no command
  prints it on stderr with exit 2, a short option's value given after an `=` in
  its own argument (`-l=1:2`) keeps the `=`, as click reads it, since the
  command line is split there before clap reads it, and `--version` prints the
  bare version; every help text is v1's, given as an attribute, since clap drops
  the period of a doc comment's summary, and an unknown argument gets clap's own
  message (D2). A valued option a command adds takes `allow_hyphen_values`, as
  click reads a value that opens with a dash, and an option whose empty value
  the command refuses in v1's words takes it as an `OsString` (`--path ""`). A
  parameter error that v1's command raises is a `CommandError` whose message
  opens with `Invalid value: `, printed with no usage lines (D2 excuses them).
  The writer has three paths: `data` (and `data_text`, which adds no newline)
  for a command's product and `status` for its narration, both on stdout, where
  v1 prints them, and `notice` for what v1 prints on stderr. stdout is written
  through a copy of its descriptor, since std's own handle reports a write to a
  descriptor opened for reading as done. It is buffered, and flushed after each
  line of narration, before each notice and once after the command: the streams
  keep v1's order, and a failing stdout stops a command before its next step, as
  v1 flushes each line. The line that reports how the run ended is written
  without a second flush, since a failed write keeps its bytes in the buffer. A
  line and its newline go in one write, as v1 writes them. Each stream is
  written by a thread of its own, one write at a time: a write to a full pipe
  restarts after a signal's handler, so the run waits for each write's outcome
  and checks the signal's flag as it waits, and once the flag is set it leaves a
  write that has not ended within a grace of 250 ms (`app/output.rs`). A signal
  thus ends a run whose reader has stalled, as it ends v1's, and the last flush
  after a signal still writes what a pipe with room takes. Each write returns
  the count of bytes the thread's writer took, so the buffer sends no byte
  twice, and a write the run has left refuses every later write to its stream,
  since how much of it went out is not known. A write that would block fails in
  the words of Python's buffered writer. Nothing is stripped from either stream:
  v1 writes with color on. Test data may hold raw escape bytes where the test is
  about them, as the stream tests' `SEQUENCES` and `wiki-format`'s fuzz alphabet
  do: the org's rule against escape sequences in source is about what the binary
  writes. A command that narrates each thing it does as it does it hands the
  engine a callback that writes the line (`skill::install`). A failure prints
  `Error: <message>`, with v1's message and the message of each cause after it,
  and exits 2; a closed stdout or stderr in a command ends the run with exit 0,
  and help, the version or the line of a failure that meets a failed write exits
  1, as in v1. A command watches for SIGINT and SIGTERM from its start
  (`src/interrupt.rs`), each but one the process inherited as ignored, which
  stays ignored as in v1: the first sets a flag that `wiki_core::Context`
  carries into the engine, which returns `Interrupted` at its next check, and a
  second ends the process at once. The error of an operation that checks the
  context has an `Interrupted(#[from] Interrupted)` variant of its own; where it
  wraps a lower error that has one, its conversion from that error is written by
  hand and lifts the interrupt to its own variant, and `CommandError`'s
  conversion from it, written by hand too, sends the variant to
  `CommandError::Interrupted` (`ResolveWikiError` is the first). `main` reads
  the flag before it maps any result: after SIGINT the run prints `Interrupted.`
  and exits 130, and after SIGTERM it ends by the signal. A public command then
  judges `WIKI_FREEZE_TIME` and opens stderr with v1's line while it is set;
  what the parser answers itself and the probe read no clock.
- **An operation returns a `Run`, and the command line renders it.** Every
  operation of `wiki-core` returns a `wiki_core::Run`: its result and the
  notices it emitted, in order, which a failure keeps, so the command line
  prints them ahead of the error, as v1 does. A notice is a variant of
  `wiki_core::notice::Notice`, which holds every kind of v1's, each with the
  fields of v1's event in v1's order, the line v1 prints for it (`description`),
  the note `lint --json` writes for it (`row`) and v1's level of it; code that
  emits a kind uses its variant, and the catalog grows only with a kind v1 adds.
  No code of the engine prints, and a worker of a parallel stage returns its
  notices with its value: the command line prints each, condenses them and
  routes them to a stream, in v1's order. The probe's `notice` holds every kind
  to v1's event on drawn fields.
- **A command finds its wiki in one step.** A command that runs on a wiki
  refuses an empty `--path` before anything else it checks
  (`app::root::refuse_empty_path`), and then calls `app::root::resolve`, which
  runs `wiki_core::root::resolve_wiki`, prints each notice of the resolution on
  stderr, and returns them with the root, for `lint --json` to report among its
  notes. The resolution ports v1's step for step, held by the Rust tests of
  `crates/wiki-core/tests/it/root.rs` with v1's answers, and refuses a wiki with
  a hook (`.wiki/wiki.py`, registry entry D6) once its notices are out; the
  merge driver never resolves a wiki, and a guest wiki is judged without it, so
  neither refuses a hook. The home directory and the parent of the config home
  (`WIKI_CONFIG_DIR`, or `.wiki` in the home directory) are never a root. The
  user's own home is read as Python reads it, `HOME` or, where it is not set,
  the user database through `std::env::home_dir`; no other user is looked up, so
  a path that opens with another user's `~name` fails with the words of
  `pathlib`'s own failure to find a home (registry entry D12). Each walk below a
  folder checks the run's `Context` before it lists a folder.
- **Every child process runs through `wiki_core::child`.** `child::run` is the
  one function that starts a process, and `clippy.toml` disallows
  `std::process::Command::new` everywhere else; a test helper that runs a
  program carries the `#[expect]`. It writes the child's stdin on a thread of
  its own and reads stdout and stderr on two more, so a child that fills one
  pipe never waits on the run. The run's thread does not block on the child: it
  checks the `Context` at least every 20 ms, and once the run is asked to stop
  it gives the child Python's 0.25 s to end by itself, kills it if it has not,
  reaps it and returns `RunChildError::Interrupted`. The run checks the
  `Context` again once the child has ended, so a child killed by the same Ctrl-C
  is the interrupt, whatever its status, and never an answer. The kill is
  SIGKILL: a child that outlives the 0.25 s has no chance to clean up and leaves
  its lock or half-written file behind, so the kill is safe only for a child
  that takes no lock and writes no file, and the first child that writes needs a
  stop that lets it clean up. A child that closes its stdin before it has read
  it all is no failure; its status says what it did. `RunChildError` keeps
  Python's `OSError` text as its whole message, with no `source`, where the
  subprocess convention keeps the `io::Error` as the source: a renderer that
  prints each cause would print the cause twice.
- **The merge driver runs v1's index merge script.** `wiki_core::merge` embeds
  `wiki/_assets/git/merge_index.sh` and runs it with `bash -c` and v1's fixed
  arguments, so the index merge is v1's by construction; the steps around it are
  ported, and a step that fails leaves the files as the merge left them. Its
  children write only the files git hands the driver and the script's own
  temporary folder, which an interrupted merge abandons, so the kill of a
  stopped run is safe there, as it is in v1.
- **Every git call goes through `wiki_core::git::Git`.** It keeps v1's argv and
  v1's scrub of the environment: every `GIT_*` variable is dropped but
  `GIT_CEILING_DIRECTORIES` and `GIT_OPTIONAL_LOCKS`, which only restrict git,
  and a name the environment holds twice keeps its first value, as Python's
  `os.environ` does. A missing git is no error: `Git::run` and `Git::read`
  answer `None`, as v1's `_git` does. Where the subprocess convention has a
  helper set the child's working folder and judge its status, `Git::run` hands
  the folder to git as `-C` and leaves the status to its caller, as v1 does: a
  folder that is gone is then git's own failure and not a failed start, which
  would read as a missing git, and the fence reads exit 1 as an answer. The
  fence is one `git check-ignore` over the walk's whole listing, as raw bytes
  (`git::gitignore_matches`); its answer is data, and the caller reports
  `IgnoreProbe::Unavailable` as `git_fence_unavailable`. Whether a repository
  encloses the root is read from the file system alone (`git::in_repository`),
  up to the ceiling git honors.
- **A build script is tested as a program.** Cargo runs no test inside a build
  script, and a test target on `build.rs` would put one file into two targets.
  The tests of the build script (`crates/wiki-cli/tests/it/build_script.rs`)
  compile it with the `rustc` beside the cargo that built them, once per content
  of the script, run it as cargo does on repositories that git makes in the
  test's own root, and read the `cargo::` lines it prints. Their helpers are
  child modules of the CLI test harness (`tests/it/support/build_script.rs` and
  `tests/it/support/git.rs`), so those two build a `Command` beside the helper
  that runs the binary.
- **A build script reads the variables cargo sets.** The binary reads its
  environment in the configuration module alone. The build script reads
  `CARGO_MANIFEST_DIR` when it runs, under an `#[expect]`, because its tests
  point it at other roots through that variable.
- **The manifests carry the license.** The template renders no license key.
  `pyproject.toml` holds `license` and `license-files`, `[workspace.package]`
  holds `license`, and every member inherits it with `license.workspace = true`,
  the two seed crates included, so a new crate's manifest carries the line.
- **v1's CLI suite is the conformance check.**
  `python -m parity suite --engine rust` runs v1's CLI tests, unedited, from the
  oracle checkout, with every call of a command that `parity/ported.toml` lists
  sent to the binary, in the `suite` job of every pull request. It stays until
  the Rust CLI tests hold the same contract. The same job, on Ubuntu and macOS,
  runs the replay and the fixture families with `--engine rust` (every family on
  Linux alone, since macOS cannot hold names that are not UTF-8), and the
  `replay` job builds the binary and replays every mode with it. The
  `perturbation` job and the `nightly` job run the perturbation loop with
  `--engine rust`: the binary holds `lint`, whose cases show every kind the loop
  perturbs a tree to make.
- **The Miri job names the components of its toolchain.** Every other
  `rustup toolchain install` step takes no argument and reads
  `rust-toolchain.toml`. The `miri` job installs the dated nightly that
  `RUST_NIGHTLY` names in `tests.yaml` with `miri` and `rust-src`, which the
  minimal profile lacks. It also builds both fuzz targets on that nightly, so a
  change that breaks a target fails its pull request, and the `fuzz` job runs
  each target for an hour on the schedule and on a dispatch, one leg of its
  matrix for each.
- **One crate holds `unsafe`, and five functions besides.** The template's lint
  table forbids `unsafe_code`, and a crate cannot relax `forbid`, so the root
  manifest lowers it to `deny`: `wiki-yaml` wraps libyaml's translation, whose
  interface is C's. The library of `wiki-core` declares `#![deny(unsafe_code)]`
  for three functions and that of `wiki-cli` for two, and every other crate root
  declares `#![forbid(unsafe_code)]` (the library and test binary of
  `wiki-format` and `wiki-pytext`, the test binaries and build script of
  `wiki-core`, the binary, the test binary and the build script of `wiki-cli`,
  the test binary of `wiki-yaml` and both fuzz targets), so none of them can
  take an exception. In `wiki-yaml`, `src/reader.rs` holds every unsafe item,
  each under `#[expect(unsafe_code, reason = "...")]`, and each `unsafe` block
  holds one operation under a `// SAFETY:` comment; the four functions take the
  same form. `wiki-cli`'s `interrupt::ignored` reads the action a signal holds
  through `libc`'s `sigaction`, since no crate of the lock file reads it safely,
  so a signal the process inherited as ignored stays ignored, as v1 leaves it.
  Its `interrupt::kill_children_again` registers, through `signal-hook`'s
  `low_level::register`, an action that kills each child `wiki_core::child::run`
  has started and not reaped (`child::live`, a fixed array of atomic pids) once
  a signal has arrived before: the second signal ends the process at once,
  before the run stops its children, and v1 kills its child on the way out. The
  action loads atomics and calls `kill`, and allocates nothing. `wiki-core`'s
  `child::search_in_child` searches the `PATH` as Python's `subprocess` does, in
  the forked child, by a `pre_exec` closure that runs `child::Exec::search`,
  which calls `libc`'s `execve` on each candidate. libc's own search, which
  std's spawn uses, runs a file with no `#!` line through `sh` and reports
  another entry's error than Python's, and on macOS a spawn of each candidate's
  path in turn still runs such a file through `sh`. The closure allocates
  nothing and passes its own environment, and `pre_exec` makes std fork where it
  would otherwise call `posix_spawn`. The search returns its failure with the
  number negated, so `run` tells it from std's own failures to start the child,
  which name no program, as Python's fork and pipe failures name no file. Miri
  runs no child process, so the `miri` job leaves `wiki-core` out; the git tests
  run the search over each kind of entry, and a unit test runs `Exec::search` in
  the test's own process over candidates none of which starts, so coverage sees
  its lines. `wiki-core`'s `filesystem::close` closes the temporary file of a
  write through `libc`'s `close`, since std's drop of a file passes over the
  failure a close reports, which a network file system may report in place of a
  failed write, and v1 fails such a write before its rename.
- **libyaml's translation is kept in the repository, with one line changed.**
  `crates/wiki-yaml/unsafe-libyaml-norway/` is the library source of that
  crate's 0.2.15 release, under its MIT license. It reads as libyaml 0.2.5 does
  in all but one rule: it counts the index of a mark in bytes, where libyaml
  counts code points, and it limits a simple key by that index, so it refuses a
  key of more than 1,024 bytes that libyaml reads. The one changed line, under a
  `NOTE` in `src/scanner.rs`, measures the limit by the column instead. The
  crate is excluded from the workspace, so no lint or test of the workspace
  reads it; its manifest allows `unused_assignments`, the one warning the
  compiler gives on it; its `rustfmt.toml` turns formatting off, since
  `cargo fmt --all` formats a path dependency too; and the top-level `exclude`
  of `.pre-commit-config.yaml` keeps the other hooks off it and off the fuzz
  seeds. A change to the copy changes only the lines it must, each under a
  `NOTE` that gives its reason. The reader's own corrections stay in the reader:
  `src/reader.rs` gives the problem of a bad hex escape in libyaml's spelling.
  No advisory check reads a path crate, so whoever runs
  `cargo deny --locked check advisories` (at a lock refresh and before a
  release) also reads the RustSec entries for `unsafe-libyaml` and
  `unsafe-libyaml-norway` and upstream libyaml's security fixes, and carries a
  fix that applies into the copy. The copy's MIT license is in `license-files`
  of `pyproject.toml`, so every wheel and the sdist carry it, and the README
  names the copy. The notices of the other crates the binary links are owed
  before the first 2.0 wheel is published: one generated notices file, added to
  `license-files`, with the `license` expression left at `Apache-2.0` until
  then.
- **Each fuzz crate is a workspace of its own.** `crates/wiki-yaml/fuzz/` and
  `crates/wiki-format/fuzz/` are `cargo fuzz` crates, each with its own
  `[workspace]` table and `Cargo.lock`, built on the nightly `RUST_NIGHTLY`
  names; the sdist ships neither. Each has one target. `reader` reads a text of
  at most 64 KiB with `Reader::new` and nothing more: libyaml reads its input
  through a raw buffer of 16 KiB, and a longer text fills it again, where a
  character the buffer's end cuts is carried into the next fill. The megabyte
  tests of `wiki-format` refill on ASCII text; a test of the reader's own and
  four long seeds cover a character cut by the buffer's end. `entry_points`
  reads a text of at most 16 KiB, the bound `wiki_format::fuzz::LONGEST` sets
  and two rows of its test pin, since the refill is the reader's own path and
  `reader` reaches it. `entry_points` is one call to `wiki_format::fuzz::check`,
  which runs every public entry point of `wiki-format` on the text as a page, as
  its block, as an index and line by line, and which the crate's property test
  drives on the stable toolchain. The check is public in `wiki-format`, where a
  crate of test helpers would otherwise hold it, because one of its two callers
  is the fuzz crate outside the workspace, and a crate of test helpers would
  have to ship in the sdist; no code of the binary calls it, so the linker drops
  it. The seeds in `seeds/<target>/` are drawn from the grammars of
  `parity/inputs.py` (the `YAML` kind for `reader`; pages, indexes, Markdown and
  the blocks a repair meets for `entry_points`) and never hold text of a wiki;
  libFuzzer writes what it finds into `corpus/`, which git ignores. libFuzzer
  starts its length limit at the longest input it is given and raises it slowly,
  so four seeds of `reader` run to between 17 and 50 KiB, each with a character
  of two to four bytes across byte 16,384 after a stream the reader reads
  without an error, and four seeds of `entry_points` run to between 8 and 16 KiB
  (a long page, a long index, a key past libyaml's 1,024 characters and a long
  folded value beside a deep flow value): each run then mutates texts near the
  bound from its start, and the length control stays on, where `-len_control=0`
  would drop it. The jobs name the target, `--target x86_64-unknown-linux-gnu`:
  the cargo-fuzz that installs in CI is a musl build, whose own target links
  libc statically, which AddressSanitizer refuses.
- **`wiki-pytext` has no fuzz crate.** It reads bytes from outside the
  repository by hand: its JSON scanner reads a settings file, `time::tzif` reads
  a zone file, and the regex gateway parses a user's pattern. Each is held to
  CPython by the differential on every case it draws, and a property test of the
  crate's own drives each with drawn and changed inputs and holds that none
  panics (`tests/it/json.rs`, `tests/it/time.rs` and `tests/it/re.rs`), which is
  the fuzz crate's one assertion. A fuzz crate would add a third nightly
  campaign for the same check.
- **`wiki-core`'s glob reader has no fuzz crate, for the same reason.**
  `wiki_core::glob::translate` reads a user's exclude pattern by hand. The
  differential holds its verdict on a path to v1's on every case it draws, and
  `Exclusions::excluded_by` to v1's on every path of the corpora, and
  `tests/it/glob.rs::any_text_is_a_glob` holds that no text panics as a glob or
  a path, which is a fuzz target's one assertion.
- **A fuzz target asserts no property v1 breaks.** The one assertion of a target
  is that nothing panics. The engine answers as v1 does, so a property of its
  answers joins a target's check only once v1's own functions are shown to hold
  it, on the harness's draws and on every corpus block. "A repair that does not
  break a block is idempotent" stays out: v1 breaks it on blocks a planner
  repairs, where a line that two byte order marks open loses one mark each run,
  and where the second run drops a comment that holds a quote after a name the
  first run wrote quoted.
- **The differential is the proof of a ported crate, and its tests pin the
  rest.** `python -m parity probe` holds a function of `wiki-yaml`,
  `wiki-pytext` or `wiki-format`, or a glob function of `wiki-core`
  (`glob::translate`, `glob::literal` and `Exclusions::excluded_by`), to v1 on
  every case it draws, so the crate's own tests pin only what the oracle cannot
  show: that no text panics, that a value frees what it holds wherever it is
  dropped, the boundaries of a limit, the units of a position, and an invariant
  the Rust shape adds. A case the differential already compares is not repeated
  as a Rust test. There are three exceptions. Coverage is measured on these
  tests alone, so a module may hold one table that reaches each path of its
  functions once, with v1's answers. Where a test of v1's is routed to the
  crate, its cases are a table here. And a find of a long run of the
  differential that the pull request's run does not draw at its count is a row
  of a table, with the oracle's answer. A property test drives the entry point a
  fuzz target calls, and a fuzz find becomes a fixture under
  `tests/fixtures/fuzzed/`, with a test that replays every fixture there. A test
  that calls fallible code returns the `TestResult` of its binary's
  `tests/it/support.rs` and uses `?`; a property test that asks only that a call
  returns hands the answer to `ran` of that module, which says why it is
  dropped, as `wiki_format::fuzz` does, so every bare `let _` of the code sits
  under its own reason; a table of cases is `#[test_case]` attributes, or a
  slice of a named struct whose test collects every wrong row before it asserts.
  `crates/wiki-pytext/tests/it/re.rs` is the file to copy. A helper shared by
  the test binaries of two crates is written in each of them, such as
  `oracle_side`, which reads `parity/oracle.toml`; a third user moves it into a
  crate of test helpers, which the sdist must then ship as the path dependency
  of a crate it holds.
- **Every pattern runs through the regex gateway.** `wiki_pytext::re::Pattern`
  reads a pattern as Python's parser of the oracle's interpreter reads it, all
  of Python's syntax with its errors and its two warnings, and writes it out as
  a native pattern with nothing passed through: every class, `\b`, `$` and case
  fold is spelled from the character tables. A pattern Python rejects with an
  error of `re`'s own is `CompileError::Invalid`, and one with a number longer
  than Python's `int` reads is `CompileError::Digits`, the `ValueError` that
  v1's callers do not catch; either holds whatever else the pattern holds, and
  the probe answers it as Python's error, with one exception: the gateway holds
  no table of names, so it cannot tell which error Python gives once its parser
  has read a named character `\N{...}`, and it refuses every pattern that names
  one, whatever else it holds. A construct outside the supported set is
  `CompileError::Unsupported` and names its `Construct`, and a pattern the
  native engine does not compile is `CompileError::Native`: both are refusals
  under registry entry D3, never a pattern run by rules that are not Python's.
  So the backtracking engine runs a pattern as it is written, without the
  rewrites it makes first by default, two of which read a pattern by rules that
  are not Python's. The differential excuses a refusal only where the judge
  (`parity/judge.py`) calls the pattern outside the set, so a construct the
  gateway comes to refuse goes into the judge's walk and the spec's table, under
  the Decision that puts it outside, in the same change.
- **A search on the backtracking engine can run out of its stack.** The
  backtracking engine keeps at most 1,000,000 places to go back to, and Python's
  has no such limit: a greedy repeat it runs keeps one for each round and one
  for each choice a round leaves untried, so `(?:(?=a)a)*` runs out at 1,000,000
  rounds and `(?:(?=a)a|b)*` at 500,000. The operations that return no error
  panic there, so they are for a pattern and a text that bound the rounds; each
  has a `try_` form that returns `SearchError` (`try_finditer` yields it and
  ends), and a user's pattern, or a pattern run over a whole page or block,
  takes them. The proof is by call site, not by pattern: a static that holds a
  lookaround, a backreference, `\b` or a `$` outside the multiline flag states
  at its site what text it is given (one line, or a whole block or page), and a
  site that gives unbounded text of several lines takes the fallible form, a
  hand scanner, or a text with no lookaround that matches what v1's matches (a
  row's `rewrite`). Each pattern built for a key that the readers of a field run
  over a whole block (`field_extent`, `valued_extent`, `key_value`, `plain_body`
  and `block_body`) is such a text, so the readers and the check of a repair run
  on the automaton and return no error.
- **A pattern a user wrote enters at three places, through one gateway.**
  `wiki match` compiles its pattern with `Pattern::new`, under `i` where
  `--ignore-case` asks, and asks `LineSearch::try_is_match` of each line;
  `naming.pattern` of the settings is compiled under no flag and asks
  `try_fullmatch` of each page name; and the hint lines `match` prints come from
  `re::hints`, which reads the warnings of the same parse under no flag and
  returns the `ValueError` of a number longer than `int` reads
  (`CompileError::Digits`) in place of any hint, so `match` prints that error
  before any hint line, as v1 does. Both searches are the fallible ones, since
  the pattern and the text are the user's. A `LineSearch` first asks its line
  filter, the pattern with `\b`, `\B` and each lookaround, with what it holds,
  left out, which the automaton runs on any text and which matches every line
  the pattern matches; only a line the filter hits is searched with the pattern,
  so a lookaround or a spelled `\b` costs only the lines that hold what the
  pattern looks for. The filter keeps the anchors, so it refuses a line where
  the pattern's anchor does, and reads a `$` outside the multiline flag as the
  end of the text, so a line that ends in a newline is searched without it. A
  pattern with a backreference, or with none of `\b`, `\B` and the lookarounds,
  whose filter would be itself, or whose filter the automaton does not compile,
  is searched without one. The probe answers for the three under one name,
  `regex_verdict`, which the three rows of the format map share, and answers
  each line's find with and without the filter, so a filter that changes a
  verdict shows. A pattern nested deeper than `NESTING_LIMIT` (20 levels) is
  refused, since one level more would not compile in every form on the
  backtracking engine, and the parser reads no deeper than `PARSE_LIMIT` (100
  levels), its stack bound; a change to either moves the judge's constants and
  the tests that pin both sides of each in the same commit.
- **An exclude pattern is a tree, not a regex.** A wiki's `exclude.patterns`
  enter the engine at one place: `wiki_core::exclusion::Exclusions::new` takes
  the list the settings check has passed, in its order, and the walk asks
  `Exclusions::excluded_by` of each path, by its text relative to the root.
  `wiki_core::glob::translate` takes v1's steps in v1's order and builds a
  `Glob`, the parts of the regex v1 writes, in place of that regex's text, and
  reads each class as `re`'s parser reads the class v1 writes. For each pattern
  that holds a wildcard, v1 runs a regex on a path and on each of its ancestors:
  a glob is read once, and matching a path compiles and runs no regex. The
  lookups v1 builds name the first pattern that holds no wildcard by text, and
  each glob listed before it is put to the path and its ancestors in one pass
  over the path's segments. A tree has no text to compare with v1's, so the
  differential holds `translate` by its verdict on a path, and
  `exclusion_verdict` by the pattern named for every path of the corpora.
  `STAR_RUN` and `SET_OPERATOR`, which v1's translation runs on a segment and on
  a class, are statics of the regex gateway, run once for each pattern.
- **Settings are read one block at a time.** `wiki_core::settings::Settings`
  reads `.wiki/settings.json` once and checks each block in a cell of its own
  the first time it is read, as v1's cached policies do: which of two broken
  blocks a command names turns on which it reads first, so a command reads a
  cell at the point v1 reads the policy. `update`, `new`, `lint`, `map`,
  `search` and `match` call `Settings::validate` before they resolve a scope,
  walk, emit a notice or write, which reads every cell in the order
  `docs/configuration.rst` lists them (naming, timestamp, map, titles, lint,
  exclude, links); `init` runs it on its seed before its first write. `read`,
  `config` and the merge driver never run it: each reads only the cells it uses,
  so a page stays readable, the repair runnable and a merge settled under a
  broken block elsewhere. `init`, `update`, `new` and `lint` say
  `Settings::warnings` once a run, ahead of every other notice: `update`, `new`
  and `lint` straight after the check, `init` once its file stands, and `new`
  not again in the `update` it runs. The refusal of a link folder an alias leads
  back into the wiki follows a path in the checkout, so it is `lint`'s and
  `init`'s, not the check's. Every message is v1's but three refusals of input
  v1 runs, each naming its key: a naming pattern outside the regex gateway's set
  and a zone no folder of the search path holds a file of, which registry entry
  D3 covers, and a format whose stamps the gateway cannot read back, which no
  entry covers, since no drawn format and no corpus reaches it. The probe's
  `settings` and `name_violation` hold the check, its warnings, each policy and
  the naming rules to v1's on drawn settings files.
- **The tree is listed once.** `wiki_core::walk::Listing` lists each folder the
  first time anything asks about it and keeps the listing, raw names and all,
  for the walk, the fence's candidates and a planner's view of a folder, where
  v1 lists a folder each time it asks and the whole tree again for the fence. A
  folder another process changes during a run is therefore seen as first listed
  (registry entry D8). `Listing::walk` classifies each entry in v1's order (an
  index, a dot, a link, a pattern, the fence) and sorts siblings by the code
  points of their names, a byte that is no UTF-8 read as its surrogate, as
  Python sorts a folder's paths. It asks git for the fence the first time an
  entry needs it, as v1 does, so a walk that needs none runs no git and emits no
  `git_fence_unavailable`. A name the walk would keep that is no UTF-8 is
  refused (D4), one only a pattern for the name itself would take out among
  them: the patterns are matched against such a name's folder alone, which is
  text, so a name below a folder a pattern takes out goes with the folder, and
  the fence reads a name's bytes; neither is decoded. A folder's index is the
  listing's `_index.md`, or else what the file system finds under that name, as
  v1's `is_file` asks it, and a folder that can be read but not searched walks
  as empty, as v1 walks it. The reads of a file (`wiki_core::read`) give v1's
  text, v1's line for bytes that are no UTF-8, and a file that is gone as gone
  where v1 tolerates it. The probe's `walk` and `page_text` hold both to v1's.
  The listing takes the settings (`PatternSource::Settings`) and reads the
  exclude block the first time it tests an entry against a pattern, which is
  where v1 first reads it, so a command that runs no settings check, such as
  `read`, reads the block and fails on a broken one only where v1 does.
  `Listing::find_entries` is one folder of the walk, v1's `_find_entries`, for a
  command that lists only the folders its rows reach.
- **`match` searches each file of the walk in parallel.**
  `wiki_core::matching::compile` is the start of v1's `match`, the settings
  check and then the pattern, and `match_lines` resolves the scope, walks it and
  hands the files a search reads (`Tree::search_files`) to `find_lines`, which
  reads and searches them through `parallel::map` and returns the lines in the
  walk's order, each file's notice and failure kept until the files before it
  are taken. `find_lines` is the seam the race test changes the tree at. A line
  ends at `\n` alone, a final one opening none, and the run's interrupt is
  checked before each line and between the rounds of a line's search on the
  backtracking engine: `LineSearch::try_is_match_checking` runs that search with
  a count of backtracks it gives up past, doubled each round, since one call of
  the engine cannot be stopped and Python's stops at a signal. The command
  learns from `compile` whether the engine runs the pattern before it prints a
  hint line: a refusal (D3) prints none, since the one line that refuses the
  pattern stands for v1's hint lines and its error.
- **`update` runs v1's steps in v1's order, with `git status` beside the walk.**
  `wiki_core::update::write` and `update::check` share one body up to the plan's
  changes: check the settings and say their warnings, resolve the scope, make
  the refusals of `wiki_core::sweep` (the legacy layout, a settings file git
  still holds) after the refusal of a scope inside a wiki of its own, walk, note
  inside a repository each path the user's own excludes file ignores
  (`sweep::untrackable_rows`, the two probes of 1.10.0), refuse a walk that
  reaches a wiki of its own; a write then restores a missing settings file
  (`sweep::ensure_settings`, which makes the two refusals again, while git is
  asked once per run whether it holds the file, `sweep::Asked`) and walks again
  where the first walk found no folder; then plan, refuse conflict markers
  (`conflict::refuse_conflicted`) and restamp each file edited since its stamp
  (`wiki_core::edited`). A check lists the plan's changes, and nothing is read
  again after the plan. A write writes them (`wiki_core::apply`) and refreshes
  the counts cache (`counts::load_counts`): from the run's own walk, cloned
  before the plan judges it, when the scope is the whole wiki, and from a fresh
  listing that keeps the fence (`Listing::relisted`) for a scoped run; every
  file is asked for its stat before any is read, and `cache_restore` follows
  where `.wiki/cache` was missing and the root is still a plain folder.
  `edited::status` runs on a scoped thread beside the walk; its answer and its
  failure are judged after the conflict refusal, and `git cat-file` reads HEAD's
  texts there. The command condenses the notices as v1's `_condense` does
  (`app::condense`), worded for a write or for a check; `--full` prints each
  notice's description, or words each change as pending in a check
  (`condense::check_line`); and the notices print before the count or the files
  and before an error, so a run that fails after a write still says what it
  wrote. After SIGTERM the condensed notices do not print: v1 holds them until
  the command ends, and SIGTERM, which v1 does not handle, ends it first. Once
  any signal has arrived, a command whose run returned ends after its notices
  with no answer on stdout (`Interrupt::ends`), since v1 meets a signal between
  any two steps; each command's choice of lines and that end are one function,
  `said`, which its unit tests hold. `lint` makes the same checks of a sweep, so
  `wiki_core::sweep` is shared.
- **`new` makes v1's refusals in v1's order, then writes and sweeps.**
  `wiki_core::new::new` runs three steps a test may run apart. `new::prepare`
  checks the settings and says their warnings, refuses a blank or placeholder
  input, reads the target from the name as text alone (`link::joined`, which is
  `os.path.normpath` of `pathlib`'s join), makes the target's refusals, renders
  the index under the clock's first read, and makes the sweep's refusals against
  the parent's scope with a plan it throws away, the plan's notices with it and
  the walk's and the fence's kept. For a parent below the root it also draws the
  fence, where the walk did not, and walks the whole wiki on its listing for a
  name that is not UTF-8 (`Listing::refuse_not_utf8`, D4), as `update` does
  before a write of one folder, since the counts refresh walks the whole wiki
  only after the writes. The `Draft` it returns has private fields and carries
  the root it was cleared against, so `new::write_index` writes only a draft
  `prepare` made: it makes the folder without its parents
  (`filesystem::make_folder`) and writes the index. `update::write_warned` then
  sweeps the scope on the caller's listing, relisted, which keeps the fence: it
  reads the clock again, says no settings warning, makes no second walk for D4,
  and asks git nothing about the settings file that the pre-flight asked. A
  cause that lands after the pre-flight fails the sweep with the index written,
  as in v1. The command refuses an argument that is not UTF-8 in v1's words
  after the empty `--path`, so `NAME`, `--desc` and `--content` are taken as
  bytes; refuses a `--path` inside a wiki (`Inside::Refuse`); and condenses the
  sweep's notices as a write's, closed by the line that names
  `wiki update --check --full`, which a count of `write_skip` alone does not
  draw.
- **A wiki's file is written whole or not at all.**
  `wiki_core::filesystem::write_atomic` is v1's `write_atomic`: a temporary file
  in the target's folder, named after it with a dot first so a walk passes it
  by, the target's mode kept or a new file's taken, then a rename. The temporary
  file of a target that is there is made under mode 0600, less the umask, as
  Python's `mkstemp` makes it, and takes its last mode once it holds the bytes
  and is closed, so no other user reads a file's new text before the file has
  the mode it keeps; that of a new file is made under a new file's mode, the
  mode it keeps. A target that goes between the look that chose the mode and the
  write takes a new file's mode, read from a file made to be asked and then
  removed. The close is checked before the rename, as v1 closes the file before
  it, so a failure reported only at the close leaves the target as it was. It is
  a guard that removes itself on every path that leaves before the rename, an
  interrupt among them. Nothing is synced, as v1 syncs nothing, and a target
  that is a link becomes a plain file with the mode of the file the link led to,
  as v1's `os.replace` leaves it. A failure reads as Python's `OSError` of the
  step that failed (`WriteAtomicError`): with the temporary file where it cannot
  be made or given its mode, with the target where that cannot be asked for its
  mode, with no file where the bytes cannot be written or the file closed, and
  with both where the rename fails. The function opens the temporary file itself
  (`Builder::make_in`), since `tempfile`'s own open wraps the error and loses
  its number. The random part of the name is `tempfile`'s, of Python's length
  and not its alphabet. `clippy.toml` disallows `std::fs::write`; a seed or test
  function that writes a file of its own tree carries an `#[expect]`.
  `test_case` keeps no attribute but `allow` on the body of the function it
  expands, so there each write carries the `#[expect]`.
- **The writer reads again only the files it writes, and writes them one at a
  time.** `wiki_core::apply::apply` is v1's `_apply_plan` over
  `Plan::changes()`, in v1's order, and `apply::write_file` is one turn of it. A
  file is read again once, its text and its bytes together
  (`read::read_source`). The checks keep v1's order: a file that holds the
  planned text, with no carriage return, is left silently; then a file whose
  text is not the text the plan read is left with `Notice::WriteSkip`; so an
  edit that lands on the planned text draws no notice. A write is stamped only
  where it changes the file's text, and the block is put in order and stripped
  of stray blank lines after the stamp, never before: the stamp can drop the
  alias that kept the order or close the quote that kept a blank line. A write
  of line ends alone and a text with no closed block are not stamped. A write
  that finds its folder gone is dropped, and so is any other failed write once
  the folder is no folder; a failure while the folder is there ends the run. The
  writes are serial on purpose: a failure leaves every file before it written
  and none after it touched, which a parallel write could not promise. A file
  the plan changes nothing of is not read again, where v1 reads every planned
  file, so an edit to one during the run draws no notice and is kept (registry
  entry D8). The run is asked whether to stop before each file, and
  `write_atomic` asks again before its rename, so after an interrupt every file
  is the old one or the new one.
- **The counts cache is 2.0's own file.** `wiki_core::counts` keeps the word
  counts in `.wiki/cache/word_counts.v2.json`, which holds what v1's
  `word_counts.json` holds, each mtime as Python's `st_mtime` and the file as
  `json.dumps(..., indent=2, sort_keys=True)` writes it, and never opens v1's
  file. A refresh is three stages a test runs apart: `survey` (the walk and a
  stat of each Markdown file), `count` (a read of each stale file, in parallel)
  and `store` (a write where an entry changed, a failure passed over). A cached
  count below 0 or past its file's size is stale (D15), which keeps the sums of
  the counts within 64 bits.
- **`map` reads each folder its rows reach once.** `wiki_core::map::Indexes`
  gathers the folders a level of the tree at a time, each level's indexes read
  in parallel, and keeps a folder's failure with it; the category pass and
  `render` read what it holds and meet each failure at v1's step, so a run
  reports v1's failure. A folder no gather reached is read when a pass reaches
  it, which is a seam the race tests change the tree at; `Indexes::probe` and
  `Indexes::read_probed`, the two steps of a folder's read, are the other.
  `wiki_core::marker::index_missing_marker` is the one judge of a missing
  delimiter, applied to each index as it is read.
- **A path below a root is a `RelativePath`.** `wiki_core::RelativePath` is a
  path as the walk spells it: names joined with `/`, none empty, `.` or `..`,
  empty for the root. The walk takes its scope as one and gives its folders and
  files as ones, a read takes its file as one, and a typed scope becomes one
  where it is resolved, so every join onto a root joins a checked path.
- **A typed name resolves through `wiki_core::name`.** `resolve_path` (what
  `read` is given) and `resolve_folder` (a scope) port v1's resolution step for
  step: the name is joined onto the root as `pathlib` joins it and resolved by
  `realpath`, never `canonicalize`, and the file system is asked v1's `is_dir`,
  `is_file`, `exists` and link questions in v1's order, since the answers follow
  the volume's rules of case and normal form. A scope's names take the disk's
  spelling where only the case differs, from the listing, and each folder on its
  way down is tested as the walk tests one, by the same listing and fence. The
  `.md` that `read` adds is added to the name as typed, never to the resolved
  path, which may lead through a link of the same stem elsewhere. A scope whose
  folder is not UTF-8, which only a link leads to, is refused as the walk
  refuses such a name (D4). Where v1 catches a `ValueError` (`_is_scope`), the
  engine treats each of its errors v1 raises as one alike, a broken exclude
  block among them. `refuse_enclosing_wiki` and `refuse_enclosed_wiki` are v1's
  two refusals of a scope inside or around another declared wiki, and
  `path_to_name`, `link_target`, `target_page`, `links_by_stem`, `inside_root`
  and `relpath` the names and links of a path. The probe's `resolve_path`,
  `resolve_folder`, `path_to_name` and `target_page` hold them to v1's on every
  root of the pool and on names drawn from each tree, on each host's own file
  system; the Rust tests of `tests/it/name.rs` hold what those trees do not
  show.
- **A link means what its text says.** `wiki_core::link` reads the folders of
  `links.external` as v1 does: a target is joined onto a folder by its text
  (`link::joined`, `os.path.normpath` of `pathlib`'s join), contained by its
  parts and never resolved, and only the questions put to the file system follow
  a link on its path. A target inside the walked tree has no link on its path,
  so only a folder outside it is resolved, where v1 resolves one. A guest wiki,
  another root that encloses an external target, is judged by `link::Links`,
  which keeps each folder's verdict for the run, a failure excepted, as v1 keeps
  it: a guest is the folder nearest the target holding a settings file, the home
  directory and the parent of the config home never among them; its settings are
  read without their warnings and only its exclude block is checked, so a links
  block of its own, one that names the host back among them, is never read; its
  hook is never loaded or refused, since it is never resolved as a command's
  wiki; its walk reaches a folder by its own patterns and its own fence, which
  git is asked for once a run (`link::SharedFence`), and the fence's notices are
  the host's; and a failure of its settings is the host's error behind
  `links.external wiki '<folder>': `, which `external_spelling` alone passes
  over. The run-level steps of `lint` and `init` are
  `link::refuse_aliased_link_folders` and `link::missing_link_folders`, and
  `link::skip_cause` asks of a row's target in v1's order whether a link, a
  pattern or the fence takes it out. The probe's `link_folders`,
  `external_target`, `skip_cause` and `canonical_link_target` hold them to v1's
  on the family `links` and the probe's own trees; the Rust tests of
  `tests/it/link.rs` hold what those trees do not show.
- **Every parallel stage is one order-preserving map, on one pool.**
  `wiki_core::parallel::map` applies a worker to each item of a slice on the
  ambient rayon pool and returns the answers in the slice's order; it checks the
  run's `Context` before each item, so an interrupt passes the rest by, and it
  returns the error of the first item in the slice's order, never the first a
  thread meets, so which error a run reports does not turn on scheduling. A
  worker returns its notices with its value and writes nothing another worker
  reads, and the caller emits them in v1's order. `wiki-core` builds no pool:
  the binary builds rayon's global pool once, as a command starts
  (`app::threads`), of the size `WIKI_THREADS` names, a positive integer up to
  256 in ASCII digits, or 8 by default; any other value is the command's error:
  rayon starts every thread at once and cuts a larger count to its own limit
  unsaid. So `rayon` is declared by `wiki-core` for the map and by `wiki-cli`
  for the pool, and `grep -rn 'build_global' --include='*.rs' crates` finds the
  binary's call alone. The `_merge` driver runs no parallel stage and git reads
  its exit code as the merge's outcome, so it builds no pool and reads no
  `WIKI_THREADS`. The size of the pool changes no output: the harness runs the
  engine with `WIKI_THREADS=1` beside the default, and the core tests of
  `parallel` and `floor` hold one thread and four to one answer.
- **A plan is one value, and a file's text belongs to the stage that reads it.**
  `wiki_core::plan::Plan` is what `update` would write: the files of the plan in
  v1's order, the texts it keeps of them, its notices, and the stamp of the run.
  `update --check`, `lint` and the writer read the same plan, and no step plans
  again. The clock is read once a run, after the walk and before the wait for
  `git status`, where v1 reads it after the walk and the settings restore (the
  steps between take no stamp), and every write of a plan carries the plan's
  stamp. A stage reads each file once, and everything that needs the file's text
  is done before the stage's worker returns: the plan, the scan for conflict
  markers, and the checks of `lint` with the diff they report. v1 holds every
  text it read and every text it planned until the run ends. The engine keeps a
  text past its worker only through `Kept::admit`: both texts of a file that
  changes (its planned text is not the text read, or its bytes hold a carriage
  return), and the text read of a file `git status` lists, which the check of a
  file edited since its stamp compares with HEAD's. An index's text also lives
  from the stage that plans its block to the stage that builds its rows. So the
  texts a run holds follow the files that change, not the wiki; what stays for
  every file is small: its path, a flag for a conflict marker, its notices and
  the three fields its folder's index reads. `git status` starts as the run
  starts, beside the walk and the fence, and the run waits for it before it
  plans the first file, since a stage must know what git lists before it drops a
  text; its answer and any failure are held and judged where v1 runs it, after
  the conflict refusal, so the error a run reports is v1's. `--check` reads no
  file again: it reports what the plan's one read found, so what it says of a
  file edited after the plan is an outcome under a concurrent edit (registry
  entry D8). A new reader of a file's text joins the stage that holds the text.
  A step that runs after the plan takes what it needs from the stage as a value,
  such as a flag or a field, and never the text; a reader that could not move
  without changing what a run prints would keep its texts, and this bullet would
  say so.
- **The plan is two parallel stages and one pass.** Stage A plans every page
  whole and the frontmatter block of every index; stage B builds the rows of
  every index and renders it; each is one `parallel::map`, and one pass then
  takes the answers in v1's order (`plan::Position`: every page, then every
  index, each folder after the folders below it). v1 plans the indexes from the
  deepest folder up, because an index reads the planned blocks of the files in
  its folder and of the indexes one level down. Two stages give the same texts
  because that is all one file's plan reads of another: three fields of the
  block of its planned text (`plan::ChildFields`), never its rows or its
  content; because no block turns on another file; and because an index is
  rendered with its block first and unchanged, so the block read back from a
  planned index is the block stage A made. A change that has a plan read another
  file's rows or content, derive a block from a listing or from another file, or
  rewrite a block as it renders, breaks the equality, and so would a hook that
  edits a block, which v1 has (`_enrich_frontmatter`) and the engine never runs
  (registry entry D6). v1 sees a planned text only once it is planned, so
  `Children::seen_from` gives an index the files that come before it in v1's
  order, and a path spelled otherwise than the walk spells it is read from the
  disk, as v1 reads it. A read of a field that fails where v1 raises is kept in
  `ChildFields` as its error, and raised by the index that reads it. A worker
  returns a failure v1 would meet later as its answer, and the pass reports the
  first failure in v1's order: every page's, then each index's, and for `lint`
  every failure of the plan before any of a check. A page that is gone since the
  walk plans as absent and has no row. The stages are functions a caller runs
  one after the other, so a test changes a tree between the walk, each stage and
  the write.
- **A page's plan is the one stage that reads it.** `plan::stage_pages` judges
  each `.md` file of the walk again, as v1 judges it, reads it once, and in the
  one worker plans it (`plan::plan_page`), scans it for merge conflict markers
  (`wiki_core::conflict`) and reads the three fields its index reads, so
  `Staged` and `ChildFields` are all that outlive the worker but the texts
  `Kept::admit` keeps. Its tree is the walk after the folders are judged again:
  the stage judges a page, not the folders above it. A page's name is
  `name::entry_name`, which asks the file system as v1's `_path_to_name` does. A
  field the plan reads or writes has a key of the schema, so no pattern is built
  for a key a page holds. A key line with no colon ends the plan as
  `PlanPageError::NoKeyLine`, whose message is Python's
  `list index out of range`, as v1's `IndexError` ends the command.
- **An index is planned in two stages, in v1's order of steps.** `plan::plan` is
  v1's `_plan`: `plan::judge` drops each walked folder that is now a link or no
  folder, with its subtree; stage A plans the pages and, in
  `plan::stage_index_blocks`, reads each index once and settles its block (the
  steps of `_plan_index` before its listing); `plan::stage_index_rows` builds
  the rows (the steps from the listing on) from the walk's listing less the
  pages stage A found gone and the `ChildFields` each file's stage read; and
  `plan::finish` asks the listing why each pruned row's target is taken out and
  puts every file and notice in v1's order. A failure travels with its index to
  the pass, so the run reports v1's first: a page's, then the deepest index's,
  and within an index the step where v1 raises. The engine lists a folder once,
  so a file created after the walk gets no row until the next run (D8). The
  root's name is read from the block of its index as stage A read it, so a plan
  composes each distinct block text of a file once, which the test binary
  `tests/composes` counts.
- **The clock is read once, through `wiki_core::clock`.** `clock::now` is v1's
  `_now`, the one read of the wall clock: it takes the instant
  `WIKI_FREEZE_TIME` pins, which the command line judges (`src/app/clock.rs`),
  or the clock's second, and `clock::utc_now` writes it in the policy's format
  and zone, as v1's `_utc_now` does. `clippy.toml` disallows `SystemTime::now`
  and `jiff::Timestamp::now`, so a call elsewhere carries an `#[expect]` that
  says why no stamp reads it.
- **A stamp compares as Python compares it.** `wiki_core::stamp` reads a stamp
  back in the policy's format. A stamp with no offset takes the policy's zone,
  at the offset in force before a change of the clock that skips or repeats its
  time (Python's `fold` 0), and Python compares two datetimes that share a zone
  by their dates and times of day, so such a stamp compares with another, or
  with a file's time in that zone, as the zone's clock reads them; across a
  change of the clock that differs from the order of their instants. A stamp
  with an offset of its own compares as an instant.
- **`lint` reports issues as data.** `wiki_core::lint::Issue` is v1's `Issue`:
  the line v1 prints, the kind, the path, and the other fields in v1's order,
  with the row `lint --json` writes; `IssueKind` holds every issue kind of
  `parity/kinds.toml`, which a test holds it to. The check of one file is a
  function of a `lint::CheckedFile` and the settings that returns a
  `Run<Vec<Issue>, _>`: the issues and the notices each in v1's order, the
  notices kept where the check fails. It runs in the stage that holds the file's
  text, a page's in stage A and an index's in stage B, where its rows and the
  fields of its files are at hand, and it reads the `Frontmatter` the planner
  read, so `lint` reads no file twice and composes no text again. The checks of
  a file's own text are v1's helpers of the same names, less the underscore
  (`_diff` is `diff`): each reads what the plan hands on, the six checks of a
  block run as one, `lint_block`, and the pass places the checks between them
  that read more than the file. A check that asks the file system about a link's
  target reads no other file's text, so it runs there too: `LinkCheck` is v1's
  `_lint_stale_links`, which asks the file system v1's questions as each link is
  read, so its verdicts follow the volume's rules of case and normal form, and
  the probe's `lint_stale_links` holds it to v1's on the fixture families and on
  files of each corpus, on each host. A fence, the wiki's or a guest's, is drawn
  once a run, and v1 notices one git cannot draw where a question first asks it,
  while workers ask in any order: a `link::SharedFence` is drawn by the first
  question that needs it, under its lock, and a check returns what it noticed as
  a `link::Noticed`, which keeps every question that asked such a fence;
  `lint::pass` places each file's `Findings`' `Noticed` in v1's order of files,
  with one set of placed fences for the run, which puts `git_fence_unavailable`
  at the first, and `CheckedLinks::place` places the check of one file. A fence
  is keyed by its wiki as v1 holds one (`link::FenceOwner`): the host, or a
  guest by the folder it was judged at, so two folders that lead to one root
  notice twice. A guest whose settings fail is judged again by each question
  that needs it, since v1 keeps no failed verdict, so every file that needs it
  fails, and the pass ends the run at the first failed file in v1's order.
- **`lint` runs v1's steps, and its checks in the stages of the plan.**
  `wiki_core::lint::lint` checks the settings, says their warnings and refuses a
  link folder an alias leads into the wiki; resolves the scope and makes the
  three refusals of `update --check`; notes a merge driver half wired (an index
  map with no driver, or no page map, asked of `git check-attr` for the root's
  index and `page.md`); walks and runs the untrackable check inside a
  repository; notes the missing link folders; reads the clock; and plans, the
  walk outside a repository coming after the notes, where v1's plan walks. The
  checks run in the stages: `plan::stage_checked_pages` and
  `plan::stage_checked_index_rows` are the plan's stages with a check run in
  each worker while the file's texts are in hand, `lint::Checks` is that check
  (a page's own, and a folder's with its index's and its files' names), and its
  answer is a `lint::Findings`: the issues, what was noticed, and the failure
  that ended the check. `lint::check_pages` and `lint::check_folders` run the
  two stages with the checks, the steps both `lint` and the race tests that
  change the tree between them run. The plan's own notices are no notes of
  `lint`, and a failure of the plan comes before any check's. `lint::pass` then
  takes the findings folder by folder in the walk's order, the folder's own and
  its index's, then each file's name and its page's, placing each fence's notice
  where v1 first asks it and ending the run at the first failed finding. A page
  stage A found gone is no file of its folder for the checks, as v1 lists the
  folder again after the plan. The command prints the notes before the issues:
  condensed by `lint`'s own table of kinds (`condense::condense_notes`), each
  under `--full`, and none under `--count` or `--json`; the JSON document lists
  the resolution's notices and the run's as its notes.
- **`WIKI_TIMINGS` is a test seam.** Under `WIKI_TIMINGS=<path>` the binary
  appends one line of JSON to the file for each stage of the run, in the order
  the stages end, once the command has ended: its name (`walk`, `git`, `read`,
  `rules` or `output`), the arguments of a git child, and its wall time in
  seconds. The engine records a stage through `Context::time`, which runs the
  work alone where the run records nothing, and `Git::run` records each child; a
  stage that waits for another holds its time, as the walk holds the fence's
  child. The records are for timing runs and never part of a command's output: a
  failed write of the file is not reported.
- **`\b` and `$` fit a line.** Their plain spellings, which run on the
  automaton, read a text as Python does where every word character of the text
  is an ASCII one and where the text holds no newline but a last one. Any other
  text runs on the backtracking engine at several times CPython's cost, so a
  pattern with either runs per line where v1's call allows it, and a static run
  over a page is timed on the text it is really given.
- **JSON is read by a port of Python's scanner.** `wiki_pytext::json` reads a
  text as the C scanner of the oracle's interpreter does, step for step, so a
  syntax error names Python's place in Python's words (the differential excuses
  that text, so the crate's tests pin it), and `strict_loads`, v1's reader of a
  settings file, refuses in v1's order: the nesting counted on the text first,
  then a constant, a number past the range of a double and a key named twice
  where the scanner meets them, and a lone surrogate once the whole text is
  read. `serde_json` stops at a constant or a lone surrogate before an error
  later in the text, so it reads the probe's requests and nothing of a wiki; a
  request gives a float as the text `float.hex` writes, so the probe needs none
  of its optional features. `loads`, Python's plain `json.loads`, refuses two
  texts v1 reads: a lone surrogate, which a Rust string cannot hold, and nesting
  past `LOADS_DEPTH_LIMIT`. Each is a limit of the engine, not an error of
  Python's, so `LoadError` names them apart and the probe answers them as
  refusals.
- **A path is spelled and resolved as Python does.** `wiki_pytext::path` holds
  `normpath` and `relpath` over text, `realpath` over the file system, and
  `PurePath`, a path as `pathlib` parses it, with the parts of `pathlib` v1
  calls. Rust's own paths read a text otherwise: `Path` keeps a `.` that opens a
  path, reads `//` as `/`, writes back the separators it was given, and splits a
  name that opens with dots at another dot, so `clippy.toml` disallows
  `Path::extension`, `Path::file_stem`, `Path::with_extension` and
  `PathBuf::set_extension`. `Path::parent` of one name is empty and of `/` is
  `None`, `Path::strip_prefix` of a path by itself is empty, and
  `Path::join("")` adds a separator, where `pathlib` gives `.`, `/`, `.` and
  nothing; file I/O needs those three, so they stay allowed, and the spelling of
  a page path goes through `PurePath`. `canonicalize` fails where a part is
  missing and gives a name the case it has on the disk, where `realpath` keeps
  what it cannot read and the case it is typed in. `Path.resolve` is `realpath`
  in the oracle's interpreter, so the engine calls `realpath` for it. `relpath`
  takes absolute paths only, as v1 gives it, and panics on a relative one, which
  Python reads from the working folder. `realpath` takes the working folder,
  which the configuration module reads once (`clippy.toml` disallows
  `env::current_dir` elsewhere) and keeps with the error where it cannot be
  read, since only a relative path needs it and Python prints that error's own
  text (`[Errno n] <strerror>`) there. `realpath` reads bytes, so a link whose
  target is not UTF-8 resolves as in Python; a caller that needs text decides at
  its boundary.
- **`regex` and `fancy-regex` are taken without their default features.** The
  gateway passes nothing through, so no native Unicode class, case fold or word
  boundary is ever used, and the crates' Unicode tables are left out. A feature
  that brings one in is a change to the gateway's proof.
- **A timestamp is written and read as Python's `datetime` does.**
  `wiki_pytext::time` holds a format of the eight directives v1 takes, writes a
  datetime in it as `strftime` does, and reads one as `strptime` does: by the
  pattern CPython's `_strptime` builds from the format, run through the regex
  gateway, so the probe holds that pattern's text to CPython's as well. A format
  of some hundred thousand characters is past the gateway's size limit, and
  `strptime` refuses it. A named zone is the TZif file of its key on the folders
  `PYTHONTZPATH` names, or on the interpreter's own folders where it is not set,
  as `zoneinfo` finds it; the configuration module reads the variable, and a key
  no folder holds a file of is a refusal under registry entry D3. v1 judges the
  file before `zoneinfo` reads it, and `wiki_pytext::time::tzif` is that judge:
  `wiki.core._tzif` ported function for function, each under v1's name.
  `refusal` runs v1's checks in v1's order, so data with several faults is
  refused for the reason v1 names, and `UnusableError` holds v1's reasons as its
  texts. Change a check only with v1, in `dev` first: a file one side reads and
  the other refuses is a difference, and so is another reason. The judge refuses
  what `zoneinfo` reads otherwise than RFC 8536: a header whose version has it
  read another block or footer, a first type of daylight time at another offset
  than standard time, transitions out of order or whose wall-clock times its
  tables misread, a daylight type a day or more from standard time, a footer
  rule with a zero-based day or `J59`, with daylight time a day or more from
  standard time, with dates within three days of each other or of a year's end
  or that first changes the clock within four days of the last transition, and a
  first transition where its 64-bit sums wrap. It also refuses what a strict
  reader of the RFC refuses and what Python's `datetime` does not hold: data cut
  short, counts, indices, abbreviations or indicators that are not valid, an
  offset of a day or more, a footer that is no rule or disagrees with the last
  transition, and a transition in the last 400 years the strict reader holds,
  where the engine reads an instant past them 400 years before. v1 has one
  reason more: a last transition to a daylight type that `zoneinfo` looks past
  the transitions for, under the Python releases without the bound check (before
  3.13.13, and 3.14.0 to 3.14.3). The oracle's interpreter has the check and
  reads such a file by the RFC, so the engine reads it too and has no such
  reason. `jiff` builds the zone from data the judge takes and gives the offset
  of an instant. A local time up to the last transition takes its offset from
  `zoneinfo`'s table of wall-clock times (`tzif::Walls`), and `jiff`'s past it.
  `zoneinfo` gives the last local time type, not the first, to a zone with no
  transition and no rule, and the engine follows it there with one fixed offset.
  `ZoneInfoError::reason` gives the words v1's settings error holds between its
  parentheses: the judge's reason, or `it cannot be read: ` and the platform's
  text for a file that does not read. A folder, or a name too long for a file,
  is a key no file is found for, which v1 calls a zone it does not know. jiff's
  own words for data it refuses are never printed: the judge refuses first, and
  `Unparsed` stands for data the judge takes and jiff refuses, of which none is
  known. `strftime` fails where `%z` meets an offset of a day or more, as
  `utcoffset()` does. jiff is taken without its default features, so neither its
  own lookup of a zone nor a database of zones is compiled; `clippy.toml`
  disallows the calls that look a zone up by name or read the host's zone, and
  the engine parses no text into jiff's zoned datetime, whose parsers look a
  name up too.
- **`rusqlite` is taken without its default features.** The engine uses the
  bundled SQLite and nothing else of the crate, so the dependency graph holds no
  license beyond the template's three; a feature that brings one adds it to the
  `allow` list of `deny.toml` in the same change.

### Parity Harness

`parity/` compares two sides: each is an argv prefix that the harness runs under
one built environment, on its own copy-on-write clone of one snapshot, at the
same absolute path. `python -m parity matrix` compares two sides over the
command matrix, and `python -m parity selfcheck` proves the harness with one
side: clean under two hash seeds, then against a doctored copy for each check in
the spec's table; the unit tests in `parity/tests` pin the rules no doctored
check reaches. `parity/SPEC.md` is the specification, and a change to a rule
changes the spec and the matching doctored check or unit test in the same
commit. `parity/differences.toml` is the registry of differences, the one list
of what a comparison may excuse. A classifier (`parity/classify.py`) recognizes
an entry's difference, and `python -m parity registry` proves each one with one
side against a stand-in: on fixtures inside the entry's scope and on one just
outside it, which must still be reported. The registry is for a second engine:
between two builds of v1 nothing is registered, so `matrix` fails on an excused
command unless `--registered` is given. A change to the registry or to a
classifier changes the entry, the spec and the fixtures in the same commit, and
its pull request names the question whose Decision line approves it. Two sides
that fail the same way agree on everything, so each matrix case names the exit
codes it allows (`_case` in `parity/matrix.py`), and a search or match draws its
word from the text the command reads; a new case states both. A side declares
the names of its two cache files (`Side.caches`, v1's unless stated), and the
cache rule reads each side in its own: the side that builds the Rust engine
(`parity/binary.py`) declares `word_counts.v2.json` and `search.v2.db`, and a
command that writes a cache file of another side is a difference. On stderr a
side's own file names read as v1's only in a whole path below the cache folder
of a wiki the command ran on (`cache.printed`, which `side.run` applies), so any
other path or name still differs. The harness treats a side as a black box, so
it imports nothing from `wiki` and nothing from `tests/`: its own tests run v1
as a side. Corpus paths come only from the TOML file a run names: nothing
committed names a wiki the harness ran on, its paths, its sizes or its text, and
result files stay outside the repository. The harness snapshots a checkout and
runs only in clones, in a new work folder outside any wiki.

The oracle is v1 at the commit `parity/oracle.toml` names, the merge base of
this branch and `dev`. `python -m parity oracle ensure` builds its checkout, a
detached worktree beside the main checkout, at `worktrees/wiki-oracle-<sha7>`,
with one venv per v1 side: `oracle`, which defines parity; `alt`, the same
commit under a second interpreter that v1 supports, with its own package
versions; and `crossed`, the alt side's interpreter under the oracle side's
packages. Each side's constraints file in `parity/constraints/` pins every
package of its venv. A v1 side runs through `parity/launcher.py` and proves on
every command that it is the oracle commit. Never edit the oracle checkout, and
never sync or install into its venvs by hand: the harness refuses a checkout or
a venv that is not what the file names. This tree holds none of v1's Python,
neither its engine nor its command line nor its tests (`parity/removed.txt`
lists the paths, and `oracle check` fails when one is tracked again), so the
oracle checkout is also where v1 is read: port from its `wiki/` folder, the code
every comparison runs, and not from another branch or an installed package.
`python -m parity oracle check` holds the file level with v1; run it after
`git fetch origin` when a work session starts. When its `level` check fails, v1
has gained a commit, and a sync brings this branch level: it merges `dev`, keeps
the listed paths removed and this branch's version, moves `commit` and `version`
of the file to the new merge base, brings the format map level with it
(`python -m parity formatmap`), and carries the port of each change to a command
the binary has. The five scripts the harness runs inside a side's interpreter,
`launcher.py`, `facts.py`, `judge.py`, `tap.py` and `points.py`, import nothing
from `parity`, and neither do the modules in `parity/plugins/`, which are loaded
there by names of their own.

`python -m parity formatmap` holds `parity/format_map.toml` to v1
(`parity/formatmap.py`). It walks v1's sources as git holds them at the oracle
commit and lists the functions of the modules the format crate ports and every
pattern text a module hands to `re`; each needs a row. A sync that brings a new
function, a new pattern or a pattern in a new place therefore changes the map in
the same pull request. The walk follows a pattern argument through names, the
module's own functions and f-strings, and through a top-level function that
hands a parameter on as a pattern to every call of it in any module, as the spec
states. A text that reaches `re` another way shows as a template of the
expression that hands it over, and so does a pattern that a method takes: no
call on an instance is resolved by name, so the walk does not follow a method to
its callers. Where a template hides a pattern the engine ports, extend the walk
to follow it instead of giving the template a row.

`python -m parity narration` holds `parity/narration.toml` to v1
(`parity/narration.py`): each call site of v1 that writes to stdout, marked as a
command's product or as narration, which 2.0 writes on stderr from the switch.
It walks v1's sources at the oracle commit as `formatmap` does, and fails for a
call site of a ported command or of no command with no row, and for a row with
no call site. A change that ports a command adds a row for each of its call
sites, and a sync that moves or rewords one changes its row. The `suite` job
runs it.

`python -m parity tables` holds the character tables of the Rust engine to the
oracle's interpreter (`parity/tables.py`, and Character Tables in the spec). It
builds each table from what the oracle side's `points` command answers for every
code point, so a property a table needs is first a property of
`parity/points.py`, which the interpreters run then also compares between the
two interpreters. Where the engine reads two properties as one, the command
refuses answers that hold them apart, and it refuses a surrogate in a table.
`--write` writes the engine's source file and the file its tests read; without
it the command fails until both are the files the answers render. A change to a
table changes `TABLES`, the spec's table and both files in the same commit.

`python -m parity probe` is the function differential (`parity/probe.py`, and
Function Differential in the spec). It asks two probes for the same cases and
compares the answers: the reference side's (`parity/plugins/parity_probe.py`,
which calls v1's functions, and Python's own under the names of `OWN`, in the
oracle's interpreter) and the engine's (`wiki _probe`); with no `--engine`, v1
under a second hash seed is the second side. The cases are the calls v1's format
tests make, which the run records itself; cases drawn from a seed; with
`--corpora`, every frontmatter block and every index of the corpora, and with
`--pages`, which the full gate passes, every page for the functions that read a
page's text; and each character table at every code point. `parity/inputs.py`
states what each parameter of a function takes, as a kind that draws it and may
name the pool of a corpus the parameter is given whole; an engine's function
with no row there fails the run, as does a row that does not name v1's
parameters, so a sync that changes a signature changes the row. A name of the
format map the engine does not answer for waits, and so does a test the routing
table sends to the probe before its function exists, whose row names the crate
it waits on. `--every` fails while a name waits on a crate that `crates` of
`parity/ported.toml` lists, so the change that completes a crate's port adds the
crate there, and a list of every crate is what a release asks. Only a name with
a row, of the format map or the routing table, can wait; the listing snapshot of
`crates/wiki-cli/tests/it/probe.rs` pins the names that have none, such as the
character tables. The `suite` job draws the default count of cases from seed
zero on every pull request, under `--every`, and each of the four shards of the
`differential` job, which runs on the schedule, draws 250,000 for each function
from a fresh seed. On Ubuntu both first install `tzdata-legacy`, which holds the
zone files of the link names and which the runner's image leaves out: a key of
`parity/zones.txt` with no file is one the judge excuses, so its cases are
compared with nothing. The step lists the keys with no file before and after.
The `differential` job is its own, so its hours are not the perturbation loop's;
when the functions outgrow them, the job gets more shards, each with some of the
functions (`--name`), and no longer limit. A draw turns on the seed, on the
calls the run records, with `--corpora`, on the pools, and on the interpreter
that runs the harness, whose `re` parser and `strftime` some kinds draw with:
the run records the format tests under one fixed clock, so a seed gives the same
cases again wherever the recorded calls, the corpora and that interpreter are
the same, which is how the seed a failed run prints brings its cases back.
`.python-version` names the interpreter, the line that prints the seed prints
its version, and the result file records it as `host.python`. Give a kind whose
values an engine may refuse under registry entry D3 its `judged` input, and the
judge then decides each refusal; any other refusal is a difference. The zone of
`strftime` names a drawn zone file four times in ten (`parity/tzif.py`): the run
writes the file from its key below a zone folder both sides read through
`PYTHONTZPATH`, and the key names the classes of fault the file is in, as the
spec lists them. The reference side gives a key the zone v1's settings give it
(`_timestamp_zone`), which judges the file first, and answers v1's error with
the reason alone where v1 refuses the file: an engine answers that error with
that reason, or it differs. `refusal` puts the bytes of a zone file, whole or
with faults, to v1's judge and to the engine's. A margin v1 starts to enforce
gets its class in `tzif.CLASSES`, its rule in `tzif._classes`, its row in the
spec's table, and draws on both sides of it at instants where `zoneinfo` reads a
file past it otherwise, which `parity/tests/test_tzif.py` holds against the
reference interpreter's `zoneinfo`. A pattern is judged under the flags of its
case, which the parameter whose kind is judged as `flags` gives. Where the
reference side raised an error of `re`'s own on a pattern (`re.error`,
`OverflowError`, `RecursionError`), an engine that raised agrees whatever type
and text it gives, since the words are the library's; any other exception, such
as the `IndexError` of a replacement that names no group, is compared whole. The
pattern functions draw from the kinds `pattern`, `flags`, `subject`,
`replacement`, `user flags` and `texts`. Python's backtracking over a pattern
that nests repeats takes several times as long for each character more, so
`subject` and `texts` are drawn beside the pattern and cut the text where any
reading of it nests repeats, and cut it shorter where one repeats what can match
the empty text, which the gateway refuses; now and then a drawn pattern nests a
level either side of a limit the judge holds (`NESTING_LIMIT` and `PARSE_LIMIT`
of `parity/judge.py`, the gateway's constants of the same names), so the
differential meets both sides of each on every pull request. A pattern of v1 the
engine answers for has no function behind it: its text does, which the reference
side runs under `re` through `pattern_spans`, and each operation its row of the
format map lists, those v1 calls on it, is compared in spans and groups. A
pattern v1 builds for a key needs a row in `PARAMETERS`; the harness builds v1's
text for each case from the template and the pieces of the format map (`_PIECES`
in `parity/probe.py` names the piece of each brace), and the engine's answer
must state that text. A pattern v1 holds whole is put to the texts
`inputs.reaching` draws, which plant a text the pattern takes and run the
characters it names, and a pattern no drawn case matches is a finding. A change
to a rule of the differential changes the spec and its test in
`parity/tests/test_probe.py` in the same commit.

`python -m parity suite` runs v1's CLI tests (`tests/test_cli` of the oracle
checkout, unedited) and a short table of commands on a pseudo-terminal
(`parity/terminal.py`). Every `wiki` call goes through the dispatcher
(`parity/dispatch.py`), one executable that sends the calls of the ported
commands to the side `--engine` names and every other call to v1.
`parity/ported.toml` is the list of ported commands, and a change that ports a
command adds it there; an entry may name a command with the one flag a call must
hold. The same list routes the cases of `matrix --engine`, `fixtures`, `perturb`
and `merges`: the engine runs the cases an entry takes, v1 runs every other case
on the engine's own clone, and each run prints how many cases of each stage the
engine took, with `not compared` for a stage in which it took none. The side
named `rust` is built in (`parity/binary.py`): the release build of this
checkout, held on every command to the version in `Cargo.toml` and to the commit
of `HEAD`, and refused when it is older than a file cargo built it from, so
build again after each edit and each commit. A run against a binary built over
uncommitted changes prints and records the paths that differ from `HEAD`, and a
gate refuses it. The tests' own assertions are the verdict; a skipped test and
an expected failure are findings, and so is a call that does not leave the
identity record of the side it went to. A test the routing table drops, which
called the engine and fails, is excused and printed with its row's citation, so
a test that holds v1's side of a registered difference (the help layout of D2,
the hook of D6) is routed there. `parity/plugins/` holds only what the oracle's
interpreter loads, so nothing else may be added to that folder.

`python -m parity argv` runs the argv table, `parity/argv.toml`, on v1 and on
the side `--engine` names (`parity/argv.py`): command lines that put the parser
to work, each run from the root of one small wiki on a fresh copy of it, and
compared on both streams, the exit code and the tree it leaves. Every row goes
to the engine, where the suite routes a call by its first argument, so the table
is where a command line that opens with an option, or that two parsers read in
another order, is compared. A change that ports a command adds its rows: each
paired flag, a negative number, an empty value and a value that starts with a
dash, each in a command line whose output or tree shows how the parser read it.
A row states the exit code v1 ends with; a row that pins a clause of a registry
entry that no classifier holds names the entry instead, and the engine must
refuse it as a usage error. A stdout that is the version a side's identity
states reads as any version. With no `--engine` the table runs v1 against itself
and ends with a control, an engine that runs one command line as another, which
must be reported. The `suite` job runs the table with `--engine rust`.

`python -m parity replay` runs v1's core and CLI tests under a recorder
(`parity/plugins/parity_record.py`) and then runs each call they made again as a
command line, on a copy of the tree the call found (`parity/replay.py`). The
sides are compared by the rules of the matrix, and v1's side is also held to
what the call did in its test: a replay that does not repeat the test's own call
compares another scenario. A call with no command line and a call v1's command
line does not repeat are findings, never skips, unless `parity/routing.toml`
names the test with the check that holds it in the replay's place. A row for a
test the replay holds is a finding too, so the table stays as short as the
replay allows. The recorder also keeps the format calls of the format tests
(`test_format.py` and the two tests of `test_update.py` that `parity/record.py`
names), which the replay makes again in v1. Each call is recorded in the output
mode that prints the most, and `--every-mode`, which the nightly `replay` job
passes, also replays each call of an engine method in every other mode of its
command (`MODES` in `parity/replay.py`): a mode v1 gains gets its option there
and its row in the spec. A change to a recorded method's command line, to a row
of the fidelity table or to a rule of the replay changes the spec and its test
in `parity/tests/test_replay.py` in the same commit; a change to a rule the
table's loader refuses on changes `parity/tests/test_routing.py`.

A whole replay of v1 alone ends with an account of v1 itself. Every test v1
collects has one home (`parity/homes.py`): the CLI suite, the replay, the format
calls, or a row of the routing table, so a test of v1 that calls nothing the
harness can run on a second engine needs a row. Every notice and issue kind of
the engine has one home in `parity/kinds.toml` (`parity/kinds.py`): a test whose
replayed call shows the kind, or the perturbation. And a call that v1 runs on
input outside the supported set is a finding unless the table drops its test
under D3. A new v1 test or kind, and new input of a recorded call, therefore
fails the `parity-replay` job until the table or the list accounts for it. The
inputs of a test that records no call are not judged.

`python -m parity fixtures` writes the fixture families (`parity/fixtures.py`)
and runs each as a corpus: the stages of the matrix, then the family's own,
whose commands name its pages. A family is one converged base wiki with the
family's own files added raw, so the read-only commands report on input no
engine wrote and `update` has to take it in. The generator writes the same bytes
and times on every host and the same modes under any umask; a symlink's mode is
the platform's, and the commit of `names` differs on macOS, where git composes a
decomposed name. A new fixture goes into the family it belongs to, or into a new
one, with its row in the spec's table. Keep every folder of a family's first two
levels one a command can be scoped to, because the matrix sample draws them; a
folder the wiki excludes or refuses lies deeper. A family whose wiki `update`
refuses runs its own stage alone, and each of its cases states the exit codes it
allows. The family `linux` and the four refused trees need a file system that
keeps case and bytes, so on macOS they are left out: run them in the container.
The family `epoch` needs a file system that keeps a time before the epoch. CI
runs `fixtures --every`, which fails where a family would be left out. The
refused trees show what v1 does on a name that is no valid UTF-8 where registry
entry D4 has a second engine refuse the tree. Only the tests in
`parity/tests/test_fixtures.py` write them, and they hold v1 to the spec's table
on Linux, so a change in v1 there changes the table and, as a change to the
registry does, the entry.

`python -m parity perturb` changes trees by a seed (`parity/perturb.py`) and
runs each as a corpus, because a converged wiki gives `update` and `lint` little
to do. `perturb corpus` perturbs a snapshot of each corpus once and runs the
matrix on it; `perturb loop` runs many seeds on small trees through a short
stage: the example wiki and the fixture families, or the wiki of each corpus
copied into a repository of its own. Each seed gives three trees: the one the
operators leave, that tree with every index deleted, and that tree with conflict
markers, which `update` refuses. An operator is one kind of change, and it names
the notice and issue kinds its change puts into the tree. The tap
(`parity/tap.py`) runs `lint` and `update` inside v1's interpreter on each tree,
and a named kind that v1 does not meet there is a finding. With an engine, a
named kind that no case the engine ran shows (a `lint --json` document, or an
`update` that prints every notice) is a finding too. So an operator names a kind
only where its change shows it whatever else the perturbation did: draw a page,
an index or a folder through the tree's own methods, which hand out what the
engine left and keep the operators off each other's files. One seed gives one
tree, byte for byte: draw only from the generator the operator is handed, and
write only through the tree, which sets every file's time (one of two fixed
times far from any stamp, or the time an operator gives the file, which the file
then keeps) and refuses a path that leads out of the checkout through a symlink.
The matrix of `perturb corpus` may draw any folder of the first two levels for
its scoped commands, and it expects each command to work there. An operator that
adds a folder with no index under a denied name lists it as denied, as
`invalid-folder` does. The matrix then runs its scoped cases on the first
sampled folder that is not denied, and adds `read` of the first denied one and
`new` below it, which must exit 2. The list fits that shape alone: a folder on
which v1 refuses a scoped command for another reason needs cases of its own. A
new operator goes into `operators()`, with a row in the spec's table, and each
kind it names takes the home `perturbation` in `parity/kinds.toml`; a run exits
2 while the list and the operators disagree. `parity/seeds.toml` holds the seeds
every pull request runs. A change to an operator changes what every seed leaves,
so run the loop again on the committed seeds.

`python -m parity interpreters` compares the `alt` side with the oracle over the
matrix on a snapshot of each corpus (`parity/interpreters.py`), with no
perturbation: it asks what the second interpreter makes of the wikis' real names
and text. The stages that differ run once more on all three sides, and what the
`crossed` side does there lays each difference to the interpreter, to a package
or to both, so `crossed` keeps the alt side's interpreter and the oracle side's
constraints file whenever either moves. The run also asks both interpreters what
they make of every code point (`parity/points.py`) and reads the name of the
wiki root and every name below it for a code point they do not agree on; such a
name fails the corpus even where the matrix shows no difference. A property an
engine starts to read from the Unicode tables goes into `PROPERTIES` there and
into the spec's table.

`python -m parity merges` replays the merge commits of a corpus's history
(`parity/merges.py`), because the trees real merges leave were written by every
older version of the engine. On every side it checks out the first parent in a
repository of the harness's own, which borrows the snapshot's objects and holds
no hook, filter or config of the checkout; merges the other parents with the
side's merge driver; and runs `update --check`, `update` and `update --check` on
each wiki the merged tree declares. A merge runs at a path its commit names, so
the paths a side prints are those of every other run. `--cache` keeps what v1
did on each merge: a run of v1 alone stores a merge that shows no difference and
skips the ones the cache holds, and a run with an engine reads v1's part from
it. An entry holds what v1's processes and trees left, and a run compares it
anew, so a change to the comparison or the report needs no fill. An entry is
keyed on what v1 was handed and on nothing else of the harness: the oracle's
engine files, its constraints file, the interpreter, the side's command line
with the launcher, git and its system config, the platform, the file mode mask,
the merge and its parents, the instant, the path, and every command, variable
and home file of the pass. The key is made of the values the pass runs with
(`_key` and `_pass` in `parity/merges.py` call the same definitions), so a
change to what v1 is handed moves it and a release that changes no engine file
keeps the cache. A step added to a pass goes through those definitions, and a
change to what an entry holds moves `_HOLDS`. A wiki that a merge git made alone
leaves as another merge left it shares that merge's replay: its commands run
once, at a path the digest of their input names (`_input`), and `--whole`
replays every command and compares it with what the cache and the run held,
which a full gate does on its sample of the merges, with v1 and with the engine
(`--whole-sample`). A change to what `_input` covers, and an engine change that
adds a read of git or of a path outside the wiki, owes a whole replay of a
history. The runs that share a cache replay their merges in one folder, which
`--at` names.

`python -m parity gate` runs a gate (`parity/gate.py`): the layers of the
harness on the corpora, one after the other, each step a harness command in a
process of its own. `gate full` checks the harness with v1 alone, compares v1
with an engine if `--engine` names one, and ends with the merge history;
`gate daily` holds the comparison and the merges the cache does not hold yet. It
records the seconds, the processor seconds and the load of each layer, so run it
on a host that does nothing else, and with the same `--work` every time: the
cache of the merge history is keyed on the path, and the gate hands every step
that replays merges the folder `<work>/at`. A new harness command that a gate
should hold gets its layer in `layers` and its row in the spec's table.

`python -m parity contracts` holds a built wheel and sdist to what the package
keeps for whoever installs it (`parity/contracts.py`): the distribution name,
the bare version, a `wiki` that is the wheel's binary and works where each
installer puts it (uv, pip, pipx, `uv tool`, `uv run --with`), an upgrade from
v1's wheel and back, and a project that pins the commit and builds it. It
compares no two engines. What the files must be is read from the checkout, the
version in `Cargo.toml` and the commit of `HEAD`, so build the wheel and the
sdist at the commit they are checked at. Every install runs on a scratch host
below the work folder, which inherits nothing and holds no `cargo`: the sdist
and the pin are built as on a host with no Rust, which fetches the pinned
toolchain and needs the network. The `contracts` job of `build.yaml` runs the
checks on the wheels that workflow builds, on macOS and on Linux, and the
`publish` job waits for it. A new contract of the package gets its check in
`CHECKS` and its row in the spec's table. A check that no wheel can fail proves
nothing, so `parity/tests/test_contracts.py` doctors a stand-in wheel in the one
thing each of twelve checks holds; for `sdist` that is the empty build id, with
a stand-in in the sdist's place. No test builds the sdist or runs `pipx`,
`upgrade` or `lock`, which fetch pipx, v1's packages and a Rust toolchain: only
the job's real runs hold those.

The checks of the command line in `CHECKS`, from `lint-exit` on, hold the `wiki`
of the wheel and the `wiki` of v1's wheel to the exit codes, `lint --json`, the
two stderr phrases, `--path`, a folder's name and `WIKI_CONFIG_DIR`, each on a
small wiki it writes. A check waits while `parity/ported.toml` leaves a command
it runs to v1, and prints as waiting. The five that wait on `init` and `config`
are not built: once its commands are ported, each is a finding until it is.
Their tests run them on stand-ins of both wheels that run v1's command line, one
of them doctored in one contract.

`python -m parity mdformat` holds `update` and the repository's mdformat hook to
a fixed point on each corpus (`parity/mdformat.py`, and Formatter Fixed Point in
the spec): `update` may write a file the formatter changed only to restamp it,
or to write the page's heading over a `#` heading the formatter made; `LISTED`
in that module names these writes, which fail nothing. The formatter runs from a
venv the run makes below its work folder, through `parity/formatter.py`, which
imports nothing from `parity`. `parity/constraints/mdformat.txt` pins every
package of that venv, and `parity/tests/test_mdformat.py` holds the pins and the
arguments to the hook in `.pre-commit-config.yaml`; a change to the hook changes
the pins in the same commit.

`python -m parity scale` writes a scale fixture (`parity/scale.py`, and Scale
Fixtures in the spec): a converged wiki of a given count of managed files, drawn
from a seed with invented text and committed, for timing the Rust engine at
sizes no corpus reaches. No comparison runs on one. A timing run writes each
size once under the work root and keeps it; the one fixture CI writes is the
small one of the system-call count. The probe's `floor`, the walk and the reads
of every file a search reads, is the bare cost the engine's own work on such a
tree is measured against.

`python -m parity syscalls` counts the system calls and child processes of the
binary's `lint`, `update --check` and `update` on a 2,000-file scale fixture
under `strace -c -f` (`parity/syscalls.py`, and System-Call Count in the spec):
`update` four times in turn: with no cache, converged, with every index deleted
and with a line added to every page, so that its writes are counted too. It
leaves out the calls whose number turns on timing, and holds each count to its
record in `parity/syscalls.toml`, either way, within an allowance a file. A
count needs no quiet machine: a stat, open or child added for each file or
folder shows on any host. It runs on Linux alone, where strace is, so the
`syscalls` job of `tests.yaml` runs it; `--write` records what it counted, on
the runner's platform, and the job prints each count for a record copied by
hand. A command counted for the first time needs its record, or the count fails.

`python -m parity container` runs one command in the Linux container
(`parity/container.py`, `parity/Dockerfile`): the Ubuntu release of the CI
runners, with a clone of the repository at `HEAD` on the container's own file
system. Its git and its processor architecture are not the runners', so a result
there stands for Linux, not for CI. The clone holds what is committed, so commit
before a run. Nothing a side runs on is mounted from the host. A change to the
container changes the spec's Container section in the same commit.
