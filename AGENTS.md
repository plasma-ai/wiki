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

`plasma-wiki` is a standalone plugin providing the **wiki** skill.

The `wiki/` Python package is organized into `cli/` (typer app), `core/`
(business logic), `skills/` (the plugin skill), `util/` (shared utilities), and
`_assets/` (wiki config templates and the git merge driver), with the pytest
suite in `tests/`.

`parity/` at the repository root is the parity harness, a development tool that
runs two engines on clones of one tree and reports every difference between them
(`parity/SPEC.md`). It is not part of the wheel or the sdist; its tests are in
`tests/test_parity/`.

A wiki is a folder tree of markdown pages indexed at every level by `_index.md`
files, with `.wiki/settings.json` declaring the root. The tool owns the
generated surfaces — `wiki update` regenerates index link blocks, frontmatter,
and path-derived names from the filesystem, and `wiki lint` checks structure —
while authored content lives below the `***` delimiter. The `_assets/` git merge
driver auto-resolves the generated region of `_index.md` merges, so parallel
edits conflict only on authored prose; `wiki config` installs the Obsidian
integration.

`core/` decomposes into `wiki.py` (the `Wiki` engine class), `format.py`
(functions over the on-disk page format; frontmatter values come from PyYAML's
composed node graph, with the line grammar as the fallback for a block a strict
reader rejects, and every write stays byte-level; the composed blocks and
quoting verdicts are memoized for one public `Wiki` operation, bracketed by
`format.run_scoped`), `event.py` (the payload-only `Event` base), `_obsidian.py`
(the internal Obsidian integration), `_search.py` (the internal SQLite FTS5
index), and `_tzif.py` (the internal judge of the zone file a
`timestamp.timezone` names). Engine diagnostics are typed notice events: each
kind has an `on_<kind>` hook delegating to the `on_notice` funnel, which logs
`event.description` through the stdlib `Wiki.logger`; hosts intercept by
overriding hooks (the CLI swaps `on_notice` per instance to capture and condense
narration).

## Build & Development

```bash
# install dev dependencies (creates a .venv if none is active)
./install.sh --all-extras --groups=test,lint,type

# or set up the environment manually
uv sync --all-extras --group test --group lint --group type
uv run pre-commit install

# run tests
uv run --no-sync pytest

# run pre-commit
uv run --no-sync pre-commit run [--all-files]

# run type check (not enforced)
uv run --no-sync pyright

# run security scan (not enforced)
uv sync --inexact --group security
uv run --no-sync safety scan
```

The test suite uses `pytest` with `--doctest-modules` enabled.

`.github/workflows/nightly.yaml` is a fifth workflow beside the four CI
workflows: a schedule fires only on the default branch, so it dispatches the
tests workflow and `v2`'s lint workflow, whose dispatch runs only the advisories
check, on `v2` each night, and `dev` carries `main`'s copy byte for byte, so a
release merge changes nothing.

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

Step-by-step `# verb noun` comments before logical blocks — but aim for the
middle ground: short methods need no comments; longer methods label logical
blocks, not every line, and never leave long stretches of dense logic
uncommented.

Module-level public data (constants, type aliases) carries `#:` doc-comments
rather than plain `#` comments — Sphinx autodoc renders only doc-commented data
members.

A module's private helpers sit last, under `# ------ helper classes` and then
`# ------ helper functions`. A module made almost wholly of private helpers in
distinct stages, such as `core/_tzif.py`, splits its helper functions under one
`# ------ <stage>` header per stage instead.

No absolute paths in persisted data — everything should be relative or derivable
from the git repo root.

See `pyproject.toml` for formatter/linter config.

### CLI Commands (`cli/cmd/`)

- All commands live in a single module, `cli/cmd/wiki.py`; there are no sub-apps
- Each command's registration function is named after the command, with
  signature `def name(app: typer.Typer) -> typer.Typer`, registered directly on
  the wiki app in `cli/main.py`
- Use the `@command(app, 'name')` decorator (from `wiki.cli.utils`) — commands
  are error-wrapped, catching all but typer's `Exit`/`Abort`/`BadParameter`
- Typer args/options as local variables before the inner function
- A command that takes `--path` opens with `refuse_empty_path(path)` (from
  `wiki.cli.utils`): an empty value is a usage error, never the default root
- `-h`, `--help` and the color setting that keeps a page's escape sequences in
  piped output come from the app's context settings in `cli/main.py`, so a
  command sets none of them. `_merge` alone registers with
  `add_help_option=False`: git hands it any pathname, and one read as a help
  flag would exit 0 with nothing merged
- Do not inline method calls in `typer.echo()` — assign to a variable first
- When mixing positional and keyword args in multi-line calls, pass all as
  kwargs, except a single obvious main argument and an argument Python will not
  take by name (a positional-only parameter, or one `*args` collects, as
  `typer.Option` collects its flag strings)
- A command never catches `Exception` itself; the `@command` wrapper owns that.
  The one sanctioned case is the `_merge` driver. A merge driver passes git's
  merge exit code through, and hook code is loaded from outside the package and
  can raise anything, so the driver's best-effort steps catch `Exception` around
  hook code: `_index_canonicalizer`, `_merge_stamps`, `_is_managed_page` and
  `_canonicalize_index`, each under a `# NOTE:` giving this reason. They catch
  `SystemExit` too: a hook's exit would end the driver before the merge runs
- The `@command` wrapper and `cli()` (`cli/main.py`) depart from the template on
  a stream that takes no write, and their outcomes are this repository's
  exception to the org's exit-code convention. `cli()` installs `guard_stderr()`
  before `app()`, and the wrapper's `_run_past_closed_stderr` relies on it: a
  reader that closes stderr's pipe never stops a command. A public command then
  exits 0; a usage error, a run with no command, an `Error:` line that is the
  first write to find the pipe closed, and an interrupt exit 1; `_merge` keeps
  its own code, which git reads. `cli()` alone catches errors around `app()`:
  help or the version that stdout refuses exits 1 with nothing on stderr
- SIGTERM, SIGHUP and SIGQUIT are this repository's second exception to the
  org's exit-code convention: `cli()` runs `app()` under `guard_stop_signals()`
  (`cli/utils.py`), whose handler raises `_Terminated` for each signal whose
  action the process started with is the default, so the run unwinds as on
  Ctrl-C (a write removes its temp file; `update`, `new` and `lint` print their
  notes) and then ends the process by the signal it recorded, with no
  `Interrupted.` line, past a closed stderr pipe too and whatever the unwind
  raised in the exception's place (a note printed to a terminal that hung up
  fails with `EIO`); `_run_past_closed_stderr` re-raises `_Terminated` as it
  does `KeyboardInterrupt`

### Errors

A refusal of the state of the wiki or its checkout raises `ValueError`, as a bad
argument or setting does, though `RuntimeError` is the usual type for an invalid
state: merge conflict markers, the legacy `_config/` layout, a path that
encloses a wiki, a settings file the checkout lost while git still holds it.
Changing the type would break every Python caller that catches `ValueError`, and
2.0 has no Python API, so the change would buy nothing that lasts. A new state
refusal raises `ValueError` too; a public command prints either type as the same
`Error:` line with exit 2.

### Event Hooks

Event hooks follow a uniform shape: the per-kind `on_<kind>` hooks on `Wiki`
(`core/wiki.py`) each carry a `logging_level: int = logging.<LEVEL>` signature
default and delegate to the `on_notice` funnel. `on_notice` itself is the one
exception: it takes `logging_level: Optional[int] = None`, and severity falls
back to the event's own `logging_level`.

### Clock

Every wall-clock read goes through `_now` (`core/wiki.py`), so the
`WIKI_FREEZE_TIME` test seam governs all of them: when the variable holds an RFC
3339 instant, `_now` returns that instant instead of the clock's. `_pinned_now`
is the one reader and validator of the variable. The `@command` wrapper calls it
as each public command starts — after typer has parsed the command line, before
the command's own option checks: an invalid value is a command error, and a
valid one opens stderr with the fixed `_PINNED_CLOCK_NOTICE` line, so a seam
left set in a real shell is never silent. Help, `--version` and a parse error
never reach the wrapper, so they never read the variable. A private command is
exempt: git reads the `_merge` driver's exit code as the merge outcome, and the
driver reads no clock. A new clock read calls `_now`, never `datetime.now`
(`grep -rn --include='*.py' 'datetime\.now' wiki` shows the one call, in
`_now`).

### Parity Harness

`parity/` compares two sides: each is an argv prefix that the harness runs under
one built environment, on its own copy-on-write clone of one snapshot, at the
same absolute path. `python -m parity matrix` compares two sides over the
command matrix, and `python -m parity selfcheck` proves the harness with one
side: clean under two hash seeds, then against a doctored copy for each check in
the spec's table; the unit tests in `tests/test_parity` pin the rules no
doctored check reaches. `parity/SPEC.md` is the specification, and a change to a
rule changes the spec and the matching doctored check or unit test in the same
commit. Two sides that fail the same way agree on everything, so each matrix
case names the exit codes it allows (`_case` in `parity/matrix.py`), and a
search or match draws its word from the text the command reads; a new case
states both. The harness treats a side as a black box, so it imports nothing
from `wiki`. Corpus paths come only from the TOML file a run names: nothing
committed names a wiki the harness ran on, its paths, its sizes or its text, and
result files stay outside the repository. The harness snapshots a checkout and
runs only in clones, in a new work folder outside any wiki.

### Run Bracket

Every operation the `Wiki` class docstring names carries `@format.run_scoped`
(`core/format.py`): the bracket memoizes composed frontmatter blocks and quoting
verdicts for one operation. A nested operation — `new` runs `update` — joins the
enclosing run rather than opening its own, so the memo is freed when the
outermost operation returns or raises. A subclass operation that reads
frontmatter itself carries the decorator too, whether or not it calls the base
method: a call inside a run joins it. The decorator count
(`grep -c '@format.run_scoped' wiki/core/wiki.py`) equals the count of
operations the class docstring names.

### Settings Check

An operation that reads policy (`update`, `new`, `lint`, `map`, `search`,
`match`) opens with `self._validate_settings()` (`core/wiki.py`), and `init`
runs it on its seed before its first write: every settings block, in the order
`docs/configuration.rst` lists them. `read`, `update_config`, `_settle_stamps`
and `canonicalize_index` never call it; each reads only the per-block policy
properties it uses, so a page stays readable, the repair runnable and a merge
settled on a wiki with a broken block elsewhere. A settings check that follows a
path in the checkout stays out of the routine: the one there is,
`_refuse_aliased_link_folders`, runs in `lint` and `init`. The routine's one
read outside the settings file is the lookup of a named `timestamp.timezone` in
the interpreter's zone database, which reads its zone file.

`init`, `update`, `new` and `lint` then call `self._warn_settings()`, which
emits a `settings_warning` notice for each setting the file holds to no effect,
ahead of every other notice: `update`, `new` and `lint` straight after the
check, `init` once its settings file stands (the seed it writes, or the file it
keeps). No other operation calls it and no settings property emits a notice, so
`read`, `search`, `match`, `map`, `update_config`, the merge driver's engines
and a linked wiki's stay silent. The keys the file may hold are the
`Wiki.settings_keys` table; a new settings key joins the table and
`docs/configuration.rst` together.

### Install Check

`init` and `config` make every refusal before their first write, so a refused
run leaves the tree as it was. The checks read what the writes use:
`_plan_vault` (`core/wiki.py`) plans every top-level `.obsidian/` JSON file
`update_config` writes, and `read_merge_wiring` (`cli/utils.py`) refuses an
attributes file the merge driver's wiring cannot read; `write_merge_wiring`
reads each file again and appends to what it holds then, so an edit committed
during the run is kept. `_check_vault` checks every folder `update_config` makes
and every file it writes, so a step added to `update_config` gets its check in
`_check_vault` in the same change.

### Link Check

A command that writes in the wiki (`init`, `config`, `update`, `new`, `search`,
`map`) calls `Wiki._check_links` (`core/wiki.py`) before its first write, with
the paths `named_paths` (`cli/utils.py`) gives for its `--path` and the level of
what it writes under `.wiki`; `init` and `config` pass the same listing to
`_check_vault`. A run that writes nothing (`lint`, `read`, `match`,
`update --check`, `map --no-words`) skips it and reads through every link. A
folder or file a command writes in or through under `.wiki` gets its path in
`_check_links` in the same change; a file written whole replaces a link and
needs none.

### Shell Scripts

The only shell script in the `wiki/` package is `_assets/git/merge_index.sh`,
the git merge driver for `_index.md` files — `wiki init`/`wiki config` wire it
into a target wiki's `.gitattributes` (`merge=wiki`), git invokes the hidden
`wiki _merge` command, and the command dispatches `_index.md` pathnames to the
script with fixed positional args. It is a merge driver, not a CLI; match its
existing conventions when editing it.
